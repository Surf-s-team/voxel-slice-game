//! 掉落物实体：破坏方块后在原地生成，落地停稳，玩家靠近 2 格内才自动拾取。

use core_gen::save::DropSave;
use core_world::{BlockId, VoxelWorld};

/// 玩家自动拾取半径（足底到掉落物中心的 3D 距离，格）。
pub const PICKUP_RADIUS: f32 = 2.0;
/// 掉落物物理半径（用于与实心体素碰撞，略小于半格避免擦边卡住）。
pub const DROP_HALF: f32 = 0.16;
/// 掉落物高度（图标悬停高度）。
pub const DROP_HEIGHT: f32 = 0.28;
/// 掉落物重力（格/秒²），比玩家略轻以便观察落地。
pub const DROP_GRAVITY: f32 = 12.0;
/// 掉落物最大下落速度。
pub const DROP_TERMINAL_VY: f32 = -12.0;
/// 水平扩散初速度范围（格/秒）。
pub const SPREAD_SPEED: f32 = 0.85;
/// 水平阻尼系数（指数衰减，越大停得越快）。
pub const HORIZ_DAMPING: f32 = 5.0;
/// 进入「停稳」状态的速度阈值。
pub const REST_SPEED: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropItem {
    pub block: BlockId,
    pub count: u16,
    /// 掉落物中心（xz 为中心，y 为底部/足底）
    pub pos: [f32; 3],
    pub vel: [f32; 3],
    /// 存活时间（秒），用于渲染轻微上下浮动
    pub age: f32,
    /// 是否已落地停稳（停稳后不再做物理积分）
    pub settled: bool,
}

impl DropItem {
    /// 在被破坏方块中心生成掉落物。
    /// 用极小的确定性水平扩散避免多个掉落物完全重叠；若中心卡在实心方块里，
    /// 向上抬到最近的空气格，保证「在地上」而不嵌进方块。
    pub fn spawn(world: &VoxelWorld, block: BlockId, cell: [i32; 3], count: u16) -> Self {
        let x = cell[0] as f32 + 0.5;
        let z = cell[2] as f32 + 0.5;
        let mut y = cell[1] as f32;
        // 打破完全重合：基于方块坐标的确定性小偏移
        let h = (cell[0].wrapping_mul(73856093) ^ cell[1].wrapping_mul(19349663)
            ^ cell[2].wrapping_mul(83492791)) as u32;
        let vx = (((h >> 8) & 0xff) as f32 / 255.0 - 0.5) * 2.0 * SPREAD_SPEED;
        let vz = (((h >> 16) & 0xff) as f32 / 255.0 - 0.5) * 2.0 * SPREAD_SPEED;
        // 生成点被其他实心方块占据时，逐格上抬寻找空位
        let mut cy = cell[1];
        for _ in 0..8 {
            if !Self::overlaps_solid(world, x, y, z) {
                break;
            }
            cy += 1;
            y = cy as f32;
        }
        Self {
            block,
            count,
            pos: [x, y, z],
            vel: [vx, 0.0, vz],
            age: 0.0,
            settled: false,
        }
    }

    /// 掉落物 AABB 是否与实心体素相交（只查已加载世界，未加载区块视为空气）。
    fn overlaps_solid(world: &VoxelWorld, x: f32, y: f32, z: f32) -> bool {
        let x0 = (x - DROP_HALF).floor() as i32;
        let x1 = (x + DROP_HALF).ceil() as i32 - 1;
        let y0 = y.floor() as i32;
        let y1 = (y + DROP_HEIGHT).ceil() as i32 - 1;
        let z0 = (z - DROP_HALF).floor() as i32;
        let z1 = (z + DROP_HALF).ceil() as i32 - 1;
        for by in y0..=y1 {
            for bz in z0..=z1 {
                for bx in x0..=x1 {
                    if world.get_block(bx, by, bz).is_solid() {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 推进一帧物理：重力、落地、水平阻尼、停稳。
    pub fn step(&mut self, world: &VoxelWorld, dt: f32) {
        self.age += dt;
        if self.settled {
            return;
        }
        self.vel[1] = (self.vel[1] - DROP_GRAVITY * dt).max(DROP_TERMINAL_VY);
        let damp = (-HORIZ_DAMPING * dt).exp();
        self.vel[0] *= damp;
        self.vel[2] *= damp;

        // 分轴移动：撞到实心方块则停在该轴，避免穿透或卡在方块内部
        let nx = self.pos[0] + self.vel[0] * dt;
        if !Self::overlaps_solid(world, nx, self.pos[1], self.pos[2]) {
            self.pos[0] = nx;
        } else {
            self.vel[0] = 0.0;
        }
        let nz = self.pos[2] + self.vel[2] * dt;
        if !Self::overlaps_solid(world, self.pos[0], self.pos[1], nz) {
            self.pos[2] = nz;
        } else {
            self.vel[2] = 0.0;
        }
        let prev_y = self.pos[1];
        let ny = prev_y + self.vel[1] * dt;
        if !Self::overlaps_solid(world, self.pos[0], ny, self.pos[2]) {
            self.pos[1] = ny;
        } else if self.vel[1] < 0.0 {
            // 落到实心方块顶面：在 prev_y 与预测落点 ny 之间，从高到低枚举整数
            // 地板顶面 y+1，取第一个「上方无实心、下方紧贴实心」的候选。
            // 支持单帧穿过多格（高速下落），且精确吸附到整数顶面，不会卡进方块。
            let hi = prev_y.ceil() as i32 + 1;
            let lo = ny.floor() as i32 - 2;
            let mut surface = None;
            for y in (lo..=hi).rev() {
                let top = (y + 1) as f32;
                if top > prev_y + 0.001 {
                    continue;
                }
                if !Self::overlaps_solid(world, self.pos[0], top, self.pos[2])
                    && Self::overlaps_solid(world, self.pos[0], top - 0.02, self.pos[2])
                {
                    surface = Some(top);
                    break;
                }
            }
            self.pos[1] = surface.unwrap_or(prev_y);
            self.vel[1] = 0.0;
        } else {
            self.pos[1] = prev_y;
            self.vel[1] = 0.0;
        }
        if self.vel[0].abs() < REST_SPEED
            && self.vel[1].abs() < REST_SPEED
            && self.vel[2].abs() < REST_SPEED
            && Self::overlaps_solid(world, self.pos[0], self.pos[1] - 0.02, self.pos[2])
        {
            self.vel = [0.0, 0.0, 0.0];
            self.settled = true;
        }
    }

    /// 玩家足底中心与掉落物中心的 3D 距离。
    pub fn distance_to_player(&self, player_pos: [f32; 3]) -> f32 {
        let dx = self.pos[0] - player_pos[0];
        let dy = self.pos[1] + DROP_HEIGHT * 0.5 - player_pos[1];
        let dz = self.pos[2] - player_pos[2];
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    pub fn to_save(&self) -> DropSave {
        DropSave {
            block: self.block as u16,
            count: self.count,
            pos: self.pos,
            vel: self.vel,
            age: self.age,
        }
    }

    pub fn from_save(s: DropSave) -> Self {
        Self {
            block: BlockId::from_raw(s.block),
            count: s.count,
            pos: s.pos,
            vel: s.vel,
            age: s.age,
            settled: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn floor_world() -> VoxelWorld {
        let mut w = VoxelWorld::new();
        for x in -8..=8 {
            for z in -8..=8 {
                w.set_block(x, 5, z, BlockId::Stone);
            }
        }
        w
    }

    #[test]
    fn drop_falls_and_rests_on_solid_floor() {
        let world = floor_world();
        let mut d = DropItem::spawn(&world, BlockId::Stone, [2, 8, 2], 1);
        d.vel = [0.0, 0.0, 0.0];
        for _ in 0..120 {
            d.step(&world, 1.0 / 60.0);
        }
        assert!((d.pos[1] - 6.0).abs() < 0.01, "should rest on floor y=6, got {}", d.pos[1]);
        assert!(d.settled, "drop should settle");
        assert!(!DropItem::overlaps_solid(&world, d.pos[0], d.pos[1], d.pos[2]));
    }

    #[test]
    fn drop_does_not_tunnel_into_floor() {
        let world = floor_world();
        let mut d = DropItem::spawn(&world, BlockId::Dirt, [1, 7, 1], 1);
        for _ in 0..300 {
            d.step(&world, 1.0 / 60.0);
            assert!(!DropItem::overlaps_solid(&world, d.pos[0], d.pos[1], d.pos[2]));
        }
        assert!(d.pos[1] >= 6.0, "must never sink into solid floor");
    }

    #[test]
    fn spawn_escapes_solid_enclosure_upward() {
        let mut world = floor_world();
        // 把 (3,6,3) 四周填满实心方块，模拟在相邻方块内生成
        for x in 2..=4 {
            for z in 2..=4 {
                if x != 3 || z != 3 {
                    world.set_block(x, 6, z, BlockId::Stone);
                }
            }
        }
        world.set_block(3, 6, 3, BlockId::Stone);
        let d = DropItem::spawn(&world, BlockId::Stone, [3, 6, 3], 1);
        assert!(!DropItem::overlaps_solid(&world, d.pos[0], d.pos[1], d.pos[2]));
        assert_eq!(d.pos[1], 7.0, "should be lifted above occupied cell");
    }

    #[test]
    fn drop_distance_uses_player_foot_center() {
        let mut world = floor_world();
        let mut d = DropItem::spawn(&world, BlockId::Stone, [2, 5, 0], 1);
        d.vel = [0.0, 0.0, 0.0];
        for _ in 0..120 {
            d.step(&world, 1.0 / 60.0);
        }
        // 掉落物在 (2.5, 6.0, 0.5)，玩家在 (0.5, 6.0, 0.5)，distance ≈ 2.03 > 2.0
        assert!(d.distance_to_player([0.5, 6.0, 0.5]) > PICKUP_RADIUS);
        assert!(d.distance_to_player([1.5, 6.0, 0.5]) <= PICKUP_RADIUS);
    }
}
