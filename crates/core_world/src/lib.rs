//! 三维体素世界数据层：整个项目唯一真实世界，所有 2D 画面都是它的切片投影。
//! 纯 CPU、无平台依赖、可编译到 wasm32-unknown-unknown。

use std::collections::HashMap;
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};

pub const CHUNK_SIZE: i32 = 16;
pub const CHUNK_AREA: usize = (CHUNK_SIZE as usize) * (CHUNK_SIZE as usize);
pub const CHUNK_VOLUME: usize = CHUNK_AREA * (CHUNK_SIZE as usize);

/// MC 式天光最高亮度级（`render_wgpu::SKY_LIGHT_LEVELS`、`SKY_LIGHT_MAX` 一致）。
pub const SKY_LIGHT_MAX: u8 = 15;
/// 开放天空起始高度：地形只生成到 `y <= 31`，该高度及以上为天空。
pub const SKY_OPEN_Y: i32 = 32;
/// 进入 Water 格时的额外天光衰减级（每步 1 级基础衰减之外再扣 2 级）。
pub const WATER_LIGHT_PENALTY: u8 = 2;
/// 天光计算的高度上界（含）：`SKY_OPEN_Y` 之上留少量余量供天空列起始。
const SKY_LIGHT_TOP: i32 = SKY_OPEN_Y + 16;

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
            Self::Air | Self::Water | Self::Bedrock => 0.0,
            Self::Dirt | Self::Sand => 0.5,
            Self::Grass | Self::Wood | Self::Plank => 1.0,
            Self::Stone | Self::Cobble | Self::OreCoal => 2.0,
            Self::OreIron | Self::OreCopper => 2.5,
            Self::Ladder | Self::Sapling | Self::Leaves | Self::BerryBush => 0.2,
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
    /// 天光缓存：键为世界坐标，值为 0..=15；只存已加载区块内的非实心格。
    sky_light_cache: HashMap<(i32, i32, i32), u8, FxBuild>,
    /// 缓存是否已与当前区块内容同步；任何写入/插入/卸载都会置脏。
    sky_light_dirty: bool,
}

impl VoxelWorld {
    pub fn new() -> Self {
        Self::default()
    }

    /// 取区块，不存在则创建空区块。
    pub fn ensure_chunk(&mut self, pos: ChunkPos) -> &mut Chunk {
        self.sky_light_dirty = true;
        self.chunks.entry(pos).or_insert_with(|| Chunk::new(pos))
    }

    /// 插入一个区块（生成或读档），同位置覆盖。
    pub fn insert_chunk(&mut self, chunk: Chunk) {
        self.chunks.insert(chunk.pos, chunk);
        self.sky_light_dirty = true;
    }

    /// 卸载区块，返回被移除的区块。
    pub fn remove_chunk(&mut self, pos: ChunkPos) -> Option<Chunk> {
        let removed = self.chunks.remove(&pos);
        if removed.is_some() {
            self.sky_light_dirty = true;
        }
        removed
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
        let pos = ChunkPos::from_world(x, y, z);
        let lx = local_coord(x);
        let ly = local_coord(y);
        let lz = local_coord(z);
        let changed = match self.chunks.get_mut(&pos) {
            Some(c) => {
                let i = local_index(lx, ly, lz);
                let old = c.blocks[i];
                if old != id as u16 {
                    c.blocks[i] = id as u16;
                    c.dirty = true;
                    c.modified = true;
                    true
                } else {
                    false
                }
            }
            None => {
                let mut c = Chunk::new(pos);
                c.set_local(lx, ly, lz, id);
                self.chunks.insert(pos, c);
                true
            }
        };
        if changed {
            self.sky_light_dirty = true;
        }
    }

    pub fn loaded_chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// 查询世界坐标的天光亮度 `0..=SKY_LIGHT_MAX`；缓存脏时懒刷新。
    /// 未加载格按开放天空 15 处理；已加载非实心格返回六邻 BFS 天光，
    /// 实心块取其六面暴露空气的最大受光（可见块顶恒为露天 15，剖开块在洞穴内变暗）。
    #[inline]
    pub fn sky_light(&mut self, x: i32, y: i32, z: i32) -> u8 {
        if self.sky_light_dirty {
            self.refresh_sky_light();
        }
        // 未加载格按开放天空 15 处理；不参与缓存，也不影响封闭洞穴内部。
        if !self.contains_chunk(ChunkPos::from_world(x, y, z)) {
            return SKY_LIGHT_MAX;
        }
        if !self.get_block(x, y, z).is_solid() {
            return self
                .sky_light_cache
                .get(&(x, y, z))
                .copied()
                .unwrap_or(0);
        }
        let mut best = 0u8;
        for (dx, dy, dz) in Self::NEIGHBORS {
            let (nx, ny, nz) = (x + dx, y + dy, z + dz);
            if ny < 0 || ny > SKY_LIGHT_TOP {
                continue;
            }
            if !self.contains_chunk(ChunkPos::from_world(nx, ny, nz)) {
                continue;
            }
            if self.get_block(nx, ny, nz).is_solid() {
                continue;
            }
            best = best.max(
                self.sky_light_cache
                    .get(&(nx, ny, nz))
                    .copied()
                    .unwrap_or(0),
            );
        }
        best
    }

    /// 重算天光 BFS 缓存；缓存干净时近零成本，可在每帧安全调用。
    pub fn refresh_sky_light(&mut self) {
        if !self.sky_light_dirty {
            return;
        }
        self.recompute_sky_light();
        self.sky_light_dirty = false;
    }

    /// 单步天光传播：进入目标格时先衰减 1，Water 再额外扣 `WATER_LIGHT_PENALTY`。
    #[inline]
    fn step_light(level: u8, target: BlockId) -> u8 {
        let mut next = level.saturating_sub(1);
        if target == BlockId::Water {
            next = next.saturating_sub(WATER_LIGHT_PENALTY);
        }
        next
    }

    const NEIGHBORS: [(i32, i32, i32); 6] = [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (0, 0, 1),
        (0, 0, -1),
    ];

    /// MC 式六邻天光 BFS：
    /// 1. 从 `SKY_LIGHT_TOP` 向下扫描每个已加载水平列，
     ///    首个 `is_solid()` 方块之前的非实心格置 15（露天天空段恒 15）；
     ///    被实心顶盖封住的水平列不直接灌 15，仅靠洞口侧向/下方 BFS 衰减照明；
     /// 2. 以亮度降序队列向六邻传播，每步衰减 1，进入 Water 再扣 2，实心块不接收不传播；
     /// 3. 每格取六面传入最大值；未加载格在 `sky_light` 中按开放天空 15 处理，但不入缓存。
    fn recompute_sky_light(&mut self) {
        let mut levels: HashMap<(i32, i32, i32), u8, FxBuild> = HashMap::default();
        let mut queue: VecDeque<(i32, i32, i32, u8)> = VecDeque::new();

        // 收集所有已加载水平列，建立天空列初值。
        let mut columns: Vec<(i32, i32)> = Vec::new();
        for pos in self.chunks.keys() {
            for dx in 0..CHUNK_SIZE {
                for dz in 0..CHUNK_SIZE {
                    columns.push((pos.x * CHUNK_SIZE + dx, pos.z * CHUNK_SIZE + dz));
                }
            }
        }
        columns.sort_unstable();
        columns.dedup();
        // 未加载外圈只作 15 级传播源，不写缓存；外扩 16 格保证覆盖已加载域任意位置。
        let mut seed_columns: Vec<(i32, i32)> = Vec::new();
        let (min_x, max_x) = (columns.first().unwrap().0, columns.last().unwrap().0);
        let (min_z, max_z) = (
            columns.iter().map(|&(_, z)| z).min().unwrap(),
            columns.iter().map(|&(_, z)| z).max().unwrap(),
        );
        for x in min_x - 16..=max_x + 16 {
            for z in min_z - 16..=max_z + 16 {
                seed_columns.push((x, z));
            }
        }
        seed_columns.sort_unstable();
        seed_columns.dedup();
        for &(x, z) in &columns {
            // 所有已加载非实心格预填 0：保证完全封闭洞穴的亮度严格为 0。
            for y in 0..=SKY_LIGHT_TOP {
                if !self.get_block(x, y, z).is_solid() {
                    levels.insert((x, y, z), 0);
                }
            }
        }
        // 记录每个水平列最高实心块的高度 `surface`：
        // `y > surface` 的露天天空段恒为 15，被顶盖封住的遮蔽区只靠洞口侧向 BFS 衰减照明。
        let mut surface: HashMap<(i32, i32), i32, FxBuild> = HashMap::default();
        for &(x, z) in &seed_columns {
            let mut highest_solid = -1;
            for y in (0..=SKY_LIGHT_TOP).rev() {
                let id = self.get_block(x, y, z);
                if id.is_solid() {
                    if highest_solid < 0 {
                        highest_solid = y;
                    }
                    break;
                }
                if columns.binary_search(&(x, z)).is_ok() {
                    let level = SKY_LIGHT_MAX;
                    let key = (x, y, z);
                    if levels.get(&key).copied().unwrap_or(0) < level {
                        levels.insert(key, level);
                        queue.push_back((x, y, z, level));
                    }
                }
            }
            surface.insert((x, z), highest_solid);
        }

        // 标准 MC 降序 BFS：按亮度从高到低分层松弛，每格取六面传入最大值。
        let mut buckets: Vec<Vec<(i32, i32, i32)>> = vec![Vec::new(); (SKY_LIGHT_MAX + 1) as usize];
        for (x, y, z, level) in queue.drain(..) {
            if level > 0 {
                buckets[level as usize].push((x, y, z));
            }
        }
        for level in (1..=SKY_LIGHT_MAX).rev() {
            let mut i = 0;
            while i < buckets[level as usize].len() {
                let (x, y, z) = buckets[level as usize][i];
                i += 1;
                let in_open_column = level == SKY_LIGHT_MAX
                    && y > surface.get(&(x, z)).copied().unwrap_or(-1);
                let mut relax = |nx: i32, ny: i32, nz: i32| {
                    if ny < 0 || ny > SKY_LIGHT_TOP {
                        return;
                    }
                    let id = self.get_block(nx, ny, nz);
                    if id.is_solid() {
                        return;
                    }
                    // 露天 15 级天空段不向相邻露天天空段回灌衰减值；
                    // 但可向下/侧向灌入被屋顶遮蔽的区域，由洞口建立正确衰减。
                    if in_open_column
                        && ny > surface.get(&(nx, nz)).copied().unwrap_or(-1)
                    {
                        return;
                    }
                    let next = Self::step_light(level, id);
                    if next == 0 {
                        return;
                    }
                    let key = (nx, ny, nz);
                    if columns.binary_search(&(nx, nz)).is_err() {
                        return;
                    }
                    if levels.get(&key).copied().unwrap_or(0) < next {
                        levels.insert(key, next);
                        buckets[next as usize].push((nx, ny, nz));
                    }
                };
                relax(x + 1, y, z);
                relax(x - 1, y, z);
                relax(x, y + 1, z);
                relax(x, y - 1, z);
                relax(x, y, z + 1);
                relax(x, y, z - 1);
            }
        }

        // 只缓存已加载的非实心格；实心块的不透明度由 sky_light 的邻面查询体现。
        self.sky_light_cache = levels.into_iter().collect();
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
            (BlockId::Water, 0.0),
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
            (BlockId::Water, false),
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

    #[test]
    fn open_sky_returns_max_level() {
        let mut w = VoxelWorld::new();
        w.set_block(0, 2, 0, BlockId::Grass);
        w.refresh_sky_light();
        assert_eq!(w.sky_light(0, 3, 0), SKY_LIGHT_MAX);
        assert_eq!(w.sky_light(0, 2, 0), SKY_LIGHT_MAX);
        // 未加载格子不 panic，按开放天空返回 15。
        assert_eq!(w.sky_light(999, 10, -999), SKY_LIGHT_MAX);
    }

    #[test]
    fn solid_roof_decays_sky_light_by_distance() {
        let mut w = VoxelWorld::new();
        // 全部 y=0..=9 填实心石，仅在 x=-3,z=0 挖一条直通天空的竖井，
        // 并在 y=5 从竖井底向东挖横向通道；天光沿通道每步衰减 1。
        for x in -30..=30 {
            for z in -30..=30 {
                for y in 0..=9 {
                    w.set_block(x, y, z, BlockId::Stone);
                }
            }
        }
        for y in 5..=48 {
            w.set_block(-3, y, 0, BlockId::Air);
        }
        for x in -3..=2 {
            w.set_block(x, 5, 0, BlockId::Air);
        }
        w.refresh_sky_light();
        assert_eq!(w.sky_light(-3, 5, 0), SKY_LIGHT_MAX, "open sky shaft bottom");
        assert_eq!(w.sky_light(-2, 5, 0), 14, "one step inside the roofed corridor");
        assert_eq!(w.sky_light(-1, 5, 0), 13);
        assert_eq!(w.sky_light(0, 5, 0), 12);
        assert_eq!(w.sky_light(2, 5, 0), 10, "deepest corridor cell stays dim");
        // 顶盖朝露天 → 15；实心块不接收也不传播天光：内部全实心格 → 0。
        assert_eq!(w.sky_light(0, 10, 0), SKY_LIGHT_MAX);
        assert_eq!(w.sky_light(0, 6, 2), 0, "solid block beneath roof stays dark");
    }

    #[test]
    fn enclosed_cave_is_dark() {
        let mut w = VoxelWorld::new();
        // 9x9x7 石壳完全封闭于 4x4 区块加载区内，中间掏出 3x3x3 洞穴；
        // 任何方向光线都需穿透 ≥3 格实心石壁，天光衰减到 0。
        for x in -30..=30 {
            for z in -30..=30 {
                for y in 0..=6 {
                    if (-4..=4).contains(&x) && (-4..=4).contains(&z) {
                        w.set_block(x, y, z, BlockId::Stone);
                    }
                }
            }
        }
        for x in -1..=1 {
            for z in -1..=1 {
                for y in 1..=3 {
                    w.set_block(x, y, z, BlockId::Air);
                }
            }
        }
        w.refresh_sky_light();
        assert_eq!(w.sky_light(0, 2, 0), 0);
        assert_eq!(w.sky_light(1, 3, 1), 0);
        // 洞穴顶面实心块暴露于全暗空气 → 0，不 panic。
        assert_eq!(w.sky_light(0, 4, 0), 0);
        // 外壳顶面朝露天 → 15（供渲染采样可见块）。
        assert_eq!(w.sky_light(0, 6, 0), SKY_LIGHT_MAX);
    }

    #[test]
    fn takes_max_across_six_faces_side_opening_brighter_than_deep_hole() {
        let mut w = VoxelWorld::new();
        // 全部 y=0..=13 填实心石，y=5 有两条不同长度的侧向开口通道，
        // 分别连到 x=-7 与 z=6 的露天竖井：
        // -X 开口到 (0,5,0) 距 7 步（亮度 8），+Z 开口距 6 步（亮度 9），
        // 验证同一格按六面传入取最大值。
        for x in -30..=30 {
            for z in -30..=30 {
                for y in 0..=13 {
                    w.set_block(x, y, z, BlockId::Stone);
                }
            }
        }
        for y in 5..=48 {
            w.set_block(-7, y, 0, BlockId::Air);
            w.set_block(0, y, 6, BlockId::Air);
        }
        // 西侧长通道：-X 开口 x=-6 到 (0,5,0)
        for x in -7..=0 {
            w.set_block(x, 5, 0, BlockId::Air);
        }
        // 南侧短通道：+Z 开口 z=6 到 (0,5,0)
        for z in 0..=6 {
            w.set_block(0, 5, z, BlockId::Air);
        }
        w.refresh_sky_light();
        assert_eq!(w.sky_light(-7, 5, 0), SKY_LIGHT_MAX, "west sky shaft");
        assert_eq!(w.sky_light(0, 5, 0), 9, "max of west (8) vs south (9)");
        assert_eq!(w.sky_light(0, 5, 3), 12, "short south channel decays 1 per step");
        assert_eq!(w.sky_light(-3, 5, 0), 11, "west channel four steps from shaft");
    }

    #[test]
    fn water_adds_extra_decay() {
        let mut w = VoxelWorld::new();
        // 全部 y=0..=13 填实心石，x=-3,z=0 竖井直通天空；
        // y=7 挖出两条同等长度的侧向通道：z=-1 为空气，z=1 为 Water。
        for x in -30..=30 {
            for z in -30..=30 {
                for y in 0..=13 {
                    w.set_block(x, y, z, BlockId::Stone);
                }
            }
        }
        for y in 7..=48 {
            w.set_block(-3, y, 0, BlockId::Air);
        }
        for x in -3..=2 {
            w.set_block(x, 7, -1, BlockId::Air);
            w.set_block(x, 7, 1, BlockId::Water);
        }
        w.refresh_sky_light();
        assert_eq!(w.sky_light(0, 7, -1), 11, "air corridor decays 1 per step");
        assert_eq!(w.sky_light(-3, 7, 1), 12, "first water cell: -1 -2 from 15");
        assert_eq!(w.sky_light(-2, 7, 1), 9, "water steps add -2 each");
        assert_eq!(w.sky_light(-1, 7, 1), 6);
        assert_eq!(w.sky_light(0, 7, 1), 3, "deeper water cell is dimmer");
    }

    #[test]
    fn digging_roof_raises_sky_light_and_placing_solid_lowers_it() {
        let mut w = VoxelWorld::new();
        for x in -2..=2 {
            for z in -2..=2 {
                w.set_block(x, 8, z, BlockId::Stone);
            }
        }
        w.refresh_sky_light();
        let before = w.sky_light(0, 7, 0);
        assert!(before < SKY_LIGHT_MAX, "roofed cell starts dim");
        w.set_block(0, 8, 0, BlockId::Air);
        w.refresh_sky_light();
        assert_eq!(w.sky_light(0, 7, 0), SKY_LIGHT_MAX, "digging roof restores full sky light");
        w.set_block(0, 8, 0, BlockId::Stone);
        w.refresh_sky_light();
        assert_eq!(w.sky_light(0, 7, 0), before, "placing solid roof dims again");
    }

    #[test]
    fn refresh_sky_light_is_idempotent() {
        let mut w = VoxelWorld::new();
        w.set_block(0, 5, 0, BlockId::Stone);
        w.refresh_sky_light();
        let before: Vec<_> = w.sky_light_cache.iter().map(|(k, v)| (*k, *v)).collect();
        w.refresh_sky_light();
        w.refresh_sky_light();
        assert_eq!(w.sky_light_cache.len(), before.len());
        assert_eq!(w.sky_light_cache.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>(), before);
        assert!(!w.sky_light_dirty);
    }

    #[test]
    fn sky_light_works_across_negative_chunk_borders() {
        let mut w = VoxelWorld::new();
        // 全部 y=0..=9 填实心石，x=-3,z=0 竖井直通天空，
        // y=5 横向通道横跨 x=-1 与 x=0 区块边界，检查负坐标侧逐格衰减与实心内部全暗。
        for x in -30..=30 {
            for z in -30..=30 {
                for y in 0..=9 {
                    w.set_block(x, y, z, BlockId::Stone);
                }
            }
        }
        for y in 5..=48 {
            w.set_block(-3, y, 0, BlockId::Air);
        }
        for x in -3..=2 {
            w.set_block(x, 5, 0, BlockId::Air);
        }
        w.refresh_sky_light();
        assert_eq!(w.sky_light(-2, 5, 0), 14);
        assert_eq!(w.sky_light(-1, 5, 0), 13);
        assert_eq!(w.sky_light(0, 5, 0), 12);
        assert_eq!(w.sky_light(-1, 7, 2), 0, "negative-chunk solid interior stays dark");
    }
}
