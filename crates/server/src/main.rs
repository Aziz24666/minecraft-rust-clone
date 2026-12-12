use std::{
    collections::HashMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};

use rustcraft_core::{
    initial_mobs, BlockEdit, MobKind, MobState, Packet, PlayerState, Recipe,
    SavedPlayer, SavedWorld, ServerInfo, World, AIR, BLOCK_COUNT, ITEM_APPLE, ITEM_COOKED_MEAT,
    ITEM_RAW_MEAT, MAX_EDITS, MAX_PLAYERS, WORLD_DEPTH, WORLD_HEIGHT, WORLD_WIDTH,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UdpSocket,
    time::{interval, Instant},
};

const MAX_DATAGRAM: usize = 4_096;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);
const EDIT_REACH: f32 = 8.5;

struct Peer {
    player: PlayerState,
    last_seen: Instant,
    next_survival_tick: Instant,
    next_damage_tick: Instant,
    next_regen_tick: Instant,
    next_attack: Instant,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = argument_value("--bind").unwrap_or_else(|| "0.0.0.0:25565".to_owned());
    let save_path = PathBuf::from(
        argument_value("--world-save").unwrap_or_else(|| "rustcraft-world.json".to_owned()),
    );
    let world_name = argument_value("--server-name").unwrap_or_else(|| "Rustcraft Server".to_owned());
    let directory = argument_value("--directory");
    let advertised_address = argument_value("--public-address");
    let socket = UdpSocket::bind(&bind).await?;
    println!("Rustcraft server listening on {}", socket.local_addr()?);
    println!("Max players: {MAX_PLAYERS}. World file: {}", save_path.display());

    let mut world = World::new();
    let mut peers: HashMap<SocketAddr, Peer> = HashMap::new();
    let mut edits: HashMap<(i16, i16, i16), u8> = HashMap::new();
    let mut saved_players: HashMap<String, SavedPlayer> = HashMap::new();
    if let Ok(bytes) = fs::read(&save_path) {
        match serde_json::from_slice::<SavedWorld>(&bytes) {
            Ok(save) if save.version == 1 => {
                for edit in save.edits {
                    if valid_edit(edit) {
                        world.set(edit.x, edit.y, edit.z, edit.block);
                        edits.insert((edit.x, edit.y, edit.z), edit.block);
                    }
                }
                for player in save.players {
                    saved_players.insert(player.name.to_lowercase(), player);
                }
                println!("Loaded {} saved edits and {} saved players", edits.len(), saved_players.len());
            }
            Ok(_) => eprintln!("Ignoring world save with an unsupported version"),
            Err(error) => eprintln!("Could not read world save: {error}"),
        }
    }

    let mut mobs: HashMap<u64, MobState> = initial_mobs(&world)
        .into_iter()
        .map(|mob| (mob.id, mob))
        .collect();
    let mut mob_attack_ready = HashMap::<u64, Instant>::new();
    let mut next_id = 1u64;
    let mut buffer = [0u8; MAX_DATAGRAM];
    let mut ticker = interval(Duration::from_millis(100));
    let mut tick_count = 0u64;
    let mut dirty = false;
    let mut last_save = Instant::now();
    let mut last_directory_register = Instant::now() - Duration::from_secs(20);

    loop {
        tokio::select! {
            received = socket.recv_from(&mut buffer) => {
                let (length, address) = received?;
                let Ok(packet) = serde_json::from_slice::<Packet>(&buffer[..length]) else {
                    continue;
                };

                match packet {
                    Packet::Hello { name } => {
                        let clean_name = clean_name(&name);
                        if peers.contains_key(&address) {
                            let player = {
                                let peer = peers.get_mut(&address).expect("peer was checked above");
                                peer.player.name = clean_name;
                                peer.last_seen = Instant::now();
                                peer.player.clone()
                            };
                            send_packet(
                                &socket,
                                address,
                                &Packet::Welcome {
                                    player,
                                    players: player_list(&peers, Some(address)),
                                    mobs: mob_list(&mobs),
                                },
                            ).await;
                            for ((x, y, z), block) in &edits {
                                send_packet(
                                    &socket,
                                    address,
                                    &Packet::Edit {
                                        edit: BlockEdit { x: *x, y: *y, z: *z, block: *block },
                                    },
                                ).await;
                            }
                            continue;
                        }
                        if peers.len() >= MAX_PLAYERS {
                            send_packet(
                                &socket,
                                address,
                                &Packet::System { text: "Server is full".to_owned() },
                            ).await;
                            continue;
                        }

                        let saved = saved_players.remove(&clean_name.to_lowercase());
                        let spawn = world.spawn_position();
                        let player = PlayerState {
                            id: next_id,
                            name: clean_name,
                            position: saved.as_ref().map(|item| item.position).unwrap_or(spawn),
                            yaw: 0.0,
                            health: saved.as_ref().map(|item| item.health.min(20)).unwrap_or(20),
                            hunger: saved.as_ref().map(|item| item.hunger.min(20)).unwrap_or(20),
                            inventory: saved.map(|item| item.inventory).unwrap_or_default(),
                        };
                        next_id = next_id.wrapping_add(1).max(1);
                        let now = Instant::now();
                        peers.insert(address, Peer {
                            player: player.clone(),
                            last_seen: now,
                            next_survival_tick: now + Duration::from_secs(40),
                            next_damage_tick: now + Duration::from_secs(4),
                            next_regen_tick: now + Duration::from_secs(5),
                            next_attack: now,
                        });
                        send_packet(
                            &socket,
                            address,
                            &Packet::Welcome {
                                player: player.clone(),
                                players: player_list(&peers, Some(address)),
                                mobs: mob_list(&mobs),
                            },
                        ).await;
                        for ((x, y, z), block) in &edits {
                            send_packet(
                                &socket,
                                address,
                                &Packet::Edit {
                                    edit: BlockEdit { x: *x, y: *y, z: *z, block: *block },
                                },
                            ).await;
                        }
                        broadcast(
                            &socket,
                            &peers,
                            &Packet::System { text: format!("{} joined", player.name) },
                        ).await;
                        broadcast_players(&socket, &peers).await;
                    }
                    Packet::Move { position, yaw } => {
                        let Some(peer) = peers.get_mut(&address) else { continue };
                        if position.iter().any(|value| !value.is_finite()) || !yaw.is_finite() {
                            continue;
                        }
                        peer.player.position = [
                            position[0].clamp(0.5, WORLD_WIDTH as f32 - 0.5),
                            position[1].clamp(-10.0, WORLD_HEIGHT as f32 + 8.0),
                            position[2].clamp(0.5, WORLD_DEPTH as f32 - 0.5),
                        ];
                        peer.player.yaw = yaw;
                        peer.last_seen = Instant::now();
                        dirty = true;
                    }
                    Packet::Edit { edit } => {
                        if !valid_edit(edit) {
                            continue;
                        }
                        let key = (edit.x, edit.y, edit.z);
                        if !edits.contains_key(&key) && edits.len() >= MAX_EDITS {
                            send_packet(&socket, address, &Packet::System { text: "World edit limit reached".to_owned() }).await;
                            continue;
                        }
                        let old_block = edits.get(&key).copied().unwrap_or_else(|| world.get(edit.x, edit.y, edit.z));
                        let result = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            if !within_reach(&peer.player, edit) {
                                Err("That block is out of reach")
                            } else if edit.block == AIR {
                                if old_block == AIR {
                                    Err("There is no block there")
                                } else if !peer.player.inventory.add(old_block, 1) {
                                    Err("Inventory stack is full")
                                } else {
                                    Ok(peer.player.clone())
                                }
                            } else if old_block != AIR {
                                Err("That space is occupied")
                            } else if !peer.player.inventory.remove(edit.block, 1) {
                                Err("You do not have that block")
                            } else {
                                Ok(peer.player.clone())
                            }
                        };
                        match result {
                            Ok(player) => {
                                world.set(edit.x, edit.y, edit.z, edit.block);
                                edits.insert(key, edit.block);
                                dirty = true;
                                send_packet(&socket, address, &Packet::Inventory {
                                    inventory: player.inventory,
                                    health: player.health,
                                    hunger: player.hunger,
                                }).await;
                                broadcast(&socket, &peers, &Packet::Edit { edit }).await;
                            }
                            Err(message) => send_packet(&socket, address, &Packet::System { text: message.to_owned() }).await,
                        }
                    }
                    Packet::Craft { recipe } => {
                        let result = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            if recipe.craft(&mut peer.player.inventory) {
                                Ok(peer.player.clone())
                            } else {
                                Err("Missing ingredients or crafting table")
                            }
                        };
                        match result {
                            Ok(player) => {
                                dirty = true;
                                send_inventory(&socket, address, &player).await
                            }
                            Err(message) => send_packet(&socket, address, &Packet::System { text: message.to_owned() }).await,
                        }
                    }
                    Packet::Eat { item } => {
                        let hunger_gain: u8 = match item {
                            ITEM_APPLE => 4,
                            ITEM_RAW_MEAT => 2,
                            ITEM_COOKED_MEAT => 7,
                            _ => 0,
                        };
                        if hunger_gain == 0 {
                            continue;
                        }
                        let result = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            if peer.player.hunger >= 20 || !peer.player.inventory.remove(item, 1) {
                                None
                            } else {
                                peer.player.hunger = peer.player.hunger.saturating_add(hunger_gain).min(20);
                                Some(peer.player.clone())
                            }
                        };
                        if let Some(player) = result {
                            dirty = true;
                            send_inventory(&socket, address, &player).await;
                        }
                    }
                    Packet::Damage { amount } => {
                        if amount == 0 || amount > 8 {
                            continue;
                        }
                        let result = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            peer.player.health = peer.player.health.saturating_sub(amount);
                            if peer.player.health == 0 {
                                peer.player.position = world.spawn_position();
                                peer.player.health = 20;
                                peer.player.hunger = peer.player.hunger.min(12);
                                Some((peer.player.clone(), true))
                            } else {
                                Some((peer.player.clone(), false))
                            }
                        };
                        if let Some((player, defeated)) = result {
                            dirty = true;
                            send_inventory(&socket, address, &player).await;
                            if defeated {
                                send_packet(&socket, address, &Packet::System { text: "You were defeated and returned to spawn".to_owned() }).await;
                                send_packet(&socket, address, &Packet::Respawn { position: player.position }).await;
                            }
                        }
                    }
                    Packet::Attack { mob_id } => {
                        let now = Instant::now();
                        let Some(attacker) = peers.get_mut(&address) else { continue };
                        attacker.last_seen = now;
                        if now < attacker.next_attack {
                            continue;
                        }
                        let Some(mob) = mobs.get_mut(&mob_id) else { continue };
                        if distance_squared(attacker.player.position, mob.position) > 25.0 {
                            continue;
                        }
                        attacker.next_attack = now + Duration::from_millis(550);
                        let damage = if attacker.player.inventory.count(rustcraft_core::ITEM_STONE_PICKAXE) > 0 { 6 } else if attacker.player.inventory.count(rustcraft_core::ITEM_WOODEN_PICKAXE) > 0 { 4 } else { 2 };
                        mob.health = mob.health.saturating_sub(damage);
                        let defeated = mob.health == 0;
                        let kind = mob.kind;
                        if defeated {
                            mobs.remove(&mob_id);
                            let player = if let Some(peer) = peers.get_mut(&address) {
                                let drop = if matches!(kind, MobKind::Cow | MobKind::Pig) { ITEM_RAW_MEAT } else { ITEM_APPLE };
                                peer.player.inventory.add(drop, 1);
                                Some(peer.player.clone())
                            } else { None };
                            if let Some(player) = player {
                                dirty = true;
                                send_inventory(&socket, address, &player).await;
                            }
                        }
                        broadcast_mobs(&socket, &peers, &mobs).await;
                    }
                    Packet::Chat { text, .. } => {
                        let from = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            peer.player.name.clone()
                        };
                        let text = clean_chat(&text);
                        if !text.is_empty() {
                            broadcast(&socket, &peers, &Packet::Chat { from, text }).await;
                        }
                    }
                    Packet::Welcome { .. }
                    | Packet::Players { .. }
                    | Packet::Inventory { .. }
                    | Packet::Mobs { .. }
                    | Packet::Respawn { .. }
                    | Packet::System { .. } => {}
                }
            }
            _ = ticker.tick() => {
                tick_count += 1;
                let now = Instant::now();
                let before = peers.len();
                peers.retain(|_, peer| peer.last_seen.elapsed() < CLIENT_TIMEOUT);
                if peers.len() != before {
                    broadcast_players(&socket, &peers).await;
                    dirty = true;
                }

                let updates = update_survival(&mut peers, now, &world);
                dirty |= !updates.is_empty();
                for (address, player, message) in updates {
                    send_inventory(&socket, address, &player).await;
                    if let Some(message) = message {
                        send_packet(&socket, address, &Packet::System { text: message }).await;
                        send_packet(&socket, address, &Packet::Respawn { position: player.position }).await;
                    }
                }
                let damage = update_mobs(&mut mobs, &peers, &world, tick_count, now, &mut mob_attack_ready);
                for (address, amount) in damage {
                    if let Some(peer) = peers.get_mut(&address) {
                        peer.player.health = peer.player.health.saturating_sub(amount);
                        let mut message = None;
                        if peer.player.health == 0 {
                            peer.player.position = world.spawn_position();
                            peer.player.health = 20;
                            peer.player.hunger = peer.player.hunger.min(12);
                            message = Some("You were defeated and returned to spawn".to_owned());
                        }
                        let player = peer.player.clone();
                        send_inventory(&socket, address, &player).await;
                        if let Some(text) = message {
                            send_packet(&socket, address, &Packet::System { text }).await;
                            send_packet(&socket, address, &Packet::Respawn { position: player.position }).await;
                        }
                    }
                }
                if tick_count % 10 == 0 {
                    broadcast_players(&socket, &peers).await;
                    broadcast_mobs(&socket, &peers, &mobs).await;
                }

                if dirty && last_save.elapsed() >= Duration::from_secs(5) {
                    save_checkpoint(&save_path, &edits, &peers, &mut saved_players);
                    dirty = false;
                    last_save = now;
                }
                if let (Some(directory), Some(address)) = (&directory, &advertised_address) {
                    if last_directory_register.elapsed() >= Duration::from_secs(15) {
                        let info = ServerInfo {
                            name: world_name.clone(),
                            address: address.clone(),
                            players: peers.len(),
                            max_players: MAX_PLAYERS,
                        };
                        register_with_directory(directory, &info).await;
                        last_directory_register = now;
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => {
                save_checkpoint(&save_path, &edits, &peers, &mut saved_players);
                println!("Saved world to {}", save_path.display());
                return Ok(());
            }
        }
    }
}

fn argument_value(flag: &str) -> Option<String> {
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        if argument == flag {
            return arguments.next();
        }
    }
    None
}

fn clean_name(name: &str) -> String {
    let name: String = name.chars().filter(|character| !character.is_control()).take(16).collect();
    let name = name.trim();
    if name.is_empty() { "Player".to_owned() } else { name.to_owned() }
}

fn clean_chat(text: &str) -> String {
    text.chars().filter(|character| !character.is_control()).take(240).collect::<String>().trim().to_owned()
}

fn valid_edit(edit: BlockEdit) -> bool {
    edit.x >= 0 && edit.x < WORLD_WIDTH as i16
        && edit.y >= 0 && edit.y < WORLD_HEIGHT as i16
        && edit.z >= 0 && edit.z < WORLD_DEPTH as i16
        && edit.block < BLOCK_COUNT
}

fn within_reach(player: &PlayerState, edit: BlockEdit) -> bool {
    let target = [edit.x as f32 + 0.5, edit.y as f32 + 0.5, edit.z as f32 + 0.5];
    distance_squared([player.position[0], player.position[1] + 1.1, player.position[2]], target) <= EDIT_REACH * EDIT_REACH
}

fn distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn player_list(peers: &HashMap<SocketAddr, Peer>, exclude: Option<SocketAddr>) -> Vec<PlayerState> {
    peers.iter().filter(|(address, _)| Some(**address) != exclude).map(|(_, peer)| peer.player.clone()).collect()
}

fn mob_list(mobs: &HashMap<u64, MobState>) -> Vec<MobState> {
    mobs.values().cloned().collect()
}

async fn broadcast_players(socket: &UdpSocket, peers: &HashMap<SocketAddr, Peer>) {
    broadcast(socket, peers, &Packet::Players { players: player_list(peers, None) }).await;
}

async fn broadcast_mobs(socket: &UdpSocket, peers: &HashMap<SocketAddr, Peer>, mobs: &HashMap<u64, MobState>) {
    broadcast(socket, peers, &Packet::Mobs { mobs: mob_list(mobs) }).await;
}

async fn broadcast(socket: &UdpSocket, peers: &HashMap<SocketAddr, Peer>, packet: &Packet) {
    for address in peers.keys().copied() {
        send_packet(socket, address, packet).await;
    }
}

async fn send_inventory(socket: &UdpSocket, address: SocketAddr, player: &PlayerState) {
    send_packet(socket, address, &Packet::Inventory {
        inventory: player.inventory.clone(),
        health: player.health,
        hunger: player.hunger,
    }).await;
}

async fn send_packet(socket: &UdpSocket, address: SocketAddr, packet: &Packet) {
    if let Ok(bytes) = serde_json::to_vec(packet) {
        let _ = socket.send_to(&bytes, address).await;
    }
}

fn save_checkpoint(
    path: &Path,
    edits: &HashMap<(i16, i16, i16), u8>,
    peers: &HashMap<SocketAddr, Peer>,
    saved_players: &mut HashMap<String, SavedPlayer>,
) {
    for peer in peers.values() {
        let player = &peer.player;
        saved_players.insert(player.name.to_lowercase(), SavedPlayer {
            name: player.name.clone(),
            position: player.position,
            health: player.health,
            hunger: player.hunger,
            inventory: player.inventory.clone(),
        });
    }
    let save = SavedWorld {
        version: 1,
        edits: edits.iter().map(|((x, y, z), block)| BlockEdit { x: *x, y: *y, z: *z, block: *block }).collect(),
        players: saved_players.values().cloned().collect(),
    };
    let Ok(bytes) = serde_json::to_vec_pretty(&save) else { return };
    let temporary = path.with_extension("json.tmp");
    if fs::write(&temporary, bytes).is_err() {
        eprintln!("Could not write temporary save {}", temporary.display());
        return;
    }
    if fs::rename(&temporary, path).is_err() {
        let _ = fs::remove_file(path);
        if fs::rename(&temporary, path).is_err() {
            eprintln!("Could not replace world save {}", path.display());
        }
    }
}

fn update_survival(
    peers: &mut HashMap<SocketAddr, Peer>,
    now: Instant,
    world: &World,
) -> Vec<(SocketAddr, PlayerState, Option<String>)> {
    let mut updates = Vec::new();
    for (address, peer) in peers.iter_mut() {
        let mut changed = false;
        let mut message = None;
        if now >= peer.next_survival_tick {
            peer.player.hunger = peer.player.hunger.saturating_sub(1);
            peer.next_survival_tick = now + Duration::from_secs(40);
            changed = true;
        }
        if peer.player.hunger == 0 && peer.player.health > 0 && now >= peer.next_damage_tick {
            peer.player.health = peer.player.health.saturating_sub(1);
            peer.next_damage_tick = now + Duration::from_secs(4);
            changed = true;
        } else if peer.player.hunger >= 18 && peer.player.health < 20 && now >= peer.next_regen_tick {
            peer.player.health = (peer.player.health + 1).min(20);
            peer.next_regen_tick = now + Duration::from_secs(5);
            changed = true;
        }
        if peer.player.health == 0 {
            peer.player.position = world.spawn_position();
            peer.player.health = 20;
            peer.player.hunger = peer.player.hunger.min(12);
            message = Some("You were defeated and returned to spawn".to_owned());
            changed = true;
        }
        if changed {
            updates.push((*address, peer.player.clone(), message));
        }
    }
    updates
}

fn update_mobs(
    mobs: &mut HashMap<u64, MobState>,
    peers: &HashMap<SocketAddr, Peer>,
    world: &World,
    tick: u64,
    now: Instant,
    attack_ready: &mut HashMap<u64, Instant>,
) -> Vec<(SocketAddr, u8)> {
    let mut damage = Vec::new();
    for mob in mobs.values_mut() {
        let target = if mob.kind.hostile() {
            peers.iter().min_by(|(_, a), (_, b)| {
                distance_squared(a.player.position, mob.position)
                    .partial_cmp(&distance_squared(b.player.position, mob.position))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        } else { None };
        let mut direction = [0.0f32, 0.0];
        let mut speed = 0.0;
        if let Some((address, peer)) = target {
            let dx = peer.player.position[0] - mob.position[0];
            let dz = peer.player.position[2] - mob.position[2];
            let distance = (dx * dx + dz * dz).sqrt();
            if distance > 1.1 {
                direction = [dx / distance, dz / distance];
                speed = 1.15;
            } else if now >= *attack_ready.entry(mob.id).or_insert(now) {
                damage.push((*address, 2));
                attack_ready.insert(mob.id, now + Duration::from_secs(1));
            }
        } else {
            let phase = ((tick / 80 + mob.id * 7) % 8) as f32 * std::f32::consts::FRAC_PI_4;
            direction = [phase.cos(), phase.sin()];
            speed = 0.25;
        }
        mob.position[0] = (mob.position[0] + direction[0] * speed * 0.1).clamp(1.0, WORLD_WIDTH as f32 - 2.0);
        mob.position[2] = (mob.position[2] + direction[1] * speed * 0.1).clamp(1.0, WORLD_DEPTH as f32 - 2.0);
        let x = mob.position[0].floor() as usize;
        let z = mob.position[2].floor() as usize;
        let surface = world.surface_y(x, z);
        mob.position[1] = surface as f32 + 1.0;
    }
    damage
}

async fn register_with_directory(directory: &str, info: &ServerInfo) {
    let Ok(body) = serde_json::to_vec(info) else { return };
    let Ok(Ok(mut stream)) = tokio::time::timeout(Duration::from_secs(2), tokio::net::TcpStream::connect(directory)).await else { return };
    let request = format!(
        "POST /register HTTP/1.1\r\nHost: {directory}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    if stream.write_all(request.as_bytes()).await.is_err() || stream.write_all(&body).await.is_err() { return; }
    let mut response = [0u8; 512];
    let _ = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut response)).await;
}
