//! 三维体素世界数据层：整个项目唯一真实世界，所有 2D 画面都是它的切片投影。
//! 纯 CPU、无平台依赖、可编译到 wasm32-unknown-unknown。

use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};

pub const CHUNK_SIZE: i32 = 16;
pub const CHUNK_AREA: usize = (CHUNK_SIZE as usize) * (CHUNK_SIZE as usize);
pub const CHUNK_VOLUME: usize = CHUNK_AREA * (CHUNK_SIZE as usize);

/// 区块本地坐标 -> 稠密数组下标。顺序 y -> z -> x，使同一水平层连续。
#[inline]
pub const fn local_index(x: u8, y: u8, z: u8) -> usize {
    (y as usize) * CHUNK_AREA + (z as usize) * (CHUNK_SIZE as usize) + (x as usize)
}

#[inline]
pub const fn chunk_coord(v: i32) -> i32 {
    v.div_euclid(CHUNK_SIZE)
}

#[inline]
pub const fn local_coord(v: i32) -> u8 {
    v.rem_euclid(CHUNK_SIZE) as u8
}

/// 方块 ID。0 恒为空气；1..=255 为已定义方块。
#[repr(u16)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockId {
    Air = 0,
    Dirt = 1,
    Grass = 2,
    Stone = 3,
    Wood = 4,
    Plank = 5,
    Cobble = 6,
    Sand = 7,
    Water = 8,
    OreIron = 9,
    OreCopper = 10,
    OreCoal = 11,
    Bedrock = 15,
    Ladder = 16,
    Sapling = 17,
    Leaves = 18,
    BerryBush = 19,
}

impl BlockId {
    #[inline]
    pub const fn from_raw(raw: u16) -> Self {
        match raw {
            1 => Self::Dirt,
            2 => Self::Grass,
            3 => Self::Stone,
            4 => Self::Wood,
            5 => Self::Plank,
            6 => Self::Cobble,
            7 => Self::Sand,
            8 => Self::Water,
            9 => Self::OreIron,
            10 => Self::OreCopper,
            11 => Self::OreCoal,
            15 => Self::Bedrock,
            16 => Self::Ladder,
            17 => Self::Sapling,
            18 => Self::Leaves,
            19 => Self::BerryBush,
            _ => Self::Air,
        }
    }

    /// 碰撞实体性：植物、水、梯子可穿过。
    #[inline]
    pub const fn is_solid(self) -> bool {
        !matches!(
            self,
            Self::Air
                | Self::Water
                | Self::Ladder
                | Self::Sapling
                | Self::BerryBush
        )
    }

    /// 是否遮挡视线/被切片采样绘制。
    #[inline]
    pub const fn is_opaque(self) -> bool {
        !matches!(
            self,
            Self::Air | Self::Water | Self::Ladder | Self::Sapling
        )
    }

    /// 梯子允许在垂面模式按键上下攀爬；克隆体不参与碰撞。
    #[inline]
    pub const fn is_climbable(self) -> bool {
        matches!(self, Self::Ladder)
    }

    /// 破坏所需时间（秒）；`0.0` 表示不可破坏（空气、基岩）。
    #[inline]
    pub const fn hardness(self) -> f32 {
        match self {
            Self::Air | Self::Bedrock => 0.0,
            Self::Dirt | Self::Sand => 0.5,
            Self::Grass | Self::Wood | Self::Plank => 1.0,
            Self::Stone | Self::Cobble | Self::OreCoal => 2.0,
            Self::OreIron | Self::OreCopper => 2.5,
            Self::Water | Self::Ladder | Self::Sapling | Self::Leaves | Self::BerryBush => 0.2,
        }
    }

    /// 是否可被玩家破坏（硬度 > 0）。
    #[inline]
    pub const fn is_breakable(self) -> bool {
        self.hardness() > 0.0
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Air => "空气",
            Self::Dirt => "泥土",
            Self::Grass => "草方块",
            Self::Stone => "石头",
            Self::Wood => "原木",
            Self::Plank => "木板",
            Self::Cobble => "圆石",
            Self::Sand => "沙子",
            Self::Water => "水",
            Self::OreIron => "铁矿",
            Self::OreCopper => "铜矿",
            Self::OreCoal => "煤矿",
            Self::Bedrock => "基岩",
            Self::Ladder => "梯子",
            Self::Sapling => "树苗",
            Self::Leaves => "树叶",
            Self::BerryBush => "浆果丛",
        }
    }

    /// 水平面切片取顶面图集块；垂面切片取侧面图集块。
    #[inline]
    pub const fn atlas_tile(self, horizontal: bool) -> u16 {
        let top = match self {
            Self::Air => 0,
            Self::Dirt => 1,
            Self::Grass => 2,
            Self::Stone => 3,
            Self::Wood => 4,
            Self::Plank => 5,
            Self::Cobble => 6,
            Self::Sand => 7,
            Self::Water => 8,
            Self::OreIron => 9,
            Self::OreCopper => 10,
            Self::OreCoal => 11,
            Self::Bedrock => 15,
            Self::Ladder => 16,
            Self::Sapling => 17,
            Self::Leaves => 18,
            Self::BerryBush => 19,
        };
        if horizontal {
            top
        } else {
            // 侧面图集排在顶面之后（0..31 顶，32..63 侧）
            top + 32
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ChunkPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl ChunkPos {
    #[inline]
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    #[inline]
    pub const fn from_world(x: i32, y: i32, z: i32) -> Self {
        Self {
            x: chunk_coord(x),
            y: chunk_coord(y),
            z: chunk_coord(z),
        }
    }
}

/// SoA 稠密区块：约 12KB/区块。
#[derive(Clone)]
pub struct Chunk {
    pub pos: ChunkPos,
    pub blocks: Box<[u16; CHUNK_VOLUME]>,
    pub meta: Box<[u8; CHUNK_VOLUME]>,
    pub light: Box<[u8; CHUNK_VOLUME]>,
    /// 方块实体句柄（机器/容器），(local_index, slot_id)
    pub entities: Vec<(u16, u32)>,
    /// 渲染缓存失效标记
    pub dirty: bool,
    /// 玩家是否改动过（存档只写改动过的区块；改动过的区块不随视距卸载）
    pub modified: bool,
}

impl Chunk {
    pub fn new(pos: ChunkPos) -> Self {
        Self {
            pos,
            blocks: Box::new([0; CHUNK_VOLUME]),
            meta: Box::new([0; CHUNK_VOLUME]),
            light: Box::new([0; CHUNK_VOLUME]),
            entities: Vec::new(),
            dirty: true,
            modified: false,
        }
    }

    #[inline]
    pub fn get_local(&self, x: u8, y: u8, z: u8) -> BlockId {
        BlockId::from_raw(self.blocks[local_index(x, y, z)])
    }

    /// 玩家改动：标记 dirty 与 modified（会被存档）。
    #[inline]
    pub fn set_local(&mut self, x: u8, y: u8, z: u8, id: BlockId) {
        let i = local_index(x, y, z);
        if self.blocks[i] != id as u16 {
            self.blocks[i] = id as u16;
            self.dirty = true;
            self.modified = true;
        }
    }

    /// 地形生成写入：不标记 modified（不进入存档 diff）。
    #[inline]
    pub fn set_generated(&mut self, x: u8, y: u8, z: u8, id: BlockId) {
        let i = local_index(x, y, z);
        if self.blocks[i] != id as u16 {
            self.blocks[i] = id as u16;
            self.dirty = true;
        }
    }
}

/// 快速非加密哈希器（FxHash 风格），供区块表使用。
#[derive(Default)]
struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, v: u64) {
        self.hash = (self.hash.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(b as u64);
        }
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    #[inline]
    fn write_i32(&mut self, i: i32) {
        self.add(i as u32 as u64);
    }
}

#[derive(Default, Clone, Copy)]
struct FxBuild;
impl BuildHasher for FxBuild {
    type Hasher = FxHasher;
    fn build_hasher(&self) -> FxHasher {
        FxHasher::default()
    }
}

/// 世界体素容器：按需加载区块，支持流式卸载；存档只存 modified 区块 + 种子。
#[derive(Default)]
pub struct VoxelWorld {
    chunks: HashMap<ChunkPos, Chunk, FxBuild>,
}

impl VoxelWorld {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取区块，不存在则创建空区块。
    pub fn ensure_chunk(&mut self, pos: ChunkPos) -> &mut Chunk {
        self.chunks.entry(pos).or_insert_with(|| Chunk::new(pos))
    }

    /// 插入一个区块（生成或读档），同位置覆盖。
    pub fn insert_chunk(&mut self, chunk: Chunk) {
        self.chunks.insert(chunk.pos, chunk);
    }

    /// 卸载区块，返回被移除的区块。
    pub fn remove_chunk(&mut self, pos: ChunkPos) -> Option<Chunk> {
        self.chunks.remove(&pos)
    }

    pub fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.chunks.get(&pos)
    }

    pub fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        self.chunks.get_mut(&pos)
    }

    pub fn contains_chunk(&self, pos: ChunkPos) -> bool {
        self.chunks.contains_key(&pos)
    }

    pub fn chunk_positions(&self) -> Vec<ChunkPos> {
        self.chunks.keys().copied().collect()
    }

    /// 所有被玩家改动过的区块（存档 diff）。
    pub fn modified_chunks(&self) -> impl Iterator<Item = &Chunk> {
        self.chunks.values().filter(|c| c.modified)
    }

    #[inline]
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> BlockId {
        let pos = ChunkPos::from_world(x, y, z);
        match self.chunks.get(&pos) {
            Some(c) => c.get_local(local_coord(x), local_coord(y), local_coord(z)),
            None => BlockId::Air,
        }
    }

    #[inline]
    pub fn set_block(&mut self, x: i32, y: i32, z: i32, id: BlockId) {
        self.ensure_chunk(ChunkPos::from_world(x, y, z))
            .set_local(local_coord(x), local_coord(y), local_coord(z), id);
    }

    pub fn loaded_chunk_count(&self) -> usize {
        self.chunks.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_index_is_bijective() {
        let mut seen = [false; CHUNK_VOLUME];
        for y in 0..16u8 {
            for z in 0..16u8 {
                for x in 0..16u8 {
                    let i = local_index(x, y, z);
                    assert!(!seen[i]);
                    seen[i] = true;
                }
            }
        }
        assert!(seen.iter().all(|b| *b));
    }

    #[test]
    fn negative_coordinates_work() {
        assert_eq!(chunk_coord(-1), -1);
        assert_eq!(local_coord(-1), 15);
        assert_eq!(chunk_coord(-16), -1);
        assert_eq!(local_coord(-16), 0);
        assert_eq!(chunk_coord(-17), -2);
        assert_eq!(local_coord(-17), 15);
    }

    #[test]
    fn world_roundtrip_across_negative_chunk_borders() {
        let mut w = VoxelWorld::new();
        for (x, y, z) in [(-1, -1, -1), (-17, 3, 15), (0, 0, 0), (31, -32, 17)] {
            w.set_block(x, y, z, BlockId::Stone);
        }
        for (x, y, z) in [(-1, -1, -1), (-17, 3, 15), (0, 0, 0), (31, -32, 17)] {
            assert_eq!(w.get_block(x, y, z), BlockId::Stone, "at {x},{y},{z}");
        }
        assert_eq!(w.get_block(-2, -1, -1), BlockId::Air);
        assert_eq!(w.loaded_chunk_count(), 4);
    }

    #[test]
    fn atlas_tile_separates_top_and_side() {
        assert_eq!(BlockId::Grass.atlas_tile(true), 2);
        assert_eq!(BlockId::Grass.atlas_tile(false), 34);
    }

    #[test]
    fn hardness_covers_every_block_id() {
        let all = [
            (BlockId::Air, 0.0),
            (BlockId::Dirt, 0.5),
            (BlockId::Grass, 1.0),
            (BlockId::Stone, 2.0),
            (BlockId::Wood, 1.0),
            (BlockId::Plank, 1.0),
            (BlockId::Cobble, 2.0),
            (BlockId::Sand, 0.5),
            (BlockId::Water, 0.2),
            (BlockId::OreIron, 2.5),
            (BlockId::OreCopper, 2.5),
            (BlockId::OreCoal, 2.0),
            (BlockId::Bedrock, 0.0),
            (BlockId::Ladder, 0.2),
            (BlockId::Sapling, 0.2),
            (BlockId::Leaves, 0.2),
            (BlockId::BerryBush, 0.2),
        ];
        assert_eq!(all.len(), 17, "新增方块时请同步本表");
        for (id, expected) in all {
            assert_eq!(id.hardness(), expected, "{id:?}");
        }
    }

    #[test]
    fn is_breakable_matches_hardness_for_every_block_id() {
        let all = [
            (BlockId::Air, false),
            (BlockId::Dirt, true),
            (BlockId::Grass, true),
            (BlockId::Stone, true),
            (BlockId::Wood, true),
            (BlockId::Plank, true),
            (BlockId::Cobble, true),
            (BlockId::Sand, true),
            (BlockId::Water, true),
            (BlockId::OreIron, true),
            (BlockId::OreCopper, true),
            (BlockId::OreCoal, true),
            (BlockId::Bedrock, false),
            (BlockId::Ladder, true),
            (BlockId::Sapling, true),
            (BlockId::Leaves, true),
            (BlockId::BerryBush, true),
        ];
        assert_eq!(all.len(), 17, "新增方块时请同步本表");
        for (id, expected) in all {
            assert_eq!(id.is_breakable(), expected, "{id:?}");
            assert_eq!(id.is_breakable(), id.hardness() > 0.0, "{id:?}");
        }
    }

    #[test]
    fn modified_flag_tracks_player_edits_only() {
        let mut w = VoxelWorld::new();
        let mut c = Chunk::new(ChunkPos::new(0, 0, 0));
        c.set_generated(1, 2, 3, BlockId::Stone);
        assert!(!c.modified);
        w.insert_chunk(c);
        assert_eq!(w.modified_chunks().count(), 0);
        w.set_block(1, 2, 3, BlockId::Dirt);
        assert!(w.chunk(ChunkPos::new(0, 0, 0)).unwrap().modified);
        assert_eq!(w.modified_chunks().count(), 1);
        assert!(w.remove_chunk(ChunkPos::new(0, 0, 0)).is_some());
        assert_eq!(w.loaded_chunk_count(), 0);
    }
}
