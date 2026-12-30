//! 存档与区块流式加载（M2）：
//! - 只把「种子 + 玩家改动过的区块」写盘，未改动区块读档时按种子重新生成 → 无限世界、小存档；
//! - 流式加载/卸载：以玩家为中心按区块半径加载，走远后卸载（已改动的区块保留在内存中直到存档）。
//! - VXSL0003：在 VXSL0002 基础上，玩家状态后增加固定 144 字节背包段（9 快捷栏 + 27 背包）；
//!   改动区块列表之后可附带 "DROP" 掉落物扩展段（旧版解析器忽略尾部扩展段）。

use crate::inventory::InventorySave;
use crate::{generate_chunk, surface_height, GenConfig};
use core_world::{Chunk, ChunkPos, VoxelWorld, CHUNK_SIZE, CHUNK_VOLUME};
use std::collections::HashSet;
use std::io;
use std::path::Path;

/// 当前存档魔数：含玩家背包段（快捷栏 9 + 背包 27）。
pub const SAVE_MAGIC: &[u8; 8] = b"VXSL0003";
/// M2 旧版存档魔数（无背包段、无掉落物段），仍可读取。
pub const SAVE_MAGIC_V2: &[u8; 8] = b"VXSL0002";
/// M1 旧版存档魔数，仍可读取。
pub const SAVE_MAGIC_V1: &[u8; 8] = b"VXSL0001";
/// 带掉落物扩展段的存档魔数（与 SAVE_MAGIC 相同，扩展段由尾部 "DROP" 标记识别）。
pub const SAVE_MAGIC_V3: &[u8; 8] = b"VXSL0003";
/// 掉落物扩展段魔数 "DROP"。
const DROP_EXT_MAGIC: u32 = u32::from_le_bytes(*b"DROP");

/// 掉落物的纯数据存档表示（core_gen 不依赖 game）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropSave {
    pub block: u16,
    pub count: u16,
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    pub age: f32,
}

/// 玩家位置存档信息。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayerSave {
    pub pos: [f32; 3],
    pub selected: u8,
    pub slice_mode: u8,
    /// VXSL0003 存档携带的完整背包；旧版存档（VXSL0001/VXSL0002）为 None，
    /// 由 `Game::load_from` 按默认初始背包填充。
    pub inventory: Option<InventorySave>,
}

/// 区块流式管理器：决定加载哪些区块、何时卸载。
pub struct Streamer {
    pub radius: i32,
    /// 当前已加载（由本管理器生成或读档）的区块集合
    pub loaded: HashSet<ChunkPos>,
}

impl Streamer {
    pub fn new(radius: i32) -> Self {
        Self {
            radius,
            loaded: HashSet::new(),
        }
    }

    /// 以世界坐标为中心，计算应加载的区块（水平范围 radius，竖直 0..=1）。
    pub fn wanted(&self, player: [i32; 3]) -> Vec<ChunkPos> {
        let cx = player[0].div_euclid(CHUNK_SIZE);
        let cz = player[2].div_euclid(CHUNK_SIZE);
        let mut out = Vec::new();
        for dz in -self.radius..=self.radius {
            for dx in -self.radius..=self.radius {
                for cy in 0..=1 {
                    out.push(ChunkPos::new(cx + dx, cy, cz + dz));
                }
            }
        }
        out
    }

    /// 加载缺失区块（优先调用 generate 生成），返回新加载数量。
    pub fn load_around(
        &mut self,
        world: &mut VoxelWorld,
        cfg: GenConfig,
        player: [i32; 3],
    ) -> usize {
        let mut n = 0;
        for pos in self.wanted(player) {
            if world.contains_chunk(pos) {
                self.loaded.insert(pos);
                continue;
            }
            world.insert_chunk(generate_chunk(pos, cfg));
            self.loaded.insert(pos);
            n += 1;
        }
        n
    }

    /// 卸载超出半径的区块；已 modified 的区块保留（等存档）。
    pub fn unload_far(&mut self, world: &mut VoxelWorld, player: [i32; 3]) -> usize {
        let wanted: HashSet<ChunkPos> = self.wanted(player).into_iter().collect();
        let mut removed = 0;
        let mut to_remove = Vec::new();
        for pos in self.loaded.iter() {
            if !wanted.contains(pos) {
                to_remove.push(*pos);
            }
        }
        for pos in to_remove {
            let keep = world.chunk(pos).map(|c| c.modified).unwrap_or(false);
            if !keep {
                world.remove_chunk(pos);
                removed += 1;
            }
            self.loaded.remove(&pos);
        }
        removed
    }
}

/// 存档头：magic + 种子 + 海平面/基准高度 + 玩家状态 + 改动区块数。
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_i32(buf: &mut Vec<u8>, v: i32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn read_u32(data: &[u8], off: &mut usize) -> Option<u32> {
    let b: [u8; 4] = data.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(u32::from_le_bytes(b))
}
fn read_u16(data: &[u8], off: &mut usize) -> Option<u16> {
    let b: [u8; 2] = data.get(*off..*off + 2)?.try_into().ok()?;
    *off += 2;
    Some(u16::from_le_bytes(b))
}
fn read_i32(data: &[u8], off: &mut usize) -> Option<i32> {
    Some(read_u32(data, off)? as i32)
}
fn read_f32(data: &[u8], off: &mut usize) -> Option<f32> {
    Some(f32::from_bits(read_u32(data, off)?))
}

/// 序列化存档到字节。
pub fn encode_save(world: &VoxelWorld, cfg: GenConfig, player: PlayerSave) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4096);
    buf.extend_from_slice(SAVE_MAGIC);
    push_u32(&mut buf, cfg.seed);
    push_i32(&mut buf, cfg.sea_level);
    push_i32(&mut buf, cfg.base_height);
    push_f32(&mut buf, player.pos[0]);
    push_f32(&mut buf, player.pos[1]);
    push_f32(&mut buf, player.pos[2]);
    buf.push(player.selected);
    buf.push(player.slice_mode);
    // VXSL0003：玩家背包段（9 + 27 格，固定 144 字节）写在改动区块之前。
    player.inventory.unwrap_or_default().encode_into(&mut buf);
    // 只写 modified 区块；每个区块只存非零方块，用稀疏列表压缩
    let modified: Vec<&Chunk> = world.modified_chunks().collect();
    push_u32(&mut buf, modified.len() as u32);
    for chunk in modified {
        push_i32(&mut buf, chunk.pos.x);
        push_i32(&mut buf, chunk.pos.y);
        push_i32(&mut buf, chunk.pos.z);
        // 稀疏：先写数量，再写 (u16 index, u16 block)
        let non_zero: Vec<(u16, u16)> = chunk
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, &b)| b != 0)
            .map(|(i, &b)| (i as u16, b))
            .collect();
        push_u32(&mut buf, non_zero.len() as u32);
        for (i, b) in non_zero {
            buf.extend_from_slice(&i.to_le_bytes());
            buf.extend_from_slice(&b.to_le_bytes());
        }
    }
    buf
}

/// 序列化存档并附带掉落物扩展段（旧版解析器忽略尾部扩展段）。
pub fn encode_save_with_drops(
    world: &VoxelWorld,
    cfg: GenConfig,
    player: PlayerSave,
    drops: &[DropSave],
) -> Vec<u8> {
    let mut buf = encode_save(world, cfg, player);
    if !drops.is_empty() {
        push_u32(&mut buf, DROP_EXT_MAGIC);
        push_u32(&mut buf, drops.len() as u32);
        for d in drops {
            buf.extend_from_slice(&d.block.to_le_bytes());
            buf.extend_from_slice(&d.count.to_le_bytes());
            for v in d.pos {
                push_f32(&mut buf, v);
            }
            for v in d.vel {
                push_f32(&mut buf, v);
            }
            push_f32(&mut buf, d.age);
        }
    }
    buf
}

/// 反序列化存档主体，并返回读到的字节偏移供扩展段解析。
/// 兼容 v1/v2/v3。
fn decode_save_inner(data: &[u8]) -> Option<(VoxelWorld, GenConfig, PlayerSave, usize)> {
    if data.len() < 8
        || (&data[..8] != SAVE_MAGIC
            && &data[..8] != SAVE_MAGIC_V2
            && &data[..8] != SAVE_MAGIC_V1)
    {
        return None;
    }
    let has_inventory = &data[..8] == SAVE_MAGIC;
    let mut off = 8usize;
    let seed = read_u32(data, &mut off)?;
    let sea_level = read_i32(data, &mut off)?;
    let base_height = read_i32(data, &mut off)?;
    let px = read_f32(data, &mut off)?;
    let py = read_f32(data, &mut off)?;
    let pz = read_f32(data, &mut off)?;
    let selected = *data.get(off)?;
    off += 1;
    let slice_mode = *data.get(off)?;
    off += 1;
    let inventory = if has_inventory {
        Some(InventorySave::decode_from(data, &mut off)?)
    } else {
        None
    };
    let count = read_u32(data, &mut off)?;
    let mut world = VoxelWorld::new();
    for _ in 0..count {
        let cx = read_i32(data, &mut off)?;
        let cy = read_i32(data, &mut off)?;
        let cz = read_i32(data, &mut off)?;
        let n = read_u32(data, &mut off)?;
        let mut chunk = Chunk::new(ChunkPos::new(cx, cy, cz));
        chunk.modified = true;
        chunk.dirty = true;
        for _ in 0..n {
            let i = read_u16(data, &mut off)?;
            let b = read_u16(data, &mut off)?;
            if (i as usize) < CHUNK_VOLUME {
                chunk.blocks[i as usize] = b;
            }
        }
        world.insert_chunk(chunk);
    }
    let cfg = GenConfig {
        seed,
        sea_level,
        base_height,
    };
    Some((
        world,
        cfg,
        PlayerSave {
            pos: [px, py, pz],
            selected,
            slice_mode,
            inventory,
        },
        off,
    ))
}

/// 反序列化存档：返回 (世界, 生成配置, 玩家)。
/// 兼容 v1/v2/v3；尾部若存在扩展段则忽略。
pub fn decode_save(data: &[u8]) -> Option<(VoxelWorld, GenConfig, PlayerSave)> {
    let (world, cfg, player, _) = decode_save_inner(data)?;
    Some((world, cfg, player))
}

/// 反序列化存档并返回掉落物列表；v1/v2 旧存档返回空列表。
pub fn decode_save_with_drops(
    data: &[u8],
) -> Option<(VoxelWorld, GenConfig, PlayerSave, Vec<DropSave>)> {
    let (world, cfg, player, mut off) = decode_save_inner(data)?;
    let mut drops = Vec::new();
    if data.get(..8) == Some(SAVE_MAGIC_V3.as_slice())
        && read_u32(data, &mut off) == Some(DROP_EXT_MAGIC)
    {
        let count = read_u32(data, &mut off)? as usize;
        if count <= 65536 {
            for _ in 0..count {
                let block = read_u16(data, &mut off)?;
                let item_count = read_u16(data, &mut off)?;
                let pos = [
                    read_f32(data, &mut off)?,
                    read_f32(data, &mut off)?,
                    read_f32(data, &mut off)?,
                ];
                let vel = [
                    read_f32(data, &mut off)?,
                    read_f32(data, &mut off)?,
                    read_f32(data, &mut off)?,
                ];
                let age = read_f32(data, &mut off)?;
                drops.push(DropSave {
                    block,
                    count: item_count,
                    pos,
                    vel,
                    age,
                });
            }
        }
    }
    Some((world, cfg, player, drops))
}

pub fn save_to_file(path: &Path, world: &VoxelWorld, cfg: GenConfig, player: PlayerSave) -> io::Result<()> {
    let data = encode_save(world, cfg, player);
    std::fs::write(path, data)
}

pub fn save_to_file_with_drops(
    path: &Path,
    world: &VoxelWorld,
    cfg: GenConfig,
    player: PlayerSave,
    drops: &[DropSave],
) -> io::Result<()> {
    let data = encode_save_with_drops(world, cfg, player, drops);
    std::fs::write(path, data)
}

pub fn load_from_file(path: &Path) -> io::Result<Option<(VoxelWorld, GenConfig, PlayerSave)>> {
    match std::fs::read(path) {
        Ok(data) => Ok(decode_save(&data)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn load_from_file_with_drops(
    path: &Path,
) -> io::Result<Option<(VoxelWorld, GenConfig, PlayerSave, Vec<DropSave>)>> {
    match std::fs::read(path) {
        Ok(data) => Ok(decode_save_with_drops(&data)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// 玩家初始落点：地表之上两格。
pub fn spawn_position(cfg: GenConfig) -> [f32; 3] {
    let h = surface_height(0, 0, cfg) + 2;
    [0.5, h as f32, 0.5]
}

/// 校验一个存档与生成器的地形一致性（读档后未改动区块应按种子复现）。
pub fn verify_chunk_matches_generator(world: &VoxelWorld, cfg: GenConfig, pos: ChunkPos) -> bool {
    let expected = generate_chunk(pos, cfg);
    match world.chunk(pos) {
        Some(c) => c.blocks.as_ref() == expected.blocks.as_ref(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use core_world::BlockId;
    use super::*;

    #[test]
    fn streamer_loads_and_unloads_by_radius() {
        let cfg = GenConfig::default();
        let mut world = VoxelWorld::new();
        let mut s = Streamer::new(1);
        let n = s.load_around(&mut world, cfg, [0, 8, 0]);
        assert!(n > 0);
        let loaded_before = world.loaded_chunk_count();
        // 走远 100 格：旧区块应被卸载，新位置区块被加载
        let far = [1000, 8, 1000];
        s.load_around(&mut world, cfg, far);
        s.unload_far(&mut world, far);
        assert!(world.loaded_chunk_count() <= loaded_before + 1);
        assert!(world.contains_chunk(ChunkPos::new(far[0].div_euclid(16), 0, far[2].div_euclid(16))));
    }

    #[test]
    fn modified_chunk_survives_unload() {
        let cfg = GenConfig::default();
        let mut world = VoxelWorld::new();
        let mut s = Streamer::new(1);
        s.load_around(&mut world, cfg, [0, 8, 0]);
        world.set_block(1, 10, 1, BlockId::Plank);
        let far = [1000, 8, 1000];
        s.load_around(&mut world, cfg, far);
        s.unload_far(&mut world, far);
        assert!(world.contains_chunk(ChunkPos::new(0, 0, 0)), "modified chunk kept");
        assert_eq!(world.get_block(1, 10, 1), BlockId::Plank);
    }

    #[test]
    fn save_roundtrip_restores_edits_and_player() {
        let cfg = GenConfig::default();
        let mut world = VoxelWorld::new();
        let mut s = Streamer::new(1);
        s.load_around(&mut world, cfg, [0, 8, 0]);
        world.set_block(2, 9, 3, BlockId::Plank);
        world.set_block(2, 10, 3, BlockId::Wood);
        let player = PlayerSave {
            pos: [12.5, 9.0, -3.25],
            selected: 4,
            slice_mode: 1,
            inventory: Some(InventorySave::starting()),
        };
        let data = encode_save(&world, cfg, player);
        let (w2, cfg2, p2) = decode_save(&data).expect("decode");
        assert_eq!(cfg2.seed, cfg.seed);
        assert_eq!(p2, player);
        assert_eq!(w2.get_block(2, 9, 3), BlockId::Plank);
        assert_eq!(w2.get_block(2, 10, 3), BlockId::Wood);
        // 未改动区块按种子重新生成应一致（用另一块未编辑的区块验证）
        let mut w3 = VoxelWorld::new();
        let mut s3 = Streamer::new(1);
        s3.load_around(&mut w3, cfg, [0, 8, 0]);
        assert!(verify_chunk_matches_generator(&w3, cfg, ChunkPos::new(0, 0, 0)));
        // 读档后的世界再按种子补全区块，地形应与生成器一致
        let mut w4 = w2;
        s3.load_around(&mut w4, cfg, [0, 8, 0]);
        assert_eq!(w4.get_block(-5, 1, -5), generate_chunk(ChunkPos::new(-1, 0, -1), cfg).get_local(11, 1, 11));
    }

    #[test]
    fn corrupt_or_foreign_file_is_rejected() {
        assert!(decode_save(b"not a save").is_none());
        assert!(decode_save(b"VXSL0001").is_none());
        assert!(decode_save_with_drops(b"VXSL0001").is_none());
    }

    #[test]
    fn save_preserves_modified_inventory_and_legacy_saves_decode() {
        use crate::inventory::{ItemStack, BACKPACK_SLOTS, HOTBAR_SLOTS};

        let cfg = GenConfig::default();
        let world = VoxelWorld::new();
        let mut inv = InventorySave::starting();
        inv.hotbar[0] = ItemStack::new(BlockId::OreIron, 999);
        inv.hotbar[8] = ItemStack::new(BlockId::Stone, 12);
        inv.backpack[BACKPACK_SLOTS - 1] = ItemStack::new(BlockId::OreCoal, 37);
        let player = PlayerSave {
            pos: [1.5, 9.0, 2.5],
            selected: 8,
            slice_mode: 0,
            inventory: Some(inv),
        };
        let data = encode_save(&world, cfg, player);
        assert_eq!(&data[..8], SAVE_MAGIC);
        let (_, _, decoded) = decode_save(&data).expect("decode v3");
        assert_eq!(decoded.inventory, Some(inv));
        assert_eq!(decoded.inventory.unwrap().hotbar.len(), HOTBAR_SLOTS);

        // 旧版 VXSL0001 / VXSL0002 存档：头部之后直接是 u32 改动区块数，无背包段。
        let mut legacy = Vec::new();
        legacy.extend_from_slice(SAVE_MAGIC_V2);
        legacy.extend_from_slice(&cfg.seed.to_le_bytes());
        legacy.extend_from_slice(&cfg.sea_level.to_le_bytes());
        legacy.extend_from_slice(&cfg.base_height.to_le_bytes());
        legacy.extend_from_slice(&player.pos[0].to_le_bytes());
        legacy.extend_from_slice(&player.pos[1].to_le_bytes());
        legacy.extend_from_slice(&player.pos[2].to_le_bytes());
        legacy.push(player.selected);
        legacy.push(player.slice_mode);
        legacy.extend_from_slice(&0u32.to_le_bytes());
        let (_, _, old) = decode_save(&legacy).expect("decode v2");
        assert_eq!(old.inventory, None);
        assert_eq!(old.selected, 8);
        assert_eq!(old.pos, player.pos);

        legacy[..8].copy_from_slice(SAVE_MAGIC_V1);
        let (_, _, old1) = decode_save(&legacy).expect("decode v1");
        assert_eq!(old1.inventory, None);
    }

    #[test]
    fn drop_extension_roundtrip_and_old_save_compat() {
        let cfg = GenConfig::default();
        let mut world = VoxelWorld::new();
        let mut s = Streamer::new(1);
        s.load_around(&mut world, cfg, [0, 8, 0]);
        let player = PlayerSave {
            pos: [0.5, 9.0, 0.5],
            selected: 2,
            slice_mode: 0,
            inventory: Some(InventorySave::starting()),
        };
        let drops = vec![
            DropSave {
                block: BlockId::Stone as u16,
                count: 1,
                pos: [3.5, 9.0, -2.5],
                vel: [0.1, -0.2, 0.0],
                age: 0.75,
            },
            DropSave {
                block: BlockId::Wood as u16,
                count: 3,
                pos: [-4.25, 10.0, 5.0],
                vel: [0.0, 0.0, 0.0],
                age: 2.0,
            },
        ];
        let data = encode_save_with_drops(&world, cfg, player, &drops);
        assert_eq!(&data[..8], SAVE_MAGIC_V3);
        // 只读主体的解析器忽略尾部扩展段，仍可读出主体（含背包）
        let (mut w_old, cfg_old, p_old) = decode_save(&data).expect("body reader should decode v3");
        assert_eq!(p_old, player);
        assert_eq!(cfg_old.seed, cfg.seed);
        s.load_around(&mut w_old, cfg, [0, 8, 0]);
        // 新版读取器恢复掉落物
        let (_, _, p_new, d_new) = decode_save_with_drops(&data).expect("decode v3 drops");
        assert_eq!(p_new, player);
        assert_eq!(d_new, drops);
        // 不带掉落物扩展段的 v3 存档返回空掉落物列表
        let old_data = encode_save(&world, cfg, player);
        let (_, _, _, d_empty) = decode_save_with_drops(&old_data).expect("decode v3 without drops");
        assert!(d_empty.is_empty());
        // 截断的扩展段不应导致 panic
        let truncated = &data[..data.len() - 3];
        assert!(decode_save_with_drops(truncated).is_none());
    }

    #[test]
    fn spawn_is_above_surface() {
        let cfg = GenConfig::default();
        let p = spawn_position(cfg);
        let h = surface_height(0, 0, cfg);
        assert!(p[1] > h as f32);
    }
}
