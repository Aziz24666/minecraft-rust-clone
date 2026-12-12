use serde::{Deserialize, Serialize};

pub const WORLD_WIDTH: usize = 48;
pub const WORLD_DEPTH: usize = 48;
pub const WORLD_HEIGHT: usize = 32;
pub const MAX_PLAYERS: usize = 16;
pub const MAX_EDITS: usize = 4_096;

pub const AIR: u8 = 0;
pub const GRASS: u8 = 1;
pub const DIRT: u8 = 2;
pub const STONE: u8 = 3;
pub const SAND: u8 = 4;
pub const WOOD: u8 = 5;
pub const LEAVES: u8 = 6;
pub const BLOCK_COUNT: u8 = 7;
pub const HOTBAR_BLOCKS: [u8; 6] = [GRASS, DIRT, STONE, SAND, WOOD, LEAVES];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockEdit {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    pub block: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: u64,
    pub name: String,
    pub position: [f32; 3],
    pub yaw: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Packet {
    Hello { name: String },
    Welcome { id: u64, players: Vec<PlayerState> },
    Move { position: [f32; 3], yaw: f32 },
    Players { players: Vec<PlayerState> },
    Edit { edit: BlockEdit },
    Chat { from: String, text: String },
    System { text: String },
}

#[derive(Clone)]
pub struct World {
    blocks: Vec<u8>,
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        let mut world = Self {
            blocks: vec![AIR; WORLD_WIDTH * WORLD_DEPTH * WORLD_HEIGHT],
        };

        for z in 0..WORLD_DEPTH {
            for x in 0..WORLD_WIDTH {
                let height = world.terrain_height(x, z);
                for y in 0..=height {
                    let block = if y == height {
                        if height <= 7 { SAND } else { GRASS }
                    } else if y + 3 >= height {
                        DIRT
                    } else {
                        STONE
                    };
                    world.set(x as i16, y as i16, z as i16, block);
                }
            }
        }

        // A small deterministic grove gives the empty island a recognizable
        // silhouette without requiring external art or texture assets.
        for z in 3..(WORLD_DEPTH - 3) {
            for x in 3..(WORLD_WIDTH - 3) {
                if hash(x as u32, z as u32) % 127 != 0
                    || (x.abs_diff(WORLD_WIDTH / 2) < 5 && z.abs_diff(WORLD_DEPTH / 2) < 5)
                {
                    continue;
                }
                let ground = world.terrain_height(x, z);
                if ground <= 7 {
                    continue;
                }
                for y in (ground + 1)..=(ground + 4) {
                    world.set(x as i16, y as i16, z as i16, WOOD);
                }
                for dz in -2i16..=2 {
                    for dx in -2i16..=2 {
                        for dy in 3i16..=5 {
                            if dx.abs() + dz.abs() + (dy - 4).abs() <= 4 {
                                world.set(
                                    x as i16 + dx,
                                    ground as i16 + dy,
                                    z as i16 + dz,
                                    LEAVES,
                                );
                            }
                        }
                    }
                }
            }
        }

        world
    }

    pub fn get(&self, x: i16, y: i16, z: i16) -> u8 {
        let Some(index) = index(x, y, z) else {
            return AIR;
        };
        self.blocks[index]
    }

    pub fn set(&mut self, x: i16, y: i16, z: i16, block: u8) -> bool {
        let Some(index) = index(x, y, z) else {
            return false;
        };
        if block >= BLOCK_COUNT {
            return false;
        }
        self.blocks[index] = block;
        true
    }

    pub fn terrain_height(&self, x: usize, z: usize) -> usize {
        let wave = (x as f32 * 0.21).sin() * 2.1 + (z as f32 * 0.17).cos() * 1.8;
        let roughness = (hash(x as u32, z as u32) % 3) as f32 - 1.0;
        (9.0 + wave + roughness).round().clamp(6.0, 15.0) as usize
    }

    pub fn spawn_position(&self) -> [f32; 3] {
        let x = (WORLD_WIDTH / 2) as i16;
        let z = (WORLD_DEPTH / 2) as i16;
        let mut y = WORLD_HEIGHT as i16 - 2;
        while y > 0 && self.get(x, y, z) == AIR {
            y -= 1;
        }
        [x as f32 + 0.5, y as f32 + 1.0, z as f32 + 0.5]
    }

    pub fn in_bounds(x: i16, y: i16, z: i16) -> bool {
        index(x, y, z).is_some()
    }
}

fn index(x: i16, y: i16, z: i16) -> Option<usize> {
    if x < 0 || y < 0 || z < 0 {
        return None;
    }
    let (x, y, z) = (x as usize, y as usize, z as usize);
    if x >= WORLD_WIDTH || y >= WORLD_HEIGHT || z >= WORLD_DEPTH {
        return None;
    }
    Some(x + z * WORLD_WIDTH + y * WORLD_WIDTH * WORLD_DEPTH)
}

fn hash(x: u32, z: u32) -> u32 {
    let mut value = x.wrapping_mul(0x9E37_79B9) ^ z.wrapping_mul(0x85EB_CA6B);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7FEB_352D);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846C_A68B);
    value ^ (value >> 16)
}
