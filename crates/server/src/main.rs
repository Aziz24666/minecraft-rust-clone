use std::{collections::HashMap, net::SocketAddr, time::Duration};

use rustcraft_core::{
    BlockEdit, Packet, PlayerState, World, BLOCK_COUNT, MAX_EDITS, MAX_PLAYERS, WORLD_DEPTH,
    WORLD_HEIGHT, WORLD_WIDTH,
};
use tokio::{
    net::UdpSocket,
    time::{interval, Instant},
};

const MAX_DATAGRAM: usize = 4_096;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(60);
const EDIT_REACH: f32 = 8.5;

struct Peer {
    player: PlayerState,
    last_seen: Instant,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let bind = argument_value("--bind").unwrap_or_else(|| "0.0.0.0:25565".to_owned());
    let socket = UdpSocket::bind(&bind).await?;
    println!("Rustcraft server listening on {}", socket.local_addr()?);
    println!("Max players: {MAX_PLAYERS}. Stop with Ctrl+C.");

    let world = World::new();
    let mut peers: HashMap<SocketAddr, Peer> = HashMap::new();
    let mut edits: HashMap<(i16, i16, i16), u8> = HashMap::new();
    let mut next_id = 1u64;
    let mut buffer = [0u8; MAX_DATAGRAM];
    let mut ticker = interval(Duration::from_millis(100));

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
                            let id = {
                                let peer = peers.get_mut(&address).expect("peer was checked above");
                                peer.player.name = clean_name;
                                peer.last_seen = Instant::now();
                                peer.player.id
                            };
                            let welcome = Packet::Welcome {
                                id,
                                players: player_list(&peers, Some(address)),
                            };
                            send_packet(&socket, address, &welcome).await;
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

                        let spawn = world.spawn_position();
                        let player = PlayerState {
                            id: next_id,
                            name: clean_name,
                            position: spawn,
                            yaw: 0.0,
                        };
                        next_id = next_id.wrapping_add(1).max(1);
                        peers.insert(address, Peer { player: player.clone(), last_seen: Instant::now() });
                        send_packet(
                            &socket,
                            address,
                            &Packet::Welcome {
                                id: player.id,
                                players: player_list(&peers, Some(address)),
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
                        let next = [
                            position[0].clamp(0.5, WORLD_WIDTH as f32 - 0.5),
                            position[1].clamp(-10.0, WORLD_HEIGHT as f32 + 8.0),
                            position[2].clamp(0.5, WORLD_DEPTH as f32 - 0.5),
                        ];
                        peer.player.position = next;
                        peer.player.yaw = yaw;
                        peer.last_seen = Instant::now();
                    }
                    Packet::Edit { edit } => {
                        let Some(peer) = peers.get_mut(&address) else { continue };
                        peer.last_seen = Instant::now();
                        if !valid_edit(edit) || !within_reach(&peer.player, edit) {
                            continue;
                        }
                        let key = (edit.x, edit.y, edit.z);
                        if !edits.contains_key(&key) && edits.len() >= MAX_EDITS {
                            send_packet(
                                &socket,
                                address,
                                &Packet::System { text: "World edit limit reached".to_owned() },
                            ).await;
                            continue;
                        }
                        edits.insert(key, edit.block);
                        broadcast(&socket, &peers, &Packet::Edit { edit }).await;
                    }
                    Packet::Chat { text, .. } => {
                        let from = {
                            let Some(peer) = peers.get_mut(&address) else { continue };
                            peer.last_seen = Instant::now();
                            peer.player.name.clone()
                        };
                        let text = clean_chat(&text);
                        if text.is_empty() {
                            continue;
                        }
                        broadcast(
                            &socket,
                            &peers,
                            &Packet::Chat { from, text },
                        ).await;
                    }
                    Packet::Welcome { .. }
                    | Packet::Players { .. }
                    | Packet::System { .. } => {}
                }
            }
            _ = ticker.tick() => {
                let before = peers.len();
                peers.retain(|_, peer| peer.last_seen.elapsed() < CLIENT_TIMEOUT);
                if peers.len() != before {
                    broadcast_players(&socket, &peers).await;
                }
                broadcast_players(&socket, &peers).await;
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
    let name: String = name
        .chars()
        .filter(|character| !character.is_control())
        .take(16)
        .collect();
    let name = name.trim();
    if name.is_empty() { "Player".to_owned() } else { name.to_owned() }
}

fn clean_chat(text: &str) -> String {
    text.chars()
        .filter(|character| !character.is_control())
        .take(240)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn valid_edit(edit: BlockEdit) -> bool {
    edit.x >= 0
        && edit.x < WORLD_WIDTH as i16
        && edit.y >= 0
        && edit.y < WORLD_HEIGHT as i16
        && edit.z >= 0
        && edit.z < WORLD_DEPTH as i16
        && edit.block < BLOCK_COUNT
}

fn within_reach(player: &PlayerState, edit: BlockEdit) -> bool {
    let dx = player.position[0] - (edit.x as f32 + 0.5);
    let dy = player.position[1] + 1.1 - (edit.y as f32 + 0.5);
    let dz = player.position[2] - (edit.z as f32 + 0.5);
    dx * dx + dy * dy + dz * dz <= EDIT_REACH * EDIT_REACH
}

fn player_list(
    peers: &HashMap<SocketAddr, Peer>,
    exclude: Option<SocketAddr>,
) -> Vec<PlayerState> {
    peers
        .iter()
        .filter(|(address, _)| Some(**address) != exclude)
        .map(|(_, peer)| peer.player.clone())
        .collect()
}

async fn broadcast_players(socket: &UdpSocket, peers: &HashMap<SocketAddr, Peer>) {
    let packet = Packet::Players {
        players: player_list(peers, None),
    };
    broadcast(socket, peers, &packet).await;
}

async fn broadcast(socket: &UdpSocket, peers: &HashMap<SocketAddr, Peer>, packet: &Packet) {
    for address in peers.keys().copied() {
        send_packet(socket, address, packet).await;
    }
}

async fn send_packet(socket: &UdpSocket, address: SocketAddr, packet: &Packet) {
    if let Ok(bytes) = serde_json::to_vec(packet) {
        let _ = socket.send_to(&bytes, address).await;
    }
}
