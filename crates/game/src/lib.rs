//! 组装层：把世界、切片、生成、玩家物理、渲染数据、输入接在一起（M2 阶段）。

pub const PLAYER_HALF_W: f32 = 0.3;
/// 第九轮 D3：玩家一格高（只占 `player[1]` 这一层）。
pub const PLAYER_HEIGHT: f32 = 1.0;
pub const MOVE_SPEED: f32 = 4.5; // 格/秒
pub const GRAVITY: f32 = 14.0;   // 格/秒²
pub const JUMP_SPEED: f32 = 6.4807; // 格/秒；v²/(2g) ≈ 1.5 格（留 0.5 格余量越过 1 格方块）
pub const TERMINAL_VY: f32 = -24.0;
pub const STEP_HEIGHT: f32 = 1.25; // 自动跨 1 格台阶的最大抬升高度
/// 玩家可操作方块的半径（格）：操作中心到目标方块 AABB 最近点的 3D 距离 <= REACH_RADIUS。
pub const REACH_RADIUS: f32 = 3.0;
/// 操作中心相对足底的高度（格）：第九轮 D3 起 = PLAYER_HEIGHT / 2 = 0.5（身体中心）。
pub const REACH_CENTER_HEIGHT: f32 = 0.5;
/// 默认 2D 投影视口半宽/半高（格），与 main.rs 的 960x576 / 默认 32px 档一致。
pub const VIEW_HALF_W: i32 = 30;
pub const VIEW_HALF_H: i32 = 18;

use core_gen::inventory::HOTBAR_SLOTS;
use core_gen::save::{spawn_position, PlayerSave, Streamer};
use core_gen::GenConfig;
pub(crate) mod cjk_font;
pub mod drop;
pub mod hud;
pub mod i18n;
pub mod inventory;
pub mod settings;
pub mod settings_ui;

use core_slice::{Facing, SliceCamera, SliceMode};
use core_world::{BlockId, VoxelWorld};
use drop::{DropItem, PICKUP_RADIUS};
use platform::{Action, InputState};
use std::path::Path;

pub use inventory::{
    Inventory, ItemStack, SlotArea, BACKPACK_SLOTS as INVENTORY_BACKPACK_SLOTS,
    HOTBAR_SLOTS as INVENTORY_HOTBAR_SLOTS, STACK_LIMIT,
};

/// 兼容旧接口：`ItemSlot` 现等价于 `ItemStack`。
pub type ItemSlot = ItemStack;

/// 玩家方块操作被拒绝的原因；`OutOfReach` 表示超出半径 3 格，`Blocked` 表示与玩家之间
/// 在投影平面上被实体方块阻挡（或该屏幕格没有任何投影命中）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionRejectReason {
    OutOfReach,
    Blocked,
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
    /// 玩家背包（快捷栏 9 格 + 背包 27 格 + 选中 + 面板状态）
    pub inventory: Inventory,
    // 已移除 `slice_offset`：两种视图都是无剖切面的有向正交投影（水平=天空向下俯视，
    // 垂直=从屏幕外侧向世界内部第一命中），`[`/`]` 不再改变采样平面，游戏也不保存楼层偏移。
    /// 最近一次挖掘/放置的目标，供 UI 与测试观测
    pub last_target: Option<[i32; 3]>,
    /// 最近一次玩家挖掘/放置是否被拒绝（超范围或其他非法条件）
    pub last_action_rejected: bool,
    /// 最近一次拒绝的具体原因，供 UI 提示与测试断言
    pub last_reject_reason: Option<ActionRejectReason>,
    /// 鼠标当前指向的屏幕格，供 F/G 键挖放复用（None 时取屏幕中心）
    pub mouse_cell: Option<(i32, i32)>,
    /// 地上的掉落物（挖掉方块后生成，玩家靠近 2 格内自动拾取）
    pub drops: Vec<DropItem>,
    /// 区块流式管理器（M2）
    pub streamer: Streamer,
    /// 玩家上次所在区块，用于检测跨区块触发流式加载
    last_stream_chunk: (i32, i32),
    /// 玩家累计存活秒数（HUD 展示）
    pub elapsed: f32,
    /// 水平俯视模式下是否启用自动跳上一格高方块（设置面板可关闭，默认开启）
    pub auto_step: bool,
    /// 仅本平面操作开关：true 时限挖/放命中块必须位于玩家操作平面（默认开启）
    pub plane_only: bool,
    /// 当前按住左键挖掘的进度：世界坐标 -> (累计秒数, 距离上次推进的秒数)。
    /// 达到方块 hardness() 后破坏并清理；松开/切换目标后保留 3 秒再超时归零。
    pub mining_progress: std::collections::HashMap<[i32; 3], (f32, f32)>,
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
            last_target: None,
            last_action_rejected: false,
            last_reject_reason: None,
            mouse_cell: None,
            drops: Vec::new(),
            streamer,
            last_stream_chunk: (cell[0].div_euclid(16), cell[2].div_euclid(16)),
            elapsed: 0.0,
            auto_step: true,
            plane_only: true,
            mining_progress: std::collections::HashMap::new(),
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

    /// 玩家操作中心：足底中心 + 0.5 格（一格高玩家的身体中心，第九轮 D3）。
    #[inline]
    pub fn reach_origin(&self) -> [f32; 3] {
        [self.pos[0], self.pos[1] + REACH_CENTER_HEIGHT, self.pos[2]]
    }

    /// 操作中心到目标方块单位 AABB `[pos, pos + 1]` 最近点的 3D 欧氏距离（格）。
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
            selected: self.inventory.selected as u8,
            slice_mode: if self.camera.mode == SliceMode::Vertical { 1 } else { 0 },
            inventory: Some(self.inventory.to_save()),
        }
    }

    /// 存档到文件（只写改动过的区块 + 种子 + 玩家状态）。
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let drops: Vec<_> = self.drops.iter().map(DropItem::to_save).collect();
        core_gen::save::save_to_file_with_drops(path, &self.world, self.gen, self.player_save(), &drops)
    }

    /// 从存档文件读档；文件不存在或损坏时返回 None。
    pub fn load_from(path: &Path) -> Option<Game> {
        let (world, gen, player, drop_saves) =
            core_gen::save::load_from_file_with_drops(path).ok().flatten()?;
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
        g.drops = drop_saves.into_iter().map(DropItem::from_save).collect();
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

    /// 挖/放之后立刻校验足底支撑，不等下一帧：玩家正下方那一格失去支撑时马上开始受重力下落。
    ///
    /// 玩家采用「单列占格」：只与足底中心所在的方块列 `(floor(px), *, floor(pz))` 交互。
    /// 以前这里按 0.6 宽 AABB 检查碰撞并自动把玩家抬到最高实心块之上——只要身体边缘还压着
    /// 相邻一格（例如脚踩在 `[0,5,0]` 与 `[0,5,1]` 交界处），挖掉脚下一格后就会被顶回原位，
    /// 必须连相邻一格一起挖才能下落。现在不再有「自动顶起」，也不再被相邻列吸住。
    fn refresh_ground_after_edit(&mut self, dt: f32) {
        if self.climbing {
            return;
        }
        let was_grounded = self.on_ground;
        if self.has_foot_support() {
            if self.vel_y <= 0.0 {
                self.vel_y = 0.0;
                self.on_ground = true;
            }
        } else {
            self.on_ground = false;
            // 失地时立即施加同 tick 重力加速；位移交给本 tick 后续 apply_gravity，
            // 避免编辑路径与 tick 路径重复下落，也避免同 tick 多次挖掘重复加速。
            if was_grounded {
                self.vel_y = (self.vel_y - GRAVITY * dt).max(TERMINAL_VY);
            }
        }
    }

    pub fn player_cell(&self) -> [i32; 3] {
        [
            self.pos[0].floor() as i32,
            self.pos[1].floor() as i32,
            self.pos[2].floor() as i32,
        ]
    }

    /// 足底中心 `(x, z)` 所在的方块列（单列占格）。
    #[inline]
    fn column_of(x: f32, z: f32) -> (i32, i32) {
        (x.floor() as i32, z.floor() as i32)
    }

    /// 玩家身体占据的体素格：足底中心所在列 `(floor(x), floor(z))`，高度从 `floor(y)`
    /// 到 `floor(y + PLAYER_HEIGHT - ε)`（第九轮 D3：`PLAYER_HEIGHT = 1.0`，站立于整格地面
    /// 时 `floor(y + 0.75) = floor(y)`，只占 `player[1]` 这一格）。
    /// 渲染侧画出的玩家碰撞盒与物理使用同一组格，保证「看到的体积 = 实际碰撞的体积」。
    #[inline]
    fn body_cells(&self) -> (i32, i32, i32, i32) {
        let (cx, cz) = Self::column_of(self.pos[0], self.pos[2]);
        let y0 = self.pos[1].floor() as i32;
        let y1 = (self.pos[1] + PLAYER_HEIGHT - 0.25).floor() as i32;
        (cx, cz, y0, y1)
    }

    /// 位置 `(x, y, z)` 处的玩家身体是否与任何实心体素相交（单列占格，不再跨相邻列）。
    fn collides(&self, x: f32, y: f32, z: f32) -> bool {
        let (cx, cz) = Self::column_of(x, z);
        let y0 = y.floor() as i32;
        let y1 = (y + PLAYER_HEIGHT - 0.25).floor() as i32;
        for by in y0..=y1 {
            if self.world.get_block(cx, by, cz).is_solid() {
                return true;
            }
        }
        false
    }

    fn overlaps_ladder(&self) -> bool {
        let (cx, cz, y0, y1) = self.body_cells();
        (y0..=y1).any(|y| self.world.get_block(cx, y, cz).is_climbable())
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

        // 模式切换 / 朝向旋转只处理一次上升沿
        if self.input.just_pressed(Action::ToggleSliceMode) {
            let m = match self.camera.mode {
                SliceMode::Horizontal => SliceMode::Vertical,
                SliceMode::Vertical => SliceMode::Horizontal,
            };
            self.camera.set_mode(m);
        }
        // R 旋转：只在「从下往上」(South，视线朝 −Z) 与「从左往右」(West，视线朝 +X) 之间切换。
        if self.input.just_pressed(Action::RotateFacing) {
            self.camera.facing = self.camera.facing.next_facing();
        }
        // SliceUp / SliceDown 已废弃：不存在剖切面或楼层偏移，投影结果只由世界本身决定。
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
                Facing::West => (0.0, -ix as f32 * speed),
            }
        };

        // 起跳判定先于水平位移
        if self.on_ground && self.input.just_pressed(Action::Jump) {
            self.vel_y = JUMP_SPEED;
            self.on_ground = false;
        }
        self.move_horiz(dx, dz, horizontal && self.auto_step);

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
            self.apply_gravity(dt);
        }

        // 流式加载：跨区块时加载新地形/卸载远处
        self.stream_if_needed();
        // 相机中心跟随玩家（水平 [px,pz]；垂直玩家头部投影居中），再刷新头顶遮挡提示
        let cell = self.player_cell();
        self.camera.player = cell;
        self.camera.sync_to_player();
        // 每帧根据头顶遮挡刷新洞穴模式，避免移动/挖掘/切换后状态滞留
        self.camera.update_cave_mode(&self.world);
        // 掉落物物理与 2 格内自动拾取
        self.update_drops(dt);
        // just_pressed 在本 tick 已被消费，清掉上升沿
        self.input.pressed = 0;
    }

    /// 推进掉落物物理，并在玩家距离 <= 2 格时拾取进背包（快捷栏优先、背包兜底；全满则留在地上）。
    pub fn update_drops(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        for d in &mut self.drops {
            d.step(&self.world, dt);
        }
        let drops = std::mem::take(&mut self.drops);
        let mut remaining = Vec::with_capacity(drops.len());
        for mut d in drops {
            if d.distance_to_player(self.pos) <= PICKUP_RADIUS {
                let left = self.inventory.add_item(d.block, d.count);
                if left == 0 {
                    // 拾取成功：不推回 remaining
                    continue;
                }
                d.count = left;
            }
            remaining.push(d);
        }
        self.drops = remaining;
    }

    /// 兼容旧接口：尝试把物品放入背包（快捷栏优先、背包兜底），返回是否全部放入。
    pub fn add_to_hotbar(&mut self, block: BlockId, count: u16) -> bool {
        if block == BlockId::Air || count == 0 {
            return false;
        }
        self.inventory.add_item(block, count) == 0
    }

    /// 足底正下方（玩家所在列、脚下紧邻的一格 `y = floor(y) - 1`）是否有实心支撑。
    /// 只看这一格：挖掉它，无论相邻列是否还有方块，玩家都立即失去支撑开始下落。
    fn has_foot_support(&self) -> bool {
        let (cx, cz) = Self::column_of(self.pos[0], self.pos[2]);
        let below = self.pos[1].floor() as i32 - 1;
        self.world.get_block(cx, below, cz).is_solid()
    }

    /// 重力一步：先扣速度再探测落点；脚下支撑消失时立即由静止转为下落。
    fn apply_gravity(&mut self, dt: f32) {
        self.vel_y = (self.vel_y - GRAVITY * dt).max(TERMINAL_VY);
        let target_y = self.pos[1] + self.vel_y * dt;
        if self.vel_y <= 0.0 {
            // 下落：按实际扫过的高度区间找足底落点，避免实体块未落在 ny.floor() 而穿地。
            // 单列占格：只落在玩家足底中心所在列的实心块顶面。
            let (cx, cz) = Self::column_of(self.pos[0], self.pos[2]);
            let top_y = self.pos[1].ceil() as i32;
            let bottom_y = target_y.floor() as i32 - 1;
            let mut found = None;
            for y in (bottom_y..=top_y).rev() {
                // 只有方块顶面位于 (target_y, pos[1]] 区间内才构成落点；y+1 必须高于落点。
                if (y + 1) as f32 > self.pos[1] + 0.001 || (y + 1) as f32 <= target_y {
                    continue;
                }
                if self.world.get_block(cx, y, cz).is_solid() {
                    found = Some(y);
                    break;
                }
            }
            if let Some(y) = found {
                self.pos[1] = (y + 1) as f32;
                self.vel_y = 0.0;
                self.on_ground = true;
                return;
            }
            if self.collides(self.pos[0], target_y, self.pos[2]) {
                // 未找到落点但目标位置被实心体占据：保持原位，不穿入方块。
                self.on_ground = false;
                return;
            }
            self.pos[1] = target_y;
            self.on_ground = false;
        } else if self.collides(self.pos[0], target_y, self.pos[2]) {
            // 上升撞顶：保持当前高度，清零上升速度。
            self.vel_y = 0.0;
            self.on_ground = false;
        } else {
            self.pos[1] = target_y;
            self.on_ground = false;
        }
    }

    /// 根据屏幕格坐标反推该格「实际显示的方块」（与渲染器 SliceCamera::sample 完全同源）。
    /// 水平面：该列从玩家脚下支撑层向下第一命中块；垂面：沿视深从玩家深度层向世界内部第一命中块。
    /// 整条射线都没有命中（纯空气/水/梯子等）时退回 `plane_to_world`：投影平面层上的格
    /// （不可操作，挖/放会被拒绝）。
    pub fn target_from_screen_cell(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 3] {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        match self.camera.sample(&self.world, u, v) {
            Some(s) => s.world_pos,
            None => self.camera.plane_to_world(u, v),
        }
    }

    /// 投影平面内从玩家所在格到目标格的直线（Bresenham）经过的平面格，
    /// **不含起点与终点**。平面格坐标与 `screen_cell_to_plane` 同一套 (u,v)。
    /// 水平视图 (u,v)=(x,z)，垂直视图 (u,v) 由朝向决定（见 `world_to_plane`）。
    fn plane_line_between(&self, from: [i32; 2], to: [i32; 2]) -> Vec<[i32; 2]> {
        let mut out = Vec::new();
        let (mut x, mut y) = (from[0], from[1]);
        let (x1, y1) = (to[0], to[1]);
        let dx = (x1 - x).abs();
        let dy = -(y1 - y).abs();
        let sx = if x < x1 { 1 } else { -1 };
        let sy = if y < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            if (x, y) == (x1, y1) {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
            if (x, y) == (x1, y1) {
                break;
            }
            out.push([x, y]);
        }
        out
    }

    /// 投影平面上 (u,v) 处的世界格是否是「实体阻挡」（`is_solid`）：水、梯子、树苗、
    /// 浆果丛视作空气，不阻挡。
    fn plane_cell_blocks(&self, u: i32, v: i32) -> bool {
        let p = self.camera.plane_to_world(u, v);
        self.world.get_block(p[0], p[1], p[2]).is_solid()
    }

    /// 玩家在投影平面上的所在格 (u,v)：
    /// * 水平：(px, pz)；
    /// * 垂直：u 取相机中心 u（= 玩家水平轴坐标），v 为玩家足底投影 -(py+1)（深度层上玩家列的足底格）。
    fn player_plane_cell(&self) -> [i32; 2] {
        match self.camera.mode {
            SliceMode::Horizontal => [self.camera.player[0], self.camera.player[2]],
            SliceMode::Vertical => [self.camera.center[0], -(self.camera.player[1] + 1)],
        }
    }

    /// 投影平面内玩家格到目标格的直线上是否有实体方块阻挡（不含两端）。
    fn line_blocked(&self, target: [i32; 3]) -> bool {
        let Some([tu, tv]) = self.camera.world_to_plane(target[0], target[1], target[2]) else {
            return true;
        };
        let start = self.player_plane_cell();
        self.plane_line_between(start, [tu, tv])
            .into_iter()
            .any(|[u, v]| self.plane_cell_blocks(u, v))
    }

    /// 目标位置是否可操作：必须在交互半径内，且与玩家之间在投影平面上没有实体方块阻挡。
    pub fn can_operate(&self, target: [i32; 3]) -> bool {
        self.in_reach(target) && !self.line_blocked(target)
    }

    /// 放置目标是否合法：空气/水、在交互半径内、六向至少邻接一个实体方块、
    /// 且不与玩家身体占据的格重叠。
    pub fn can_place_at(&self, pos: [i32; 3], block: BlockId) -> bool {
        if block == BlockId::Air || block == BlockId::Bedrock || !self.in_reach(pos) {
            return false;
        }
        let existing = self.world.get_block(pos[0], pos[1], pos[2]);
        if existing != BlockId::Air && existing != BlockId::Water {
            return false;
        }
        let (cx, cz, y0, y1) = self.body_cells();
        if block.is_solid() && pos[0] == cx && pos[2] == cz && pos[1] >= y0 && pos[1] <= y1 {
            return false;
        }
        const NEIGHBORS: [[i32; 3]; 6] = [
            [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
        ];
        NEIGHBORS.iter().any(|[dx, dy, dz]| {
            self.world
                .get_block(pos[0] + dx, pos[1] + dy, pos[2] + dz)
                .is_solid()
        })
    }

    /// 屏幕格对应的「本平面格」：水平 `[u, operation_plane_y, v]`（脚下支撑层），
    /// 垂直 `[u, -v]` 在玩家深度层上；供跨平面模式按住 Shift 建造使用。
    #[inline]
    pub fn plane_cell_at_screen(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 3] {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        self.camera.plane_cell_from_plane_coord(u, v)
    }

    /// 目标是否处于「仅本平面」规则允许的操作平面内。
    #[inline]
    pub fn in_operation_plane(&self, target: [i32; 3]) -> bool {
        self.camera.is_in_operation_plane(target)
    }

    /// 屏幕格选中状态（第九轮 D1）：返回 `(mine_ok, place_ok)`，与左键挖掘 / 右键放置完全同源。
    ///
    /// * 左（`mine_ok`）⇔ `mine_screen_cell(sx, sy, half_w, half_h, self.plane_only)` 会成功：
    ///   屏幕格有投影命中块；若 `plane_only` 则命中块必须在本平面；在交互半径内；
    ///   投影平面直线未被实体阻挡；且方块可破坏（`hardness > 0`，Air/Bedrock 不可破坏）。
    /// * 右（`place_ok`）⇔ `place_screen_cell(sx, sy, half_w, half_h, self.plane_only, shift)` 会成功：
    ///   先按与 `place_screen_cell` 相同的规则求目标格（水平恒为屏幕格本层格 `[u, y_op, v]`；
    ///   垂直且 `!plane_only && shift` → 屏幕格本平面格；否则 = 投影第一命中块 + 朝相机一步，
    ///   且需命中、本平面（`plane_only` 时）、半径内、视线未阻挡），再用与放置同源的方块
    ///   （选中快捷栏为空时取背包第一格，见 `Inventory::preview_selected_block`）做 `can_place_at`。
    ///
    /// 左半格画小锤子（绿=可破坏/红=不可破坏），右半格画小方块（绿=可放置/红=不可放置），
    /// 由渲染层 `FrameBuffer::draw_selection_glyphs` 绘制。
    pub fn screen_selection_state(
        &self,
        sx: i32,
        sy: i32,
        half_w: i32,
        half_h: i32,
        shift: bool,
    ) -> (bool, bool) {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        let hit = self.camera.sample(&self.world, u, v);
        let plane_only = self.plane_only;
        // 左：可破坏 ⇔ mine_screen_cell 会成功。
        let mine_ok = match hit {
            Some(sample) => {
                let target = sample.world_pos;
                (!plane_only || self.in_operation_plane(target))
                    && self.in_reach(target)
                    && !self.line_blocked(target)
                    && self.world.get_block(target[0], target[1], target[2]).is_breakable()
            }
            None => false,
        };
        // 右：可放置 ⇔ place_screen_cell 会成功（目标格求法、库存补位与放置逻辑逐一对应）。
        let block = self.inventory.preview_selected_block();
        let place_target = if self.camera.mode == SliceMode::Horizontal || (!plane_only && shift) {
            Some(self.camera.plane_cell_from_plane_coord(u, v))
        } else {
            match hit {
                Some(sample) if !plane_only || self.in_operation_plane(sample.world_pos) => {
                    let target = sample.world_pos;
                    if self.in_reach(target) && !self.line_blocked(target) {
                        let step = self.camera.toward_camera_step();
                        Some([target[0] + step[0], target[1] + step[1], target[2] + step[2]])
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };
        let place_ok = place_target.is_some_and(|target| self.can_place_at(target, block));
        (mine_ok, place_ok)
    }

    /// 挖掘进度时长（秒），用于渲染裂纹叠加。
    pub fn mining_cracks(&self) -> std::collections::HashMap<[i32; 3], f32> {
        self.mining_progress
            .iter()
            .filter_map(|(&pos, &(t, _))| {
                let hardness = self.world.get_block(pos[0], pos[1], pos[2]).hardness();
                (hardness > 0.0).then_some((pos, (t / hardness).clamp(0.0, 1.0)))
            })
            .collect()
    }

    /// 推进/衰减挖掘进度：`holding=true` 时按 `dt` 推进当前屏幕格目标，进度达到
    /// `BlockId::hardness()` 后调用 `mine_at` 破坏并清除该格；其余进度 3 秒无推进即超时归零。
    /// 区块被卸载时同步清除该进度。返回本次是否完成了破坏。
    pub fn tick_mining_progress(
        &mut self,
        sx: i32,
        sy: i32,
        half_w: i32,
        half_h: i32,
        dt: f32,
        holding: bool,
        plane_only: bool,
        _shift: bool,
    ) -> bool {
        const PROGRESS_TTL: f32 = 3.0;
        let dt = dt.clamp(0.0, 0.1);
        let mut active = None;
        if holding {
            let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
            if let Some(hit) = self.camera.sample(&self.world, u, v).map(|s| s.world_pos) {
                let in_plane = self.camera.is_in_operation_plane(hit);
                if (!plane_only || in_plane) && self.can_operate(hit) {
                    let id = self.world.get_block(hit[0], hit[1], hit[2]);
                    if id.is_breakable() {
                        active = Some((hit, id.hardness()));
                    }
                }
            }
        }
        let mut broke = false;
        let mut retain = std::collections::HashMap::new();
        let old = std::mem::take(&mut self.mining_progress);
        for (pos, (t, idle)) in old {
            let [x, y, z] = pos;
            let chunk = core_world::ChunkPos::from_world(x, y, z);
            if !self.world.contains_chunk(chunk) {
                continue;
            }
            let id = self.world.get_block(x, y, z);
            if !id.is_breakable() {
                continue;
            }
            let is_active = active.is_some_and(|(p, _)| p == pos);
            let (t, idle) = if is_active {
                (t, 0.0)
            } else {
                (t, idle + dt)
            };
            if idle >= PROGRESS_TTL {
                continue;
            }
            if is_active && t >= active.expect("checked").1 {
                self.mine_at(pos);
                broke = true;
                continue;
            }
            retain.insert(pos, (t, idle));
        }
        if let Some((pos, hardness)) = active {
            let entry = retain.entry(pos).or_insert((0.0, 0.0));
            entry.1 = 0.0;
            if entry.0 + dt >= hardness {
                self.mine_at(pos);
                retain.remove(&pos);
                broke = true;
            } else {
                entry.0 += dt;
            }
        }
        self.mining_progress = retain;
        broke
    }

    /// 屏幕格对应的可操作目标：投影命中块存在、在交互半径内、且平面直线未被实体方块阻挡。
    /// 不可操作（无命中 / 超距 / 被阻挡）时返回 None。
    pub fn operable(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> Option<[i32; 3]> {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        let hit = self.camera.sample(&self.world, u, v)?.world_pos;
        self.can_operate(hit).then_some(hit)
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
        self.mining_progress.remove(&pos);
        self.refresh_ground_after_edit(platform::SIM_DT_NS as f32 / 1_000_000_000.0);
        // 挖掉的方块以掉落物形式留在地上，玩家靠近 2 格内才自动拾取
        if id != BlockId::Water {
            self.drops.push(DropItem::spawn(&self.world, id, pos, 1));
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
        // 与物理同一套碰撞：不允许把实心方块放进玩家身体占据的格（单列占格）。
        let (cx, cz, y0, y1) = self.body_cells();
        let overlap = pos[0] == cx && pos[2] == cz && pos[1] >= y0 && pos[1] <= y1;
        if block.is_solid() && overlap {
            self.reject_action(ActionRejectReason::PlayerOverlap);
            return false;
        }
        // D2：任何模式下放置必须至少六向邻接一个实体方块
        const NEIGHBORS: [[i32; 3]; 6] = [
            [1, 0, 0], [-1, 0, 0], [0, 1, 0], [0, -1, 0], [0, 0, 1], [0, 0, -1],
        ];
        if !NEIGHBORS.iter().any(|[dx, dy, dz]| {
            self.world
                .get_block(pos[0] + dx, pos[1] + dy, pos[2] + dz)
                .is_solid()
        }) {
            self.reject_action(ActionRejectReason::Blocked);
            return false;
        }
        if !self.inventory.consume_selected(block, 1) {
            self.reject_action(ActionRejectReason::NoItem);
            return false;
        }
        self.world.set_block(pos[0], pos[1], pos[2], block);
        self.refresh_ground_after_edit(platform::SIM_DT_NS as f32 / 1_000_000_000.0);
        self.last_target = Some(pos);
        true
    }

    /// 挖掘屏幕格子：按 `plane_only` 过滤命中块所在操作平面，再检查 reach 与视线阻挡。
    /// 拒绝原因：无命中 / 非本平面 / 被阻挡 → `Blocked`；超距 → `OutOfReach`。
    pub fn mine_screen_cell(
        &mut self,
        sx: i32,
        sy: i32,
        half_w: i32,
        half_h: i32,
        plane_only: bool,
    ) -> BlockId {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        let Some(hit) = self.camera.sample(&self.world, u, v).map(|s| s.world_pos) else {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return BlockId::Air;
        };
        if plane_only && !self.in_operation_plane(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return BlockId::Air;
        }
        if !self.in_reach(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::OutOfReach);
            return BlockId::Air;
        }
        if self.line_blocked(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return BlockId::Air;
        }
        self.mine_at(hit)
    }

    /// 右键放置方块会落到哪一格（选中框预览同源）：
    /// * 水平俯视（第八轮修复 D2）：当前屏幕格的本层格 `[u, y_op, v]`
    ///   （脚下支撑层，其 +Y 为空气即顶面）。即使该格目前为空，只要六向邻接实体即可填；
    ///   不再用 `toward_camera_step()` 的 `[0,+1,0]` 偏移到看不见的头顶层。
    /// * 垂直侧视：投影第一命中块 `sample.world_pos` 沿视线朝相机方向的紧邻格
    ///   （如朝南看时是 +Z），它仍投影在同一屏幕格；整条射线都没有命中时返回 None。
    pub fn place_target_from_screen_cell(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> Option<[i32; 3]> {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        if self.camera.mode == SliceMode::Horizontal {
            return Some(self.camera.plane_cell_from_plane_coord(u, v));
        }
        let hit = self.camera.sample(&self.world, u, v)?.world_pos;
        let step = self.camera.toward_camera_step();
        Some([hit[0] + step[0], hit[1] + step[1], hit[2] + step[2]])
    }

    /// 选中框颜色：目标位置可操作（半径内且未被实体方块阻挡）为绿色，否则为红色
    /// （红色即不可操作，渲染层同时画红色斜线填充）。
    #[inline]
    pub fn selection_color(&self, target: [i32; 3]) -> [u8; 3] {
        if self.can_operate(target) {
            SELECTION_IN_REACH
        } else {
            SELECTION_OUT_OF_REACH
        }
    }

    /// 在屏幕高亮格放置方块（目标与选中框共用 `place_target_from_screen_cell`）：
    /// * 水平俯视（D2）：目标恒为当前屏幕格本层格 `[u, y_op, v]`，`plane_only` / Shift 统一；
    /// * 垂直侧视：`plane_only=false, shift=true` 时目标 = 屏幕格本平面格；
    ///   其余目标 = 命中块 + 朝相机方向一步（命中块可为任意深度）。
    /// 放置仍需 reach / 视线（水平本层格本身无需射线命中）/ 六向邻接实体 / 不重叠玩家 / 空格等检查。
    pub fn place_screen_cell(
        &mut self,
        sx: i32,
        sy: i32,
        half_w: i32,
        half_h: i32,
        plane_only: bool,
        shift: bool,
    ) -> bool {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        if self.camera.mode == SliceMode::Horizontal || (!plane_only && shift) {
            let target = self.camera.plane_cell_from_plane_coord(u, v);
            self.inventory.refill_selected_from_backpack();
            let block = self.inventory.selected_block();
            return self.place_at(target, block);
        }
        let Some(hit) = self.camera.sample(&self.world, u, v).map(|s| s.world_pos) else {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return false;
        };
        if plane_only && !self.in_operation_plane(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return false;
        }
        if !self.in_reach(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::OutOfReach);
            return false;
        }
        if self.line_blocked(hit) {
            self.begin_action();
            self.reject_action(ActionRejectReason::Blocked);
            return false;
        }
        let step = self.camera.toward_camera_step();
        let target = [hit[0] + step[0], hit[1] + step[1], hit[2] + step[2]];
        self.inventory.refill_selected_from_backpack();
        let block = self.inventory.selected_block();
        self.place_at(target, block)
    }
}

/// 选中框（半径内）：绿色。
pub const SELECTION_IN_REACH: [u8; 3] = [90, 230, 120];
/// 选中框（半径外）：红色。
pub const SELECTION_OUT_OF_REACH: [u8; 3] = [240, 70, 70];

/// 选中框颜色：可操作绿，否则红。
#[inline]
pub fn selection_color_for_state(operable: bool) -> [u8; 3] {
    if operable { SELECTION_IN_REACH } else { SELECTION_OUT_OF_REACH }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_world::ChunkPos;

    fn ground_game() -> Game {
        let mut g = Game::new(7);
        for x in -8..=8 {
            for z in -8..=8 {
                // 两层实心地面 y=4、y=5：挖掉顶层后水平俯视仍命中 y=4
                g.world.set_block(x, 4, z, BlockId::Stone);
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
        assert!(peak > 7.4 && peak < 7.7, "jump apex should be ~1.5 blocks, peak={peak}");
        for _ in 0..60 {
            g.apply_input(&[]);
            g.tick();
        }
        assert!((g.pos[1] - 6.0).abs() < 0.05, "should land back on ground, got {}", g.pos[1]);
    }

    #[test]
    fn jump_of_1_5_blocks_clears_one_block_step_without_auto_step() {
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Horizontal);
        // 玩家位于 (0.5, 6.0, 0.5) 单列占格，前方 +X 放一格实心台阶 y=6
        for x in 0..=8 {
            for z in 0..=8 {
                g.world.set_block(x, 6, z, BlockId::Air);
            }
        }
        for z in 0..=8 {
            g.world.set_block(1, 6, z, BlockId::Stone);
        }
        g.apply_input(&[]);
        g.tick();
        assert!(g.on_ground);
        // 无自动跳格：直接向 +X 移动被挡住
        for _ in 0..6 {
            g.apply_input(&[Action::MoveRight]);
            g.tick();
        }
        assert!(g.pos[0] < 1.0, "without auto step the 1-block wall blocks movement");
        // 起跳并持续向 +X 移动，应越过台阶落到 y=7.0
        g.apply_input(&[Action::Jump, Action::MoveRight]);
        g.tick();
        for _ in 0..40 {
            g.apply_input(&[Action::MoveRight]);
            g.tick();
        }
        assert!(g.pos[0] > 1.0, "jump should clear the 1-block wall, x={}", g.pos[0]);
        assert!(g.pos[1] > 6.9, "jump arc should stay above the 1-block step, y={}", g.pos[1]);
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
        assert_eq!(g.drops.len(), 1, "mined block should become a drop");
        assert_eq!(g.drops[0].block, BlockId::Stone);
        // 走近后拾取进快捷栏
        g.pos = [2.5, 6.0, 2.5];
        g.update_drops(1.0 / 60.0);
        assert!(g.drops.is_empty(), "nearby drop should be picked up");
        assert_eq!(g.inventory.hotbar.iter().filter(|s| s.block == BlockId::Stone).count(), 1);
        let old = g.inventory.selected;
        g.inventory.selected = g.inventory.hotbar.iter().position(|s| s.block == BlockId::Stone).unwrap();
        assert!(g.place_at([2, 5, 2], BlockId::Stone));
        assert_eq!(g.world.get_block(2, 5, 2), BlockId::Stone);
        g.inventory.selected = old;
    }

    #[test]
    fn mine_creates_drop_not_instant_hotbar() {
        let mut g = ground_game();
        let before: Vec<_> = g.inventory.hotbar.iter().map(|s| (s.block, s.count)).collect();
        assert_eq!(g.mine_at([2, 5, 2]), BlockId::Stone);
        let after: Vec<_> = g.inventory.hotbar.iter().map(|s| (s.block, s.count)).collect();
        assert_eq!(before, after, "hotbar must not change until pickup");
        assert_eq!(g.drops.len(), 1);
        assert_eq!(g.drops[0].block, BlockId::Stone);
        assert_eq!(g.drops[0].count, 1);
        // 生成在被破坏方块中心附近
        assert!((g.drops[0].pos[0] - 2.5).abs() < 0.01);
        assert!((g.drops[0].pos[2] - 2.5).abs() < 0.01);
        assert!(g.drops[0].pos[1] >= 5.0);
    }

    #[test]
    fn drop_not_picked_up_beyond_two_blocks() {
        let mut g = ground_game();
        g.mine_at([2, 5, 2]); // 距玩家 (0.5,6.0,0.5) ≈ 2.9 格 > 2
        assert_eq!(g.drops.len(), 1);
        // 让掉落物落地停稳后跑多帧，仍不应拾取
        for _ in 0..120 {
            g.tick_dt(1.0 / 60.0);
        }
        assert_eq!(g.drops.len(), 1, "far drop must stay on ground");
        assert_eq!(g.inventory.hotbar.iter().map(|s| s.count).sum::<u16>(), 320, "hotbar unchanged");
    }

    #[test]
    fn drop_picked_up_within_two_blocks() {
        let mut g = ground_game();
        // 距玩家 (0.5,6.0,0.5) 约 2.5 格：超过 2 格阈值
        g.mine_at([2, 5, 0]);
        assert_eq!(g.drops.len(), 1);
        for _ in 0..30 {
            g.tick_dt(1.0 / 60.0);
        }
        assert_eq!(g.drops.len(), 1, "drop beyond 2 blocks should not be picked up yet");
        // 玩家向掉落物移动约 1.5 格，进入 2 格半径
        g.apply_input(&[Action::MoveRight]);
        for _ in 0..25 {
            g.tick_dt(1.0 / 60.0);
        }
        assert!(g.drops.is_empty(), "drop should be picked up once within 2 blocks");
        assert_eq!(
            g.inventory.hotbar.iter().filter(|s| s.block == BlockId::Stone).map(|s| s.count).sum::<u16>(),
            1
        );
    }

    #[test]
    fn full_hotbar_keeps_drop_on_ground() {
        let mut g = ground_game();
        for s in g.inventory.hotbar.iter_mut().chain(g.inventory.backpack.iter_mut()) {
            s.block = BlockId::Cobble;
            s.count = 999;
        }
        g.mine_at([1, 5, 1]); // 紧贴玩家，落地后距离 < 2
        for _ in 0..120 {
            g.tick_dt(1.0 / 60.0);
        }
        assert_eq!(g.drops.len(), 1, "full inventory must not discard drop");
        assert_eq!(g.drops[0].block, BlockId::Stone);
    }

    #[test]
    fn stacked_drop_restores_after_freeing_slot() {
        let mut g = ground_game();
        for s in g.inventory.hotbar.iter_mut().chain(g.inventory.backpack.iter_mut()) {
            s.block = BlockId::Cobble;
            s.count = 999;
        }
        g.mine_at([1, 5, 1]);
        for _ in 0..60 {
            g.tick_dt(1.0 / 60.0);
        }
        assert_eq!(g.drops.len(), 1);
        g.inventory.hotbar[0] = ItemStack::default();
        g.tick_dt(1.0 / 60.0);
        assert!(g.drops.is_empty());
        assert_eq!(g.inventory.hotbar[0].block, BlockId::Stone);
        assert_eq!(g.inventory.hotbar[0].count, 1);
    }

    #[test]
    fn save_load_roundtrip_preserves_drops() {
        let dir = std::env::temp_dir().join("voxel_slice_drop_save_test.sav");
        let mut g = ground_game();
        g.mine_at([2, 5, 2]);
        g.update_drops(1.0 / 60.0);
        g.save_to(&dir).unwrap();
        let loaded = Game::load_from(&dir).unwrap();
        assert_eq!(loaded.drops.len(), 1);
        assert_eq!(loaded.drops[0].block, BlockId::Stone);
        assert!((loaded.drops[0].pos[0] - g.drops[0].pos[0]).abs() < 1e-4);
        assert_eq!(loaded.world.get_block(2, 5, 2), BlockId::Air);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn old_save_without_drops_loads_cleanly() {
        use core_gen::save::encode_save;
        let dir = std::env::temp_dir().join("voxel_slice_old_save_test.sav");
        let g = ground_game();
        let data = encode_save(&g.world, g.gen, g.player_save());
        std::fs::write(&dir, &data).unwrap();
        let loaded = Game::load_from(&dir).unwrap();
        assert!(loaded.drops.is_empty(), "old save should yield no drops");
        assert!((loaded.pos[0] - g.pos[0]).abs() < 1e-4);
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn toggle_mode_keeps_camera_on_player() {
        let mut g = ground_game();
        g.camera.sync_to_player();
        assert_eq!(g.camera.center, [0, 0], "horizontal center = [px, pz]");
        g.apply_input(&[Action::ToggleSliceMode]);
        g.tick();
        assert_eq!(g.camera.mode, SliceMode::Vertical);
        // 垂直投影：玩家头部 (0, 6+2, 0) 的平面投影 [u, v] = [0, -8] 落在屏幕中心
        assert_eq!(g.camera.center, [0, -8]);
        assert_eq!(g.camera.player, [0, 6, 0]);
        assert!(!g.camera.cave_mode, "vertical mode never reports cave hint");
        // 松开一个 tick，让下一个 Tab 形成新的上升沿
        g.apply_input(&[]);
        g.tick();
        g.apply_input(&[Action::ToggleSliceMode]);
        g.tick();
        assert_eq!(g.camera.mode, SliceMode::Horizontal);
        assert_eq!(g.camera.center, [0, 0]);
    }

    #[test]
    fn horizontal_view_starts_at_foot_support_layer_and_ignores_slice_keys() {
        let mut g = ground_game();
        // D3：玩家足底 y=6 → 本层（玩家身体所在格层）y_plane=6。正上方 (0,8,0) 有屋顶，
        // 屋顶在玩家当前平面之上、不参与扫描；玩家列从 y=6 向下第一命中是脚下地面 y=5（depth 1）。
        g.world.set_block(0, 8, 0, BlockId::Stone);
        // 远处 (3,0) 列同样铺地面 y=5，另有高柱 Wood y=6..=11、顶部树叶 y=12。
        // 从 y_plane=6 向下第一命中是 y=6 的原木（depth 0，与玩家同层）。
        g.world.set_block(3, 5, 0, BlockId::Stone);
        for y in 6..=11 {
            g.world.set_block(3, y, 0, BlockId::Wood);
        }
        g.world.set_block(3, 12, 0, BlockId::Leaves);
        g.camera.sync_to_player();
        g.tick();
        assert!(g.camera.cave_mode && g.camera.in_cave(), "roof overhead is only a hint");
        assert_eq!(g.camera.horizontal_plane_y(), 6);
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 5, 0], "ground below the player layer is still the first hit, one layer down");
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 6, 0],
            "column scan starts at the player layer, so the wood at y=6 is the first hit"
        );
        let s = g.camera.sample(&g.world, 3, 0).unwrap();
        assert_eq!((s.depth, s.dim), (0, false), "planar-layer hit is depth 0");
        let s_ground = g.camera.sample(&g.world, 0, 0).unwrap();
        assert_eq!((s_ground.depth, s_ground.dim), (1, true), "foot support is one layer below the player layer");

        // 玩家升到足底 y=9 → 本层 y_plane=9：屋顶 y=8 在本层之下 → 玩家列第一命中 y=8 屋顶（depth 1）；
        // 远处柱在 y=9 仍有原木 → 第一命中 y=9（depth 0）。
        g.pos = [0.5, 9.0, 0.5];
        g.camera.player = [0, 9, 0];
        g.camera.sync_to_player();
        assert_eq!(g.camera.horizontal_plane_y(), 9);
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 8, 0]);
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 9, 0],
            "at y_plane=9 the wood pillar is hit at the player layer"
        );

        // `[`/`]` 不再移动采样平面：反复按键后画面中心与目标都不变
        for _ in 0..5 {
            g.apply_input(&[Action::SliceUp]);
            g.tick();
            g.apply_input(&[]);
            g.tick();
        }
        for _ in 0..8 {
            g.apply_input(&[Action::SliceDown]);
            g.tick();
            g.apply_input(&[]);
            g.tick();
        }
        assert_eq!(g.camera.mode, SliceMode::Horizontal);
        assert_eq!(g.camera.center, [0, 0]);
        assert_eq!(g.camera.horizontal_plane_y(), 9);
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 8, 0]);
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 9, 0]
        );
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
    // ---- 任务3回归：脚下挖掘即时下落 + 选格/放置一致性 ----

    fn settle(g: &mut Game) {
        g.apply_input(&[]);
        g.tick();
        assert!(g.on_ground, "player should be grounded before test");
        assert_eq!(g.pos[1], 6.0, "foot y should rest on y=5 floor");
        assert_eq!(g.vel_y, 0.0);
    }

    #[test]
    fn mining_underfoot_falls_immediately_in_same_tick() {
        let mut g = ground_game();
        settle(&mut g);
        let floor = [[0, 5, 0], [0, 5, 1]];
        for p in floor {
            assert_eq!(g.mine_at(p), BlockId::Stone);
        }
        assert!(!g.on_ground, "on_ground must clear immediately when support is mined");
        assert!(g.vel_y < 0.0, "gravity must engage immediately, vel_y={}", g.vel_y);
        let y_after_mine = g.pos[1];
        g.apply_input(&[]);
        g.tick();
        assert!(!g.on_ground);
        assert!(g.pos[1] < y_after_mine, "foot y must drop on next tick");
    }

    #[test]
    fn mining_underfoot_falls_immediately_in_vertical_mode() {
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Vertical);
        settle(&mut g);
        g.apply_input(&[]);
        g.tick();
        assert!(g.on_ground);
        for p in [[0, 5, 0], [0, 5, 1]] {
            g.mine_at(p);
        }
        assert!(!g.on_ground);
        assert!(g.vel_y < 0.0);
        let y0 = g.pos[1];
        g.apply_input(&[]);
        g.tick();
        assert!(g.pos[1] < y0);
    }

    #[test]
    fn continuous_multi_block_fall_and_landing_restores_on_ground() {
        let mut g = ground_game();
        for x in -8..=8 {
            for z in -8..=8 {
                for y in 0..=5 {
                    g.world.set_block(x, y, z, BlockId::Air);
                }
                g.world.set_block(x, 0, z, BlockId::Stone);
                g.world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        g.pos = [0.5, 4.0, 0.5];
        g.apply_input(&[]);
        g.tick();
        assert!(g.on_ground && g.pos[1] == 4.0);
        // 挖掉 y=3 的立足层，连续下落 3 格到 y=1
        for p in [[0, 3, 0], [0, 3, 1]] {
            g.mine_at(p);
        }
        assert!(!g.on_ground);
        let mut saw_midair = false;
        for _ in 0..60 {
            g.apply_input(&[]);
            g.tick();
            if !g.on_ground && g.pos[1] < 3.0 && g.pos[1] > 1.0 {
                saw_midair = true;
            }
            if g.on_ground {
                break;
            }
        }
        assert!(saw_midair, "should fall continuously through multiple blocks");
        assert!(g.on_ground, "should land on y=0 floor");
        assert!((g.pos[1] - 1.0).abs() < 0.001, "should land at y=1, got {}", g.pos[1]);
        assert_eq!(g.vel_y, 0.0);
    }

    #[test]
    fn ladder_climb_does_not_force_ground_when_ladder_removed() {
        let mut g = ground_game();
        for y in 6..12 {
            g.world.set_block(1, y, 0, BlockId::Ladder);
        }
        g.pos = [1.5, 8.0, 0.5];
        g.camera.set_mode(SliceMode::Vertical);
        g.apply_input(&[]);
        g.tick();
        assert!(!g.on_ground, "should not be grounded mid-air on a ladder");
        for y in 6..12 {
            g.world.set_block(1, y, 0, BlockId::Air);
        }
        g.apply_input(&[]);
        g.tick();
        assert!(g.vel_y < 0.0, "should fall after ladder is removed");
        assert!(g.pos[1] < 8.0);
    }

    #[test]
    fn placing_solid_block_inside_player_is_rejected_and_adjacent_column_is_not_body() {
        let mut g = ground_game();
        settle(&mut g);
        // 单列占格（D3 一格高）：玩家身体只占 (0,6,0)；放实心块进身体格被拒绝（PlayerOverlap）
        assert!(!g.place_at([0, 6, 0], BlockId::Stone));
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::PlayerOverlap));
        // 正上方 (0,7,0) 不再属于身体：不再报 PlayerOverlap，但悬空无六向实心邻居 → Blocked
        assert!(!g.place_at([0, 7, 0], BlockId::Stone));
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Blocked));
        assert_eq!(g.world.get_block(0, 6, 0), BlockId::Air);
        assert_eq!(g.body_cells(), (0, 0, 6, 6), "one-block-tall player only occupies y=6");
        // 相邻列 (1,6,0) 不在玩家身体列内，且下邻 (1,5,0) 是实体满足六向邻接
        assert!(g.place_at([1, 6, 0], BlockId::Dirt));
        assert!(!g.last_action_rejected);
    }

    #[test]
    fn digging_only_the_block_underfoot_starts_falling_without_auto_lift() {
        let mut g = ground_game();
        settle(&mut g);
        assert_eq!(g.pos, [0.5, 6.0, 0.5]);
        assert!(g.on_ground);
        // 只挖脚底中心正下方那一格 [0,5,0]，相邻列 [0,5,1] 保持实心
        assert_eq!(g.mine_at([0, 5, 0]), BlockId::Stone);
        assert_eq!(g.world.get_block(0, 5, 1), BlockId::Stone);
        assert!(!g.on_ground, "must lose ground support after mining the single block underfoot");
        assert!(g.vel_y < 0.0, "gravity must apply in the same tick as the edit");
        // 编辑路径只给初速度，不下沉位置；下一 tick 由 apply_gravity 位移
        assert_eq!(g.pos[1], 6.0);
        let mut saw_midair = false;
        for _ in 0..40 {
            g.apply_input(&[]);
            g.tick();
            if !g.on_ground && g.pos[1] < 6.0 {
                saw_midair = true;
            }
            if g.on_ground {
                break;
            }
        }
        assert!(saw_midair, "player should visibly fall after the edit");
        assert!(g.on_ground, "should land on the next solid block below");
        assert!((g.pos[1] - 5.0).abs() < 0.001, "expected to land at y=5, got {}", g.pos[1]);
        assert_eq!(g.vel_y, 0.0);
    }

    #[test]
    fn screen_cell_mine_and_place_are_identical_in_both_modes_and_facings() {
        const HW: i32 = 30;
        const HH: i32 = 18;
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            for facing in [Facing::South, Facing::West] {
                let mut g = ground_game();
                g.camera.facing = facing;
                g.camera.set_mode(mode);
                // 两种模式都取屏幕中心附近、玩家 3 格操作半径内的可见格。
                // 水平（D3）：屏幕格 (HW+1, HH) 对应列 (1,0)（玩家紧邻列；玩家自己那列 (0,0) 的本层格是身体，放置会被 PlayerOverlap 拒绝），
                // 俯视从 y=6 向下命中顶层石头 y=5（depth 1）；
                // 垂直：屏幕中心 v 对齐 headroom y+2=8，即世界 y=6（玩家头部高度），
                // 该高度在纯空气地面上无命中，因此先在玩家身侧放一块石头作为第一命中块。
                let (target, expect_y) = match mode {
                    SliceMode::Horizontal => (g.target_from_screen_cell(HW + 1, HH, HW, HH), 5),
                    SliceMode::Vertical => {
                    // 垂直投影：屏幕中心 (HW,HH) 对应 u=0、v=-8 即世界 y=8（玩家 y=6 上方 2 格）。
                        // 在玩家所在深度放一块石头（成为第一命中），并在其身后 2 格再放一块（挖掉近块后的新命中）。
                        let far = match facing {
                            Facing::South => [0, 8, -2],
                            Facing::West => [2, 8, 0],
                        };
                        g.world.set_block(far[0], far[1], far[2], BlockId::Stone);
                        g.world.set_block(0, 8, 0, BlockId::Stone);
                        ([0, 8, 0], 8)
                    }
                };
                let (sx, sy) = match mode {
                    SliceMode::Horizontal => (HW + 1, HH),
                    SliceMode::Vertical => (HW, HH),
                };
                assert_eq!(g.target_from_screen_cell(sx, sy, HW, HH), target, "{mode:?} {facing:?}");
                assert_eq!(target[1], expect_y, "{mode:?} {facing:?}: target at expected height");
                g.world.set_block(target[0], target[1], target[2], BlockId::Stone);
                let mined = g.mine_screen_cell(sx, sy, HW, HH, false);
                assert_eq!(mined, BlockId::Stone);
                assert_eq!(g.last_target, Some(target));
                assert_eq!(g.world.get_block(target[0], target[1], target[2]), BlockId::Air);
                // 挖掉命中块后，右键直接放到「高亮格」：
                // 水平俯视（D3）→ 当前屏幕格的本层格 [u, y_op, v] = [0, 6, 0]（玩家身体所在层，depth 0 的空气格）；
                // 垂直侧视 → 命中块朝相机一侧的相邻格（如朝南看是 +Z），不再错误地放到世界 +Y 上方。
                let base_after = g.target_from_screen_cell(sx, sy, HW, HH);
                let expected_place = g.place_target_from_screen_cell(sx, sy, HW, HH).expect("ray still hits");
                let step = g.camera.toward_camera_step();
                if mode == SliceMode::Horizontal {
                    assert_eq!(expected_place, [1, 6, 0], "top-down place targets the player's own layer cell of the pointed column");
                } else {
                    assert_eq!(expected_place, [base_after[0] + step[0], base_after[1] + step[1], base_after[2] + step[2]]);
                }
                // 放到高亮格后，该屏幕格的投影第一命中就是新放的块本身
                g.world.set_block(expected_place[0], expected_place[1], expected_place[2], BlockId::Air);
                // 水平放置目标在玩家身体所在层；该列地面 [1,5,0] 刚被挖空，需补一个六向实心邻居 (2,6,0)
                if mode == SliceMode::Horizontal {
                    g.world.set_block(2, 6, 0, BlockId::Stone);
                }
                g.inventory.hotbar[g.inventory.selected] = ItemStack::new(BlockId::Stone, 1);
                let placed = g.place_screen_cell(sx, sy, HW, HH, false, false);
                assert!(placed, "{mode:?} {facing:?}: target={target:?} expected_place={expected_place:?} after_target={:?} hotbar={:?}",
                    g.target_from_screen_cell(sx, sy, HW, HH), g.inventory.hotbar[g.inventory.selected]);
                assert_eq!(
                    g.world.get_block(expected_place[0], expected_place[1], expected_place[2]),
                    BlockId::Stone,
                    "{mode:?} {facing:?}: target={target:?} expected_place={expected_place:?}"
                );
                assert_eq!(
                    g.target_from_screen_cell(sx, sy, HW, HH),
                    expected_place,
                    "{mode:?} {facing:?}: placed block must occupy the highlighted cell"
                );
                if mode != SliceMode::Horizontal {
                    // 垂直：放置方向是朝相机的水平一步，绝不是世界 +Y
                    assert_eq!(expected_place[1], base_after[1], "vertical place keeps world Y of the hit");
                    assert_eq!(expected_place[0] + expected_place[2], base_after[0] + base_after[2] + step[0] + step[2]);
                    assert_eq!(expected_place[1], target[1], "vertical place is on the same screen row");
                }
                // 目标格世界坐标 -> 屏幕格互逆（水平模式按剖切层投影，垂面按切片层投影）
                let [u, v] = match mode {
                    SliceMode::Horizontal => [target[0], target[2]],
                    SliceMode::Vertical => g.camera.world_to_plane(target[0], target[1], target[2]).unwrap(),
                };
                assert_eq!(g.camera.plane_to_screen_cell(u, v, HW, HH), [sx, sy], "{mode:?} {facing:?}");
            }
        }
    }

    #[test]
    fn screen_cell_target_is_projection_hit_independent_of_player_height() {
        const HW: i32 = 30;
        const HH: i32 = 18;
        let mut g = ground_game();
        g.world.set_block(4, 9, 4, BlockId::Plank); // 悬空木板 y=9
        g.world.set_block(4, 5, 4, BlockId::Cobble);
        g.world.set_block(4, 7, 4, BlockId::Stone); // 身体层，D1 后不再遮挡俯视
        g.camera.sync_to_player();
        let base = g.target_from_screen_cell(HW + 4, HH + 4, HW, HH);
        assert_eq!(base, [4, 5, 4], "D3: top-down target scans down from the player layer y=6, so the body-layer stone at y=7 is above the scan and y=5 is hit");
        assert_eq!(g.world.get_block(base[0], base[1], base[2]), BlockId::Cobble);
        // 玩家沉到地下或升到高空：脚下支撑层变化，同一屏幕格的命中随起点下移/上移
        for y in 0..=3 {
            g.world.set_block(4, y, 4, BlockId::Air); // 清掉 Game::new 生成的地形残留
        }
        g.camera.player = [0, 1, 0]; // y_plane = 0 → 该列 y<=0 无块，只有 y=5 的 Cobble 在平面之上 → 无命中
        g.camera.sync_to_player();
        assert_eq!(g.target_from_screen_cell(HW + 4, HH + 4, HW, HH), [4, 1, 4], "no hit below y_plane=1 → plane reference cell [u, y_plane, v]");
        assert_eq!(g.camera.sample(&g.world, 4, 4), None);
        g.camera.player = [0, 20, 0]; // y_plane = 20 → 命中 y=9 的悬空木板，depth = 20 - 9 = 11
        g.camera.sync_to_player();
        assert_eq!(g.target_from_screen_cell(HW + 4, HH + 4, HW, HH), [4, 9, 4], "player y=20");
        let s = g.camera.sample(&g.world, 4, 4).unwrap();
        assert_eq!(s.depth, 11);
        assert!(s.dim);

        // 垂面：从玩家深度层向世界内部扫描，取该射线第一命中块；相机一侧的实体不可见
        let mut g2 = ground_game();
        g2.camera.set_mode(SliceMode::Vertical);
        g2.camera.facing = Facing::West; // 从左往右：视线朝 +X，向内 = +X
        g2.camera.sync_to_player();
        for x in -64..=64 {
            g2.world.set_block(x, 7, 3, BlockId::Air);
        }
        g2.world.set_block(3, 7, 3, BlockId::Stone); // 玩家深度层 x=0 以内 3 层
        g2.world.set_block(-5, 7, 3, BlockId::Cobble); // 相机一侧（x<0）→ 不可见
        let [u, v] = g2.camera.world_to_plane(3, 7, 3).unwrap();
        let [sx, sy] = g2.camera.plane_to_screen_cell(u, v, HW, HH);
        assert_eq!(g2.target_from_screen_cell(sx, sy, HW, HH), [3, 7, 3], "camera-side cobble is ignored");
        // 玩家深度层本身放一块：它成为第一命中（depth 0），挡住更深的石头
        g2.world.set_block(0, 7, 3, BlockId::Plank);
        assert_eq!(g2.target_from_screen_cell(sx, sy, HW, HH), [0, 7, 3], "player depth layer is the projection plane");
    }

    fn hotbar_snapshot(g: &Game) -> Vec<(BlockId, u16)> {
        g.inventory.hotbar.iter().map(|s| (s.block, s.count)).collect()
    }

    #[test]
    fn reach_distance_uses_aabb_nearest_point() {
        let mut g = ground_game();
        // 足底 [0.5,6.0,0.5]，D3 一格高身体中心 = 操作中心 [0.5,6.5,0.5]
        assert_eq!(g.reach_origin(), [0.5, 6.5, 0.5]);
        // 正下方地面块 [0,5,0] 的 AABB 最近点 [0.5,6.0,0.5] -> 0.5 格
        assert!((g.reach_distance([0, 5, 0]) - 0.5).abs() < 1e-5);
        // 相邻块 [1,6,0] 的 AABB 最近点 [1,6.5,0.5]，到操作中心 [0.5,6.5,0.5] 距离 0.5（origin y 落在块 y 区间内）
        assert!((g.reach_distance([1, 6, 0]) - 0.5).abs() < 1e-5);
        // 对角 2 格：AABB 最近点 [2,6.5,2]，距离 sqrt(1.5^2+1.5^2) ≈ 2.12 < 3
        assert!(g.in_reach([2, 6, 2]));
        assert!((g.reach_distance([2, 6, 2]) - (1.5f32 * 1.5 + 1.5 * 1.5).sqrt()).abs() < 1e-5);
        assert!(g.reach_distance([2, 6, 2]) < REACH_RADIUS);
        // 边界内：X 端点距 2.5，Y/Z 区间重叠（origin y=6.5 落在块 [3,6,0] 的 [6,7] 内）
        let boundary = [3, 6, 0];
        assert!((g.reach_distance(boundary) - 2.5).abs() < 1e-5);
        assert!(g.in_reach(boundary));
        // 刚好越界：X 端点距 3.5 > 3.0
        let beyond = [4, 6, 0];
        assert!((g.reach_distance(beyond) - 3.5).abs() < 1e-5);
        assert!(!g.in_reach(beyond));
        // 垂面对角越界：dx=3.5、dy=0.5（[4,9,1] 的 y∈[9,10]，origin y=6.5 在其下 2.5）→ sqrt(3.5^2+2.5^2) > 3.0
        let far_vert = [4, 9, 1];
        assert!(g.reach_distance(far_vert) > REACH_RADIUS);
        assert!(!g.in_reach(far_vert));
    }

    #[test]
    fn selection_color_is_green_within_reach_and_red_outside() {
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let mut g = ground_game();
            g.camera.set_mode(mode);
            g.camera.sync_to_player();
            // 半径内：脚下地面 [0,5,0]（距离 1.5）、水平边界 [3,5,0] / 垂直 [3,7,0]（距离 2.5）→ 绿色
            assert!(g.in_reach([0, 5, 0]));
            assert_eq!(g.selection_color([0, 5, 0]), SELECTION_IN_REACH, "{mode:?}");
            let near_edge = if mode == SliceMode::Horizontal { [3, 5, 0] } else { [3, 7, 0] };
            let far_edge = if mode == SliceMode::Horizontal { [4, 5, 0] } else { [4, 7, 0] };
            // D1：水平俯视 y_plane=5 时，地面 (1,5,0)/(2,5,0) 位于视线中间；清掉后近处边界格无阻挡
            if mode == SliceMode::Horizontal {
                g.world.set_block(1, 5, 0, BlockId::Air);
                g.world.set_block(2, 5, 0, BlockId::Air);
            }
        assert!(g.in_reach(near_edge));
        assert_eq!(g.selection_color(near_edge), SELECTION_IN_REACH, "{mode:?}");
        assert_eq!(SELECTION_IN_REACH, [90, 230, 120]);
            // 半径外（距离 3.5）→ 红色
            assert!(!g.in_reach(far_edge));
            assert_eq!(g.selection_color(far_edge), SELECTION_OUT_OF_REACH, "{mode:?}");
            assert_eq!(SELECTION_OUT_OF_REACH, [240, 70, 70]);
        }
    }

    #[test]
    fn selection_color_follows_the_actual_screen_cell_target() {
        const HW: i32 = 30;
        const HH: i32 = 18;
        let mut g = ground_game();
        // 在玩家列 (0,0) 旁放一根石柱，并让近处有可放置的命中块
        // D1：水平俯视从脚下支撑层 y=5 起扫，石柱放 y=5 才成为水平命中块
        g.world.set_block(4, 5, 0, BlockId::Stone);
        g.camera.sync_to_player();
        // 水平：屏幕格偏移 dx 对应世界列 x=dx。x=0 地面在半径内（绿），x=4 石柱在半径外（红）
        let near = g.target_from_screen_cell(HW, HH, HW, HH);
        let far = g.target_from_screen_cell(HW + 4, HH, HW, HH);
        assert_eq!(near, [0, 5, 0]);
        assert_eq!(far, [4, 5, 0]);
        assert_eq!(g.selection_color(near), SELECTION_IN_REACH);
        assert_eq!(g.selection_color(far), SELECTION_OUT_OF_REACH);
        // 把鼠标往右移到 x=4 与 x=3 之间，验证颜色跟着屏幕格的目标走
        let boundary = g.target_from_screen_cell(HW + 3, HH, HW, HH);
        assert_eq!(boundary, [3, 5, 0]);
        // 清理视线中间格，使 (3,5,0) 在水平俯视无阻挡
        g.world.set_block(1, 5, 0, BlockId::Air);
        g.world.set_block(2, 5, 0, BlockId::Air);
        assert!(g.in_reach(boundary));
        assert_eq!(g.selection_color(boundary), SELECTION_IN_REACH);
        // 垂直（朝南）：屏幕格 (HW+4, HH) 对应 x=4, y=8 → 放石头使其在半径外 → 红
        g.camera.set_mode(SliceMode::Vertical);
        g.camera.facing = Facing::South;
        g.camera.sync_to_player();
        // 清空 y=8 整层，避免远处生成地形的树叶/树干进入垂直射线
        for x in -8..=8 {
            for z in -8..=8 {
                g.world.set_block(x, 8, z, BlockId::Air);
            }
        }
        g.world.set_block(4, 8, 0, BlockId::Stone);
        g.world.set_block(0, 8, 0, BlockId::Stone);
        let far_v = g.target_from_screen_cell(HW + 4, HH, HW, HH);
        assert_eq!(far_v, [4, 8, 0]);
        assert_eq!(g.selection_color(far_v), SELECTION_OUT_OF_REACH);
        let near_v = g.target_from_screen_cell(HW, HH, HW, HH);
        assert!(g.in_reach(near_v), "near vertical target {near_v:?}");
        assert_eq!(g.selection_color(near_v), SELECTION_IN_REACH);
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
        g.world.set_block(2, 7, 0, BlockId::Stone); // 提供六向邻接实体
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
            // 近处屏幕格（偏移 2 格，玩家头附近）：命中块在 3 格操作半径内，可挖
            let near_sx = VIEW_HALF_W + 2;
            let near_pos = g.target_from_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
            if mode == SliceMode::Vertical {
                // 垂直投影：屏幕中心行 v 对应世界 y=8（玩家头 6+2），先在该高度放石头作为第一命中
                let side = match g.camera.facing {
                    Facing::South => [near_pos[0], 8, 0],
                    Facing::West => [0, 8, near_pos[2]],
                };
                g.world.set_block(side[0], side[1], side[2], BlockId::Stone);
                let near_pos = g.target_from_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
                assert!(g.in_reach(near_pos), "{mode:?} near hit {near_pos:?} should be in reach");
                assert_eq!(g.mine_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H, false), BlockId::Stone);
                assert!(!g.last_action_rejected);
            } else {
                // D1：水平俯视 y_plane=5；先清掉玩家与近处目标之间的平面阻挡
                g.world.set_block(1, 5, 0, BlockId::Air);
                g.world.set_block(near_pos[0], near_pos[1], near_pos[2], BlockId::Stone);
                assert!(g.in_reach(near_pos), "{mode:?} near hit {near_pos:?} should be in reach");
                assert_eq!(g.mine_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H, false), BlockId::Stone);
                assert!(!g.last_action_rejected);
            }

            // 偏移 6 格（屏幕半宽 30）：目标远超 3 格，挖/放均拒绝
            let far_sx = VIEW_HALF_W + 6;
            let far_pos = g.target_from_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
            assert!(!g.in_reach(far_pos), "{mode:?} far cell should be out of reach");
            g.world.set_block(far_pos[0], far_pos[1], far_pos[2], BlockId::Stone);
            let inv = hotbar_snapshot(&g);
            assert_eq!(g.mine_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H, false), BlockId::Air);
            assert_eq!(g.world.get_block(far_pos[0], far_pos[1], far_pos[2]), BlockId::Stone);
            assert_eq!(hotbar_snapshot(&g), inv);
            assert!(g.last_action_rejected);
            assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
            assert!(!g.place_screen_cell(far_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H, false, false));
            assert_eq!(hotbar_snapshot(&g), inv);
            assert!(g.last_action_rejected);
            assert_eq!(g.last_reject_reason, Some(ActionRejectReason::OutOfReach));
        }
    }

    #[test]
    fn mining_progress_uses_hardness_and_ttl() {
        let mut g = ground_game();
        let sx = VIEW_HALF_W + 2;
        let sy = VIEW_HALF_H;
        // D1：水平俯视 y_plane=5；清掉玩家与目标之间的平面阻挡
        g.world.set_block(1, 5, 0, BlockId::Air);
        let pos = g.target_from_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        g.world.set_block(pos[0], pos[1], pos[2], BlockId::Stone); // hardness 2.0
        // dt 上限 0.1s，5 次推进累计 0.5s → 0.5/2.0 = 0.25
        for _ in 0..5 {
            assert!(!g.tick_mining_progress(sx, sy, VIEW_HALF_W, VIEW_HALF_H, 0.1, true, false, false));
        }
        assert_eq!(g.mining_cracks().get(&pos).copied(), Some(0.25));
        // 松手后 3 秒内保留，超过 3 秒归零
        for _ in 0..20 {
            g.tick_mining_progress(sx, sy, VIEW_HALF_W, VIEW_HALF_H, 0.1, false, false, false);
        }
        assert!(g.mining_cracks().contains_key(&pos));
        for _ in 0..11 {
            g.tick_mining_progress(sx, sy, VIEW_HALF_W, VIEW_HALF_H, 0.1, false, false, false);
        }
        assert!(!g.mining_cracks().contains_key(&pos));
        assert_eq!(g.world.get_block(pos[0], pos[1], pos[2]), BlockId::Stone);
        // 累计到硬度后自动破坏
        for _ in 0..20 {
            if g.tick_mining_progress(sx, sy, VIEW_HALF_W, VIEW_HALF_H, 0.1, true, false, false) {
                break;
            }
        }
        assert_eq!(g.world.get_block(pos[0], pos[1], pos[2]), BlockId::Air);
        assert!(!g.mining_cracks().contains_key(&pos));
    }

    #[test]
    fn plane_only_limits_mining_and_shift_places_on_operation_plane() {
        let mut g = ground_game();
        let sx = VIEW_HALF_W;
        let sy = VIEW_HALF_H;
        g.plane_only = true;
        // D3 本平面是玩家身体所在层 y=6；屏幕中心格命中脚下地面 (0,5,0)（depth 1）→ 非本层，严格 plane_only 下不可挖
        let surface = g.target_from_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        assert_eq!(surface, [0, 5, 0]);
        assert_eq!(g.mine_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H, true), BlockId::Air);
        assert_eq!(g.world.get_block(0, 5, 0), BlockId::Stone, "ground below the player layer is untouchable under strict plane_only");
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Blocked));
        // 中心格：左红（地面非本层）、右红（本层格 (0,6,0) 正是玩家身体格 → PlayerOverlap）
        assert_eq!(g.screen_selection_state(sx, sy, VIEW_HALF_W, VIEW_HALF_H, false), (false, false));
        assert!(!g.can_place_at([0, 6, 0], BlockId::Plank));
        // 紧邻列 (1,6,0)：本层空格，下方 (1,5,0) 是实心地面 → 水平右键目标 = 本层格 [1,6,0]（不受 plane_only 影响）
        let [ax, ay] = g.camera.plane_to_screen_cell(1, 0, VIEW_HALF_W, VIEW_HALF_H);
        assert_eq!(g.place_target_from_screen_cell(ax, ay, VIEW_HALF_W, VIEW_HALF_H), Some([1, 6, 0]));
        g.inventory.hotbar[g.inventory.selected] = ItemStack::new(BlockId::Plank, 4);
        assert_eq!(g.screen_selection_state(ax, ay, VIEW_HALF_W, VIEW_HALF_H, false), (false, true), "left red (ground out of plane), right green (own layer placeable)");
        assert!(g.place_screen_cell(ax, ay, VIEW_HALF_W, VIEW_HALF_H, true, false));
        assert_eq!(g.world.get_block(1, 6, 0), BlockId::Plank);
        assert_eq!(g.world.get_block(1, 5, 0), BlockId::Stone, "ground under the placed block stays untouched");
        assert_eq!(g.world.get_block(0, 6, 0), BlockId::Air, "player column never filled");
        // 本层 (1,6,0) 现在有木板命中（depth 0）→ 严格 plane_only 下左半转绿可挖，右半转红（格子已被占）
        assert_eq!(g.screen_selection_state(ax, ay, VIEW_HALF_W, VIEW_HALF_H, false), (true, false), "own-layer plank is mineable; cell occupied so not placeable");
        assert_eq!(g.mine_screen_cell(ax, ay, VIEW_HALF_W, VIEW_HALF_H, true), BlockId::Plank);
        assert_eq!(g.world.get_block(1, 6, 0), BlockId::Air);
        assert_eq!(g.world.get_block(1, 5, 0), BlockId::Stone);
        // 跨平面模式 + Shift 同样落在 (1,6,0)：左半恢复绿（地面可挖），右半绿（本层可放）
        g.plane_only = false;
        assert_eq!(g.screen_selection_state(ax, ay, VIEW_HALF_W, VIEW_HALF_H, true), (true, true), "cross-plane: ground mineable, own-layer placeable");
        assert!(g.place_screen_cell(ax, ay, VIEW_HALF_W, VIEW_HALF_H, false, true));
        assert_eq!(g.world.get_block(1, 6, 0), BlockId::Plank);
    }

    #[test]
    fn horizontal_place_and_selection_share_operation_plane_even_when_cell_is_empty() {
        let mut g = ground_game();
        let hw = VIEW_HALF_W;
        let hh = VIEW_HALF_H;
        // D3 本层 = 玩家身体所在层 y=6。指向紧邻玩家的一列 (1,0)：本层格 (1,6,0) 是空气（sample 向下命中 y=5 地面 depth 1），
        // 下方 (1,5,0) 实心地面即六向邻接实体 → 空着的本层格仍可直接填。
        g.world.set_block(1, 6, 0, BlockId::Air);
        g.world.set_block(1, 5, 0, BlockId::Stone);
        g.inventory.hotbar[g.inventory.selected] = ItemStack::new(BlockId::Plank, 4);
        let [sx, sy] = g.camera.plane_to_screen_cell(1, 0, hw, hh);
        assert_eq!(g.place_target_from_screen_cell(sx, sy, hw, hh), Some([1, 6, 0]));
        // 默认 plane_only=true：命中地面 (1,5,0)（depth 1）不在玩家本层 y=6 → 左半红；右半：本层格可放 → 绿
        assert!(g.plane_only, "default rule is strict plane_only");
        assert_eq!(g.screen_selection_state(sx, sy, hw, hh, false), (false, true));
        // 跨平面（plane_only=false）：左半命中地面 (1,5,0) 在半径内且可破坏 → 绿；右半：本层格可放 → 绿
        g.plane_only = false;
        assert_eq!(g.screen_selection_state(sx, sy, hw, hh, false), (true, true));
        assert!(g.place_screen_cell(sx, sy, hw, hh, true, false));
        assert_eq!(g.world.get_block(1, 6, 0), BlockId::Plank);
        assert_eq!(g.world.get_block(1, 7, 0), BlockId::Air, "never place into unseen +Y layer");
        assert_eq!(g.world.get_block(0, 6, 0), BlockId::Air, "player's own column is never filled");
        // 玩家自己那列的本层格是身体：左半绿（跨平面可挖脚下地面）、右半红（PlayerOverlap）
        let [cx, cy] = g.camera.plane_to_screen_cell(0, 0, hw, hh);
        assert_eq!(g.screen_selection_state(cx, cy, hw, hh, false), (true, false));
    }

    #[test]
    fn place_requires_adjacent_solid_neighbor() {
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Vertical);
        g.camera.sync_to_player();
        let sx = VIEW_HALF_W;
        let sy = VIEW_HALF_H - 1;
        // 悬空单元没有任何六向实体邻居
        let target = g.plane_cell_at_screen(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        assert_eq!(target, [0, 9, 0], "one row above the old spot so the target stays inside reach");
        assert!(g.in_reach(target));
        g.inventory.hotbar[g.inventory.selected] = ItemStack::new(BlockId::Stone, 4);
        assert!(!g.place_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H, false, true));
        assert_eq!(g.world.get_block(target[0], target[1], target[2]), BlockId::Air);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Blocked));
    }

    #[test]
    fn plane_line_blocking_rejects_unreachable_targets_in_both_modes() {
        let hw = VIEW_HALF_W;
        let hh = VIEW_HALF_H;
        // 水平：玩家在 (0,6,0)，本层 y_plane=6（D3）。在平面层 (1,6,0) 放一块石头，
        // 挡住经过它看向 (2,6,0) 的直线；但 (1,6,0) 本身可操作。
        let mut g = ground_game();
        g.world.set_block(1, 6, 0, BlockId::Stone);
        g.world.set_block(2, 6, 0, BlockId::Stone);
        let near = [1, 6, 0];
        let far = [2, 6, 0];
        assert!(g.in_reach(far));
        assert_eq!(g.selection_color(near), SELECTION_IN_REACH);
        assert_eq!(g.selection_color(far), SELECTION_OUT_OF_REACH);
        let near_cell = g.camera.plane_to_screen_cell(1, 0, hw, hh);
        let far_cell = g.camera.plane_to_screen_cell(2, 0, hw, hh);
        assert_eq!(g.operable(near_cell[0], near_cell[1], hw, hh), Some(near));
        assert_eq!(g.operable(far_cell[0], far_cell[1], hw, hh), None);
        let inv = hotbar_snapshot(&g);
        assert_eq!(g.mine_screen_cell(far_cell[0], far_cell[1], hw, hh, false), BlockId::Air);
        assert_eq!(g.world.get_block(far[0], far[1], far[2]), BlockId::Stone);
        assert!(!g.place_screen_cell(far_cell[0], far_cell[1], hw, hh, false, false));
        assert_eq!(hotbar_snapshot(&g), inv);
        assert!(g.last_action_rejected);
        // 水平本层格 (2,6,0) 已有实体石头：直接填本层格 ⇒ Occupied
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Occupied));
        g.mouse_cell = Some((far_cell[0], far_cell[1]));
        g.apply_input(&[Action::Mine]);
        g.tick();
        assert_eq!(g.world.get_block(far[0], far[1], far[2]), BlockId::Stone);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Occupied));
        assert_eq!(g.mine_screen_cell(near_cell[0], near_cell[1], hw, hh, false), BlockId::Stone);
        assert!(!g.last_action_rejected);

        // 垂直：玩家 (0,6,0) 朝南，平面层 z=0。在 (x=1,y=8,z=0) 放石头，
        // 挡住平面内 (x=2,y=8,z=0) 的目标（深度层直线相同）。
        let mut g = ground_game();
        g.camera.set_mode(SliceMode::Vertical);
        g.camera.sync_to_player();
        g.world.set_block(1, 8, 0, BlockId::Stone);
        g.world.set_block(2, 8, 0, BlockId::Stone);
        let near = [1, 8, 0];
        let far = [2, 8, 0];
        assert!(g.in_reach(far));
        assert_eq!(g.selection_color(near), SELECTION_IN_REACH);
        assert_eq!(g.selection_color(far), SELECTION_OUT_OF_REACH);
        let [nu, nv] = g.camera.world_to_plane(near[0], near[1], near[2]).unwrap();
        let [fu, fv] = g.camera.world_to_plane(far[0], far[1], far[2]).unwrap();
        let near_cell = g.camera.plane_to_screen_cell(nu, nv, hw, hh);
        let far_cell = g.camera.plane_to_screen_cell(fu, fv, hw, hh);
        assert_eq!(g.operable(near_cell[0], near_cell[1], hw, hh), Some(near));
        assert_eq!(g.operable(far_cell[0], far_cell[1], hw, hh), None);
        assert_eq!(g.mine_screen_cell(far_cell[0], far_cell[1], hw, hh, false), BlockId::Air);
        assert_eq!(g.world.get_block(far[0], far[1], far[2]), BlockId::Stone);
        assert_eq!(g.last_reject_reason, Some(ActionRejectReason::Blocked));

        // 平面层是水/梯子/空气时不阻挡：把阻挡块换成水，(2,6,0) 恢复可操作。
        let mut g = ground_game();
        g.world.set_block(1, 6, 0, BlockId::Water);
        g.world.set_block(2, 6, 0, BlockId::Stone);
        assert_eq!(g.selection_color([2, 6, 0]), SELECTION_IN_REACH);
        assert_eq!(g.mine_screen_cell(hw + 2, hh, hw, hh, false), BlockId::Stone);
        assert!(!g.last_action_rejected);
    }
}
