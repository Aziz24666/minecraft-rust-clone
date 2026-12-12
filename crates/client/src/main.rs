use std::{
    collections::{HashMap, VecDeque},
    net::{ToSocketAddrs, UdpSocket},
    time::{Duration, Instant},
};

use macroquad::prelude::*;
use rustcraft_core::{
    BlockEdit, Packet, PlayerState, World, AIR, BLOCK_COUNT, DIRT, GRASS, HOTBAR_BLOCKS,
    LEAVES, SAND, STONE, WOOD, WORLD_DEPTH, WORLD_HEIGHT, WORLD_WIDTH,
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
    messages: VecDeque<String>,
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
            messages: VecDeque::new(),
            last_hello: Instant::now() - Duration::from_secs(2),
            last_move: Instant::now(),
        })
    }

    fn send(&self, packet: &Packet) {
        if let Ok(bytes) = serde_json::to_vec(packet) {
            let _ = self.socket.send_to(&bytes, self.server);
        }
    }

    fn poll(&mut self, world: &mut World) {
        let mut buffer = [0u8; 4096];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((length, source)) if source == self.server => {
                    let Ok(packet) = serde_json::from_slice::<Packet>(&buffer[..length]) else {
                        continue;
                    };
                    match packet {
                        Packet::Welcome { id, players } => {
                            self.id = Some(id);
                            self.players = players
                                .into_iter()
                                .filter(|player| player.id != id)
                                .map(|player| (player.id, player))
                                .collect();
                            self.push_message("Connected to server".to_owned());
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
                        Packet::Chat { from, text } => {
                            self.push_message(format!("{from}: {text}"));
                        }
                        Packet::System { text } => self.push_message(text),
                        Packet::Hello { .. } | Packet::Move { .. } => {}
                    }
                }
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }
    }

    fn push_message(&mut self, message: String) {
        self.messages.push_back(message);
        while self.messages.len() > 8 {
            self.messages.pop_front();
        }
    }
}

#[macroquad::main("Rustcraft")]
async fn main() {
    let name = argument_value("--name").unwrap_or_else(|| "Player".to_owned());
    let name = name.chars().take(16).collect::<String>();
    let address = argument_value("--connect").unwrap_or_else(|| "127.0.0.1:25565".to_owned());
    let server = address
        .as_str()
        .to_socket_addrs()
        .ok()
        .and_then(|mut addresses| addresses.next());
    let mut net = server.and_then(|server| ClientNet::connect(server).ok());
    let mut world = World::new();
    let spawn = world.spawn_position();
    let mut position = vec3(spawn[0], spawn[1], spawn[2]);
    let mut velocity = Vec3::ZERO;
    let mut yaw = 0.0f32;
    let mut pitch = 0.0f32;
    let mut grounded = false;
    let mut selected = 0usize;
    let mut chat_open = false;
    let mut chat_input = String::new();
    let mut last_edit = Instant::now() - Duration::from_secs(1);

    set_cursor_grab(true);
    show_mouse(false);

    loop {
        let dt = get_frame_time().clamp(0.0, 0.05);
        if let Some(net) = &mut net {
            net.poll(&mut world);
            if net.id.is_none() && net.last_hello.elapsed() >= Duration::from_secs(1) {
                net.send(&Packet::Hello { name: name.clone() });
                net.last_hello = Instant::now();
            }
        }

        if is_key_pressed(KeyCode::Enter) {
            if chat_open {
                let message = chat_input.trim().to_owned();
                if !message.is_empty() {
                    if let Some(net) = &net {
                        net.send(&Packet::Chat {
                            from: String::new(),
                            text: message,
                        });
                    }
                }
                chat_input.clear();
                chat_open = false;
                set_cursor_grab(true);
                show_mouse(false);
            } else {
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
                set_cursor_grab(true);
                show_mouse(false);
            }
        } else {
            let mouse_delta = mouse_delta_position();
            yaw += mouse_delta.x * 0.0025;
            pitch = (pitch - mouse_delta.y * 0.0025).clamp(-1.48, 1.48);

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

            let forward = vec3(yaw.sin(), 0.0, -yaw.cos());
            let right = vec3(yaw.cos(), 0.0, yaw.sin());
            let mut direction = Vec3::ZERO;
            if is_key_down(KeyCode::W) {
                direction += forward;
            }
            if is_key_down(KeyCode::S) {
                direction -= forward;
            }
            if is_key_down(KeyCode::D) {
                direction += right;
            }
            if is_key_down(KeyCode::A) {
                direction -= right;
            }
            if direction.length_squared() > 0.0 {
                direction = direction.normalize();
            }

            let mut candidate = position;
            candidate.x += direction.x * WALK_SPEED * dt;
            if !collides(&world, candidate) {
                position.x = candidate.x;
            }
            candidate = position;
            candidate.z += direction.z * WALK_SPEED * dt;
            if !collides(&world, candidate) {
                position.z = candidate.z;
            }

            if grounded && is_key_pressed(KeyCode::Space) {
                velocity.y = JUMP_SPEED;
                grounded = false;
            }
            velocity.y -= 22.0 * dt;
            candidate = position;
            candidate.y += velocity.y * dt;
            if collides(&world, candidate) {
                if velocity.y < 0.0 {
                    grounded = true;
                }
                velocity.y = 0.0;
            } else {
                grounded = false;
                position.y = candidate.y;
            }

            if position.y < -12.0 {
                position = vec3(spawn[0], spawn[1], spawn[2]);
                velocity = Vec3::ZERO;
            }

            let eye = position + vec3(0.0, 1.62, 0.0);
            let look = look_direction(yaw, pitch);
            let hit = trace_block(&world, eye, look, REACH);
            if last_edit.elapsed() >= Duration::from_millis(160) {
                if is_mouse_button_pressed(MouseButton::Left) {
                    if let Some(hit) = hit {
                        let edit = BlockEdit { x: hit.x, y: hit.y, z: hit.z, block: AIR };
                        if let Some(net) = &net {
                            net.send(&Packet::Edit { edit });
                        }
                        apply_edit(&mut world, edit);
                        last_edit = Instant::now();
                    }
                } else if is_mouse_button_pressed(MouseButton::Right) {
                    if let Some(hit) = hit {
                        let (x, y, z) = hit.previous;
                        if x >= 0 && y >= 0 && z >= 0 {
                            let edit = BlockEdit {
                                x,
                                y,
                                z,
                                block: HOTBAR_BLOCKS[selected],
                            };
                            if !collides_with_block(position, edit) {
                                if let Some(net) = &net {
                                    net.send(&Packet::Edit { edit });
                                }
                                apply_edit(&mut world, edit);
                                last_edit = Instant::now();
                            }
                        }
                    }
                }
            }

            if let Some(net) = &mut net {
                if net.last_move.elapsed() >= Duration::from_millis(50) {
                    net.send(&Packet::Move {
                        position: [position.x, position.y, position.z],
                        yaw,
                    });
                    net.last_move = Instant::now();
                }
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
        if let Some(net) = &net {
            for player in net.players.values() {
                let feet = vec3(
                    player.position[0],
                    player.position[1],
                    player.position[2],
                );
                draw_cube(feet + vec3(0.0, 0.9, 0.0), vec3(0.62, 1.8, 0.62), None, SKYBLUE);
                draw_cube_wires(
                    feet + vec3(0.0, 0.9, 0.0),
                    vec3(0.64, 1.82, 0.64),
                    DARKBLUE,
                );
            }
        }
        if !chat_open {
            if let Some(hit) = trace_block(&world, eye, look, REACH) {
                draw_cube_wires(
                    vec3(hit.x as f32 + 0.5, hit.y as f32 + 0.5, hit.z as f32 + 0.5),
                    vec3(1.02, 1.02, 1.02),
                    BLACK,
                );
            }
        }
        set_default_camera();
        draw_hud(&name, &net, selected, chat_open, &chat_input);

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
        if cell == last {
            continue;
        }
        if world.get(cell.0, cell.1, cell.2) != AIR {
            return Some(RayHit {
                x: cell.0,
                y: cell.1,
                z: cell.2,
                previous,
            });
        }
        previous = cell;
        last = cell;
    }
    None
}

fn apply_edit(world: &mut World, edit: BlockEdit) {
    if edit.block < BLOCK_COUNT {
        world.set(edit.x, edit.y, edit.z, edit.block);
    }
}

fn draw_world(world: &World, player: Vec3) {
    let center_x = player.x.floor() as i16;
    let center_z = player.z.floor() as i16;
    let radius = 26i16;
    for z in (center_z - radius).max(0)..=(center_z + radius).min(WORLD_DEPTH as i16 - 1) {
        for x in (center_x - radius).max(0)..=(center_x + radius).min(WORLD_WIDTH as i16 - 1) {
            let dx = x - center_x;
            let dz = z - center_z;
            if dx * dx + dz * dz > radius * radius {
                continue;
            }
            for y in 0..WORLD_HEIGHT as i16 {
                let block = world.get(x, y, z);
                if block == AIR {
                    continue;
                }
                let exposed = world.get(x + 1, y, z) == AIR
                    || world.get(x - 1, y, z) == AIR
                    || world.get(x, y + 1, z) == AIR
                    || world.get(x, y - 1, z) == AIR
                    || world.get(x, y, z + 1) == AIR
                    || world.get(x, y, z - 1) == AIR;
                if exposed {
                    draw_cube(
                        vec3(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5),
                        Vec3::ONE,
                        None,
                        block_color(block),
                    );
                }
            }
        }
    }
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

fn draw_hud(
    name: &str,
    net: &Option<ClientNet>,
    selected: usize,
    chat_open: bool,
    chat_input: &str,
) {
    let width = screen_width();
    let height = screen_height();
    let status = match net {
        Some(net) if net.id.is_some() => format!("Online · {} players", net.players.len() + 1),
        Some(_) => "Connecting…".to_owned(),
        None => "Offline · server unavailable".to_owned(),
    };
    draw_text(&status, 14.0, 25.0, 22.0, WHITE);
    draw_text("WASD move · Space jump · Mouse mine/place · Enter chat", 14.0, height - 20.0, 20.0, WHITE);
    draw_text(name, width - 100.0, 25.0, 22.0, WHITE);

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
    }

    draw_line(width * 0.5 - 7.0, height * 0.5, width * 0.5 + 7.0, height * 0.5, 2.0, WHITE);
    draw_line(width * 0.5, height * 0.5 - 7.0, width * 0.5, height * 0.5 + 7.0, 2.0, WHITE);

    if let Some(net) = net {
        for (index, message) in net.messages.iter().rev().take(5).enumerate() {
            draw_text(message, 14.0, height - 112.0 - index as f32 * 22.0, 19.0, WHITE);
        }
    }
    if chat_open {
        draw_rectangle(10.0, height - 48.0, width.min(700.0), 38.0, Color::from_rgba(10, 12, 15, 225));
        draw_text(&format!("> {chat_input}_"), 18.0, height - 22.0, 22.0, WHITE);
    }
}
