//! 切片投影：3D 世界坐标 <-> 2D 屏幕格坐标的唯一换算层。
//! 重力恒为 -Y，不随模式改变。
//!
//! 两种视图都是从世界外侧向内看的「有向正交投影」，投影平面**以玩家为起点**：
//!
//! * 水平模式（俯视，D1/D3）：投影平面与操作平面合一，是玩家**当前所在格层**
//!   `y_plane = y_op = player[1]`（玩家一格高，只占这一层）。整片平面贯穿所有屏幕列：
//!   对每一列从 `y_plane` 向下（−Y，远离天空相机）扫描到 y = 0，取第一个**可见命中块**
//!   （`is_projection_hit`，即 `id != BlockId::Air`）。高于本层的方块（树冠、洞顶、玩家
//!   地下时的地表）不显示、不遮挡；玩家碰撞体就在本层。脚下地面通常在 `y = player[1] - 1`，
//!   即 `depth = 1`（非本层，按 OFF_PLANE_SHADE 压暗）。
//!   `depth = y_plane - hit_y`（0 = 正好在本层，按材质原色 + 倒角绘制）。
//!
//! * 垂直模式（侧视）：相机悬在命名方位那一侧的世界之外，朝世界内部水平看。
//!
//!   | 朝向  | 相机所在侧  | 视线方向 | 屏幕 u（向右为 +u） | 屏幕 v |
//!   |-------|-------------|----------|---------------------|--------|
//!   | South | +Z 侧（南） | -Z       | u = +x              | v = -y |
//!   | West  | -X 侧（西） | +X       | u = +z              | v = -y |
//!
//!   投影平面是玩家所在**深度层**（South 取 `z = player[2]`，West 取 `x = player[0]`）。
//!   每个屏幕格 (u, v) 对应一条与视深轴平行的射线（世界 y = -v）：
//!   从平面层起向世界内部（远离相机方向）最多扫 `VERTICAL_SCAN_DEPTH`（64）层，
//!   取第一个实体块。相机与玩家平面之间的方块不显示。`depth` = 离平面层的层数
//!   （0 = 平面层，即被剖开的方块）。
//!
//! 射线命中判定是 `id != BlockId::Air`：水、梯子、树苗、浆果丛虽不参与物理碰撞
//! （`!is_solid()`），但都是可见、可挖、带雾化的命中目标；仅空气透明穿过。
//! 平面阻挡与剖开层（`depth == 0`）仍只认 `is_solid()`，因此水不挡路、不画黑底亮边。
//! 树叶、基岩、矿石等是实体块。
//!
//! 相机 `center` 始终跟随玩家：水平为 [px, pz]；垂直为玩家头部 `(px, py+2, pz)` 的平面
//! 投影 `[u, -(py+2)]`，因此玩家足底恒在屏幕中心下方 2 格。
//!
//! 两种模式都没有 `cutaway_*` 剖切面：`cave_mode` 仅作「玩家头顶是否有遮挡」的提示信息
//! （HUD/截图命名），不改变任何采样结果。

use core_world::{BlockId, VoxelWorld};

/// 俯视洞穴提示的扫描上界（含）：世界地形只生成到 y <= 31，天空从更高处向下看。
/// 仅用于 `cave_mode` 提示；实际采样从脚下支撑层 `y_plane` 向下到 0，不再从这里起步。
pub const TOP_DOWN_SEARCH_TOP: i32 = 48;

/// 垂直（侧视）投影从玩家深度层起向世界内部最多扫描的层数（含平面层本身）。
/// 已加载区块半径 2：水平方向最远覆盖玩家 ±47 格，64 足够覆盖视距并留有余量。
pub const VERTICAL_SCAN_DEPTH: i32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// 水平面：从玩家脚下支撑层向 -Y 俯视，取该层及以下每列的第一个可见块
    Horizontal,
    /// 垂面：从玩家深度层向世界内部水平看，取该层及以内的第一个实体块（XY 或 ZY 平面）
    Vertical,
}

/// 侧向投影的相机方位：只保留两种，相机位于所命名的那一侧，朝世界内部看。
/// South = 相机在南侧(+Z)向北看（视线 -Z，`u=+x, v=-y`）；
/// West = 西侧(-X)向东看（视线 +X，`u=+z, v=-y`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    South,
    West,
}

impl Facing {
    /// `R` 键旋转辅助：在 South 与 West 之间来回切换。
    #[inline]
    pub const fn next_facing(self) -> Facing {
        match self {
            Facing::South => Facing::West,
            Facing::West => Facing::South,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SliceCamera {
    pub mode: SliceMode,
    pub facing: Facing,
    /// 玩家世界位置（格坐标，足底）
    pub player: [i32; 3],
    /// 屏幕中心对应的平面格坐标（整数格，恒为 `center_f` 的 floor）：水平 = [px, pz]；
    /// 垂直 = [u_axis, floor(-py + 0.5)]（玩家身体中心所在格带，旧头部锚点已取消）
    pub center: [i32; 2],
    /// 屏幕中心的连续平面坐标（浮点）：跟随玩家连续位置，渲染/拾取换算用它避免
    /// 玩家在格内移动时的整格步进抖动。`center` 恒为其 floor（屏幕格 sx 覆盖平面区间
    /// `[center_f + sx - half_w, +1)`，其整数格 = floor(center_f) + 偏移）。
    pub center_f: [f32; 2],
    /// 玩家头顶是否被不透明方块覆盖（地下 / 山洞 / 建筑内），仅作提示信息。
    /// 仅在水平模式结合世界数据更新；垂面模式恒为 false。不改变任何采样结果。
    pub cave_mode: bool,
}

impl SliceCamera {
    pub fn new(mode: SliceMode, player: [i32; 3]) -> Self {
        let mut cam = Self {
            mode,
            facing: Facing::South,
            player,
            center: [player[0], player[2]],
            center_f: [player[0] as f32, player[2] as f32],
            cave_mode: false,
        };
        cam.sync_to_player();
        cam
    }

    /// 切换模式时保持玩家居中（水平 [px,pz]；垂直玩家头部投影），不产生跳变。
    // 水平与垂直的相机中心语义不变：D1 只下移水平投影/扫描起点，不改屏幕居中。
    pub fn set_mode(&mut self, mode: SliceMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.sync_to_player();
    }

    /// 相机中心跟随玩家（整数格近似：直接取整数格坐标，等价于格内无小数偏移）；
    /// `facing` 改变后也应调用。与 `sync_to_player_f` 同一锚点语义（水平=玩家所在格、
    /// 垂直=玩家身体中心），只是输入只有整数格——`tick` 等有连续位置的调用方应优先用
    /// `sync_to_player_f`，否则格内小数位置会丢失、画面整格跳。
    pub fn sync_to_player(&mut self) {
        let p = self.player;
        self.sync_to_player_f([p[0] as f32, p[1] as f32, p[2] as f32]);
    }

    /// 连续相机（2027-01-02 反馈）：直接以玩家连续浮点位置为锚，每 tick 无整格吸附。
    /// * 水平：中心 = `[pos[0], pos[2]]`（玩家碰撞块中心，恒在屏幕正中）；
    /// * 垂直：中心 = `[axis, -pos[1] + 0.5]` —— 玩家矩形 v 区间为 [-py, -py+H]
    ///   （离散格带约定，见 render_wgpu 第 6 步注释），其中心 v = -py + 0.5，
    ///   以此为屏幕中心即玩家身体严格居中；旧「头部余量 +2」锚点取消。
    /// `center`（i32）写为 `center_f` 的 **floor**：屏幕格 sx 覆盖平面区间
    /// [center_f + sx - half_w, +1)，其整数格 = floor(center_f) + 偏移；
    /// 用 round 会在半格锚点（如 pos.x=0.5）时整体偏一格，导致拾取/交互与画面错位。
    pub fn sync_to_player_f(&mut self, pos: [f32; 3]) {
        match self.mode {
            SliceMode::Horizontal => {
                self.center_f = [pos[0], pos[2]];
            }
            SliceMode::Vertical => {
                let axis = match self.facing {
                    Facing::South => pos[0],
                    Facing::West => pos[2],
                };
                self.center_f = [axis, -pos[1] + 0.5];
            }
        }
        self.center = [self.center_f[0].floor() as i32, self.center_f[1].floor() as i32];
        self.cave_mode = false;
    }

    /// 水平俯视的投影平面层（第九轮 D3）：玩家身体所在格层 `player[1]`
    /// （`player[1]` 是足底格坐标，玩家一格高只占这一层）。
    /// 与 `operation_plane_y()` 水平模式一致；脚下地面在 `depth = 1`（非本层）。
    #[inline]
    pub fn horizontal_plane_y(&self) -> i32 {
        self.player[1]
    }

    /// 平面操作（D2/D3）所在层：玩家当前格层 `player[1]`（水平与垂直统一）。
    #[inline]
    pub fn operation_plane_y(&self) -> i32 {
        self.player[1]
    }

    /// 垂直侧视的投影平面层：玩家所在深度（South 为 z，West 为 x）。
    #[inline]
    pub fn vertical_plane_t(&self) -> i32 {
        match self.facing {
            Facing::South => self.player[2],
            Facing::West => self.player[0],
        }
    }

    /// 目标世界格是否位于「本平面」（D2/D3）：
    /// 水平为本层 `y == operation_plane_y()`（玩家所在格层，与水平投影平面同层）；
    /// 垂直为玩家所在深度层（South `z == player[2]`、West `x == player[0]`），不限 y。
    #[inline]
    pub fn is_in_operation_plane(&self, pos: [i32; 3]) -> bool {
        match self.mode {
            SliceMode::Horizontal => pos[1] == self.operation_plane_y(),
            SliceMode::Vertical => match self.facing {
                Facing::South => pos[2] == self.player[2],
                Facing::West => pos[0] == self.player[0],
            },
        }
    }

    /// 屏幕平面格 (u, v) 对应的「本平面」世界格（D2 Shift 放置目标）：
    /// 水平 `[u, operation_plane_y(), v]`；
    /// 垂直 South `[u, -v, player[2]]`、West `[player[0], -v, u]`。
    /// 与 `plane_to_world` 在水平模式返回同一格（D1 投影层与操作层合一）。
    #[inline]
    pub fn plane_cell_from_plane_coord(&self, u: i32, v: i32) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [u, self.operation_plane_y(), v],
            SliceMode::Vertical => match self.facing {
                Facing::South => [u, -v, self.player[2]],
                Facing::West => [self.player[0], -v, u],
            },
        }
    }

    /// 射线「命中」判定（俯视与侧视共用）：非空气即命中（`id != BlockId::Air`）。
    /// 水、梯子、树苗、浆果丛虽非实体（`!is_solid()`），仍可见、带雾化；
    /// 第十一轮起水不可挖，交互改用 [`SliceCamera::sample_interaction`] 透水命中；
    /// 剖开层与平面阻挡另行只认 `is_solid()`。
    #[inline]
    pub fn is_projection_hit(id: BlockId) -> bool {
        id != BlockId::Air
    }

    /// 交互采样：投影射线穿透水，返回第一个非空气且非水的方块。
    /// 渲染仍用 `sample`（水面 0.65 半透明可见），交互（挖掘/选中/放置依据）据此
    /// 「对水操作视作透过水操作投影到的下一个方块」。
    #[inline]
    pub fn is_interaction_hit(id: BlockId) -> bool {
        id != BlockId::Air && id != BlockId::Water
    }

    /// 该方块是否构成「头顶遮挡」：不透明方块（不含水、梯子、树苗）。
    #[inline]
    pub fn is_cave_roof(id: BlockId) -> bool {
        id.is_opaque()
    }

    /// 从玩家头顶上方到天空检查是否存在遮挡方块，更新 `cave_mode`（纯提示，不影响采样）。
    pub fn update_cave_mode(&mut self, world: &VoxelWorld) {
        if self.mode != SliceMode::Horizontal {
            self.cave_mode = false;
            return;
        }
        let [px, py, pz] = self.player;
        self.cave_mode = (py + 2..=TOP_DOWN_SEARCH_TOP)
            .any(|y| Self::is_cave_roof(world.get_block(px, y, pz)));
    }

    /// 只读查询：玩家当前是否处于「头顶有遮挡」状态（仅水平模式可能为 true）。
    #[inline]
    pub fn in_cave(&self) -> bool {
        self.cave_mode && self.mode == SliceMode::Horizontal
    }

    /// 水平模式单列 (x,z) 的命中方块：从本层 `y_plane = player[1]`（D3）
    /// 向下扫描到 y = 0，返回第一个非空气块的 (y, BlockId)。
    /// 该层以上的方块不参与。仅水平模式有效。
    /// 统一供 `sample` 与交互使用，保证「所见即所挖」。
    pub fn visible_block_in_column(
        &self,
        world: &VoxelWorld,
        x: i32,
        z: i32,
    ) -> Option<(i32, BlockId)> {
        if self.mode != SliceMode::Horizontal {
            return None;
        }
        let y_plane = self.horizontal_plane_y();
        if y_plane < 0 {
            return None;
        }
        (0..=y_plane).rev().find_map(|y| {
            let id = world.get_block(x, y, z);
            Self::is_projection_hit(id).then_some((y, id))
        })
    }

    /// 垂直投影的视深扫描参数：(平面层深度坐标, 向世界内部的步进 ±1)。
    /// 第 i 层（i = 0 为平面层本身）位于 `t_plane + step * i`，i ∈ [0, VERTICAL_SCAN_DEPTH)。
    fn vertical_scan(&self) -> (i32, i32) {
        let t_plane = self.vertical_plane_t();
        let toward_camera = match self.facing {
            Facing::South => 1,  // 相机在 +Z 侧
            Facing::West => -1, // 相机在 -X 侧
        };
        (t_plane, -toward_camera)
    }

    /// 垂直投影第 i 层（i = 0 为玩家深度层，越大越深入世界内部）对应的 3D 世界格。
    /// 屏幕列由 u 决定，高度 y = -v 已由调用方换算。
    pub fn vertical_cell(&self, u: i32, y: i32, i: i32) -> [i32; 3] {
        let (t_plane, step) = self.vertical_scan();
        let t = t_plane + step * i;
        match self.facing {
            Facing::South => [u, y, t],
            Facing::West => [t, y, u],
        }
    }

    /// 平面格 (u,v) 对应的世界格（不一定是实体块）：
    /// * HORIZONTAL：本层（玩家所在格层 `player[1]`）上的格 `[u, y_plane, v]`；
    /// * VERTICAL：玩家深度层（平面层）上的格——
    ///   South `[u, -v, pz]`、West `[px, -v, u]`。
    /// 实际可见的命中块请用 `sample(world, u, v)`。
    pub fn plane_to_world(&self, u: i32, v: i32) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [u, self.horizontal_plane_y(), v],
            SliceMode::Vertical => self.vertical_cell(u, -v, 0),
        }
    }

    /// 世界坐标 -> 平面格 (u,v)。两种投影都是沿视轴的正交投影，恒返回 Some：
    /// * HORIZONTAL：`[x, z]`（任意高度都落到同一列）；
    /// * VERTICAL：South `[x, -y]`、West `[z, -y]`。
    /// 不要求点位于某个切片层；保留 `Option` 仅为兼容既有调用方。
    pub fn world_to_plane(&self, x: i32, y: i32, z: i32) -> Option<[i32; 2]> {
        Some(match self.mode {
            SliceMode::Horizontal => [x, z],
            SliceMode::Vertical => match self.facing {
                Facing::South => [x, -y],
                Facing::West => [z, -y],
            },
        })
    }

    /// 该世界格相对投影平面层的纵深：
    /// 水平 = `y_plane - y`（平面层及以下 ≥ 0）；垂直 = 离平面层向世界内部的层数
    /// （0 = 平面层；相机与平面之间的方块为负）。
    pub fn ray_depth(&self, pos: [i32; 3]) -> i32 {
        match self.mode {
            SliceMode::Horizontal => self.horizontal_plane_y() - pos[1],
            SliceMode::Vertical => {
                let (t_plane, step) = self.vertical_scan();
                let t = match self.facing {
                    Facing::South => pos[2],
                    Facing::West => pos[0],
                };
                (t - t_plane) * step
            }
        }
    }

    /// 沿视线朝相机方向走一步的单位格向量（`ray_depth` 恰好减 1）。
    /// 右键放置新方块时用它把方块放在「命中块与相机之间的紧邻格」：新块投影后仍落在
    /// 同一个屏幕格（高亮格）里。
    /// * 水平俯视：相机在天空，朝相机 = +Y，即命中块正上方一格；
    /// * 垂直侧视：朝相机 = 相机所在方位那一侧（South +Z / West -X）。
    pub fn toward_camera_step(&self) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [0, 1, 0],
            SliceMode::Vertical => match self.facing {
                Facing::South => [0, 0, 1],
                Facing::West => [-1, 0, 0],
            },
        }
    }

    /// 屏幕格坐标（相机中心在左上是偏移的）-> 平面格坐标。
    pub fn screen_cell_to_plane(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 2] {
        [self.center[0] + sx - half_w, self.center[1] + sy - half_h]
    }

    /// 连续版本：屏幕格坐标 -> 平面格连续坐标（相机中心取 `center_f`）。
    /// 玩家在格内移动时相机平滑跟随；渲染层与玩家标记用这套换算避免整格步进。
    pub fn screen_cell_to_plane_f(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [f32; 2] {
        [self.center_f[0] + (sx - half_w) as f32, self.center_f[1] + (sy - half_h) as f32]
    }

    pub fn plane_to_screen_cell(&self, u: i32, v: i32, half_w: i32, half_h: i32) -> [i32; 2] {
        [u - self.center[0] + half_w, v - self.center[1] + half_h]
    }

    /// 连续版本：平面连续坐标 -> 屏幕格坐标（浮点格位置；0..view 宽内，可为负）。
    pub fn plane_to_screen_cell_f(&self, u: f32, v: f32, half_w: i32, half_h: i32) -> [f32; 2] {
        [u - self.center_f[0] + half_w as f32, v - self.center_f[1] + half_h as f32]
    }

    /// 物理像素（相对视口左上角）-> 屏幕格坐标。
    /// 与 render_wgpu::FrameBuffer 的 `sx * TILE_PX` 绘制规则互逆，并做边界钳制。
    /// 视口不是整格倍数时，先按 `half_w*2 * TILE_PX` 居中留出左右/上下边距，
    /// 使鼠标格与 draw_slice_with_marker 的格坐标完全对齐。
    pub fn pixel_to_screen_cell(
        &self,
        px: f64,
        py: f64,
        view_w: u32,
        view_h: u32,
        tile_px: u32,
        half_w: i32,
        half_h: i32,
    ) -> [i32; 2] {
        let tile = tile_px.max(1) as f64;
        let max_x = (half_w * 2 - 1).max(0);
        let max_y = (half_h * 2 - 1).max(0);
        let off_x = ((view_w as f64 - (max_x + 1) as f64 * tile).max(0.0) / 2.0).floor();
        let off_y = ((view_h as f64 - (max_y + 1) as f64 * tile).max(0.0) / 2.0).floor();
        let sx = ((px - off_x) / tile).floor() as i32;
        let sy = ((py - off_y) / tile).floor() as i32;
        let cap_x = (view_w as f64 / tile).floor() as i32 - 1;
        let cap_y = (view_h as f64 / tile).floor() as i32 - 1;
        [sx.clamp(0, cap_x), sy.clamp(0, cap_y)]
    }

    /// 采样一个屏幕格对应的可见块（真正的投影命中）：
    /// * 水平：从玩家脚下支撑层 `y_plane` 向下到 0 的第一个非空气块，顶面图集 `atlas_tile(true)`，
    ///   `depth = y_plane - hit_y`；
    /// * 垂直：从玩家深度层向世界内部最多 `VERTICAL_SCAN_DEPTH` 层的第一个非空气块，
    ///   侧面图集 `atlas_tile(false)`，`depth` = 离平面层的层数（0 = 平面层）。
    /// `dim = depth > 0`（位于平面层之后）。`Sample::sky_light` 读取该命中格的天光亮度
    /// (`world.sky_light_cached`)，调用方须先确保 `world` 的天光缓存已刷新。
    /// 整条射线都没有命中时返回 None。
    pub fn sample(&self, world: &mut VoxelWorld, u: i32, v: i32) -> Option<Sample> {
        match self.mode {
            SliceMode::Horizontal => {
                let y_plane = self.horizontal_plane_y();
                let (y, id) = self.visible_block_in_column(world, u, v)?;
                let depth = y_plane - y;
                let sky_light = world.sky_light(u, y, v);
                Some(Sample {
                    tile: id.atlas_tile(true),
                    dim: depth > 0,
                    depth,
                    world_pos: [u, y, v],
                    block: id,
                    sky_light,
                })
            }
            SliceMode::Vertical => {
                let y = -v;
                for i in 0..VERTICAL_SCAN_DEPTH {
                    let pos = self.vertical_cell(u, y, i);
                    let id = world.get_block(pos[0], pos[1], pos[2]);
                    if Self::is_projection_hit(id) {
                        let sky_light = world.sky_light(pos[0], pos[1], pos[2]);
                        return Some(Sample {
                            tile: id.atlas_tile(false),
                            dim: i > 0,
                            depth: i,
                            world_pos: pos,
                            block: id,
                            sky_light,
                        });
                    }
                }
                None
            }
        }
    }

    /// 交互用的投影采样：与 `sample` 同源，但跳过水面，命中投影射线上下一个非水方块。
    /// `hit` 为 None 时表示整条射线只有水/空气，无可挖目标。
    pub fn sample_interaction(&self, world: &mut VoxelWorld, u: i32, v: i32) -> Option<Sample> {
        match self.mode {
            SliceMode::Horizontal => {
                let y_plane = self.horizontal_plane_y();
                if y_plane < 0 {
                    return None;
                }
                (0..=y_plane).rev().find_map(|y| {
                    let id = world.get_block(u, y, v);
                    if !Self::is_interaction_hit(id) {
                        return None;
                    }
                    Some(Sample {
                        tile: id.atlas_tile(true),
                        dim: y_plane > y,
                        depth: y_plane - y,
                        world_pos: [u, y, v],
                        block: id,
                        sky_light: world.sky_light(u, y, v),
                    })
                })
            }
            SliceMode::Vertical => {
                let y = -v;
                for i in 0..VERTICAL_SCAN_DEPTH {
                    let pos = self.vertical_cell(u, y, i);
                    let id = world.get_block(pos[0], pos[1], pos[2]);
                    if Self::is_interaction_hit(id) {
                        let sky_light = world.sky_light(pos[0], pos[1], pos[2]);
                        return Some(Sample {
                            tile: id.atlas_tile(false),
                            dim: i > 0,
                            depth: i,
                            world_pos: pos,
                            block: id,
                            sky_light,
                        });
                    }
                }
                None
            }
        }
    }
}

/// 一个屏幕格的投影命中结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// 图集 tile：水平取顶面（`atlas_tile(true)`），垂直取侧面（`atlas_tile(false)`）
    pub tile: u16,
    /// 是否位于投影平面层之后（`depth > 0`）。平面层上的命中是「被剖开的方块」。
    pub dim: bool,
    /// 纵深：命中块所在层与玩家投影平面的层数差（0 = 平面层，越大越远）。
    pub depth: i32,
    /// 命中方块的真实世界坐标
    pub world_pos: [i32; 3],
    pub block: BlockId,
    /// 命中格天光亮度 0..=15（MC 式 BFS；用于渲染亮度调制）。
    pub sky_light: u8,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用独立暴力扫描：俯视，从脚下支撑层向下第一命中（非空气块）。
    fn brute_horizontal(world: &VoxelWorld, cam: &SliceCamera, x: i32, z: i32) -> Option<(i32, BlockId)> {
        let y_plane = cam.horizontal_plane_y();
        (0..=y_plane).rev().find_map(|y| {
            let id = world.get_block(x, y, z);
            SliceCamera::is_projection_hit(id).then_some((y, id))
        })
    }

    /// 测试用独立暴力扫描：垂直，从玩家深度层向世界内部逐层找第一命中（实体块）。
    fn brute_vertical(world: &VoxelWorld, cam: &SliceCamera, u: i32, v: i32) -> Option<[i32; 3]> {
        let y = -v;
        let d = VERTICAL_SCAN_DEPTH;
        let [px, _, pz] = cam.player;
        let hit = |p: [i32; 3]| SliceCamera::is_projection_hit(world.get_block(p[0], p[1], p[2]));
        match cam.facing {
            Facing::South => (0..d).map(|i| [u, y, pz - i]).find(|p| hit(*p)),
            Facing::West => (0..d).map(|i| [px + i, y, u]).find(|p| hit(*p)),
        }
    }

    /// 简单确定性伪随机，用于构造合成的 3D 世界。
    fn hash3(x: i32, y: i32, z: i32) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
            ^ (y as u32).wrapping_mul(0x85EB_CA6B)
            ^ (z as u32).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        h
    }

    fn synthetic_world() -> VoxelWorld {
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                for y in 0..=12 {
                    let id = match hash3(x, y, z) % 12 {
                        0..=3 => BlockId::Stone,
                        4 => BlockId::Dirt,
                        5 => BlockId::Grass,
                        6 => BlockId::Leaves,
                        7 => BlockId::Water,
                        8 => BlockId::Ladder,
                        9 => BlockId::Sapling,
                        10 => BlockId::BerryBush,
                        _ => BlockId::Air,
                    };
                    if id != BlockId::Air {
                        world.set_block(x, y, z, id);
                    }
                }
            }
        }
        world
    }

    #[test]
    fn next_facing_toggles_between_south_and_west() {
        let mut cam = SliceCamera::new(SliceMode::Vertical, [3, 4, 5]);
        assert_eq!(cam.facing, Facing::South);
        assert_eq!(Facing::South.next_facing(), Facing::West);
        assert_eq!(Facing::West.next_facing(), Facing::South);

        // 切到 West 后相机中心 = 玩家身体中心投影 [pz, -py+0.5]（2027-01-02 反馈：
        // 玩家严格居中，旧「头部余量 +2」锚点取消），向 +X 扫视，u=+z。
        // 整数格近似：sync_to_player 以格中心 (+0.5) 为连续位置 → center = floor(-4+0.5) = -4。
        cam.facing = cam.facing.next_facing();
        cam.sync_to_player();
        assert_eq!(cam.facing, Facing::West);
        assert_eq!(cam.center, [5, -4]);
        assert_eq!(cam.vertical_plane_t(), 3);
        assert_eq!(cam.toward_camera_step(), [-1, 0, 0]);
        // West 平面 x=3、视线 +X：plane_to_world(u,v) = [3, -v, u]，u=+z、v=-y。
        assert_eq!(cam.plane_to_world(0, -5), [3, 5, 0]);
        assert_eq!(cam.world_to_plane(3, 5, 0), Some([0, -5]));
        assert_eq!(cam.world_to_plane(3 + 2, 5, 1), Some([1, -5]));
        assert_eq!(cam.ray_depth([3 + 2, 5, 1]), 2);

        // 再切回 South：中心 = [px+0.5 取整, -py+0.5 取整]，向 -Z 扫视，u=+x。
        cam.facing = cam.facing.next_facing();
        cam.sync_to_player();
        assert_eq!(cam.facing, Facing::South);
        assert_eq!(cam.center, [3, -4]);
        assert_eq!(cam.vertical_plane_t(), 5);
        assert_eq!(cam.toward_camera_step(), [0, 0, 1]);
        // South 平面 z=5、视线 -Z：plane_to_world(u,v) = [u, -v, 5]，u=+x、v=-y。
        assert_eq!(cam.plane_to_world(0, -5), [0, 5, 5]);
        assert_eq!(cam.world_to_plane(3 + 2, 5, 5 - 1), Some([5, -5]));
        assert_eq!(cam.ray_depth([3 + 2, 5, 5 - 1]), 1);
    }

    #[test]
    fn horizontal_projection_roundtrip() {
        let cam = SliceCamera::new(SliceMode::Horizontal, [10, 5, -3]);
        // 水平投影/操作平面合一 = 玩家当前格层 y = player[1] = 5（D3）
        assert_eq!(cam.horizontal_plane_y(), 5);
        assert_eq!(cam.operation_plane_y(), 5);
        let w = cam.plane_to_world(7, -2);
        assert_eq!(w, [7, 5, -2]);
        assert_eq!(cam.ray_depth(w), 0);
        assert_eq!(cam.plane_cell_from_plane_coord(7, -2), w);
        assert!(cam.is_in_operation_plane(w));
        assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([7, -2]));
        // 俯视：任意高度的世界点都投影到同一 (x,z) 格
        for y in [-40, 0, 4, 5, 6, 31, TOP_DOWN_SEARCH_TOP, 200] {
            assert_eq!(cam.world_to_plane(7, y, -2), Some([7, -2]), "y={y}");
        }
        // 水平投影与朝向无关
        for facing in [Facing::South, Facing::West] {
            let mut c = cam;
            c.facing = facing;
            c.sync_to_player();
            assert_eq!(c.center, [10, -3], "{facing:?}");
            assert_eq!(c.world_to_plane(7, 9, -2), Some([7, -2]), "{facing:?}");
            assert_eq!(c.horizontal_plane_y(), 5, "{facing:?}");
        }
    }

    #[test]
    fn top_down_starts_at_player_foot_support_layer() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 2, 5, BlockId::OreIron);
        world.set_block(3, 3, 5, BlockId::Dirt);
        world.set_block(3, 4, 5, BlockId::Grass);
        world.set_block(3, 6, 5, BlockId::Stone);
        world.set_block(3, 8, 5, BlockId::Leaves);

        // 玩家所在层 y=4 → y_plane=4（D3 玩家当前平面）：命中 y=4 的草，depth=0；
        // y=6 的石头、y=8 的树叶在本层上方，不遮挡。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Grass);
        assert_eq!(s.world_pos, [3, 4, 5]);
        assert_eq!(s.tile, BlockId::Grass.atlas_tile(true));
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
        assert_eq!(cam.visible_block_in_column(&world, 3, 5), Some((4, BlockId::Grass)));

        // 玩家所在层 y=7（该层空气）→ 向下命中 y=6 的石头，depth=1（非本层，变暗）。
        // y=8 的树叶在本层上方，不遮挡。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 7, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Stone);
        assert_eq!(s.world_pos, [3, 6, 5]);
        assert_eq!(s.depth, 1);
        assert!(s.dim);

        // 玩家所在层 y=2 → 命中 y=2 的铁矿，depth=0（本层）。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 2, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::OreIron);
        assert_eq!(s.world_pos, [3, 2, 5]);
        assert_eq!(s.depth, 0);

        // 玩家所在层 y=3 → 命中 y=3 的土，depth=0（本层）。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 3, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Dirt);
        assert_eq!(s.world_pos, [3, 3, 5]);
        assert_eq!(s.depth, 0);

        // 玩家所在层 y=0 → 全列在本层及以上为空 → 无命中，不 panic。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 0, 5]);
        assert_eq!(cam.sample(&mut world, 3, 5), None);

        // 玩家所在层 y=1 → 本层与 y=0 均为空气 → 无命中。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 1, 5]);
        assert_eq!(cam.sample(&mut world, 3, 5), None);

        // 玩家所在层 y=9（该层空气）→ 向下命中 y=8 的树叶，depth=1（非本层）。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 9, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Leaves);
        assert_eq!(s.world_pos, [3, 8, 5]);
        assert_eq!(s.depth, 1);
        assert!(s.dim);

        // 玩家所在层 y=8 → 树叶正好在本层，depth=0，不变暗。
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 8, 5]);
        let s = cam.sample(&mut world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Leaves);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
    }

    #[test]
    fn top_down_hides_blocks_above_foot_support_layer() {
        let mut world = VoxelWorld::new();
        world.set_block(0, 3, 0, BlockId::Stone);
        world.set_block(0, 4, 0, BlockId::Grass); // 玩家当前格层（y_plane = 4）
        world.set_block(0, 8, 0, BlockId::Stone); // 洞顶/屋顶
        world.set_block(2, 9, 2, BlockId::Stone); // 空中孤块，下方全空
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]); // y_plane = 4
        let s = cam.sample(&mut world, 0, 0).unwrap();
        assert_eq!(s.world_pos, [0, 4, 0], "player layer is the plane; roof above must be invisible");
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
        // 列 (2,2)：y_plane=4 及以下全空，只有上方的 y=9 有块 → 无命中。
        assert_eq!(cam.sample(&mut world, 2, 2), None);
        // 挖掉玩家层草后：命中下方 y=3 的石头，depth=1（非本层，变暗）。
        world.set_block(0, 4, 0, BlockId::Air);
        let s = cam.sample(&mut world, 0, 0).unwrap();
        assert_eq!(s.world_pos, [0, 3, 0]);
        assert_eq!(s.depth, 1);
        assert!(s.dim);
    }

    #[test]
    fn top_down_non_solid_blocks_are_projection_hits() {
        let mut world = VoxelWorld::new();
        world.set_block(1, 5, 1, BlockId::Water);  // 本层上方，不参与扫描
        world.set_block(1, 4, 1, BlockId::Water);  // 玩家当前层（depth=0）
        world.set_block(1, 3, 1, BlockId::Ladder);
        world.set_block(1, 2, 1, BlockId::Sapling);
        world.set_block(1, 1, 1, BlockId::BerryBush);
        world.set_block(1, 0, 1, BlockId::Stone);
        world.set_block(1, -1, 1, BlockId::Stone); // 超出扫描下界 y>=0，不会被命中
        let cam = SliceCamera::new(SliceMode::Horizontal, [1, 4, 1]); // y_plane = 4
        let s = cam.sample(&mut world, 1, 1).unwrap();
        assert_eq!(s.block, BlockId::Water, "water is a ray hit; solidity only gates collision");
        assert_eq!(s.world_pos, [1, 4, 1]);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
        assert_eq!(s.tile, BlockId::Water.atlas_tile(true));
        assert_eq!(cam.visible_block_in_column(&world, 1, 1), Some((4, BlockId::Water)));

        // 挖掉本层的水后依次命中梯子、树苗、浆果丛、石头，深度逐层递增。
        world.set_block(1, 4, 1, BlockId::Air);
        let s = cam.sample(&mut world, 1, 1).unwrap();
        assert_eq!(s.block, BlockId::Ladder);
        assert_eq!(s.depth, 1);
        world.set_block(1, 3, 1, BlockId::Air);
        let s = cam.sample(&mut world, 1, 1).unwrap();
        assert_eq!(s.block, BlockId::Sapling);
        assert_eq!(s.depth, 2);
        world.set_block(1, 2, 1, BlockId::Air);
        let s = cam.sample(&mut world, 1, 1).unwrap();
        assert_eq!(s.block, BlockId::BerryBush);
        assert_eq!(s.depth, 3);
        assert!(s.dim);
        world.set_block(1, 1, 1, BlockId::Air);
        let s = cam.sample(&mut world, 1, 1).unwrap();
        assert_eq!(s.block, BlockId::Stone);
        assert_eq!(s.world_pos, [1, 0, 1]);
        assert_eq!(s.depth, 4);
        assert!(s.dim);
        world.set_block(1, 0, 1, BlockId::Air);
        assert_eq!(cam.sample(&mut world, 1, 1), None, "扫描到 y=0 为止");

        // 本层上方的水不参与（不遮挡）。
        world.set_block(2, 5, 2, BlockId::Water);
        assert_eq!(cam.sample(&mut world, 2, 2), None);
        // 本层的水：渲染仍命中水面（depth=0）；交互侧由 `sample_interaction` 透水取下一块。
        world.set_block(2, 4, 2, BlockId::Water);
        let s = cam.sample(&mut world, 2, 2).unwrap();
        assert_eq!(s.block, BlockId::Water);
        assert_eq!(s.world_pos, [2, 4, 2]);
        assert_eq!(s.depth, 0);
        // 只有梯子/树苗/浆果的列：命中本层 depth=0 的梯子。
        world.set_block(3, 4, 3, BlockId::Ladder);
        world.set_block(3, 3, 3, BlockId::Sapling);
        world.set_block(3, 2, 3, BlockId::BerryBush);
        let s = cam.sample(&mut world, 3, 3).unwrap();
        assert_eq!(s.block, BlockId::Ladder);
        assert_eq!(s.world_pos, [3, 4, 3]);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);

        // 只有空气才不是命中目标。
        assert!(!SliceCamera::is_projection_hit(BlockId::Air));
        for id in [
            BlockId::Water,
            BlockId::Ladder,
            BlockId::Sapling,
            BlockId::BerryBush,
            BlockId::Stone,
            BlockId::Leaves,
        ] {
            assert!(SliceCamera::is_projection_hit(id), "{id:?}");
        }
    }

    #[test]
    fn top_down_depth_is_layer_distance() {
        let mut world = VoxelWorld::new();
        for y in 0..=10 {
            world.set_block(4, y, 4, BlockId::Stone);
        }
        // 玩家当前层 y_plane = player[1]（D3）从 0 到 10：
        // 命中 min(y_plane, 10) 处的石头，depth = y_plane - hit。
        for y_plane in 0..=10 {
            let cam = SliceCamera::new(SliceMode::Horizontal, [4, y_plane, 4]);
            assert_eq!(cam.horizontal_plane_y(), y_plane);
            assert_eq!(cam.operation_plane_y(), y_plane);
            let s = cam.sample(&mut world, 4, 4).unwrap();
            let expect_y = y_plane.min(10);
            assert_eq!(s.world_pos, [4, expect_y, 4], "y_plane={y_plane}");
            assert_eq!(s.depth, y_plane - expect_y, "y_plane={y_plane}");
            assert_eq!(s.dim, s.depth > 0);
        }
        // 玩家掉到 y<0（y_plane<0）：无命中，不 panic。
        let cam = SliceCamera::new(SliceMode::Horizontal, [4, -3, 4]);
        assert_eq!(cam.sample(&mut world, 4, 4), None);
    }

    #[test]
    fn top_down_whole_plane_not_only_player_column() {
        let mut world = VoxelWorld::new();
        world.set_block(0, 4, 0, BlockId::Grass); // 玩家当前层（depth=0）
        world.set_block(0, 3, 0, BlockId::Stone); // 玩家层以下（depth=1）
        world.set_block(5, 3, 0, BlockId::Grass); // 玩家层以下（depth=1）
        world.set_block(5, 5, 0, BlockId::Plank); // 玩家层上方 → 不可见
        world.set_block(5, 4, 0, BlockId::Plank); // 玩家当前层 → 命中（depth=0）
        world.set_block(0, 9, 5, BlockId::Leaves); // 玩家层上方 → 不可见
        world.set_block(0, 2, 5, BlockId::Dirt);  // 玩家层以下（depth=2）
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]); // y_plane = 4
        assert_eq!(cam.sample(&mut world, 0, 0).unwrap().world_pos, [0, 4, 0]);
        assert_eq!(cam.sample(&mut world, 5, 0).unwrap().world_pos, [5, 4, 0]);
        assert_eq!(cam.sample(&mut world, 0, 5).unwrap().world_pos, [0, 2, 5]);
        assert_eq!(cam.sample(&mut world, 0, 5).unwrap().depth, 2);
        // 整片平面贯穿所有列：同一 y_plane 对每一列都生效。
        for u in -4..=8 {
            let s = cam.sample(&mut world, u, 0);
            match s {
                Some(s) => assert!(s.world_pos[1] <= 4),
                None => {}
            }
        }
    }

    #[test]
    fn top_down_matches_bruteforce_on_synthetic_terrain() {
        let mut world = synthetic_world();
        for player in [[0, 0, 0], [1, 3, -2], [-3, 6, 4], [2, 11, 1], [-5, -1, 3]] {
            let cam = SliceCamera::new(SliceMode::Horizontal, player);
            let y_plane = cam.horizontal_plane_y();
            for u in -8..=8 {
                for v in -8..=8 {
                    let expect = brute_horizontal(&world, &cam, u, v);
                    let got = cam.sample(&mut world, u, v);
                    match (expect, got) {
                        (None, None) => {}
                        (Some((y, id)), Some(s)) => {
                            assert_eq!(s.world_pos, [u, y, v], "player={player:?} cell=({u},{v})");
                            assert_eq!(s.block, id);
                            assert_eq!(s.depth, y_plane - y);
                            assert_eq!(s.dim, s.depth > 0);
                            assert_eq!(s.tile, id.atlas_tile(true));
                            assert!(SliceCamera::is_projection_hit(id));
                        }
                        (e, g) => panic!("mismatch player={player:?} cell=({u},{v}): expect {e:?} got {g:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn cave_mode_detects_overhead_cover_and_recovers() {
        let mut world = VoxelWorld::new();
        world.set_block(0, 8, 0, BlockId::Stone);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]);
        cam.update_cave_mode(&world);
        assert!(cam.cave_mode && cam.in_cave());
        // cave_mode 只是提示：采样从本层 y_plane=4 向下，命中本层地面。
        world.set_block(0, 4, 0, BlockId::Grass);
        let s = cam.sample(&mut world, 0, 0).unwrap();
        assert_eq!(s.block, BlockId::Grass);
        assert_eq!(s.world_pos, [0, 4, 0]);
        // 水不构成头顶遮挡
        world.set_block(0, 8, 0, BlockId::Water);
        cam.update_cave_mode(&world);
        assert!(!cam.cave_mode && !cam.in_cave());
    }

    #[test]
    fn mode_switch_clears_cave_state() {
        let mut world = VoxelWorld::new();
        world.set_block(0, 8, 0, BlockId::Stone);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]);
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
        cam.set_mode(SliceMode::Vertical);
        assert!(!cam.cave_mode && !cam.in_cave());
        cam.update_cave_mode(&world);
        assert!(!cam.cave_mode, "vertical mode never has cave hint");
        cam.set_mode(SliceMode::Horizontal);
        assert!(!cam.cave_mode, "switching back must not keep stale cave state");
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
    }

    #[test]
    fn mode_switch_keeps_player_centered() {
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [12, 6, -8]);
        assert_eq!(cam.center, [12, -8]);
        // 垂直锚点已改为玩家身体中心（-py+0.5，格中心近似取整 -6）：
        // 模式切换保持玩家居中、不跳变。
        cam.set_mode(SliceMode::Vertical);
        assert_eq!(cam.center, [12, -6]);
        cam.set_mode(SliceMode::Horizontal);
        assert_eq!(cam.center, [12, -8]);
    }

    #[test]
    fn vertical_center_maps_headroom_to_screen_center() {
        // 2027-01-02 反馈：垂直相机锚 = 玩家身体中心（v = -py + 0.5），玩家方块
        // 严格居中——身体中心落在屏幕中心格；足底格在中心下一格、头顶格在上一格。
        for facing in [Facing::South, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [12, 6, -8]);
            cam.facing = facing;
            cam.sync_to_player();
            // West 时 u 轴 = +z，u 锚取 pos.z = -8；South 时 u 锚取 pos.x = 12。v 锚同为 -6。
            let body_center = match facing {
                Facing::South => [12, -6],
                Facing::West => [-8, -6],
            };
            assert_eq!(cam.center, body_center, "{facing:?}");
            assert_eq!(cam.plane_to_screen_cell(body_center[0], body_center[1], 30, 18), [30, 18], "{facing:?}");
            // 足底格与身体中心格同格带（v_foot = -6 = center，格中心近似下同为 -6）；
            // 身体顶格 v = -7 在中心上方 1 格。
            let foot = cam.world_to_plane(12, 6, -8).unwrap();
            assert_eq!(cam.plane_to_screen_cell(foot[0], foot[1], 30, 18), [30, 18], "{facing:?}");
            let head = cam.world_to_plane(12, 7, -8).unwrap();
            assert_eq!(cam.plane_to_screen_cell(head[0], head[1], 30, 18), [30, 17], "{facing:?}");
        }
    }

    #[test]
    fn vertical_projection_roundtrip_all_facings() {
        for facing in [Facing::South, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [12, 6, -8]);
            cam.facing = facing;
            cam.sync_to_player();
            let step = cam.toward_camera_step();
            for (u, v) in [(0, 0), (3, -5), (-7, 4), (12, -8), (-30, 18)] {
                let w = cam.plane_to_world(u, v);
                assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([u, v]), "{facing:?} ({u},{v})");
                assert_eq!(cam.ray_depth(w), 0, "{facing:?}: plane_to_world must be on the player depth plane");
                for i in 0..=5 {
                    let p = cam.vertical_cell(u, -v, i);
                    assert_eq!(cam.world_to_plane(p[0], p[1], p[2]), Some([u, v]), "{facing:?} i={i}");
                    assert_eq!(cam.ray_depth(p), i, "{facing:?} i={i}");
                    let toward = [p[0] + step[0], p[1] + step[1], p[2] + step[2]];
                    assert_eq!(cam.ray_depth(toward), i - 1, "{facing:?}: toward_camera_step reduces depth by 1");
                    assert_eq!(cam.world_to_plane(toward[0], toward[1], toward[2]), Some([u, v]), "{facing:?}");
                }
            }
        }
    }

    #[test]
    fn vertical_first_hit_starts_at_player_depth_layer() {
        // South：相机在 +Z，看 -Z；玩家 z=0 → 投影平面层 z=0。
        let mut world = VoxelWorld::new();
        world.set_block(0, 5, 0, BlockId::Dirt); // 平面层（depth 0）
        world.set_block(0, 5, -5, BlockId::Plank); // 向内 5 层（depth 5）
        world.set_block(0, 5, 3, BlockId::Stone); // 相机与玩家平面之间 → 不显示
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let s = cam.sample(&mut world, 0, -5).unwrap();
        assert_eq!(s.block, BlockId::Dirt);
        assert_eq!(s.world_pos, [0, 5, 0]);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
        assert_eq!(s.tile, BlockId::Dirt.atlas_tile(false));

        // 挖掉平面层 → 命中更深的木板，depth=5，位于平面层之后（dim）。
        world.set_block(0, 5, 0, BlockId::Air);
        let s = cam.sample(&mut world, 0, -5).unwrap();
        assert_eq!(s.block, BlockId::Plank);
        assert_eq!(s.world_pos, [0, 5, -5]);
        assert_eq!(s.depth, 5);
        assert!(s.dim);

        // 再挖掉木板 → 平面层以内全空；z=3 的石头在相机一侧，永远不可见。
        world.set_block(0, 5, -5, BlockId::Air);
        assert_eq!(cam.sample(&mut world, 0, -5), None);
    }

    #[test]
    fn vertical_scan_window_is_64_layers_from_the_plane() {
        let mut world = VoxelWorld::new();
        world.set_block(1, 5, -63, BlockId::Stone); // 第 64 层（i=63）→ 可见
        world.set_block(2, 5, -64, BlockId::Stone); // 第 65 层 → 超出扫描范围
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let s = cam.sample(&mut world, 1, -5).unwrap();
        assert_eq!(s.world_pos, [1, 5, -63]);
        assert_eq!(s.depth, VERTICAL_SCAN_DEPTH - 1);
        assert_eq!(cam.sample(&mut world, 2, -5), None);
    }

    #[test]
    fn vertical_facings_look_from_their_named_side() {
        for facing in [Facing::South, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 6, -2]);
            cam.facing = facing;
            cam.sync_to_player();
            let (u, v) = (1, -5);
            let plane = cam.plane_to_world(u, v);
            let step = cam.toward_camera_step();
            let camera_side = [plane[0] + step[0], plane[1] + step[1], plane[2] + step[2]];
            let inward2 = cam.vertical_cell(u, -v, 2);
            let mut world = VoxelWorld::new();
            world.set_block(plane[0], plane[1], plane[2], BlockId::Dirt);
            world.set_block(camera_side[0], camera_side[1], camera_side[2], BlockId::Stone);
            world.set_block(inward2[0], inward2[1], inward2[2], BlockId::Plank);

            let s = cam.sample(&mut world, u, v).unwrap();
            assert_eq!(s.block, BlockId::Dirt, "{facing:?}: plane layer wins");
            assert_eq!(s.world_pos, plane);
            assert_eq!(s.depth, 0);

            world.set_block(plane[0], plane[1], plane[2], BlockId::Air);
            let s = cam.sample(&mut world, u, v).unwrap();
            assert_eq!(s.block, BlockId::Plank, "{facing:?}: camera-side block is ignored");
            assert_eq!(s.world_pos, inward2);
            assert_eq!(s.depth, 2);

            world.set_block(inward2[0], inward2[1], inward2[2], BlockId::Air);
            assert_eq!(cam.sample(&mut world, u, v), None, "{facing:?}: only camera-side block left");
        }
    }

    #[test]
    fn vertical_non_solid_blocks_are_projection_hits() {
        let mut world = VoxelWorld::new();
        world.set_block(0, 5, 0, BlockId::Water);
        world.set_block(0, 5, -1, BlockId::Ladder);
        world.set_block(0, 5, -2, BlockId::Sapling);
        world.set_block(0, 5, -3, BlockId::BerryBush);
        world.set_block(0, 5, -4, BlockId::Leaves);
        world.set_block(0, 5, -5, BlockId::Stone);
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let s = cam.sample(&mut world, 0, -5).unwrap();
        assert_eq!(s.block, BlockId::Water, "water is a ray hit at the plane layer");
        assert_eq!(s.world_pos, [0, 5, 0]);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
        assert_eq!(s.tile, BlockId::Water.atlas_tile(false));

        world.set_block(0, 5, 0, BlockId::Air);
        assert_eq!(cam.sample(&mut world, 0, -5).unwrap().block, BlockId::Ladder);
        world.set_block(0, 5, -1, BlockId::Air);
        assert_eq!(cam.sample(&mut world, 0, -5).unwrap().block, BlockId::Sapling);
        world.set_block(0, 5, -2, BlockId::Air);
        assert_eq!(cam.sample(&mut world, 0, -5).unwrap().block, BlockId::BerryBush);
        world.set_block(0, 5, -3, BlockId::Air);
        let s = cam.sample(&mut world, 0, -5).unwrap();
        assert_eq!(s.block, BlockId::Leaves);
        assert_eq!(s.world_pos, [0, 5, -4]);
        assert_eq!(s.depth, 4);
        assert!(s.dim);

        // 只有水/梯子/树苗/浆果的列：命中 depth=0 的水（最近命中）。
        world.set_block(2, 5, 0, BlockId::Water);
        world.set_block(2, 5, -1, BlockId::Ladder);
        world.set_block(2, 5, -2, BlockId::Sapling);
        world.set_block(2, 5, -3, BlockId::BerryBush);
        let s = cam.sample(&mut world, 2, -5).unwrap();
        assert_eq!(s.block, BlockId::Water);
        assert_eq!(s.world_pos, [2, 5, 0]);
        assert_eq!(s.depth, 0);
        assert!(!s.dim);
    }

    #[test]
    fn vertical_matches_bruteforce_on_synthetic_terrain_all_facings() {
        let mut world = synthetic_world();
        for facing in [Facing::South, Facing::West] {
            for player in [[1, 3, -2], [-4, 5, 3], [0, 0, 0]] {
                let mut cam = SliceCamera::new(SliceMode::Vertical, player);
                cam.facing = facing;
                cam.sync_to_player();
                for u in -6..=6 {
                    for v in -10..=-1 {
                        let expect = brute_vertical(&world, &cam, u, v);
                        let got = cam.sample(&mut world, u, v);
                        match (expect, got) {
                            (None, None) => {}
                            (Some(p), Some(s)) => {
                                assert_eq!(s.world_pos, p, "{facing:?} player={player:?} cell=({u},{v})");
                                let id = world.get_block(p[0], p[1], p[2]);
                                assert_eq!(s.block, id);
                                assert!(SliceCamera::is_projection_hit(id));
                                assert_eq!(s.depth, cam.ray_depth(p));
                                assert_eq!(s.dim, s.depth > 0);
                                assert_eq!(s.tile, id.atlas_tile(false));
                            }
                            (e, g) => panic!("mismatch {facing:?} player={player:?} cell=({u},{v}): expect {e:?} got {g:?}"),
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn screen_cell_conversions_roundtrip() {
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            for facing in [Facing::South, Facing::West] {
                let mut cam = SliceCamera::new(mode, [12, 6, -8]);
                cam.facing = facing;
                cam.sync_to_player();
                for sx in 0..60 {
                    for sy in 0..36 {
                        let plane = cam.screen_cell_to_plane(sx, sy, 30, 18);
                        assert_eq!(cam.plane_to_screen_cell(plane[0], plane[1], 30, 18), [sx, sy]);
                    }
                }
            }
        }
    }

    /// 连续相机（2027-01-02 反馈）：sync_to_player_f 直接以玩家连续坐标定锚，
    /// `center` 恒为 `center_f` 的 floor（含负数与半格锚点），屏幕格换算与 floor 网格严格互逆。
    #[test]
    fn continuous_camera_anchor_tracks_float_position_and_floors_center() {
        // 水平：中心 = [pos.x, pos.z]，与足底 y 无关。
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        for pos in [[0.5f32, 6.0, 0.5], [0.9, 6.0, -0.1], [-0.25, 6.0, 0.0], [-3.7, 6.0, -0.001], [12.0, 6.0, -8.0]] {
            cam.sync_to_player_f(pos);
            assert_eq!(cam.center_f, [pos[0], pos[2]], "horizontal center_f follows float position");
            assert_eq!(cam.center, [pos[0].floor() as i32, pos[2].floor() as i32], "center = floor(center_f)");
            // 屏幕格 ↔ 整数平面格严格互逆（含负格）。
            for (sx, sy) in [(0, 0), (30, 18), (59, 35), (7, 12)] {
                let plane = cam.screen_cell_to_plane(sx, sy, 30, 18);
                assert_eq!(cam.plane_to_screen_cell(plane[0], plane[1], 30, 18), [sx, sy]);
            }
        }
        // 垂直：中心 = [axis, -pos.y + 0.5]；半格锚点 -5.5 → center -6。
        let mut vcam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        vcam.facing = Facing::West;
        vcam.sync_to_player_f([0.5, 6.0, -3.5]);
        assert_eq!(vcam.center_f, [-3.5, -5.5], "West axis = z; body-center v = -py + 0.5");
        assert_eq!(vcam.center, [-4, -6], "floor of half-cell anchors");
        vcam.sync_to_player_f([0.5, 5.75, -3.5]);
        assert_eq!(vcam.center_f[1], -5.25);
        assert_eq!(vcam.center[1], -6, "y is continuous: center stays floor until -5.0 is reached");
        vcam.sync_to_player_f([0.5, 5.5, -3.5]);
        assert_eq!(vcam.center_f[1], -5.0);
        assert_eq!(vcam.center[1], -5);
        // tick 用连续位置：同一整数格内的移动不再让相机整格停住。
        let mut g = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        g.sync_to_player_f([0.5, 6.0, 0.5]);
        let before = g.plane_to_screen_cell_f(2.0, 0.5, 30, 18);
        g.sync_to_player_f([0.75, 6.0, 0.5]);
        let after = g.plane_to_screen_cell_f(2.0, 0.5, 30, 18);
        assert_eq!(g.center, [0, 0], "same integer cell");
        assert!((after[0] - before[0] + 0.25).abs() < 1e-5, "screen position moves continuously with the player");
    }

    #[test]
    fn pixel_to_screen_cell_centers_and_clamps() {
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let mut cam = SliceCamera::new(mode, [4, 9, -6]);
            for facing in [Facing::South, Facing::West] {
                cam.facing = facing;
                cam.sync_to_player();
                let (hw, hh, tile_px, view_w, view_h) = (30, 18, 16u32, 960u32, 576u32);
                for (sx, sy) in [(0, 0), (hw, hh), (hw * 2 - 1, hh * 2 - 1), (7, 12)] {
                    let px = (sx * tile_px as i32) as f64 + 8.0;
                    let py = (sy * tile_px as i32) as f64 + 8.0;
                    assert_eq!(
                        cam.pixel_to_screen_cell(px, py, view_w, view_h, tile_px, hw, hh),
                        [sx, sy],
                        "{mode:?} {facing:?} cell ({sx},{sy})"
                    );
                    let off_px = ((sx * tile_px as i32) as f64 + 8.0) + 3.0;
                    let off_py = ((sy * tile_px as i32) as f64 + 8.0) + 5.0;
                    assert_eq!(
                        cam.pixel_to_screen_cell(off_px, off_py, view_w + 6, view_h + 10, tile_px, hw, hh),
                        [sx, sy],
                        "non-tile-multiple viewport {mode:?} {facing:?} cell ({sx},{sy})"
                    );
                    // 屏幕格 <-> 平面格互逆
                    let plane = cam.screen_cell_to_plane(sx, sy, hw, hh);
                    assert_eq!(cam.plane_to_screen_cell(plane[0], plane[1], hw, hh), [sx, sy]);
                }
                assert_eq!(cam.pixel_to_screen_cell(-100.0, -100.0, view_w, view_h, tile_px, hw, hh), [0, 0]);
                assert_eq!(
                    cam.pixel_to_screen_cell(9999.0, 9999.0, view_w, view_h, tile_px, hw, hh),
                    [hw * 2 - 1, hh * 2 - 1]
                );
            }
        }
    }

    #[test]
    fn operation_plane_y_is_player_layer_in_both_modes() {
        let player = [10, 5, -3];
        let cam = SliceCamera::new(SliceMode::Horizontal, player);
        assert_eq!(cam.horizontal_plane_y(), 5, "水平投影层 = player[1]（D3 玩家当前平面）");
        assert_eq!(cam.operation_plane_y(), 5, "水平操作平面 = player[1]");
        assert_eq!(cam.horizontal_plane_y(), cam.operation_plane_y(), "投影层与操作层合一");
        assert_eq!(cam.plane_to_world(7, -2), [7, 5, -2], "plane_to_world 与操作平面同层");

        for facing in [Facing::South, Facing::West] {
            let mut vcam = SliceCamera::new(SliceMode::Vertical, player);
            vcam.facing = facing;
            vcam.sync_to_player();
            assert_eq!(vcam.operation_plane_y(), 5, "{facing:?} 垂面返回 player[1]");
        }
    }

    #[test]
    fn is_in_operation_plane_matches_horizontal_and_both_vertical_facings() {
        let player = [10, 5, -3];
        let cam = SliceCamera::new(SliceMode::Horizontal, player);
        assert!(cam.is_in_operation_plane([7, 5, -2]));
        assert!(cam.is_in_operation_plane([10, 5, -3]), "玩家当前所在格层就是操作平面");
        assert!(!cam.is_in_operation_plane([10, 4, -3]), "脚下支撑层不是本层");
        assert!(!cam.is_in_operation_plane([10, 6, -3]), "玩家上方不是本层");

        // South：玩家深度层 z = player[2]，任意 y 均在平面内。
        let mut vcam = SliceCamera::new(SliceMode::Vertical, player);
        assert_eq!(vcam.facing, Facing::South);
        assert!(vcam.is_in_operation_plane([7, 0, -3]));
        assert!(vcam.is_in_operation_plane([7, 12, -3]));
        assert!(!vcam.is_in_operation_plane([7, 5, -2]));
        assert!(!vcam.is_in_operation_plane([7, 5, -4]));

        // West：玩家深度层 x = player[0]，任意 y 均在平面内。
        vcam.facing = Facing::West;
        vcam.sync_to_player();
        assert!(vcam.is_in_operation_plane([10, 0, -7]));
        assert!(vcam.is_in_operation_plane([10, 12, -7]));
        assert!(!vcam.is_in_operation_plane([9, 5, -7]));
        assert!(!vcam.is_in_operation_plane([11, 5, -7]));
    }

    #[test]
    fn plane_cell_from_plane_coord_returns_operation_plane_cell() {
        let player = [10, 5, -3];
        let cam = SliceCamera::new(SliceMode::Horizontal, player);
        assert_eq!(cam.plane_cell_from_plane_coord(7, -2), [7, 5, -2]);
        assert_eq!(cam.plane_cell_from_plane_coord(10, -3), [10, 5, -3]);
        assert!(cam.is_in_operation_plane(cam.plane_cell_from_plane_coord(7, -2)));
        assert_eq!(cam.plane_to_world(7, -2), [7, 5, -2], "与 plane_cell_from_plane_coord 合一");

        let mut vcam = SliceCamera::new(SliceMode::Vertical, player);
        assert_eq!(vcam.plane_cell_from_plane_coord(7, -5), [7, 5, -3], "South");
        assert_eq!(vcam.plane_to_world(7, -5), [7, 5, -3]);
        assert!(vcam.is_in_operation_plane(vcam.plane_cell_from_plane_coord(7, -5)));

        vcam.facing = Facing::West;
        vcam.sync_to_player();
        assert_eq!(vcam.plane_cell_from_plane_coord(7, -5), [10, 5, 7], "West");
        assert_eq!(vcam.plane_to_world(7, -5), [10, 5, 7]);
        assert!(vcam.is_in_operation_plane(vcam.plane_cell_from_plane_coord(7, -5)));
    }
}
