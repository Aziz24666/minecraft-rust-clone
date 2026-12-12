use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs, UdpSocket},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

use macroquad::prelude::*;
use rustcraft_core::{
    initial_mobs, BlockEdit, Inventory, MobKind, MobState, Packet, PlayerState, Recipe,
    ServerInfo, World, AIR, BLOCK_COUNT, DIRT, GRASS, HOTBAR_BLOCKS, ITEM_APPLE,
    ITEM_COOKED_MEAT, ITEM_RAW_MEAT, LEAVES, SAND, STONE, WOOD, WORLD_DEPTH,
    WORLD_HEIGHT, WORLD_WIDTH,
};

const PLAYER_HEIGHT: f32 = 1.8;
const PLAYER_RADIUS: f32 = 0.3;
const WALK_SPEED: f32 = 5.2;
const JUMP_SPEED: f32 = 8.1;
const REACH: f32 = 6.0;

#[derive(Clone, Copy)]
struct RayHit {
    x: i16,
    y: i16,
    z: i16,
    previous: (i16, i16, i16),
}

struct ClientNet {
    socket: UdpSocket,
    server: std::net::SocketAddr,
    id: Option<u64>,
    players: HashMap<u64, PlayerState>,
    mobs: HashMap<u64, MobState>,
    messages: Vec<String>,
    last_hello: Instant,
    last_move: Instant,
}

impl ClientNet {
    fn connect(server: std::net::SocketAddr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            server,
            id: None,
            players: HashMap::new(),
            mobs: HashMap::new(),
            messages: Vec::new(),
            last_hello: Instant::now() - Duration::from_secs(2),
            last_move: Instant::now(),
        })
    }

    fn send(&self, packet: &Packet) {
        if let Ok(bytes) = serde_json::to_vec(packet) {
            let _ = self.socket.send_to(&bytes, self.server);
        }
    }

    fn poll(
        &mut self,
        world: &mut World,
        position: &mut Vec3,
        yaw: &mut f32,
        inventory: &mut Inventory,
        health: &mut u8,
        hunger: &mut u8,
    ) {
        let mut buffer = [0u8; 4096];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((length, source)) if source == self.server => {
                    let Ok(packet) = serde_json::from_slice::<Packet>(&buffer[..length]) else {
                        continue;
                    };
                    match packet {
                        Packet::Welcome { player, players, mobs } => {
                            self.id = Some(player.id);
                            *position = vec3(player.position[0], player.position[1], player.position[2]);
                            *yaw = player.yaw;
                            *inventory = player.inventory;
                            *health = player.health;
                            *hunger = player.hunger;
                            self.players = players
                                .into_iter()
                                .filter(|other| Some(other.id) != self.id)
                                .map(|other| (other.id, other))
                                .collect();
                            self.mobs = mobs.into_iter().map(|mob| (mob.id, mob)).collect();
                            self.push_message("Connected to server");
                        }
                        Packet::Players { players } => {
                            let own_id = self.id;
                            self.players = players
                                .into_iter()
                                .filter(|player| Some(player.id) != own_id)
                                .map(|player| (player.id, player))
                                .collect();
                        }
                        Packet::Edit { edit } => apply_edit(world, edit),
                        Packet::Inventory { inventory: new_inventory, health: new_health, hunger: new_hunger } => {
                            *inventory = new_inventory;
                            *health = new_health;
                            *hunger = new_hunger;
                        }
                        Packet::Mobs { mobs } => {
                            self.mobs = mobs.into_iter().map(|mob| (mob.id, mob)).collect();
                        }
                        Packet::Damage { amount } => *health = (*health).saturating_sub(amount),
                        Packet::Respawn { position: spawn } => {
                            *position = vec3(spawn[0], spawn[1], spawn[2]);
                            *health = 20;
                        }
                        Packet::Chat { from, text } => self.push_message(&format!("{from}: {text}")),
                        Packet::System { text } => self.push_message(&text),
                        Packet::Hello { .. }
                        | Packet::Move { .. }
                        | Packet::Craft { .. }
                        | Packet::Eat { .. }
                        | Packet::Attack { .. } => {}
                    }
                }
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    fn push_message(&mut self, text: &str) {
        self.messages.push(text.to_owned());
        if self.messages.len() > 8 {
            self.messages.remove(0);
        }
    }
}

#[macroquad::main("Rustcraft")]
async fn main() {
    let name = argument_value("--name").unwrap_or_else(|| "Player".to_owned());
    let name = name.chars().take(16).collect::<String>();
    let directory = argument_value("--directory").unwrap_or_else(|| "127.0.0.1:27600".to_owned());
    let directory_updates = spawn_directory_poll(directory);
    let mut servers = Vec::new();
    let mut selected_server = 0usize;
    let mut net = argument_value("--connect")
        .and_then(|address| resolve_address(&address))
        .and_then(|address| ClientNet::connect(address).ok());

    let mut world = World::new();
    let spawn = world.spawn_position();
    let mut position = vec3(spawn[0], spawn[1], spawn[2]);
    let mut velocity = Vec3::ZERO;
    let mut yaw = 0.0f32;
    let mut pitch = 0.0f32;
    let mut grounded = false;
    let mut inventory = Inventory::default();
    let mut health = 20u8;
    let mut hunger = 20u8;
    let mut local_mobs: HashMap<u64, MobState> = initial_mobs(&world)
        .into_iter()
        .map(|mob| (mob.id, mob))
        .collect();
    let mut selected = 0usize;
    let mut chat_open = false;
    let mut crafting_open = false;
    let mut directory_open = false;
    let mut chat_input = String::new();
    let mut last_edit = Instant::now() - Duration::from_secs(1);
    let mut next_hunger_tick = Instant::now() + Duration::from_secs(40);
    let mut next_starvation_tick = Instant::now() + Duration::from_secs(4);
    let mut next_regen_tick = Instant::now() + Duration::from_secs(5);
    let mut next_local_mob_damage = Instant::now();

    set_cursor_grab(true);
    show_mouse(false);

    loop {
        let dt = get_frame_time().clamp(0.0, 0.05);
        while let Ok(listing) = directory_updates.try_recv() {
            servers = listing;
            selected_server = if servers.is_empty() { 0 } else { selected_server.min(servers.len() - 1) };
        }
        if let Some(client) = &mut net {
            client.poll(&mut world, &mut position, &mut yaw, &mut inventory, &mut health, &mut hunger);
            if client.id.is_none() && client.last_hello.elapsed() >= Duration::from_secs(1) {
                client.send(&Packet::Hello { name: name.clone() });
                client.last_hello = Instant::now();
            }
        }
        let online = net.as_ref().is_some_and(|client| client.id.is_some());

        if is_key_pressed(KeyCode::Enter) {
            if chat_open {
                let message = chat_input.trim().to_owned();
                if !message.is_empty() {
                    if let Some(client) = &net {
                        client.send(&Packet::Chat { from: String::new(), text: message });
                    }
                }
                chat_input.clear();
                chat_open = false;
                set_cursor_grab(!directory_open);
                show_mouse(directory_open);
            } else if !directory_open {
                chat_open = true;
                set_cursor_grab(false);
                show_mouse(true);
            }
        }

        if chat_open {
            while let Some(character) = get_char_pressed() {
                if !character.is_control() && chat_input.chars().count() < 180 {
                    chat_input.push(character);
                }
            }
            if is_key_pressed(KeyCode::Backspace) {
                chat_input.pop();
            }
            if is_key_pressed(KeyCode::Escape) {
                chat_input.clear();
                chat_open = false;
                set_cursor_grab(!directory_open);
                show_mouse(directory_open);
            }
        } else {
            if is_key_pressed(KeyCode::M) {
                directory_open = !directory_open;
                crafting_open = false;
                set_cursor_grab(!directory_open);
                show_mouse(directory_open);
            }
            if directory_open {
                if is_key_pressed(KeyCode::Down) && !servers.is_empty() {
                    selected_server = (selected_server + 1) % servers.len();
                }
                if is_key_pressed(KeyCode::Up) && !servers.is_empty() {
                    selected_server = selected_server.checked_sub(1).unwrap_or(servers.len() - 1);
                }
                if is_key_pressed(KeyCode::Escape) {
                    directory_open = false;
                    set_cursor_grab(true);
                    show_mouse(false);
                }
                if is_key_pressed(KeyCode::Enter) && !servers.is_empty() {
                    if let Some(address) = resolve_address(&servers[selected_server].address) {
                        net = ClientNet::connect(address).ok();
                        directory_open = false;
                        set_cursor_grab(true);
                        show_mouse(false);
                    }
                }
            } else {
                if is_key_pressed(KeyCode::C) {
                    crafting_open = !crafting_open;
                }

                if crafting_open {
                    for (key, recipe) in [
                        (KeyCode::Key1, Recipe::Planks),
                        (KeyCode::Key2, Recipe::Sticks),
                        (KeyCode::Key3, Recipe::CraftingTable),
                        (KeyCode::Key4, Recipe::WoodenPickaxe),
                        (KeyCode::Key5, Recipe::StonePickaxe),
                    ] {
                        if is_key_pressed(key) {
                            if online {
                                if let Some(client) = &net {
                                    client.send(&Packet::Craft { recipe });
                                }
                            } else if !recipe.craft(&mut inventory) {
                                // Failed recipes leave all stacks untouched.
                            }
                        }
                    }
                } else {
                    for (key, index) in [
                        (KeyCode::Key1, 0),
                        (KeyCode::Key2, 1),
                        (KeyCode::Key3, 2),
                        (KeyCode::Key4, 3),
                        (KeyCode::Key5, 4),
                        (KeyCode::Key6, 5),
                    ] {
                        if is_key_pressed(key) {
                            selected = index;
                        }
                    }
                }

                if is_key_pressed(KeyCode::F) {
                    let food = [ITEM_COOKED_MEAT, ITEM_APPLE, ITEM_RAW_MEAT]
                        .into_iter()
                        .find(|item| inventory.count(*item) > 0);
                    if let Some(item) = food {
                        if online {
                            if let Some(client) = &net {
                                client.send(&Packet::Eat { item });
                            }
                        } else if inventory.remove(item, 1) {
                            hunger = hunger
                                .saturating_add(match item { ITEM_COOKED_MEAT => 7, ITEM_APPLE => 4, _ => 2 })
                                .min(20);
                        }
                    }
                }

                let mouse_delta = mouse_delta_position();
                yaw += mouse_delta.x * 0.0025;
                pitch = (pitch - mouse_delta.y * 0.0025).clamp(-1.48, 1.48);

                let forward = vec3(yaw.sin(), 0.0, -yaw.cos());
                let right = vec3(yaw.cos(), 0.0, yaw.sin());
                let mut direction = Vec3::ZERO;
                if is_key_down(KeyCode::W) { direction += forward; }
                if is_key_down(KeyCode::S) { direction -= forward; }
                if is_key_down(KeyCode::D) { direction += right; }
                if is_key_down(KeyCode::A) { direction -= right; }
                if direction.length_squared() > 0.0 { direction = direction.normalize(); }

                let mut candidate = position;
                candidate.x += direction.x * WALK_SPEED * dt;
                if !collides(&world, candidate) { position.x = candidate.x; }
                candidate = position;
                candidate.z += direction.z * WALK_SPEED * dt;
                if !collides(&world, candidate) { position.z = candidate.z; }
                if grounded && is_key_pressed(KeyCode::Space) {
                    velocity.y = JUMP_SPEED;
                    grounded = false;
                }
                velocity.y -= 22.0 * dt;
                candidate = position;
                candidate.y += velocity.y * dt;
                if collides(&world, candidate) {
                    if velocity.y < 0.0 { grounded = true; }
                    velocity.y = 0.0;
                } else {
                    grounded = false;
                    position.y = candidate.y;
                }
                if position.y < -12.0 {
                    position = vec3(spawn[0], spawn[1], spawn[2]);
                    velocity = Vec3::ZERO;
                    if online {
                        if let Some(client) = &net {
                            client.send(&Packet::Damage { amount: 4 });
                        }
                    } else {
                        health = health.saturating_sub(4);
                    }
                }

                let eye = position + vec3(0.0, 1.62, 0.0);
                let look = look_direction(yaw, pitch);
                let hit = trace_block(&world, eye, look, REACH);
                if last_edit.elapsed() >= Duration::from_millis(160) {
                    if is_mouse_button_pressed(MouseButton::Left) {
                        if let Some(hit) = hit {
                            let old_block = world.get(hit.x, hit.y, hit.z);
                            let edit = BlockEdit { x: hit.x, y: hit.y, z: hit.z, block: AIR };
                            if online {
                                if let Some(client) = &net {
                                    client.send(&Packet::Edit { edit });
                                }
                            } else if old_block != AIR {
                                inventory.add(old_block, 1);
                            }
                            apply_edit(&mut world, edit);
                            last_edit = Instant::now();
                        }
                    } else if is_mouse_button_pressed(MouseButton::Right) {
                        if let Some(hit) = hit {
                            let (x, y, z) = hit.previous;
                            let block = HOTBAR_BLOCKS[selected];
                            let edit = BlockEdit { x, y, z, block };
                            if x >= 0 && y >= 0 && z >= 0
                                && inventory.count(block) > 0
                                && !collides_with_block(position, edit)
                            {
                                if online {
                                    if let Some(client) = &net {
                                        client.send(&Packet::Edit { edit });
                                    }
                                } else {
                                    inventory.remove(block, 1);
                                }
                                apply_edit(&mut world, edit);
                                last_edit = Instant::now();
                            }
                        }
                    }
                }

                if is_mouse_button_pressed(MouseButton::Middle) {
                    let mob_id = if online {
                        if let Some(client) = &net {
                            aimed_mob(&client.mobs, eye, look)
                        } else {
                            None
                        }
                    } else {
                        aimed_mob(&local_mobs, eye, look)
                    };
                    if let Some(mob_id) = mob_id {
                        if online {
                            if let Some(client) = &net {
                                client.send(&Packet::Attack { mob_id });
                            }
                        } else if let Some(mob) = local_mobs.get_mut(&mob_id) {
                            mob.health = mob.health.saturating_sub(2);
                            if mob.health == 0 {
                                let drop = if matches!(mob.kind, MobKind::Cow | MobKind::Pig) {
                                    ITEM_RAW_MEAT
                                } else {
                                    ITEM_APPLE
                                };
                                inventory.add(drop, 1);
                                local_mobs.remove(&mob_id);
                            }
                        }
                    }
                }
            }
        }

        if !online && !directory_open {
            let now = Instant::now();
            if now >= next_hunger_tick {
                hunger = hunger.saturating_sub(1);
                next_hunger_tick = now + Duration::from_secs(40);
            }
            if hunger == 0 && health > 0 && now >= next_starvation_tick {
                health = health.saturating_sub(1);
                next_starvation_tick = now + Duration::from_secs(4);
            } else if hunger >= 18 && health < 20 && now >= next_regen_tick {
                health = (health + 1).min(20);
                next_regen_tick = now + Duration::from_secs(5);
            }
            update_local_mobs(&mut local_mobs, position, &world, dt);
            if now >= next_local_mob_damage {
                let threatened = local_mobs.values().any(|mob| mob.kind.hostile() && distance_xz(position, mob.position) < 1.4);
                if threatened {
                    health = health.saturating_sub(2);
                    next_local_mob_damage = now + Duration::from_secs(1);
                }
            }
            if health == 0 {
                position = vec3(spawn[0], spawn[1], spawn[2]);
                health = 20;
                hunger = hunger.min(12);
                velocity = Vec3::ZERO;
            }
        }

        if let Some(client) = &mut net {
            if client.last_move.elapsed() >= Duration::from_millis(50) {
                client.send(&Packet::Move { position: [position.x, position.y, position.z], yaw });
                client.last_move = Instant::now();
            }
        }

        let eye = position + vec3(0.0, 1.62, 0.0);
        let look = look_direction(yaw, pitch);
        clear_background(Color::from_rgba(135, 192, 235, 255));
        set_camera(&Camera3D {
            position: eye,
            target: eye + look,
            up: Vec3::Y,
            fovy: 70f32.to_radians(),
            z_far: 96.0,
            ..Default::default()
        });
        draw_world(&world, position);
        let active_mobs = if online { net.as_ref().map(|client| &client.mobs).unwrap_or(&local_mobs) } else { &local_mobs };
        for mob in active_mobs.values() {
            draw_mob(mob);
        }
        if let Some(client) = &net {
            for player in client.players.values() {
                let feet = vec3(player.position[0], player.position[1], player.position[2]);
                let color = if player.health < 7 { ORANGE } else { SKYBLUE };
                draw_cube(feet + vec3(0.0, 0.9, 0.0), vec3(0.62, 1.8, 0.62), None, color);
                draw_cube_wires(feet + vec3(0.0, 0.9, 0.0), vec3(0.64, 1.82, 0.64), DARKBLUE);
            }
        }
        if !chat_open && !directory_open {
            if let Some(hit) = trace_block(&world, eye, look, REACH) {
                draw_cube_wires(
                    vec3(hit.x as f32 + 0.5, hit.y as f32 + 0.5, hit.z as f32 + 0.5),
                    vec3(1.02, 1.02, 1.02),
                    BLACK,
                );
            }
        }
        set_default_camera();
        draw_hud(
            &name, &net, selected, &inventory, health, hunger, chat_open, &chat_input,
            crafting_open, directory_open, &servers, selected_server,
        );
        next_frame().await;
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

fn resolve_address(address: &str) -> Option<std::net::SocketAddr> {
    address.to_socket_addrs().ok()?.next()
}

fn spawn_directory_poll(address: String) -> Receiver<Vec<ServerInfo>> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || loop {
        if let Some(servers) = fetch_servers(&address) {
            let _ = sender.send(servers);
        }
        thread::sleep(Duration::from_secs(10));
    });
    receiver
}

fn fetch_servers(directory: &str) -> Option<Vec<ServerInfo>> {
    let address = resolve_address(directory)?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(stream, "GET /servers HTTP/1.1\r\nHost: {directory}\r\nConnection: close\r\n\r\n").ok()?;
    let mut response = Vec::new();
    stream.read_to_end(&mut response).ok()?;
    let header_end = response.windows(4).position(|window| window == b"\r\n\r\n")?;
    serde_json::from_slice(&response[header_end + 4..]).ok()
}

fn look_direction(yaw: f32, pitch: f32) -> Vec3 {
    vec3(yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos())
}

fn collides(world: &World, feet: Vec3) -> bool {
    let min_x = (feet.x - PLAYER_RADIUS).floor() as i16;
    let max_x = (feet.x + PLAYER_RADIUS).floor() as i16;
    let min_y = feet.y.floor() as i16;
    let max_y = (feet.y + PLAYER_HEIGHT - 0.01).floor() as i16;
    let min_z = (feet.z - PLAYER_RADIUS).floor() as i16;
    let max_z = (feet.z + PLAYER_RADIUS).floor() as i16;
    for y in min_y..=max_y {
        for z in min_z..=max_z {
            for x in min_x..=max_x {
                if world.get(x, y, z) != AIR {
                    return true;
                }
            }
        }
    }
    false
}

fn collides_with_block(position: Vec3, edit: BlockEdit) -> bool {
    let overlaps_x = position.x + PLAYER_RADIUS > edit.x as f32
        && position.x - PLAYER_RADIUS < edit.x as f32 + 1.0;
    let overlaps_y = position.y + PLAYER_HEIGHT > edit.y as f32
        && position.y < edit.y as f32 + 1.0;
    let overlaps_z = position.z + PLAYER_RADIUS > edit.z as f32
        && position.z - PLAYER_RADIUS < edit.z as f32 + 1.0;
    overlaps_x && overlaps_y && overlaps_z
}

fn trace_block(world: &World, origin: Vec3, direction: Vec3, distance: f32) -> Option<RayHit> {
    let mut previous = (-1, -1, -1);
    let mut last = (-1, -1, -1);
    let steps = (distance / 0.04) as usize;
    for step in 0..=steps {
        let point = origin + direction * (step as f32 * 0.04);
        let cell = (point.x.floor() as i16, point.y.floor() as i16, point.z.floor() as i16);
        if cell == last { continue; }
        if world.get(cell.0, cell.1, cell.2) != AIR {
            return Some(RayHit { x: cell.0, y: cell.1, z: cell.2, previous });
        }
        previous = cell;
        last = cell;
    }
    None
}

fn aimed_mob(mobs: &HashMap<u64, MobState>, eye: Vec3, look: Vec3) -> Option<u64> {
    mobs.values()
        .filter_map(|mob| {
            let center = vec3(mob.position[0], mob.position[1] + 0.7, mob.position[2]);
            let offset = center - eye;
            let along = offset.dot(look);
            if !(0.0..=5.0).contains(&along) { return None; }
            let side = offset - look * along;
            (side.length_squared() < 0.8).then_some((mob.id, along))
        })
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(id, _)| id)
}

fn apply_edit(world: &mut World, edit: BlockEdit) {
    if edit.block < BLOCK_COUNT {
        world.set(edit.x, edit.y, edit.z, edit.block);
    }
}

fn update_local_mobs(mobs: &mut HashMap<u64, MobState>, player: Vec3, world: &World, dt: f32) {
    let clock = get_time() as f32;
    for mob in mobs.values_mut() {
        let (dx, dz, speed) = if mob.kind.hostile() {
            let dx = player.x - mob.position[0];
            let dz = player.z - mob.position[2];
            let length = (dx * dx + dz * dz).sqrt().max(0.001);
            (dx / length, dz / length, 1.0)
        } else {
            let angle = clock * 0.35 + mob.id as f32;
            (angle.cos(), angle.sin(), 0.18)
        };
        mob.position[0] = (mob.position[0] + dx * speed * dt).clamp(1.0, WORLD_WIDTH as f32 - 2.0);
        mob.position[2] = (mob.position[2] + dz * speed * dt).clamp(1.0, WORLD_DEPTH as f32 - 2.0);
        mob.position[1] = world.surface_y(mob.position[0] as usize, mob.position[2] as usize) as f32 + 1.0;
    }
}

fn distance_xz(position: Vec3, target: [f32; 3]) -> f32 {
    let dx = position.x - target[0];
    let dz = position.z - target[2];
    (dx * dx + dz * dz).sqrt()
}

fn draw_world(world: &World, player: Vec3) {
    let center_x = player.x.floor() as i16;
    let center_z = player.z.floor() as i16;
    let radius = 26i16;
    for z in (center_z - radius).max(0)..=(center_z + radius).min(WORLD_DEPTH as i16 - 1) {
        for x in (center_x - radius).max(0)..=(center_x + radius).min(WORLD_WIDTH as i16 - 1) {
            let dx = x - center_x;
            let dz = z - center_z;
            if dx * dx + dz * dz > radius * radius { continue; }
            for y in 0..WORLD_HEIGHT as i16 {
                let block = world.get(x, y, z);
                if block == AIR { continue; }
                let center = vec3(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5);
                let color = block_color(block);
                if world.get(x + 1, y, z) == AIR { draw_cube(center + vec3(0.5, 0.0, 0.0), vec3(0.02, 1.0, 1.0), None, shade(color, 0.82)); }
                if world.get(x - 1, y, z) == AIR { draw_cube(center - vec3(0.5, 0.0, 0.0), vec3(0.02, 1.0, 1.0), None, shade(color, 0.72)); }
                if world.get(x, y + 1, z) == AIR { draw_cube(center + vec3(0.0, 0.5, 0.0), vec3(1.0, 0.02, 1.0), None, shade(color, 1.12)); }
                if world.get(x, y - 1, z) == AIR { draw_cube(center - vec3(0.0, 0.5, 0.0), vec3(1.0, 0.02, 1.0), None, shade(color, 0.56)); }
                if world.get(x, y, z + 1) == AIR { draw_cube(center + vec3(0.0, 0.0, 0.5), vec3(1.0, 1.0, 0.02), None, shade(color, 0.9)); }
                if world.get(x, y, z - 1) == AIR { draw_cube(center - vec3(0.0, 0.0, 0.5), vec3(1.0, 1.0, 0.02), None, shade(color, 0.78)); }
            }
        }
    }
}

fn shade(color: Color, factor: f32) -> Color {
    Color::new(color.r * factor, color.g * factor, color.b * factor, color.a)
}

fn block_color(block: u8) -> Color {
    match block {
        GRASS => Color::from_rgba(88, 156, 72, 255),
        DIRT => Color::from_rgba(126, 86, 55, 255),
        STONE => Color::from_rgba(123, 126, 130, 255),
        SAND => Color::from_rgba(220, 205, 145, 255),
        WOOD => Color::from_rgba(132, 91, 54, 255),
        LEAVES => Color::from_rgba(66, 139, 70, 255),
        _ => WHITE,
    }
}

fn draw_mob(mob: &MobState) {
    let feet = vec3(mob.position[0], mob.position[1], mob.position[2]);
    let (size, color) = match mob.kind {
        MobKind::Cow => (vec3(0.9, 0.9, 0.65), Color::from_rgba(92, 65, 48, 255)),
        MobKind::Pig => (vec3(0.8, 0.7, 0.65), Color::from_rgba(224, 144, 155, 255)),
        MobKind::Zombie => (vec3(0.62, 1.7, 0.55), Color::from_rgba(61, 125, 70, 255)),
        MobKind::Skeleton => (vec3(0.55, 1.75, 0.5), Color::from_rgba(207, 204, 183, 255)),
    };
    draw_cube(feet + vec3(0.0, size.y * 0.5, 0.0), size, None, color);
    draw_cube_wires(feet + vec3(0.0, size.y * 0.5, 0.0), size + vec3(0.02, 0.02, 0.02), BLACK);
}

fn draw_hud(
    name: &str,
    net: &Option<ClientNet>,
    selected: usize,
    inventory: &Inventory,
    health: u8,
    hunger: u8,
    chat_open: bool,
    chat_input: &str,
    crafting_open: bool,
    directory_open: bool,
    servers: &[ServerInfo],
    selected_server: usize,
) {
    let width = screen_width();
    let height = screen_height();
    let status = match net {
        Some(client) if client.id.is_some() => format!("Online · {} players", client.players.len() + 1),
        Some(_) => "Connecting…".to_owned(),
        None => "Singleplayer".to_owned(),
    };
    draw_text(&status, 14.0, 25.0, 22.0, WHITE);
    draw_text(&format!("HP {health:02}   FOOD {hunger:02}"), 14.0, 50.0, 22.0, WHITE);
    draw_text(
        &format!(
            "Wood {} · Planks {} · Sticks {} · Table {} · Food {} · Pickaxes {}",
            inventory.count(WOOD),
            inventory.count(rustcraft_core::ITEM_PLANKS),
            inventory.count(rustcraft_core::ITEM_STICK),
            inventory.count(rustcraft_core::ITEM_CRAFTING_TABLE),
            inventory.count(ITEM_RAW_MEAT) + inventory.count(ITEM_APPLE) + inventory.count(ITEM_COOKED_MEAT),
            inventory.count(rustcraft_core::ITEM_WOODEN_PICKAXE) + inventory.count(rustcraft_core::ITEM_STONE_PICKAXE),
        ),
        14.0,
        75.0,
        18.0,
        WHITE,
    );
    draw_text(name, width - 120.0, 25.0, 22.0, WHITE);
    draw_text(
        "WASD move · Space jump · Mouse mine/place · Middle attack · F eat · C craft · M servers · Enter chat",
        14.0,
        height - 20.0,
        18.0,
        WHITE,
    );

    for (index, block) in HOTBAR_BLOCKS.iter().enumerate() {
        let x = width * 0.5 - 153.0 + index as f32 * 51.0;
        let y = height - 82.0;
        draw_rectangle(x, y, 46.0, 46.0, Color::from_rgba(28, 31, 35, 215));
        draw_rectangle(x + 8.0, y + 8.0, 30.0, 30.0, block_color(*block));
        draw_rectangle_lines(
            x,
            y,
            46.0,
            46.0,
            if index == selected { 3.0 } else { 1.0 },
            if index == selected { YELLOW } else { LIGHTGRAY },
        );
        draw_text(&inventory.count(*block).to_string(), x + 30.0, y + 43.0, 15.0, WHITE);
    }

    draw_line(width * 0.5 - 7.0, height * 0.5, width * 0.5 + 7.0, height * 0.5, 2.0, WHITE);
    draw_line(width * 0.5, height * 0.5 - 7.0, width * 0.5, height * 0.5 + 7.0, 2.0, WHITE);

    if let Some(client) = net {
        for (index, message) in client.messages.iter().rev().take(4).enumerate() {
            draw_text(message, 14.0, height - 112.0 - index as f32 * 22.0, 19.0, WHITE);
        }
    }
    if crafting_open {
        draw_rectangle(18.0, 74.0, 360.0, 166.0, Color::from_rgba(15, 19, 22, 220));
        draw_text("CRAFTING · press a number", 30.0, 101.0, 22.0, YELLOW);
        let recipes = [
            "1  1 wood → 4 planks",
            "2  2 planks → 4 sticks",
            "3  4 planks → crafting table",
            "4  3 planks + 2 sticks + table → wooden pickaxe",
            "5  3 stone + 2 sticks + table → stone pickaxe",
        ];
        for (index, description) in recipes.iter().enumerate() {
            draw_text(description, 32.0, 128.0 + index as f32 * 22.0, 18.0, WHITE);
        }
    }
    if directory_open {
        draw_rectangle(18.0, 74.0, 520.0, 280.0, Color::from_rgba(15, 19, 22, 235));
        draw_text("SERVER BROWSER · Enter joins · M or Esc closes", 30.0, 102.0, 21.0, YELLOW);
        if servers.is_empty() {
            draw_text("No servers found. Start one with directory registration enabled.", 32.0, 138.0, 18.0, WHITE);
        }
        for (index, server) in servers.iter().take(9).enumerate() {
            let marker = if index == selected_server { ">" } else { " " };
            draw_text(
                &format!("{marker} {}  {}  ({}/{})", server.name, server.address, server.players, server.max_players),
                32.0,
                136.0 + index as f32 * 23.0,
                18.0,
                WHITE,
            );
        }
    }
    if chat_open {
        draw_rectangle(10.0, height - 48.0, width.min(700.0), 38.0, Color::from_rgba(10, 12, 15, 225));
        draw_text(&format!("> {chat_input}_"), 18.0, height - 22.0, 22.0, WHITE);
    }
}
