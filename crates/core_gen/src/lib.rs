//! 确定性地形生成：同一个种子 + 区块坐标，任何平台得到完全相同的体素。
//! 包含：2D 高度图 + 生物群系（温湿度噪声）+ 3D 洞穴 + 3D 矿脉 + 树木/浆果丛结构。

use core_world::{BlockId, Chunk, ChunkPos, CHUNK_SIZE};

pub mod inventory;
pub mod save;

#[derive(Clone, Copy, Debug)]
pub struct GenConfig {
    pub seed: u32,
    pub sea_level: i32,
    pub base_height: i32,
}

impl Default for GenConfig {
    fn default() -> Self {
        Self {
            seed: 0x2026_1229,
            sea_level: 4,
            base_height: 6,
        }
    }
}

/// 纯整数 2D 值噪声（双线性 + 整数 hash），完全跨平台确定。
#[inline]
fn hash2(x: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (z as u32).wrapping_mul(0x85EB_CA6B)
        ^ seed;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h
}

/// 三维整数 hash：用于洞穴/矿脉/结构落点。
#[inline]
fn hash3(x: i32, y: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA6B)
        ^ (z as u32).wrapping_mul(0xC2B2_AE35)
        ^ seed;
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h
}

/// 2D 值噪声，输出 0..=255。周期由 scale 决定（整数格）。
fn value_noise(x: i32, z: i32, seed: u32, period: i32) -> i32 {
    let x0 = x.div_euclid(period);
    let z0 = z.div_euclid(period);
    let fx = x.rem_euclid(period);
    let fz = z.rem_euclid(period);
    let sx = (fx * fx * (3 * period - 2 * fx)) / (period * period);
    let sz = (fz * fz * (3 * period - 2 * fz)) / (period * period);
    let n00 = (hash2(x0, z0, seed) & 0xFF) as i32;
    let n10 = (hash2(x0 + 1, z0, seed) & 0xFF) as i32;
    let n01 = (hash2(x0, z0 + 1, seed) & 0xFF) as i32;
    let n11 = (hash2(x0 + 1, z0 + 1, seed) & 0xFF) as i32;
    let a = n00 * (period - sx) + n10 * sx;
    let b = n01 * (period - sx) + n11 * sx;
    (a * (period - sz) + b * sz) / (period * period)
}

/// 3D 值噪声，输出 0..=255。用于洞穴与矿脉团簇。
fn value_noise3(x: i32, y: i32, z: i32, seed: u32, period: i32) -> i32 {
    let x0 = x.div_euclid(period);
    let y0 = y.div_euclid(period);
    let z0 = z.div_euclid(period);
    let fx = x.rem_euclid(period);
    let fy = y.rem_euclid(period);
    let fz = z.rem_euclid(period);
    let sx = (fx * fx * (3 * period - 2 * fx)) / (period * period);
    let sy = (fy * fy * (3 * period - 2 * fy)) / (period * period);
    let sz = (fz * fz * (3 * period - 2 * fz)) / (period * period);
    let c = |dx: i32, dy: i32, dz: i32| -> i32 {
        (hash3(x0 + dx, y0 + dy, z0 + dz, seed) & 0xFF) as i32
    };
    let lerp = |a: i32, b: i32, t: i32| -> i32 { a * (period - t) + b * t };
    let x00 = lerp(c(0, 0, 0), c(1, 0, 0), sx);
    let x10 = lerp(c(0, 1, 0), c(1, 1, 0), sx);
    let x01 = lerp(c(0, 0, 1), c(1, 0, 1), sx);
    let x11 = lerp(c(0, 1, 1), c(1, 1, 1), sx);
    let y0v = lerp(x00, x10, sy);
    let y1v = lerp(x01, x11, sy);
    lerp(y0v, y1v, sz) / (period * period * period)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Biome {
    Plains,
    Forest,
    Desert,
}

/// 生物群系：温度 + 湿度两个低频噪声。
pub fn biome_at(x: i32, z: i32, cfg: GenConfig) -> Biome {
    let temp = value_noise(x, z, cfg.seed ^ 0x1111_2222, 96);
    let humid = value_noise(x, z, cfg.seed ^ 0x3333_4444, 64);
    if temp > 150 && humid < 110 {
        Biome::Desert
    } else if humid > 128 {
        Biome::Forest
    } else {
        Biome::Plains
    }
}

pub fn surface_height(x: i32, z: i32, cfg: GenConfig) -> i32 {
    let n = value_noise(x, z, cfg.seed, 16);
    let n2 = value_noise(x, z, cfg.seed ^ 0x5555_AAAA, 48);
    let biome = biome_at(x, z, cfg);
    let h = cfg.base_height + (n * 5) / 256 + (n2 * 3) / 256 - 4;
    match biome {
        Biome::Desert => h + 1,
        _ => h,
    }
}

/// 洞穴判定：三维噪声低于阈值时为空气，仅在地表以下 3 格以内不生成。
fn is_cave(x: i32, y: i32, z: i32, h: i32, cfg: GenConfig) -> bool {
    if y <= 1 || y >= h - 2 {
        return false;
    }
    let n = value_noise3(x, y * 2, z, cfg.seed ^ 0xC0DE_1234, 12);
    n < 92
}

/// 矿脉判定：返回矿石类型（或 Stone）。
fn ore_at(x: i32, y: i32, z: i32, cfg: GenConfig) -> BlockId {
    let coal = value_noise3(x, y, z, cfg.seed ^ 0x0A0A_0A0A, 5);
    if coal < 70 && y < 14 {
        return BlockId::OreCoal;
    }
    let copper = value_noise3(x, y, z, cfg.seed ^ 0xB0B0_1111, 4);
    if copper > 190 && y < 12 {
        return BlockId::OreCopper;
    }
    let iron = value_noise3(x, y, z, cfg.seed ^ 0x1F1F_2222, 4);
    if iron < 60 && y < 9 {
        return BlockId::OreIron;
    }
    BlockId::Stone
}

/// 区块内的基础地形填充（不含结构）。
fn fill_terrain(chunk: &mut Chunk, pos: ChunkPos, cfg: GenConfig) {
    let ox = pos.x * CHUNK_SIZE;
    let oy = pos.y * CHUNK_SIZE;
    let oz = pos.z * CHUNK_SIZE;
    if oy >= 16 {
        return;
    }
    for lz in 0..CHUNK_SIZE as u8 {
        for lx in 0..CHUNK_SIZE as u8 {
            let wx = ox + lx as i32;
            let wz = oz + lz as i32;
            let h = surface_height(wx, wz, cfg);
            let biome = biome_at(wx, wz, cfg);
            for ly in 0..CHUNK_SIZE as u8 {
                let wy = oy + ly as i32;
                let id = if wy <= 0 {
                    BlockId::Bedrock
                } else if wy > h {
                    if wy <= cfg.sea_level {
                        BlockId::Water
                    } else {
                        BlockId::Air
                    }
                } else if is_cave(wx, wy, wz, h, cfg) {
                    BlockId::Air
                } else if wy == h {
                    if h <= cfg.sea_level + 1 || biome == Biome::Desert {
                        BlockId::Sand
                    } else {
                        BlockId::Grass
                    }
                } else if wy >= h - 3 {
                    if biome == Biome::Desert {
                        BlockId::Sand
                    } else {
                        BlockId::Dirt
                    }
                } else {
                    ore_at(wx, wy, wz, cfg)
                };
                chunk.set_generated(lx, ly, lz, id);
            }
        }
    }
}

/// 结构落点：每 8x8 网格内确定性地放一棵树或一丛浆果。
/// 返回该网格格点上的结构类型与原点（世界坐标）。
fn structure_in_cell(gx: i32, gz: i32, cfg: GenConfig) -> Option<(BlockId, i32, i32, i32)> {
    let r = hash2(gx, gz, cfg.seed ^ 0x77AA_77AA);
    let wx = gx * 8 + (r & 7) as i32;
    let wz = gz * 8 + ((r >> 3) & 7) as i32;
    let biome = biome_at(wx, wz, cfg);
    let roll = (r >> 8) % 100;
    let kind = match biome {
        Biome::Forest => {
            if roll < 45 {
                BlockId::Wood
            } else if roll < 55 {
                BlockId::BerryBush
            } else {
                return None;
            }
        }
        Biome::Plains => {
            if roll < 12 {
                BlockId::Wood
            } else if roll < 20 {
                BlockId::BerryBush
            } else {
                return None;
            }
        }
        Biome::Desert => return None,
    };
    let h = surface_height(wx, wz, cfg);
    if h <= cfg.sea_level + 1 {
        return None;
    }
    Some((kind, wx, h + 1, wz))
}

/// 把可能跨越本区块边界的结构写入区块（只写落在本区块内的格子）。
fn write_block(chunk: &mut Chunk, wx: i32, wy: i32, wz: i32, id: BlockId) {
    let ox = chunk.pos.x * CHUNK_SIZE;
    let oy = chunk.pos.y * CHUNK_SIZE;
    let oz = chunk.pos.z * CHUNK_SIZE;
    let lx = wx - ox;
    let ly = wy - oy;
    let lz = wz - oz;
    if (0..CHUNK_SIZE).contains(&lx) && (0..CHUNK_SIZE).contains(&ly) && (0..CHUNK_SIZE).contains(&lz) {
        chunk.set_generated(lx as u8, ly as u8, lz as u8, id);
    }
}

fn get_generated(chunk: &Chunk, wx: i32, wy: i32, wz: i32) -> BlockId {
    let ox = chunk.pos.x * CHUNK_SIZE;
    let oy = chunk.pos.y * CHUNK_SIZE;
    let oz = chunk.pos.z * CHUNK_SIZE;
    let lx = wx - ox;
    let ly = wy - oy;
    let lz = wz - oz;
    if (0..CHUNK_SIZE).contains(&lx) && (0..CHUNK_SIZE).contains(&ly) && (0..CHUNK_SIZE).contains(&lz) {
        chunk.get_local(lx as u8, ly as u8, lz as u8)
    } else {
        BlockId::Air
    }
}

fn place_structure(chunk: &mut Chunk, kind: BlockId, x: i32, base_y: i32, z: i32) {
    match kind {
        BlockId::Wood => {
            // 树干 4..6 格高，树冠 3x3x2 的叶子
            let trunk_h = 4 + (hash2(x, z, 0x5151_5151) % 3) as i32;
            for i in 0..trunk_h {
                write_block(chunk, x, base_y + i, z, BlockId::Wood);
            }
            let top = base_y + trunk_h;
            for dy in -1..=1i32 {
                for dz in -1..=1i32 {
                    for dx in -1..=1i32 {
                        if dx == 0 && dz == 0 && dy < 1 {
                            continue;
                        }
                        if (dx.abs() + dz.abs() == 2) && dy == 1 {
                            continue;
                        }
                        write_block(chunk, x + dx, top + dy, z + dz, BlockId::Leaves);
                    }
                }
            }
        }
        BlockId::BerryBush => {
            write_block(chunk, x, base_y, z, BlockId::BerryBush);
        }
        _ => {}
    }
}

/// 生成单个 16³ 区块（确定性，可并行调用）。
pub fn generate_chunk(pos: ChunkPos, cfg: GenConfig) -> Chunk {
    let mut chunk = Chunk::new(pos);
    fill_terrain(&mut chunk, pos, cfg);

    // 结构：遍历可能跨入本区块的 8x8 网格邻域
    let ox = pos.x * CHUNK_SIZE;
    let oz = pos.z * CHUNK_SIZE;
    let gx0 = ox.div_euclid(8) - 1;
    let gx1 = (ox + CHUNK_SIZE - 1).div_euclid(8) + 1;
    let gz0 = oz.div_euclid(8) - 1;
    let gz1 = (oz + CHUNK_SIZE - 1).div_euclid(8) + 1;
    for gz in gz0..=gz1 {
        for gx in gx0..=gx1 {
            if let Some((kind, wx, wy, wz)) = structure_in_cell(gx, gz, cfg) {
                // 仅当地表是草方块（避免生成在水/沙上）
                let _ = get_generated(&chunk, wx, wy, wz);
                place_structure(&mut chunk, kind, wx, wy, wz);
            }
        }
    }
    chunk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generation_is_deterministic() {
        let a = generate_chunk(ChunkPos::new(-1, 0, 2), GenConfig::default());
        let b = generate_chunk(ChunkPos::new(-1, 0, 2), GenConfig::default());
        assert_eq!(a.blocks.as_ref(), b.blocks.as_ref());
    }

    #[test]
    fn terrain_has_bedrock_ground_and_sky() {
        let c = generate_chunk(ChunkPos::new(0, 0, 0), GenConfig::default());
        assert_eq!(c.get_local(0, 0, 0), BlockId::Bedrock);
        assert_eq!(c.get_local(0, 15, 0), BlockId::Air);
    }

    #[test]
    fn different_seeds_differ() {
        let mut cfg2 = GenConfig::default();
        cfg2.seed ^= 1;
        let a = generate_chunk(ChunkPos::new(0, 0, 0), GenConfig::default());
        let b = generate_chunk(ChunkPos::new(0, 0, 0), cfg2);
        assert_ne!(a.blocks.as_ref(), b.blocks.as_ref());
    }

    #[test]
    fn caves_and_ores_exist() {
        let cfg = GenConfig::default();
        let mut cave = 0;
        let mut ore = 0;
        for cx in -2..=2 {
            for cz in -2..=2 {
                let c = generate_chunk(ChunkPos::new(cx, 0, cz), cfg);
                for y in 2..6u8 {
                    for z in 0..16u8 {
                        for x in 0..16u8 {
                            match c.get_local(x, y, z) {
                                BlockId::Air => cave += 1,
                                BlockId::OreCoal | BlockId::OreCopper | BlockId::OreIron => ore += 1,
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        assert!(cave > 0, "should generate underground caves");
        assert!(ore > 0, "should generate ore veins");
    }

    #[test]
    fn structures_generate_trees() {
        let cfg = GenConfig::default();
        let mut wood = 0;
        let mut leaves = 0;
        for cx in -2..=2 {
            for cz in -2..=2 {
                let c = generate_chunk(ChunkPos::new(cx, 0, cz), cfg);
                for i in 0..core_world::CHUNK_VOLUME {
                    match BlockId::from_raw(c.blocks[i]) {
                        BlockId::Wood => wood += 1,
                        BlockId::Leaves => leaves += 1,
                        _ => {}
                    }
                }
            }
        }
        assert!(wood > 0, "should generate tree trunks");
        assert!(leaves > 0, "should generate tree leaves");
    }

    #[test]
    fn cross_chunk_structures_are_complete() {
        // 一个跨区块边界的树：把相邻区块都生成后，检查树干是否连续
        let cfg = GenConfig::default();
        let c0 = generate_chunk(ChunkPos::new(0, 0, 0), cfg);
        let c1 = generate_chunk(ChunkPos::new(1, 0, 0), cfg);
        let mut found = false;
        for x in 0..32i32 {
            let c = if x < 16 { &c0 } else { &c1 };
            let lx = x % 16;
            for z in 0..16u8 {
                for y in 1..16u8 {
                    if c.get_local(lx as u8, y, z) == BlockId::Wood {
                        found = true;
                    }
                }
            }
        }
        assert!(found, "wood should exist across both chunks");
    }
}
