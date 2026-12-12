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
pub const ITEM_COUNT: usize = 15;
pub const MAX_STACK: u16 = 99;
pub const ITEM_PLANKS: u8 = 7;
pub const ITEM_STICK: u8 = 8;
pub const ITEM_CRAFTING_TABLE: u8 = 9;
pub const ITEM_WOODEN_PICKAXE: u8 = 10;
pub const ITEM_STONE_PICKAXE: u8 = 11;
pub const ITEM_APPLE: u8 = 12;
pub const ITEM_RAW_MEAT: u8 = 13;
pub const ITEM_COOKED_MEAT: u8 = 14;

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
    pub health: u8,
    pub hunger: u8,
    pub inventory: Inventory,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Inventory {
    pub items: [u16; ITEM_COUNT],
}

impl Default for Inventory {
    fn default() -> Self {
        Self { items: [0; ITEM_COUNT] }
    }
}

impl Inventory {
    pub fn count(&self, item: u8) -> u16 {
        self.items.get(item as usize).copied().unwrap_or(0)
    }

    pub fn add(&mut self, item: u8, count: u16) -> bool {
        let Some(slot) = self.items.get_mut(item as usize) else { return false };
        if item == AIR || (*slot).saturating_add(count) > MAX_STACK {
            return false;
        }
        *slot += count;
        true
    }

    pub fn remove(&mut self, item: u8, count: u16) -> bool {
        let Some(slot) = self.items.get_mut(item as usize) else { return false };
        if item == AIR || *slot < count {
            return false;
        }
        *slot -= count;
        true
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recipe {
    Planks,
    Sticks,
    CraftingTable,
    WoodenPickaxe,
    StonePickaxe,
}

impl Recipe {
    pub fn name(self) -> &'static str {
        match self {
            Self::Planks => "Wood into planks",
            Self::Sticks => "Planks into sticks",
            Self::CraftingTable => "Crafting table",
            Self::WoodenPickaxe => "Wooden pickaxe",
            Self::StonePickaxe => "Stone pickaxe",
        }
    }

    pub fn craft(self, inventory: &mut Inventory) -> bool {
        const PLANKS: &[(u8, u16)] = &[(WOOD, 1)];
        const STICKS: &[(u8, u16)] = &[(ITEM_PLANKS, 2)];
        const TABLE: &[(u8, u16)] = &[(ITEM_PLANKS, 4)];
        const WOOD_PICKAXE: &[(u8, u16)] = &[(ITEM_PLANKS, 3), (ITEM_STICK, 2)];
        const STONE_PICKAXE: &[(u8, u16)] = &[(STONE, 3), (ITEM_STICK, 2)];
        let (ingredients, output, amount, needs_table): (&[(u8, u16)], u8, u16, bool) = match self {
            Self::Planks => (PLANKS, ITEM_PLANKS, 4, false),
            Self::Sticks => (STICKS, ITEM_STICK, 4, false),
            Self::CraftingTable => (TABLE, ITEM_CRAFTING_TABLE, 1, false),
            Self::WoodenPickaxe => (WOOD_PICKAXE, ITEM_WOODEN_PICKAXE, 1, true),
            Self::StonePickaxe => (STONE_PICKAXE, ITEM_STONE_PICKAXE, 1, true),
        };
        if (needs_table && inventory.count(ITEM_CRAFTING_TABLE) == 0)
            || ingredients.iter().any(|(item, count)| inventory.count(*item) < *count)
            || inventory.count(output).saturating_add(amount) > MAX_STACK
        {
            return false;
        }
        for (item, count) in ingredients {
            inventory.remove(*item, *count);
        }
        inventory.add(output, amount)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MobKind {
    Cow,
    Pig,
    Zombie,
    Skeleton,
}

impl MobKind {
    pub fn hostile(self) -> bool {
        matches!(self, Self::Zombie | Self::Skeleton)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MobState {
    pub id: u64,
    pub kind: MobKind,
    pub position: [f32; 3],
    pub health: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedPlayer {
    pub name: String,
    pub position: [f32; 3],
    pub health: u8,
    pub hunger: u8,
    pub inventory: Inventory,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedWorld {
    pub version: u32,
    pub edits: Vec<BlockEdit>,
    pub players: Vec<SavedPlayer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub address: String,
    pub players: usize,
    pub max_players: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Packet {
    Hello { name: String },
    Welcome { player: PlayerState, players: Vec<PlayerState>, mobs: Vec<MobState> },
    Move { position: [f32; 3], yaw: f32 },
    Players { players: Vec<PlayerState> },
    Edit { edit: BlockEdit },
    Inventory { inventory: Inventory, health: u8, hunger: u8 },
    Craft { recipe: Recipe },
    Eat { item: u8 },
    Attack { mob_id: u64 },
    Mobs { mobs: Vec<MobState> },
    Damage { amount: u8 },
    Respawn { position: [f32; 3] },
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

    pub fn surface_y(&self, x: usize, z: usize) -> usize {
        let mut y = WORLD_HEIGHT - 1;
        while y > 0 && self.get(x as i16, y as i16, z as i16) == AIR {
            y -= 1;
        }
        y
    }

    pub fn in_bounds(x: i16, y: i16, z: i16) -> bool {
        index(x, y, z).is_some()
    }
}

pub fn initial_mobs(world: &World) -> Vec<MobState> {
    let mut mobs = Vec::new();
    let mut seed = 0u32;
    while mobs.len() < 12 && seed < 300 {
        let x = 4 + (hash(seed, 19) as usize % (WORLD_WIDTH - 8));
        let z = 4 + (hash(seed, 73) as usize % (WORLD_DEPTH - 8));
        seed += 1;
        if x.abs_diff(WORLD_WIDTH / 2) < 7 && z.abs_diff(WORLD_DEPTH / 2) < 7 {
            continue;
        }
        let y = world.surface_y(x, z);
        if !matches!(world.get(x as i16, y as i16, z as i16), GRASS | SAND) {
            continue;
        }
        let kind = match mobs.len() {
            0..=2 => MobKind::Cow,
            3..=5 => MobKind::Pig,
            6..=8 => MobKind::Zombie,
            _ => MobKind::Skeleton,
        };
        mobs.push(MobState {
            id: mobs.len() as u64 + 1,
            kind,
            position: [x as f32 + 0.5, y as f32 + 1.0, z as f32 + 0.5],
            health: if kind.hostile() { 12 } else { 8 },
        });
    }
    mobs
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
