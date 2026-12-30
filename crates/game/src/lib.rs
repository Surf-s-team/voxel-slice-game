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
/// 默认 2D 投影视口半宽/半高（格），与 main.rs 的 VIEW_W/H/TILE_PX 一致。
pub const VIEW_HALF_W: i32 = 30;
pub const VIEW_HALF_H: i32 = 18;

use core_gen::inventory::HOTBAR_SLOTS;
use core_gen::save::{spawn_position, PlayerSave, Streamer};
use core_gen::GenConfig;
pub mod drop;
pub mod hud;
pub mod inventory;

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

    /// 玩家操作中心：足底中心 + 1.5 格身高。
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

    /// 挖/放之后立刻校验足底支撑，不等下一帧：支撑被挖空时马上开始受重力下落。
    fn refresh_ground_after_edit(&mut self, dt: f32) {
        if self.climbing {
            return;
        }
        let was_grounded = self.on_ground;
        // 若编辑把实体塞进玩家 AABB（如补放脚下支撑，或水平视图俯视投影误选到脚下方块），抬到最高实心块之上避免卡死。
        if self.collides(self.pos[0], self.pos[1], self.pos[2]) {
            let x0 = (self.pos[0] - PLAYER_HALF_W).floor() as i32;
            let x1 = (self.pos[0] + PLAYER_HALF_W).ceil() as i32 - 1;
            let z0 = (self.pos[2] - PLAYER_HALF_W).floor() as i32;
            let z1 = (self.pos[2] + PLAYER_HALF_W).ceil() as i32 - 1;
            let y0 = self.pos[1].floor() as i32;
            let y1 = (self.pos[1] + PLAYER_HEIGHT - 0.25).floor() as i32;
            let mut top = None;
            for y in (y0..=y1).rev() {
                let mut hit = false;
                'outer: for z in z0..=z1 {
                    for x in x0..=x1 {
                        if self.world.get_block(x, y, z).is_solid() {
                            hit = true;
                            break 'outer;
                        }
                    }
                }
                if hit {
                    top = Some(y);
                    break;
                }
            }
            if let Some(y) = top {
                self.pos[1] = (y + 1) as f32;
                self.vel_y = 0.0;
                self.on_ground = true;
            }
            return;
        }
        // 足底下方一小段距离内有实心块即为有支撑；否则失地，同 tick 起下落。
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

        // 模式切换 / 朝向旋转只处理一次上升沿
        if self.input.just_pressed(Action::ToggleSliceMode) {
            let m = match self.camera.mode {
                SliceMode::Horizontal => SliceMode::Vertical,
                SliceMode::Vertical => SliceMode::Horizontal,
            };
            self.camera.set_mode(m);
        }
        // R 旋转：按方位逆时针换到下一个相机侧（南 → 西 → 北 → 东 → 南）。
        if self.input.just_pressed(Action::RotateFacing) {
            self.camera.facing = match self.camera.facing {
                Facing::South => Facing::West,
                Facing::West => Facing::North,
                Facing::North => Facing::East,
                Facing::East => Facing::South,
            };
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
        // F/G 键挖放与鼠标点击走同一条 reach 检查路径
        if self.input.is_down(Action::Mine) {
            let (sx, sy) = self.mouse_cell.unwrap_or((VIEW_HALF_W, VIEW_HALF_H));
            self.mine_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        }
        if self.input.is_down(Action::Place) {
            let (sx, sy) = self.mouse_cell.unwrap_or((VIEW_HALF_W, VIEW_HALF_H));
            self.place_screen_cell(sx, sy, VIEW_HALF_W, VIEW_HALF_H);
        }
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

    /// 足底下方是否有实心支撑（独立于身体碰撞，避免挖空脚下仍被吸附回原高度）。
    fn has_foot_support(&self) -> bool {
        self.collides(self.pos[0], self.pos[1] - 0.25, self.pos[2])
    }

    /// 重力一步：先扣速度再探测落点；脚下支撑消失时立即由静止转为下落。
    fn apply_gravity(&mut self, dt: f32) {
        self.vel_y = (self.vel_y - GRAVITY * dt).max(TERMINAL_VY);
        let target_y = self.pos[1] + self.vel_y * dt;
        if self.vel_y <= 0.0 {
            // 下落：按实际扫过的高度区间找足底落点，避免实体块未落在 ny.floor() 而穿地。
            let x0 = (self.pos[0] - PLAYER_HALF_W).floor() as i32;
            let x1 = (self.pos[0] + PLAYER_HALF_W).ceil() as i32 - 1;
            let z0 = (self.pos[2] - PLAYER_HALF_W).floor() as i32;
            let z1 = (self.pos[2] + PLAYER_HALF_W).ceil() as i32 - 1;
            let top_y = self.pos[1].ceil() as i32;
            let bottom_y = target_y.floor() as i32 - 1;
            let mut found = None;
            for y in (bottom_y..=top_y).rev() {
                // 只有方块顶面位于 (target_y, pos[1]] 区间内才构成落点；y+1 必须高于落点。
                if (y + 1) as f32 > self.pos[1] + 0.001 || (y + 1) as f32 <= target_y {
                    continue;
                }
                let mut hit = false;
                'outer: for z in z0..=z1 {
                    for x in x0..=x1 {
                        if self.world.get_block(x, y, z).is_solid() {
                            hit = true;
                            break 'outer;
                        }
                    }
                }
                if hit {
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
    /// 水平面：该列从天空向下第一命中块；垂面：沿视深从相机侧向世界内部第一命中块。
    /// 整条射线都没有命中（纯空气格）时退回 `plane_to_world`：水平为天空顶参考格，
    /// 垂直为相机侧边界参考格（都不在可操作范围内，挖/放会被 reach 拒绝）。
    pub fn target_from_screen_cell(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 3] {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        match self.camera.sample(&self.world, u, v) {
            Some(s) => s.world_pos,
            None => self.camera.plane_to_world(u, v),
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
        if !self.inventory.consume_selected(block, 1) {
            self.reject_action(ActionRejectReason::NoItem);
            return false;
        }
        self.world.set_block(pos[0], pos[1], pos[2], block);
        self.refresh_ground_after_edit(platform::SIM_DT_NS as f32 / 1_000_000_000.0);
        self.last_target = Some(pos);
        true
    }

    /// 挖掘屏幕格子。
    pub fn mine_screen_cell(&mut self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> BlockId {
        let pos = self.target_from_screen_cell(sx, sy, half_w, half_h);
        self.mine_at(pos)
    }

    /// 在屏幕高亮格放置方块：以该格投影第一命中块 `sample.world_pos` 为基准，放到它正上方
    /// （两种模式一致；无命中时退回 `plane_to_world` 参考格）。是否允许取决于 `place_at` 的
    /// reach / 占用 / 玩家重叠检查。
    pub fn place_screen_cell(&mut self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> bool {
        let [u, v] = self.camera.screen_cell_to_plane(sx, sy, half_w, half_h);
        let plane = self.camera.plane_to_world(u, v);
        let sample = self.camera.sample(&self.world, u, v);
        let base = sample.map(|s| s.world_pos).unwrap_or(plane);
        let above_base = [base[0], base[1] + 1, base[2]];
        self.inventory.refill_selected_from_backpack();
        let block = self.inventory.selected_block();
        self.place_at(above_base, block)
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
    fn horizontal_view_is_top_down_and_ignores_player_height_and_slice_keys() {
        let mut g = ground_game();
        // 玩家在 y=6：其正上方 (0,8,0) 有屋顶（像在山洞里），俯视仍应看到该列最高可见块（屋顶），
        // 而不是玩家所在平面或剖面；远处 (3,0) 列有高柱（顶部树叶在 y=12）。
        g.world.set_block(0, 8, 0, BlockId::Stone);
        for y in 6..=11 {
            g.world.set_block(3, y, 0, BlockId::Wood);
        }
        g.world.set_block(3, 12, 0, BlockId::Leaves);
        g.camera.sync_to_player();
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 8, 0], "roof above player is the topmost visible block");
        // 高柱列：从天空向下第一命中是柱顶树叶，而不是柱脚地面
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 12, 0]
        );
        // 玩家钻到地下：画面/目标完全不变，cave_mode 只是提示
        g.pos = [0.5, 1.0, 0.5];
        g.camera.player = [0, 1, 0];
        g.camera.sync_to_player();
        g.tick();
        assert!(g.camera.cave_mode && g.camera.in_cave(), "roof overhead is only a hint");
        assert_eq!(g.camera.center, [0, 0]);
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 8, 0]);
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 12, 0]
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
        assert_eq!(g.target_from_screen_cell(VIEW_HALF_W, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), [0, 8, 0]);
        assert_eq!(
            g.target_from_screen_cell(VIEW_HALF_W + 3, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H),
            [3, 12, 0]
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
    fn placing_solid_block_inside_player_depenetrates_upward() {
        let mut g = ground_game();
        settle(&mut g);
        // place_at 拒绝与 AABB 重叠的实心放置；但流式/生成产生重叠时，
        // 挖掉脚下再恢复支撑可把玩家安全抬回地面，不卡入方块。
        assert!(!g.place_at([0, 6, 0], BlockId::Stone));
        g.mine_at([0, 5, 0]);
        g.mine_at([0, 5, 1]);
        g.world.set_block(0, 6, 0, BlockId::Stone);
        g.refresh_ground_after_edit(platform::SIM_DT_NS as f32 / 1_000_000_000.0);
        assert_eq!(g.pos[1], 7.0);
        assert!(g.on_ground);
        assert!(!g.collides(g.pos[0], g.pos[1], g.pos[2]));
    }

    #[test]
    fn screen_cell_mine_and_place_are_identical_in_both_modes_and_facings() {
        const HW: i32 = 30;
        const HH: i32 = 18;
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
                let mut g = ground_game();
                g.camera.facing = facing;
                g.camera.set_mode(mode);
                // 两种模式都取屏幕中心附近、玩家 3 格操作半径内的可见格。
                // 水平：屏幕格 (HW, HH) 对应列 (0,0)，俯视命中顶层石头 y=5；
                // 垂直：屏幕中心 v 对齐 headroom y+2=8，即世界 y=6（玩家头部高度），
                // 该高度在纯空气地面上无命中，因此先在玩家身侧放一块石头作为第一命中块。
                let (sx, sy) = (HW, HH);
                let (target, expect_y) = match mode {
                    SliceMode::Horizontal => (g.target_from_screen_cell(sx, sy, HW, HH), 5),
                    SliceMode::Vertical => {
                        // 垂直投影：屏幕中心 (HW,HH) 对应 u=0、v=-8 即世界 y=8（玩家头 y=6+2 之上 2 格）。
                        // 在玩家所在深度放一块石头（成为第一命中），并在其身后 2 格再放一块（挖掉近块后的新命中）。
                        let far = match facing {
                            Facing::South => [0, 8, -2],
                            Facing::North => [0, 8, 2],
                            Facing::East => [-2, 8, 0],
                            Facing::West => [2, 8, 0],
                        };
                        g.world.set_block(far[0], far[1], far[2], BlockId::Stone);
                        g.world.set_block(0, 8, 0, BlockId::Stone);
                        ([0, 8, 0], 8)
                    }
                };
                assert_eq!(g.target_from_screen_cell(sx, sy, HW, HH), target, "{mode:?} {facing:?}");
                assert_eq!(target[1], expect_y, "{mode:?} {facing:?}: target at expected height");
                g.world.set_block(target[0], target[1], target[2], BlockId::Stone);
                let mined = g.mine_screen_cell(sx, sy, HW, HH);
                assert_eq!(mined, BlockId::Stone);
                assert_eq!(g.last_target, Some(target));
                assert_eq!(g.world.get_block(target[0], target[1], target[2]), BlockId::Air);
                // 挖掉命中块后，右键放到当前投影第一命中块的正上方：
                // 水平投影落到下一层 y=4，放在 y=5 还原地面；
                // 垂直投影沿同一射线落到更远一列的 y=5 地面，放在那一列上方 y=6。
                let base_after = g.target_from_screen_cell(sx, sy, HW, HH);
                let expected_place = [base_after[0], base_after[1] + 1, base_after[2]];
                g.world.set_block(expected_place[0], expected_place[1], expected_place[2], BlockId::Air);
                g.inventory.hotbar[g.inventory.selected] = ItemStack::new(BlockId::Stone, 1);
                let placed = g.place_screen_cell(sx, sy, HW, HH);
                assert!(placed, "{mode:?} {facing:?}: target={target:?} expected_place={expected_place:?} after_target={:?} hotbar={:?}",
                    g.target_from_screen_cell(sx, sy, HW, HH), g.inventory.hotbar[g.inventory.selected]);
                assert_eq!(
                    g.world.get_block(expected_place[0], expected_place[1], expected_place[2]),
                    BlockId::Stone,
                    "{mode:?} {facing:?}: target={target:?} expected_place={expected_place:?}"
                );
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
        g.world.set_block(4, 9, 4, BlockId::Plank); // 悬空木板：水平俯视取最高可见块
        g.world.set_block(4, 5, 4, BlockId::Cobble);
        g.camera.sync_to_player();
        let base = g.target_from_screen_cell(HW + 4, HH + 4, HW, HH);
        assert_eq!(base, [4, 9, 4], "top-down target is the topmost visible block");
        assert_eq!(g.world.get_block(base[0], base[1], base[2]), BlockId::Plank);
        // 玩家沉到地下或升到高空，同一屏幕格仍是同一最高可见块
        for y in [1, 20] {
            g.camera.player = [0, y, 0];
            g.camera.sync_to_player();
            g.camera.update_cave_mode(&g.world);
            assert_eq!(g.target_from_screen_cell(HW + 4, HH + 4, HW, HH), [4, 9, 4], "player y={y}");
        }

        // 垂面：从相机侧向内扫描，取该射线第一命中块；近处实体挡住远处实体
        let mut g2 = ground_game();
        g2.camera.set_mode(SliceMode::Vertical);
        g2.camera.facing = Facing::North; // 相机在北侧 (−Z) 向南 (+Z) 看
        g2.camera.sync_to_player();
        for z in -64..=64 {
            g2.world.set_block(3, 7, z, BlockId::Air);
        }
        g2.world.set_block(3, 7, 3, BlockId::Stone);
        let [u, v] = g2.camera.world_to_plane(3, 7, 3).unwrap();
        let [sx, sy] = g2.camera.plane_to_screen_cell(u, v, HW, HH);
        assert_eq!(g2.target_from_screen_cell(sx, sy, HW, HH), [3, 7, 3], "empty ray reaches the far stone");
        // 在相机与远处石头之间再放一块：选中格变为更近的那块
        g2.world.set_block(3, 7, -5, BlockId::Cobble);
        assert_eq!(g2.target_from_screen_cell(sx, sy, HW, HH), [3, 7, -5], "nearer block hides the far one");
    }

    fn hotbar_snapshot(g: &Game) -> Vec<(BlockId, u16)> {
        g.inventory.hotbar.iter().map(|s| (s.block, s.count)).collect()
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
            // 近处屏幕格（偏移 2 格，玩家头附近）：命中块在 3 格操作半径内，可挖
            let near_sx = VIEW_HALF_W + 2;
            let near_pos = g.target_from_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
            if mode == SliceMode::Vertical {
                // 垂直投影：屏幕中心行 v 对应世界 y=8（玩家头 6+2），先在该高度放石头作为第一命中
                let side = match g.camera.facing {
                    Facing::South | Facing::North => [near_pos[0], 8, 0],
                    Facing::East | Facing::West => [0, 8, near_pos[2]],
                };
                g.world.set_block(side[0], side[1], side[2], BlockId::Stone);
                let near_pos = g.target_from_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H);
                assert!(g.in_reach(near_pos), "{mode:?} near hit {near_pos:?} should be in reach");
                assert_eq!(g.mine_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), BlockId::Stone);
                assert!(!g.last_action_rejected);
            } else {
                g.world.set_block(near_pos[0], near_pos[1], near_pos[2], BlockId::Stone);
                assert!(g.in_reach(near_pos), "{mode:?} near hit {near_pos:?} should be in reach");
                assert_eq!(g.mine_screen_cell(near_sx, VIEW_HALF_H, VIEW_HALF_W, VIEW_HALF_H), BlockId::Stone);
                assert!(!g.last_action_rejected);
            }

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
