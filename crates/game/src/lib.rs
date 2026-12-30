//! 组装层：把世界、切片、生成、玩家物理、渲染数据、输入接在一起（M2 阶段）。

pub const PLAYER_HALF_W: f32 = 0.3;
pub const PLAYER_HEIGHT: f32 = 1.7;
pub const MOVE_SPEED: f32 = 4.5; // 格/秒
pub const GRAVITY: f32 = 14.0;   // 格/秒²
pub const JUMP_SPEED: f32 = 8.0; // 格/秒
pub const TERMINAL_VY: f32 = -24.0;
pub const STEP_HEIGHT: f32 = 1.25; // 自动跨 1 格台阶的最大抬升高度
/// 玩家可操作方块的半径（格）：操作中心到目标方块 AABB 最近点的 3D 距离 <= REACH_RADIUS。
pub const REACH_RADIUS: f32 = 3.0;
/// 操作中心相对足底的高度（格）。
pub const REACH_CENTER_HEIGHT: f32 = 1.5;
/// 默认 2D 切片视口半宽/半高（格），与 main.rs 的 VIEW_W/VIEW_H/TILE_PX 一致。
pub const VIEW_HALF_W: i32 = 30;
pub const VIEW_HALF_H: i32 = 18;

use core_gen::save::{spawn_position, PlayerSave, Streamer};
use core_gen::GenConfig;
use core_slice::{Facing, SliceCamera, SliceMode};
use core_world::{BlockId, VoxelWorld};
use platform::{Action, InputState};
use std::path::Path;

/// 玩家背包：快捷栏 9 格 + 当前选中，M1/M2 承载挖/放物品。
#[derive(Clone, Copy, Debug)]
pub struct ItemSlot {
    pub block: BlockId,
    pub count: u16,
}

impl Default for ItemSlot {
    fn default() -> Self {
        Self { block: BlockId::Air, count: 0 }
    }
}

/// 玩家方块操作被拒绝的原因；`OutOfReach` 表示超出半径 3 格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionRejectReason {
    OutOfReach,
    InvalidBlock,
    Occupied,
    PlayerOverlap,
    NoItem,
}

pub struct Game {
    pub world: VoxelWorld,
    pub camera: SliceCamera,
    pub clock: platform::FrameClock,
    pub gen: GenConfig,
    pub input: InputState,
    /// 足底中心世界坐标，浮点供 60Hz 物理使用
    pub pos: [f32; 3],
    pub vel_y: f32,
    pub on_ground: bool,
    pub climbing: bool,
    pub hotbar: [ItemSlot; 9],
    pub selected: usize,
    /// 水平模式楼层偏移（相对玩家足底），垂面模式切片深度偏移
    pub slice_offset: i32,
    /// 最近一次挖掘/放置的目标，供 UI 与测试观测
    pub last_target: Option<[i32; 3]>,
    /// 最近一次玩家挖掘/放置是否被拒绝（超范围或其他非法条件）
    pub last_action_rejected: bool,
    /// 最近一次拒绝的具体原因，供 UI 提示与测试断言
    pub last_reject_reason: Option<ActionRejectReason>,
    /// 鼠标当前指向的屏幕格，供 F/G 键挖放复用（None 时取屏幕中心）
    pub mouse_cell: Option<(i32, i32)>,
    /// 区块流式管理器（M2）
    pub streamer: Streamer,
    /// 玩家上次所在区块，用于检测跨区块触发流式加载
    last_stream_chunk: (i32, i32),
    /// 玩家累计存活秒数（HUD 展示）
    pub elapsed: f32,
}

impl Game {
    pub fn new(seed: u32) -> Self {
        let gen = GenConfig { seed, ..GenConfig::default() };
        let mut world = VoxelWorld::new();
        let mut streamer = Streamer::new(2);
        let pos = spawn_position(gen);
        let cell = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
        // 初始加载玩家周边 5x5 区块（水平视距 25 格 + 垂面视距 40 格）
        streamer.load_around(&mut world, gen, cell);
        let mut hotbar = [ItemSlot::default(); 9];
        hotbar[0] = ItemSlot { block: BlockId::Dirt, count: 64 };
        hotbar[1] = ItemSlot { block: BlockId::Plank, count: 64 };
        hotbar[2] = ItemSlot { block: BlockId::Wood, count: 64 };
        hotbar[3] = ItemSlot { block: BlockId::Cobble, count: 64 };
        hotbar[4] = ItemSlot { block: BlockId::Ladder, count: 64 };
        Self {
            world,
            camera: SliceCamera::new(SliceMode::Horizontal, cell),
            clock: platform::FrameClock::new(),
            gen,
            input: InputState::default(),
            pos,
            vel_y: 0.0,
            on_ground: false,
            climbing: false,
            hotbar,
            selected: 0,
            slice_offset: 0,
            last_target: None,
            last_action_rejected: false,
            last_reject_reason: None,
            mouse_cell: None,
            streamer,
            last_stream_chunk: (cell[0].div_euclid(16), cell[2].div_euclid(16)),
            elapsed: 0.0,
        }
    }

    /// 玩家操作中心：足底中心 + 1.5 格身高。
    #[inline]
    pub fn reach_origin(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1] + REACH_CENTER_HEIGHT, self.pos[2]]
    }

    /// 操作中心到目标方块单位 AABB `[pos, pos + 1]` 最近点的 3D 欧氏距离（格）。
    /// 采用 AABB 最近点而非方块中心，避免贴着方块表面却被中心距离误判为超距。
    pub fn reach_distance(&self, target: [i32; 3]) -> f32 {
        let origin = self.reach_origin();
        let mut sq = 0.0f32;
        for axis in 0..3 {
            let lo = target[axis] as f32;
            let hi = lo + 1.0;
            let d = if origin[axis] < lo {
                lo - origin[axis]
            } else if origin[axis] > hi {
                origin[axis] - hi
            } else {
                0.0
            };
            sq += d * d;
        }
        sq.sqrt()
    }

    /// 目标方块是否在可操作半径内；边界 `distance == REACH_RADIUS` 视为可达。
    #[inline]
    pub fn in_reach(&self, target: [i32; 3]) -> bool {
        self.reach_distance(target) <= REACH_RADIUS
    }

    fn begin_action(&mut self) {
        self.last_action_rejected = false;
        self.last_reject_reason = None;
    }

    fn reject_action(&mut self, reason: ActionRejectReason) {
        self.last_action_rejected = true;
        self.last_reject_reason = Some(reason);
    }

    /// 当前玩家存档快照（M2 存档）。
    pub fn player_save(&self) -> PlayerSave {
        PlayerSave {
            pos: self.pos,
            selected: self.selected as u8,
            slice_mode: if self.camera.mode == SliceMode::Vertical { 1 } else { 0 },
        }
    }

    /// 存档到文件（只写改动过的区块 + 种子 + 玩家状态）。
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        core_gen::save::save_to_file(path, &self.world, self.gen, self.player_save())
    }

    /// 从存档文件读档；文件不存在或损坏时返回 None。
    pub fn load_from(path: &Path) -> Option<Game> {
        let (world, gen, player) = core_gen::save::load_from_file(path).ok().flatten()?;
        let mut g = Game::new(gen.seed);
        g.gen = gen;
        g.world = world;
        g.pos = player.pos;
        g.selected = player.selected as usize % 9;
        g.camera = SliceCamera::new(
            if player.slice_mode == 1 { SliceMode::Vertical } else { SliceMode::Horizontal },
            [g.pos[0].floor() as i32, g.pos[1].floor() as i32, g.pos[2].floor() as i32],
        );
        g.camera.set_mode(if player.slice_mode == 1 { SliceMode::Vertical } else { SliceMode::Horizontal });
        let cell = g.player_cell();
        g.last_stream_chunk = (cell[0].div_euclid(16), cell[2].div_euclid(16));
        g.streamer.load_around(&mut g.world, g.gen, cell);
        Some(g)
    }

    /// 流式加载：玩家所在区块变化时加载周围区块并卸载远处区块。
    fn stream_if_needed(&mut self) {
        let cell = self.player_cell();
        let key = (cell[0].div_euclid(16), cell[2].div_euclid(16));
        if key != self.last_stream_chunk {
            self.last_stream_chunk = key;
            self.streamer.load_around(&mut self.world, self.gen, cell);
            self.streamer.unload_far(&mut self.world, cell);
        }
    }

    pub fn apply_input(&mut self, down: &[Action]) {
        self.input = platform::merge_input(self.input, down);
    }

    pub fn player_cell(&self) -> [i32; 3] {
        [
            self.pos[0].floor() as i32,
            self.pos[1].floor() as i32,
            self.pos[2].floor() as i32,
        ]
    }

    /// AABB 是否与任何实心体素相交。
    fn collides(&self, x: f32, y: f32, z: f32) -> bool {
        let x0 = (x - PLAYER_HALF_W).floor() as i32;
        let x1 = (x + PLAYER_HALF_W).ceil() as i32 - 1;
        let y0 = y.floor() as i32;
        let y1 = (y + PLAYER_HEIGHT - 0.25).floor() as i32;
        let z0 = (z - PLAYER_HALF_W).floor() as i32;
        let z1 = (z + PLAYER_HALF_W).ceil() as i32 - 1;
        for by in y0..=y1 {
            for bz in z0..=z1 {
                for bx in x0..=x1 {
                    if self.world.get_block(bx, by, bz).is_solid() {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn overlaps_ladder(&self) -> bool {
        let [_, py, _] = self.player_cell();
        let y0 = py;
        let y1 = (self.pos[1] + PLAYER_HEIGHT - 0.001).floor() as i32;
        let x0 = (self.pos[0] - PLAYER_HALF_W).floor() as i32;
        let x1 = (self.pos[0] + PLAYER_HALF_W).ceil() as i32 - 1;
        let z0 = (self.pos[2] - PLAYER_HALF_W).floor() as i32;
        let z1 = (self.pos[2] + PLAYER_HALF_W).ceil() as i32 - 1;
        for y in y0..=y1 {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if self.world.get_block(x, y, z).is_climbable() {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 按轴分离移动；撞墙时尝试自动跨 1 格台阶（星露谷手感），用有限抬升避免悬空。
    fn move_horiz(&mut self, dx: f32, dz: f32, step_up: bool) {
        if dx != 0.0 {
            let nx = self.pos[0] + dx;
            if !self.collides(nx, self.pos[1], self.pos[2]) {
                self.pos[0] = nx;
            } else if step_up && self.on_ground {
                let mut rise = 0.0;
                while rise <= STEP_HEIGHT && self.collides(nx, self.pos[1] + rise, self.pos[2]) {
                    rise += 0.025;
                }
                if rise > 0.0 && rise <= STEP_HEIGHT {
                    self.pos[1] = (self.pos[1] + rise).round();
                    self.pos[0] = nx;
                }
            }
        }
        if dz != 0.0 {
            let nz = self.pos[2] + dz;
            if !self.collides(self.pos[0], self.pos[1], nz) {
                self.pos[2] = nz;
            } else if step_up && self.on_ground {
                let mut rise = 0.0;
                while rise <= STEP_HEIGHT && self.collides(self.pos[0], self.pos[1] + rise, nz) {
                    rise += 0.025;
                }
                if rise > 0.0 && rise <= STEP_HEIGHT {
                    self.pos[1] = (self.pos[1] + rise).round();
                    self.pos[2] = nz;
                }
            }
        }
    }

    pub fn tick(&mut self) {
        self.tick_dt(platform::SIM_DT_NS as f32 / 1_000_000_000.0);
    }

    pub fn tick_dt(&mut self, dt: f32) {
        self.elapsed += dt;

        // 模式切换 / 朝向 / 切面调节只处理一次上升沿
        if self.input.just_pressed(Action::ToggleSliceMode) {
            self.slice_offset = 0;
            let m = match self.camera.mode {
                SliceMode::Horizontal => SliceMode::Vertical,
                SliceMode::Vertical => SliceMode::Horizontal,
            };
            self.camera.set_mode(m);
        }
        if self.input.just_pressed(Action::RotateFacing) {
            self.camera.facing = match self.camera.facing {
                Facing::South => Facing::West,
                Facing::West => Facing::North,
                Facing::North => Facing::East,
                Facing::East => Facing::South,
            };
        }
        if self.input.just_pressed(Action::SliceUp) {
            self.slice_offset = (self.slice_offset + 1).min(12);
        }
        if self.input.just_pressed(Action::SliceDown) {
            self.slice_offset = (self.slice_offset - 1).max(-12);
        }
        if self.input.just_pressed(Action::SelectPrev) {
            self.selected = (self.selected + 8) % 9;
        }
        if self.input.just_pressed(Action::SelectNext) {
            self.selected = (self.selected + 1) % 9;
        }

        let horizontal = self.camera.mode == SliceMode::Horizontal;
        let ix = (self.input.is_down(Action::MoveRight) as i32)
            - (self.input.is_down(Action::MoveLeft) as i32);
        let iz = (self.input.is_down(Action::MoveDown) as i32)
            - (self.input.is_down(Action::MoveUp) as i32);
        let speed = MOVE_SPEED * dt;
        let (dx, dz) = if horizontal {
            // 星露谷式：WASD 在 XZ 平面直接移动
            (ix as f32 * speed, iz as f32 * speed)
        } else {
            // 泰拉瑞亚式：A/D 沿当前水平轴移动，W/S 爬梯
            match self.camera.facing {
                Facing::South => (ix as f32 * speed, 0.0),
                Facing::North => (-ix as f32 * speed, 0.0),
                Facing::East => (0.0, ix as f32 * speed),
                Facing::West => (0.0, -ix as f32 * speed),
            }
        };

        // 起跳判定先于水平位移
        if self.on_ground && self.input.just_pressed(Action::Jump) {
            self.vel_y = JUMP_SPEED;
            self.on_ground = false;
        }
        self.move_horiz(dx, dz, horizontal);

        self.climbing = !horizontal && self.overlaps_ladder()
            && (self.input.is_down(Action::MoveUp) || self.input.is_down(Action::MoveDown)
                || self.input.is_down(Action::Jump));
        if self.climbing {
            let up = (self.input.is_down(Action::MoveUp) || self.input.is_down(Action::Jump)) as i32;
            let down = self.input.is_down(Action::MoveDown) as i32;
            let vy = (up - down) as f32 * 4.0;
            let ny = self.pos[1] + vy * dt;
            if !self.collides(self.pos[0], ny, self.pos[2]) {
                self.pos[1] = ny;
            }
            self.vel_y = 0.0;
            self.on_ground = false;
        } else {
            self.vel_y = (self.vel_y - GRAVITY * dt).max(TERMINAL_VY);
            let ny = self.pos[1] + self.vel_y * dt;
            if self.collides(self.pos[0], ny, self.pos[2]) {
                if self.vel_y < 0.0 {
                    let x0 = (self.pos[0] - PLAYER_HALF_W).floor() as i32;
                    let x1 = (self.pos[0] + PLAYER_HALF_W).ceil() as i32 - 1;
                    let z0 = (self.pos[2] - PLAYER_HALF_W).floor() as i32;
                    let z1 = (self.pos[2] + PLAYER_HALF_W).ceil() as i32 - 1;
                    let floor_y = self.pos[1].floor() as i32;
                    let mut found = None;
                    for y in (0..=floor_y).rev() {
                        let mut hit = false;
                        for z in z0..=z1 {
                            for x in x0..=x1 {
                                if self.world.get_block(x, y, z).is_solid() {
                                    hit = true;
                                    break;
                                }
                            }
                            if hit { break; }
                        }
                        if hit {
                            found = Some(y);
                            break;
                        }
                    }
                    if let Some(y) = found {
                        self.pos[1] = (y + 1) as f32;
                    }
                }
                self.vel_y = 0.0;
                self.on_ground = true;
            } else {
                self.pos[1] = ny;
                self.on_ground = false;
            }
        }

        // 流式加载：跨区块时加载新地形/卸载远处
        self.stream_if_needed();
        // 当前切片跟随玩家 + 偏移（水平看楼层，垂面看深度）
        let cell = self.player_cell();
        self.camera.player = cell;
        self.camera.sync_to_player();
        self.apply_slice_offset();
        // F/G 键挖放与鼠标点击走同一条 reach 检查路径
        if self.input.is_down(Action::Mine) {
            let (sx, sy) = self.mouse_cell.unwrap_or((VIEW_HALF_W, VIEW_HALF_H));
            self.mine_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        }
        if self.input.is_down(Action::Place) {
            let (sx, sy) = self.mouse_cell.unwrap_or((VIEW_HALF_W, VIEW_HALF_H));
            self.place_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        }
        // just_pressed 在本 tick 已被消费，清掉上升沿
        self.input.pressed = 0;
    }

    /// 在相机同步到玩家后，按当前 slice_offset 调整剖切面（水平调楼层，垂面调深度）。
    fn apply_slice_offset(&mut self) {
        match self.camera.mode {
            SliceMode::Horizontal => self.camera.cutaway_y += self.slice_offset,
            SliceMode::Vertical => match self.camera.facing {
                Facing::South | Facing::North => self.camera.cutaway_z -= self.slice_offset,
                Facing::East | Facing::West => self.camera.cutaway_x -= self.slice_offset,
            },
        }
    }

    /// 根据屏幕格坐标反推要挖/放的 3D 方块（唯一投影层，两模式共用）。
    /// 水平面：取该列从剖切面往下第一个非空气块；垂面：直接取切片层。
    pub fn target_from_screen_cell(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 3] {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        let pt = self.camera.plane_to_world(u, v);
        match self.camera.mode {
            SliceMode::Horizontal => {
                for y in (0..=self.camera.cutaway_y).rev() {
                    let id = self.world.get_block(pt[0], y, pt[2]);
                    if id.is_opaque() || id == BlockId::Water {
                        return [pt[0], y, pt[2]];
                    }
                }
                [pt[0], 0, pt[2]]
            }
            SliceMode::Vertical => pt,
        }
    }

    /// 挖掘指定 3D 方块，掉落进快捷栏（同物品堆叠）。返回被挖掉的方块。
    /// 超出半径 3 格时直接拒绝：世界与背包均不变，并置 `last_action_rejected`。
    pub fn mine_at(&mut self, pos: [i32; 3]) -> BlockId {
        self.begin_action();
        if !self.in_reach(pos) {
            self.reject_action(ActionRejectReason::OutOfReach);
            return BlockId::Air;
        }
        let id = self.world.get_block(pos[0], pos[1], pos[2]);
        if id == BlockId::Air || id == BlockId::Bedrock {
            self.last_target = Some(pos);
            return id;
        }
        self.world.set_block(pos[0], pos[1], pos[2], BlockId::Air);
        if id != BlockId::Water {
            let idx = self.hotbar.iter().position(|s| s.block == id && s.count < 999)
                .or_else(|| self.hotbar.iter().position(|s| s.count == 0));
            if let Some(i) = idx {
                let s = &mut self.hotbar[i];
                if s.count == 0 {
                    s.block = id;
                }
                s.count += 1;
            }
        }
        self.last_target = Some(pos);
        id
    }

    /// 放置当前选中快捷栏方块（不能与玩家 AABB 重叠）。
    /// 超出半径 3 格时直接拒绝：世界与背包均不变，并置 `last_action_rejected`。
    pub fn place_at(&mut self, pos: [i32; 3], block: BlockId) -> bool {
        self.begin_action();
        if !self.in_reach(pos) {
            self.reject_action(ActionRejectReason::OutOfReach);
            return false;
        }
        if block == BlockId::Air || block == BlockId::Bedrock {
            self.reject_action(ActionRejectReason::InvalidBlock);
            return false;
        }
        let existing = self.world.get_block(pos[0], pos[1], pos[2]);
        if existing != BlockId::Air && existing != BlockId::Water {
            self.reject_action(ActionRejectReason::Occupied);
            return false;
        }
        // AABB 碰撞检测：不允许把自己埋进实心方块
        let half = PLAYER_HALF_W;
        let overlap = ((pos[0] + 1) as f32 > self.pos[0] - half)
            && ((pos[0] as f32) < self.pos[0] + half)
            && ((pos[2] + 1) as f32 > self.pos[2] - half)
            && ((pos[2] as f32) < self.pos[2] + half)
            && ((pos[1] + 1) as f32 > self.pos[1])
            && ((pos[1] as f32) < self.pos[1] + PLAYER_HEIGHT);
        if block.is_solid() && overlap {
            self.reject_action(ActionRejectReason::PlayerOverlap);
            return false;
        }
        let slot = self.hotbar.get_mut(self.selected).filter(|s| s.block == block && s.count > 0);
        let Some(s) = slot else {
            self.reject_action(ActionRejectReason::NoItem);
            return false;
        };
        s.count -= 1;
        if s.count == 0 {
            s.block = BlockId::Air;
        }
        self.world.set_block(pos[0], pos[1], pos[2], block);
        self.last_target = Some(pos);
        true
    }

    /// 挖掘屏幕格子。
    pub fn mine_screen_cell(&mut self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> BlockId {
        let pos = self.target_from_screen_cell(sx, sy, half_w, half_h);
        self.mine_at(pos)
    }

    /// 在屏幕格子的相邻面放置方块。
    pub fn place_screen_cell(&mut self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> bool {
        let target = self.target_from_screen_cell(sx, sy, half_w, half_h);
        let above = [target[0], target[1] + 1, target[2]];
        let place = if self.world.get_block(above[0], above[1], above[2]).is_solid() {
            target
        } else {
            above
        };
        let block = self.hotbar[self.selected].block;
        self.place_at(place, block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_world::ChunkPos;

    fn ground_game() -> Game {
        let mut g = Game::new(7);
        for x in -8..=8 {
            for z in -8..=8 {
                g.world.set_block(x, 5, z, BlockId::Stone);
                for y in 6..=20 {
                    g.world.set_block(x, y, z, BlockId::Air);
                }
            }
        }
        g.pos = [0.5, 6.0, 0.5];
        g.camera = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        g
    }

    #[test]
    fn spawn_is_on_solid_ground() {
        // 生成地形可能有洞穴/树木，跑两帧让物理落到地表，再验证脚下为实心
        let mut g = Game::new(1);
        for _ in 0..180 {
            g.apply_input(&[]);
            g.tick();
        }
        assert!(g.on_ground, "player should settle on ground");
        let [x, y, z] = g.player_cell();
        assert!(g.world.get_block(x, y - 1, z).is_solid());
        assert!(!g.world.get_block(x, y, z).is_solid());
    }

    #[test]
    fn horizontal_wasd_moves_in_xz() {
        let mut g = ground_game();
        for _ in 0..10 {
            g.apply_input(&[Action::MoveRight]);
            g.tick();
        }
        assert!(g.pos[0] > 0.5 + 0.5, "expected rightward movement, got {}", g.pos[0]);
        let y0 = g.pos[1];
        for _ in 0..10 {
            g.apply_input(&[Action::MoveDown]);
            g.tick();
        }
        assert!(g.pos[2] > 0.5, "expected forward movement in +Z");
        assert!((g.pos[1] - y0).abs() < 0.01, "should stay on ground");
    }

    #[test]
    fn vertical_gravity_and_jump() {
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Vertical);
        // 起跳前先让物理稳定落到地面（清掉上一帧的 just_pressed 与速度）
        for _ in 0..2 {
            g.apply_input(&[]);
            g.tick();
        }
        assert!(g.on_ground, "should be grounded before jump");
        g.apply_input(&[Action::Jump]);
        g.tick();
        assert!(g.vel_y > 0.0);
        let mut peak = g.pos[1];
        for _ in 0..60 {
            g.apply_input(&[]);
            g.tick();
            peak = peak.max(g.pos[1]);
        }
        assert!(peak > 6.5, "should rise above ground, peak={peak}");
        for _ in 0..60 {
            g.apply_input(&[]);
            g.tick();
        }
        assert!((g.pos[1] - 6.0).abs() < 0.05, "should land back on ground, got {}", g.pos[1]);
    }

    #[test]
    fn ladder_climbing_in_vertical_mode() {
        let mut g = ground_game();
        for y in 6..12 {
            g.world.set_block(1, y, 0, BlockId::Ladder);
        }
        g.pos = [1.5, 6.0, 0.5];
        g.camera.set_mode(SliceMode::Vertical);
        for _ in 0..40 {
            g.apply_input(&[Action::MoveUp]);
            g.tick();
        }
        assert!(g.pos[1] > 8.0, "should climb ladder, y={}", g.pos[1]);
    }

    #[test]
    fn automatic_step_up_in_horizontal_mode() {
        let mut g = ground_game();
        g.world.set_block(1, 6, 0, BlockId::Stone);
        for _ in 0..20 {
            g.apply_input(&[Action::MoveRight]);
            g.tick();
        }
        assert!(g.pos[0] > 1.0, "should step over 1-block ledge, x={}", g.pos[0]);
        assert!(g.pos[1] >= 6.99, "should be on top of step, y={}", g.pos[1]);
    }

    #[test]
    fn mine_and_place_roundtrip() {
        let mut g = ground_game();
        let mined = g.mine_at([2, 5, 2]);
        assert_eq!(mined, BlockId::Stone);
        assert_eq!(g.world.get_block(2, 5, 2), BlockId::Air);
        assert_eq!(g.hotbar.iter().filter(|s| s.block == BlockId::Stone).count(), 1);
        let old = g.selected;
        g.selected = g.hotbar.iter().position(|s| s.block == BlockId::Stone).unwrap();
        assert!(g.place_at([2, 5, 2], BlockId::Stone));
        assert_eq!(g.world.get_block(2, 5, 2), BlockId::Stone);
        g.selected = old;
    }

    #[test]
    fn toggle_mode_keeps_camera_on_player() {
        let mut g = ground_game();
        let y0 = g.camera.cutaway_y;
        g.apply_input(&[Action::ToggleSliceMode]);
        g.tick();
        assert_eq!(g.camera.mode, SliceMode::Vertical);
        assert_eq!(g.camera.cutaway_z, 0);
        // 松开一个 tick，让下一个 Tab 形成新的上升沿
        g.apply_input(&[]);
        g.tick();
        g.apply_input(&[Action::ToggleSliceMode]);
        g.tick();
        assert_eq!(g.camera.mode, SliceMode::Horizontal);
        assert_eq!(g.camera.cutaway_y, y0);
    }

    #[test]
    fn slice_offset_changes_layer() {
        let mut g = ground_game();
        g.apply_input(&[]);
        g.tick();
        let y0 = g.camera.cutaway_y;
        g.apply_input(&[Action::SliceUp]);
        g.tick();
        assert_eq!(g.camera.cutaway_y, y0 + 1);
        g.apply_input(&[]);
        g.tick();
        let y1 = g.camera.cutaway_y;
        g.apply_input(&[Action::SliceDown]);
        g.tick();
        assert_eq!(g.camera.cutaway_y, y1 - 1);
    }

    #[test]
    fn save_load_roundtrip_at_m2() {
        let dir = std::env::temp_dir().join("voxel_slice_m2_rollback_test.sav");
        let mut g = ground_game();
        g.world.set_block(3, 7, 4, BlockId::Plank);
        g.save_to(&dir).unwrap();
        let loaded = Game::load_from(&dir).unwrap();
        assert_eq!(loaded.world.get_block(3, 7, 4), BlockId::Plank);
        assert_eq!(loaded.gen.seed, g.gen.seed);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn m2_streamer_loads_chunks_around_player() {
        let g = Game::new(99);
        assert!(g.world.contains_chunk(ChunkPos::new(0, 0, 0)));
        assert!(g.world.contains_chunk(ChunkPos::new(-1, 0, -1)));
        assert!(g.world.contains_chunk(ChunkPos::new(1, 0, 1)));
    }

    fn hotbar_snapshot(g: &Game) -> Vec<(BlockId, u16)> {
        g.hotbar.iter().map(|s| (s.block, s.count)).collect()
    }

    #[test]
    fn reach_distance_uses_aabb_nearest_point() {
        let mut g = ground_game();
        // 足底 [0.5,6.0,0.5]，操作中心 [0.5,7.5,0.5]
        assert_eq!(g.reach_origin(), [0.5, 7.5, 0.5]);
        // 正下方地面块 [0,5,0] 的 AABB 最近点 [0.5,6.0,0.5] -> 1.5 格
        assert!((g.reach_distance([0, 5, 0]) - 1.5).abs() < 1e-5);
        // 相邻块 [1,6,0] 的 AABB 最近点 [1,7,0.5]，到操作中心 [0.5,7.5,0.5] 距离 sqrt(0.5^2+0.5^2)
        assert!((g.reach_distance([1, 6, 0]) - 0.5f32.sqrt()).abs() < 1e-5);
        // 对角 2 格：AABB 最近点距离 sqrt(1^2+1^2+0.5^2) ≈ 1.50 < 3
        assert!(g.in_reach([2, 6, 2]));
        assert!(g.reach_distance([2, 6, 2]) < REACH_RADIUS);
        // 边界内：X 端点距 2.5，Y/Z 区间重叠
        let boundary = [3, 7, 0];
        assert!((g.reach_distance(boundary) - 2.5).abs() < 1e-5);
        assert!(g.in_reach(boundary));
        // 刚好越界：X 端点距 3.5 > 3.0
        let beyond = [4, 7, 0];
        assert!((g.reach_distance(beyond) - 3.5).abs() < 1e-5);
        assert!(!g.in_reach(beyond));
        // 垂面对角越界：sqrt(3.5^2 + 0.5^2) > 3.0
        let far_vert = [4, 9, 1];
        assert!(g.reach_distance(far_vert) > REACH_RADIUS);
        assert!(!g.in_reach(far_vert));
    }

    #[test]
    fn mine_at_rejects_out_of_reach_without_mutating_world_or_inventory() {
        let mut g = ground_game();
        let target = [3, 7, 0]; // 距离 2.5，在范围内
        g.world.set_block(target[0], target[1], target[2], BlockId::Stone);
        assert!(g.in_reach(target));
        assert_eq!(g.mine_at(target), BlockId::Stone);
        assert_eq!(g.world.get_block(target[0], target[1], target[2]), BlockId::Air);
        assert!(!g.last_action_rejected);
        assert_eq!(g.last_reject_reason, None);

        let far = [4, 7, 0]; // 距离 3.5 > 3.0
        g.world.set_block(far[0], far[1], far[2], BlockId::Stone);
        let inv = hotbar_snapshot(&g);
        assert_eq!(g.mine_at(far), BlockId::Air);
        assert_eq!(g.world.get_block(far[0], far[1], far[2]), BlockId::Stone);
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
    }

    #[test]
    fn place_at_rejects_out_of_reach_without_mutating_world_or_inventory() {
        let mut g = ground_game();
        let near = [3, 7, 0]; // 距离 2.5，在范围内
        assert!(g.place_at(near, BlockId::Dirt));
        assert_eq!(g.world.get_block(near[0], near[1], near[2]), BlockId::Dirt);
        assert!(!g.last_action_rejected);

        let far = [4, 7, 0]; // 距离 3.5 > 3.0
        let inv = hotbar_snapshot(&g);
        assert!(!g.place_at(far, BlockId::Dirt));
        assert_eq!(g.world.get_block(far[0], far[1], far[2]), BlockId::Air);
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
    }

    #[test]
    fn reach_applies_in_both_slice_modes_for_screen_cells_and_keys() {
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let mut g = ground_game();
            g.camera.set_mode(mode);
            g.camera.sync_to_player();
            // 屏幕中心格（玩家头附近）：在范围内可挖
            let center_pos = g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
            g.world.set_block(center_pos[0], center_pos[1], center_pos[2], BlockId::Stone);
            assert!(g.in_reach(center_pos), "{mode:?} center should be in reach");
            assert_eq!(g.mine_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), BlockId::Stone);
            assert!(!g.last_action_rejected);

            // 偏移 6 格（屏幕半宽 30）：目标远超 3 格，挖/放均拒绝
            let far_sx = VIEW_HALF_W + 6;
            let far_pos = g.target_from_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
            assert!(!g.in_reach(far_pos), "{mode:?} far cell should be out of reach");
            g.world.set_block(far_pos[0], far_pos[1], far_pos[2], BlockId::Stone);
            let inv = hotbar_snapshot(&g);
            assert_eq!(g.mine_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), BlockId::Air);
            assert_eq!(g.world.get_block(far_pos[0], far_pos[1], far_pos[2]), BlockId::Stone);
            assert_eq!(hotbar_snapshot(&g), inv);
            assert!(g.last_action_rejected);
            assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
            assert!(!g.place_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H));
            assert_eq!(hotbar_snapshot(&g), inv);
            assert!(g.last_action_rejected);
            assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
        }
    }

    #[test]
    fn tick_mine_and_place_keys_obey_reach_radius() {
        let mut g = ground_game();
        g.mouse_cell = Some((VIEW_HALF_W + 6, VIEW_HALF_H)); // 超范围格
        let far_pos = g.target_from_screen_cell(VIEW_HALF_W + 6, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
        g.world.set_block(far_pos[0], far_pos[1], far_pos[2], BlockId::Stone);
        let inv = hotbar_snapshot(&g);
        g.apply_input(&[Action::Mine]);
        g.tick();
        assert_eq!(g.world.get_block(far_pos[0], far_pos[1], far_pos[2]), BlockId::Stone);
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
        g.apply_input(&[Action::Place]);
        g.tick();
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));

        // 切到近距离格，F 键可正常挖掘
        g.mouse_cell = Some((VIEW_HALF_W, VIEW_HALF_H));
        let near_pos = g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
        g.world.set_block(near_pos[0], near_pos[1], near_pos[2], BlockId::Stone);
        g.apply_input(&[Action::Mine]);
        g.tick();
        assert_eq!(g.world.get_block(near_pos[0], near_pos[1], near_pos[2]), BlockId::Air);
        assert!(!g.last_action_rejected);
    }

    #[test]
    fn tick_keys_obey_reach_radius_in_vertical_mode() {
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Vertical);
        g.camera.sync_to_player();
        g.mouse_cell = Some((VIEW_HALF_W + 6, VIEW_HALF_H));
        let far_pos = g.target_from_screen_cell(VIEW_HALF_W + 6, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
        g.world.set_block(far_pos[0], far_pos[1], far_pos[2], BlockId::Stone);
        let inv = hotbar_snapshot(&g);
        g.apply_input(&[Action::Mine]);
        g.tick();
        assert_eq!(g.world.get_block(far_pos[0], far_pos[1], far_pos[2]), BlockId::Stone);
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
        g.apply_input(&[Action::Place]);
        g.tick();
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
    }
}
