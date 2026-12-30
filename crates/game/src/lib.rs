//! 组装层：把世界、切片、生成、玩家物理、渲染数据、输入接在一起（M2 阶段）。

pub const PLAYER_HALF_W: f32 = 0.3;
pub const PLAYER_HEIGHT: f32 = 1.7;
pub const MOVE_SPEED: f32 = 4.5; // 格/秒
pub const GRAVITY: f32 = 14.0;   // 格/秒²
pub const JUMP_SPEED: f32 = 8.0; // 格/秒
pub const TERMINAL_VY: f32 = -24.0;
pub const STEP_HEIGHT: f32 = 1.25; // 自动跨 1 格台阶的最大抬升高度

use core_gen::inventory::HOTBAR_SLOTS;
use core_gen::save::{spawn_position, PlayerSave, Streamer};
use core_gen::GenConfig;
use core_slice::{Facing, SliceCamera, SliceMode};
use core_world::{BlockId, VoxelWorld};
use platform::{Action, InputState};
use std::path::Path;

pub mod inventory;
pub mod hud;
pub use inventory::{Inventory, ItemStack, SlotArea, BACKPACK_SLOTS as INVENTORY_BACKPACK_SLOTS, HOTBAR_SLOTS as INVENTORY_HOTBAR_SLOTS, STACK_LIMIT};

/// 兼容旧接口：`ItemSlot` 现等价于 `ItemStack`。
pub type ItemSlot = ItemStack;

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
    /// 玩家背包（快捷栏 9 格 + 背包 27 格 + 选中 + 面板状态）
    pub inventory: Inventory,
    /// 水平模式楼层偏移（相对玩家足底），垂面模式切片深度偏移
    pub slice_offset: i32,
    /// 最近一次挖掘/放置的目标，供 UI 与测试观测
    pub last_target: Option<[i32; 3]>,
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
            inventory: Inventory::starting(),
            slice_offset: 0,
            last_target: None,
            streamer,
            last_stream_chunk: (cell[0].div_euclid(16), cell[2].div_euclid(16)),
            elapsed: 0.0,
        }
    }

    /// 快捷栏只读切片（兼容原 `Game.hotbar` 访问）。
    pub fn hotbar(&self) -> &[ItemStack; HOTBAR_SLOTS] {
        &self.inventory.hotbar
    }

    /// 当前选中快捷栏索引。
    pub fn selected(&self) -> usize {
        self.inventory.selected
    }

    /// 背包面板是否打开。
    pub fn inventory_open(&self) -> bool {
        self.inventory.open
    }

    /// 切换背包面板开/关。
    pub fn toggle_inventory(&mut self) -> bool {
        self.inventory.toggle_open()
    }

    /// 当前玩家存档快照（M2 存档）。
    pub fn player_save(&self) -> PlayerSave {
        PlayerSave {
            pos: self.pos,
            selected: self.inventory.selected as u8,
            slice_mode: if self.camera.mode == SliceMode::Vertical { 1 } else { 0 },
            inventory: Some(self.inventory.to_save()),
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
        g.inventory = match player.inventory {
            Some(save) => Inventory::from_save(save, player.selected as usize),
            None => {
                // VXSL0001/VXSL0002 旧存档没有背包段：按默认初始背包填充并沿用选中格。
                let mut inv = Inventory::starting();
                inv.select(player.selected as usize);
                inv
            }
        };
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
            self.inventory.select_prev();
        }
        if self.input.just_pressed(Action::SelectNext) {
            self.inventory.select_next();
        }
        // Action::Inventory 的开关在 main.rs 按键上升沿立即执行；这里不重复切换。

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

    /// 挖掘指定 3D 方块，掉落进背包（hotbar 优先，满则进 27 格背包）。返回被挖掉的方块。
    pub fn mine_at(&mut self, pos: [i32; 3]) -> BlockId {
        let id = self.world.get_block(pos[0], pos[1], pos[2]);
        if id == BlockId::Air || id == BlockId::Bedrock {
            self.last_target = Some(pos);
            return id;
        }
        self.world.set_block(pos[0], pos[1], pos[2], BlockId::Air);
        if id != BlockId::Water {
            self.inventory.add_mined(id, 1);
        }
        self.last_target = Some(pos);
        id
    }

    /// 放置当前选中快捷栏方块（不能与玩家 AABB 重叠，消耗选中格）。
    pub fn place_at(&mut self, pos: [i32; 3], block: BlockId) -> bool {
        if block == BlockId::Air || block == BlockId::Bedrock {
            return false;
        }
        let existing = self.world.get_block(pos[0], pos[1], pos[2]);
        if existing != BlockId::Air && existing != BlockId::Water {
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
            return false;
        }
        if !self.inventory.consume_selected(block, 1) {
            return false;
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
        self.inventory.refill_selected_from_backpack();
        let block = self.inventory.selected_block();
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
        assert_eq!(g.inventory.hotbar.iter().filter(|s| s.block == BlockId::Stone).count(), 1);
        let old = g.inventory.selected;
        g.inventory.selected = g.inventory.hotbar.iter().position(|s| s.block == BlockId::Stone).unwrap();
        assert!(g.place_at([2, 5, 2], BlockId::Stone));
        assert_eq!(g.world.get_block(2, 5, 2), BlockId::Stone);
        g.inventory.selected = old;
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
        g.inventory.hotbar[0] = ItemStack::new(BlockId::OreIron, 999);
        g.inventory.backpack[5] = ItemStack::new(BlockId::OreCoal, 17);
        g.inventory.select(3);
        g.save_to(&dir).unwrap();
        let loaded = Game::load_from(&dir).unwrap();
        assert_eq!(loaded.world.get_block(3, 7, 4), BlockId::Plank);
        assert_eq!(loaded.gen.seed, g.gen.seed);
        assert_eq!(loaded.inventory.to_save(), g.inventory.to_save());
        assert_eq!(loaded.inventory.selected, 3);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn m2_streamer_loads_chunks_around_player() {
        let g = Game::new(99);
        assert!(g.world.contains_chunk(ChunkPos::new(0, 0, 0)));
        assert!(g.world.contains_chunk(ChunkPos::new(-1, 0, -1)));
        assert!(g.world.contains_chunk(ChunkPos::new(1, 0, 1)));
    }

    #[test]
    fn legacy_v2_save_loads_with_default_inventory() {
        use core_gen::save::SAVE_MAGIC_V2;

        let dir = std::env::temp_dir().join("voxel_slice_legacy_v2_test.sav");
        let g = ground_game();
        let mut legacy = Vec::new();
        legacy.extend_from_slice(SAVE_MAGIC_V2);
        legacy.extend_from_slice(&g.gen.seed.to_le_bytes());
        legacy.extend_from_slice(&g.gen.sea_level.to_le_bytes());
        legacy.extend_from_slice(&g.gen.base_height.to_le_bytes());
        legacy.extend_from_slice(&g.pos[0].to_le_bytes());
        legacy.extend_from_slice(&g.pos[1].to_le_bytes());
        legacy.extend_from_slice(&g.pos[2].to_le_bytes());
        legacy.push(2u8); // selected
        legacy.push(0u8); // slice_mode
        legacy.extend_from_slice(&0u32.to_le_bytes()); // modified chunk count
        std::fs::write(&dir, &legacy).unwrap();
        let loaded = Game::load_from(&dir).unwrap();
        assert_eq!(loaded.inventory.to_save(), Inventory::starting().to_save());
        assert_eq!(loaded.inventory.selected, 2);
        assert_eq!(loaded.inventory_open(), false);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn mining_fills_hotbar_then_backpack_and_place_consumes_selected() {
        let mut g = ground_game();
        let mut inv = Inventory::starting();
        for i in 0..HOTBAR_SLOTS {
            inv.hotbar[i] = ItemStack::new(BlockId::Stone, 999);
        }
        for i in 0..INVENTORY_BACKPACK_SLOTS - 1 {
            inv.backpack[i] = ItemStack::new(BlockId::Stone, 999);
        }
        inv.select(0);
        g.inventory = inv;
        assert_eq!(g.mine_at([2, 5, 2]), BlockId::Stone);
        assert_eq!(
            g.inventory.backpack[INVENTORY_BACKPACK_SLOTS - 1],
            ItemStack::new(BlockId::Stone, 1)
        );
        assert!(g.place_at([2, 5, 2], BlockId::Stone));
        assert_eq!(g.inventory.hotbar[0].count, 998);
        assert_eq!(g.inventory.backpack[INVENTORY_BACKPACK_SLOTS - 1].count, 1);
    }

    #[test]
    fn inventory_action_toggles_panel_without_moving_player() {
        let mut g = ground_game();
        let x0 = g.pos[0];
        assert!(!g.inventory_open());
        assert!(g.toggle_inventory());
        g.tick();
        assert!(g.inventory_open());
        assert_eq!(g.pos[0], x0);
        assert!(!g.toggle_inventory());
        g.tick();
        assert!(!g.inventory_open());
    }
}
