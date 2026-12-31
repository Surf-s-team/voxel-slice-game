//! 单 atlas + 单次 instanced draw call 的 2D 投影渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。
//! CPU 侧 `FrameBuffer` 与 GPU 管线共用同一套 atlas 与 `core_slice::SliceCamera::sample`
//! 投影规则：投影平面以玩家为起点——水平 = 从玩家**当前所在格层**
//! `camera.operation_plane_y()`（第九轮 D3，= `player[1]`，与 `horizontal_plane_y()` 一致）
//! 向下（−Y）到 y=0 的第一命中；垂直 = 从玩家深度层向世界内部的第一命中（详见 `core_slice` 模块文档）。
//!
//! `FrameBuffer` 的绘制流程（「以玩家平面为起点的投影、雾化与剖开面」）：
//! 1. 仅**垂直侧视**的平面层实心命中块（depth == 0 且 `is_solid()`）被剖开：按平面内曼哈顿
//!    距离从暴露边界格（`dist = 0`）逐格向内变黑（`cutout_depth_shade`，第 5 格 `dist >= 4`
//!    起 RGB = 0，完全不可见），不再使用像素级 `cutout_fade_px` 外缘渐暗；
//!    水平俯视的 `depth == 0` 实心块（第九轮 D3 后是玩家当前格层）按材质原色 + 倒角绘制，
//!    不参与向内变黑；剖开层实心块**一律按邻接关系画倒角**（第十轮修正：取消
//!    `dist == 0` 暴露边界格不画倒角的旧规则，贴空气的地表顶面/地形断口同样有受光/背光倒角）；
//!    平面层透明块（水/梯/树苗/浆果丛）按图集绘制（水为半透明蓝，叠加于后方地形）；
//! 2. 凡 `ray_depth != 0` 的采样面统一乘 `OFF_PLANE_SHADE = 0.55`（第七轮 D1，取消分层阶梯与
//!    深度等高线），再按纵深 d 做雾化（D7 默认二次缓起 `Quad`，颜色向浅灰淡出，
//!    可选 `FogCurve::{Linear, Log, Quad}` 与 `FogParams` 覆盖），透明块同样参与；
//!    倒角（第九轮 D2）：某侧邻居屏幕格的第一命中方块 `is_solid()` 为真 → 该侧不画倒角
//!    （连成一体）；否则（空气/无命中/水/梯/树苗/浆果丛/视口外）该侧露边画倒角；
//! 3. 只对雾化地形做高斯模糊（σ 随 d 与 tile_px 增大，可分离两遍），剖开格、玩家标记、
//!    选中框、背包不参与；
//! 4. 世界地形与雾色的最终 RGB 可乘 `day_night_factor * brightness`（D5，仅地形与雾色，
//!    玩家标记/选中框/掉落物/背包 HUD 不受影响）；破坏进度裂纹在第 4 步之后叠加（D7，
//!    不参与模糊，不覆盖标记）；
//! 5. 玩家碰撞体与物理同源（第九轮 D3：一格高 `PLAYER_HEIGHT = 1.0`，垂直竖矩形画满
//!    `[py, py + 1.0]`），恒为亮黄色实心投影；选中光标由 `draw_selection_glyphs` 绘制：
//!    左半格小锤子（绿=可破坏/红=不可破坏）、右半格小方块（绿=可放置/红=不可放置）；
//!    旧 `draw_outline*` 保留兼容但 main.rs 不再调用。

use bytemuck::{Pod, Zeroable};

pub const TILE_PX: u32 = 16;
/// D3：缩放固定三档 `32 / 48 / 64 px/格`，默认 `DEFAULT_TILE_PX = 48`。
pub const MIN_TILE_PX: u32 = 32;
pub const MAX_TILE_PX: u32 = 64;
pub const TILE_PX_STEP: u32 = 16;
pub const DEFAULT_TILE_PX: u32 = 48;
/// D3：合法的缩放档位集合（只允许这三档）。
pub const TILE_PX_LEVELS: [u32; 3] = [32, 48, 64];
pub const ATLAS_COLS: u32 = 8;
pub const ATLAS_ROWS: u32 = 8;
pub const ATLAS_SIZE: u32 = TILE_PX * ATLAS_COLS; // 128x128
pub const MAX_INSTANCES: u32 = 200_000;
/// 玩家碰撞体积高度（格），与 `game::PLAYER_HEIGHT` 一致（第九轮 D3：一格高）。
pub const PLAYER_HEIGHT: f32 = 1.0;
/// 玩家碰撞体宽度（格），与 `game::PLAYER_HALF_W * 2` 一致。
pub const PLAYER_WIDTH: f32 = 0.6;
/// 碰撞占格上界的容差（格），与 `game` 侧 `floor(y + PLAYER_HEIGHT - 0.25)` 的取整规则一致。
/// 仅用于物理/占格判定；第九轮 D3 起玩家竖矩形画满 `[py, py + PLAYER_HEIGHT]`，不再减此容差。
pub const PLAYER_HEIGHT_EPS: f32 = 0.25;

// ───────────────────────── 第四轮：雾化 / 剖开面 / 斜线填充 常量 ─────────────────────────
/// D7：雾色近端（α→0）：浅灰。
pub const FOG_NEAR: [f32; 3] = [170.0, 170.0, 170.0];
/// D7：雾色远端（α→1）：浅灰（不再泛白）。
pub const FOG_FAR: [f32; 3] = [205.0, 205.0, 205.0];
/// 雾化曲线的最大纵深：d ≥ FOG_D_MAX 时 α = 1。
pub const FOG_D_MAX: f32 = 48.0;
/// D7：高斯模糊的最大标准差（像素，默认 16px 档位下）；σ(d) = FOG_SIGMA_MAX * α(d) * (tile_px / 16)。
pub const FOG_SIGMA_MAX: f32 = 1.5;
/// 剖开面线框的提亮倍数（D6 已停用，仅保留常量以兼容既有引用；绘制不再调用）。
pub const CUTOUT_LINE_GAIN: f32 = 1.45;
/// D1：凡 `ray_depth != 0` 的采样面统一压暗系数，本层保持 1.0。
pub const OFF_PLANE_SHADE: f32 = 0.55;
/// D5：昼夜系数下限（深夜）与上限（白天）。
pub const DAY_NIGHT_MIN: f32 = 0.15;
pub const DAY_NIGHT_MAX: f32 = 1.0;
/// D5：昼夜周期秒数（30 分钟）；t=0 白天 1.0，t=900s 深夜 0.15，t=1800s 回到 1.0。
pub const DAY_NIGHT_PERIOD_SECONDS: f32 = 1800.0;
/// D5：用户亮度调节区间。
pub const WORLD_BRIGHTNESS_MIN: f32 = 0.5;
pub const WORLD_BRIGHTNESS_MAX: f32 = 2.0;
/// D6 遗留兼容 API：旧像素级剖开外缘渐暗宽度（`tile_px/4` 夹到 3..=6）。
/// D2 起渲染不再使用像素级外缘渐暗，改为 `cutout_depth_shade` 方块级向内变黑。
#[inline]
pub fn cutout_fade_px(tile_px: u32) -> f32 {
    ((tile_px as f32) / 4.0).max(3.0).min(6.0)
}

/// D2/D4：剖开层实心块按平面内曼哈顿距离向内逐格变黑的系数。
/// `dist = 0` 为暴露边界格（保留原材质色 1.0，并叠加 1px 倒角——第十轮起不再豁免倒角），
/// 向内 `dist = 1..=3` 按 `[0.75, 0.5, 0.25]` 递减，`dist >= 4`（第 5 格及更深）为 0.0
/// （RGB = 0，完全不可见）。
#[inline]
pub fn cutout_depth_shade(dist: u32) -> f32 {
    const CUTOUT_DEPTH_COEFFS: [f32; 4] = [1.0, 0.75, 0.5, 0.25];
    CUTOUT_DEPTH_COEFFS.get(dist as usize).copied().unwrap_or(0.0)
}
/// D3：跨平面 `+` 标记的间距（像素）：`max(4, tile_px / 4)`。
#[inline]
pub fn plus_mark_spacing(tile_px: u32) -> usize {
    ((tile_px / 4) as usize).max(4)
}
/// 不可操作斜线的颜色（与红框同色）。
pub const HATCH_COLOR: [u8; 3] = [240, 70, 70];
/// 第九轮 D1：选中光标左右两半图标颜色——绿色 = 可操作，红色 = 不可操作
/// （与 `game` 侧 `SELECTION_IN_REACH` / `SELECTION_OUT_OF_REACH` 同值）。
pub const GLYPH_GREEN: [u8; 3] = [90, 230, 120];
pub const GLYPH_RED: [u8; 3] = [240, 70, 70];
/// 左半格小锤子的 16×16 归一化掩码（bit i = 第 i 列，行 0 在上）。
/// 锤头横放于左上（列 4..=11、行 2..=5），柄从锤头中部向右下斜伸到右下（行 6..=13）。
const HAMMER_MASK: [u16; 16] = [
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_0111_1110_0000,
    0b0000_1111_1111_0000,
    0b0000_1111_1111_0000,
    0b0000_0111_1110_0000,
    0b0000_0011_1000_0000,
    0b0000_0111_0000_0000,
    0b0000_1110_0000_0000,
    0b0001_1100_0000_0000,
    0b0011_1000_0000_0000,
    0b0111_0000_0000_0000,
    0b0011_0000_0000_0000,
    0b0110_0000_0000_0000,
    0b0000_0000_0000_0000,
    0b0000_0000_0000_0000,
];
/// 右半格小方块图标的 16×16 归一化掩码：居中实心小方块（列/行 3..=12）。
fn cube_mask(tx: usize, ty: usize) -> bool {
    (3..=12).contains(&tx) && (3..=12).contains(&ty)
}

// ───────────────────────── 倒角边缘（左上光源，仅露边绘制） ─────────────────────────
/// 倒角受光边（上/左）：贴图外圈 1 texel 的亮度系数。
pub const BEVEL_HIGHLIGHT: f32 = 1.18;
/// 倒角背光边（下/右）：外圈 1 texel 的压暗系数。
pub const BEVEL_SHADOW: f32 = 0.72;
/// 左上角点（上边与左边同时暴露）：更强的受光系数。
pub const BEVEL_CORNER_HIGHLIGHT: f32 = 1.30;
/// 右下角点（下边与右边同时暴露）：更强的背光系数。
pub const BEVEL_CORNER_SHADOW: f32 = 0.58;

/// D5：昼夜与用户亮度参数。
/// * `day_night` = 0.15..=1.0，由 `day_night_factor(elapsed_seconds)` 给出；
/// * `brightness` = 0.5..=2.0，用户可调亮度。
/// 两者只作用于世界地形与雾色，GUI / 玩家标记 / 选中框 / 掉落物 / 背包 HUD 不受影响。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldLight {
    pub day_night: f32,
    pub brightness: f32,
}

impl Default for WorldLight {
    fn default() -> Self {
        Self { day_night: 1.0, brightness: 1.0 }
    }
}

impl WorldLight {
    /// 夹取到约定区间 `day_night ∈ [0.15, 1.0]`、`brightness ∈ [0.5, 2.0]`。
    #[inline]
    pub fn clamped(self) -> Self {
        Self {
            day_night: self.day_night.clamp(DAY_NIGHT_MIN, DAY_NIGHT_MAX),
            brightness: self.brightness.clamp(WORLD_BRIGHTNESS_MIN, WORLD_BRIGHTNESS_MAX),
        }
    }

    /// 世界地形与雾色的最终乘数：`day_night * brightness`。
    #[inline]
    pub fn gain(self) -> f32 {
        self.clamped().day_night * self.clamped().brightness
    }
}

/// D5：30 分钟（1800s）余弦昼夜周期，t=0 白天 1.0，t=900s 深夜 0.15，t=1800s 回到 1.0。
#[inline]
pub fn day_night_factor(elapsed_seconds: f32) -> f32 {
    let phase = (elapsed_seconds % DAY_NIGHT_PERIOD_SECONDS).rem_euclid(DAY_NIGHT_PERIOD_SECONDS)
        / DAY_NIGHT_PERIOD_SECONDS;
    let mid = (DAY_NIGHT_MAX + DAY_NIGHT_MIN) * 0.5;
    let amp = (DAY_NIGHT_MAX - DAY_NIGHT_MIN) * 0.5;
    (mid + amp * (std::f32::consts::TAU * phase).cos()).clamp(DAY_NIGHT_MIN, DAY_NIGHT_MAX)
}

/// 雾化曲线族：D7 默认二次缓起 `Quad`；结构与 `game::settings::FogCurve` 一致，
/// lead 接线时可直接按变体名映射（例如 `Settings::fog_alpha(curve, depth, d_max)`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FogCurve {
    /// α(d) = d / d_max
    Linear,
    /// α(d) = ln(1+d) / ln(1+d_max)
    Log,
    /// α(d) = (d / d_max)^2（D7 默认）
    #[default]
    Quad,
}

/// 可调雾化参数：曲线、最大纵深、近/远雾色、最大模糊标准差（16px 档位）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FogParams {
    pub curve: FogCurve,
    pub d_max: f32,
    pub near: [u8; 3],
    pub far: [u8; 3],
    pub sigma_max: f32,
}

impl Default for FogParams {
    fn default() -> Self {
        Self {
            curve: FogCurve::default(),
            d_max: FOG_D_MAX,
            near: [FOG_NEAR[0] as u8, FOG_NEAR[1] as u8, FOG_NEAR[2] as u8],
            far: [FOG_FAR[0] as u8, FOG_FAR[1] as u8, FOG_FAR[2] as u8],
            sigma_max: FOG_SIGMA_MAX,
        }
    }
}

/// 纵深 d 在指定曲线上的雾化系数：d ≤ 0 取 0，d ≥ d_max 取 1。
#[inline]
pub fn fog_alpha_curve(curve: FogCurve, depth: f32, d_max: f32) -> f32 {
    if depth <= 0.0 || d_max <= 0.0 {
        return 0.0;
    }
    let t = (depth / d_max).clamp(0.0, 1.0);
    match curve {
        FogCurve::Linear => t,
        FogCurve::Log => (1.0 + depth.min(d_max)).ln() / (1.0 + d_max).ln(),
        FogCurve::Quad => t * t,
    }
}

/// 默认曲线（D7：Quad）下的雾化系数。
#[inline]
pub fn fog_alpha(depth: i32) -> f32 {
    fog_alpha_curve(FogCurve::default(), depth as f32, FOG_D_MAX)
}

/// 纵深 d 对应的高斯标准差（像素）：σ(d, tile_px) = sigma_max * sqrt(α(d)) * (tile_px / 16)。
/// D7 Quad 下 α 起始很缓，用 sqrt 使雾一出现就有轻微模糊；d = 0 时仍为 0（不模糊）。
#[inline]
pub fn fog_sigma(depth: i32) -> f32 {
    FOG_SIGMA_MAX * fog_alpha(depth).sqrt()
}

/// 指定雾化参数与缩放档位下的高斯标准差（像素）。
#[inline]
pub fn fog_sigma_with_params(depth: i32, params: &FogParams, tile_px: u32) -> f32 {
    params.sigma_max
        * fog_alpha_curve(params.curve, depth as f32, params.d_max).sqrt()
        * ((tile_px as f32) / (TILE_PX as f32))
}

/// 查询从 `start_depth` 起沿投影射线的第一个可见命中（含透明块）。
/// 用于 d=0 透明水叠加后方地形；与 `SliceCamera::sample` 同源，从近到远扫描。
fn deeper_hit(
    world: &core_world::VoxelWorld,
    camera: &core_slice::SliceCamera,
    u: i32,
    v: i32,
    start_depth: i32,
) -> Option<core_slice::Sample> {
    match camera.mode {
        core_slice::SliceMode::Horizontal => {
            // D1：水平本层 = 脚下支撑层，与操作平面 `operation_plane_y()` 一致。
            let y_plane = camera.operation_plane_y();
            if y_plane < 0 {
                return None;
            }
            (0..=(y_plane - start_depth).max(0)).rev().find_map(|y| {
                let id = world.get_block(u, y, v);
                core_slice::SliceCamera::is_projection_hit(id).then(|| core_slice::Sample {
                    tile: id.atlas_tile(true),
                    dim: (y_plane - y) > 0,
                    depth: y_plane - y,
                    world_pos: [u, y, v],
                    block: id,
                })
            })
        }
        core_slice::SliceMode::Vertical => {
            let y = -v;
            let (t_plane, step) = match camera.facing {
                core_slice::Facing::South => (camera.player[2], -1),
                core_slice::Facing::West => (camera.player[0], 1),
            };
            (start_depth..core_slice::VERTICAL_SCAN_DEPTH).find_map(|i| {
                let t = t_plane + step * i;
                let pos = match camera.facing {
                    core_slice::Facing::South => [u, y, t],
                    core_slice::Facing::West => [t, y, u],
                };
                let id = world.get_block(pos[0], pos[1], pos[2]);
                core_slice::SliceCamera::is_projection_hit(id).then(|| core_slice::Sample {
                    tile: id.atlas_tile(false),
                    dim: i > 0,
                    depth: i,
                    world_pos: pos,
                    block: id,
                })
            })
        }
    }
}

/// D6 遗留兼容 API：旧剖开块外缘渐暗宽度（像素）= `cutout_fade_px(tile_px)` 四舍五入。
/// D2 起渲染不再使用像素级渐暗，改为 `cutout_depth_shade` 方块级曼哈顿距离向内变黑。
#[inline]
pub fn cutout_line_width(tile_px: u32) -> usize {
    cutout_fade_px(tile_px).round() as usize
}

/// 不可操作斜线的间距（像素）：max(4, tile_px / 3)。
#[inline]
pub fn hatch_spacing(tile_px: u32) -> usize {
    ((tile_px / 3) as usize).max(4)
}

/// 不可操作斜线的线宽（像素）：max(1, tile_px / 16)。
#[inline]
pub fn hatch_width(tile_px: u32) -> usize {
    ((tile_px / 16) as usize).max(1)
}

/// D2/D4：计算剖开层实心块每格到最近暴露边界格的平面内曼哈顿距离。
/// `dist = 0` 表示本格是暴露边界格（四邻中至少有一个真实世界/层内邻格不在剖开层实心集合中）；
/// 视口外邻格不算暴露边界（视作同层实心，不产生边界源），向内逐格 +1；
/// 非剖开格或没有暴露边界时返回 `u32::MAX`。采用行列两次线性扫描（曼哈顿距离变换），
/// 与多源 BFS 等价且为 O(cols * rows)。
pub fn cutout_manhattan_distance(layer_cutout: &[bool], cols: usize, rows: usize) -> Vec<u32> {
    const INF: u32 = u32::MAX / 4;
    let mut dist = vec![INF; cols * rows];
    for sy in 0..rows {
        for sx in 0..cols {
            let idx = sy * cols + sx;
            if !layer_cutout[idx] {
                continue;
            }
            let boundary = [(0i32, -1i32), (0, 1), (-1, 0), (1, 0)]
                .into_iter()
                .any(|(dx, dy)| {
                    let nx = sx as i32 + dx;
                    let ny = sy as i32 + dy;
                    nx >= 0 && nx < cols as i32 && ny >= 0 && ny < rows as i32
                        && !layer_cutout[ny as usize * cols + nx as usize]
                });
            if boundary {
                dist[idx] = 0;
            }
        }
    }
    // 行方向：从左到右、从右到左传播距离
    for sy in 0..rows {
        for sx in 1..cols {
            let idx = sy * cols + sx;
            dist[idx] = dist[idx].min(dist[idx - 1].saturating_add(1));
        }
        for sx in (0..cols - 1).rev() {
            let idx = sy * cols + sx;
            dist[idx] = dist[idx].min(dist[idx + 1].saturating_add(1));
        }
    }
    // 列方向：从上到下、从下到上传播距离
    for sy in 1..rows {
        for sx in 0..cols {
            let idx = sy * cols + sx;
            dist[idx] = dist[idx].min(dist[idx - cols].saturating_add(1));
        }
    }
    for sy in (0..rows - 1).rev() {
        for sx in 0..cols {
            let idx = sy * cols + sx;
            dist[idx] = dist[idx].min(dist[idx + cols].saturating_add(1));
        }
    }
    for (i, d) in dist.iter_mut().enumerate() {
        if !layer_cutout[i] {
            *d = u32::MAX;
        } else if *d >= INF {
            *d = u32::MAX;
        }
    }
    dist
}

/// 32 字节 GPU 实例，#[repr(C)] 对齐安全。
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct TileInstance {
    /// 屏幕格坐标 (col, row)，整数单位
    pub cell: [i32; 2],
    /// 图集 UV（归一化 0..1）
    pub atlas_uv: [f32; 4],
    /// RGBA8 打包的 tint：dim 剪影靠 tint 压暗，无需第二批次
    pub tint: u32,
    /// bit0=dim，bit1..=3=深度档
    pub flags: u32,
}

impl TileInstance {
    #[inline]
    pub fn new(cell: [i32; 2], tile: u16, dim: bool, depth: i32) -> Self {
        let tile = (tile as u32) % (ATLAS_COLS * ATLAS_ROWS);
        let col = tile % ATLAS_COLS;
        let row = tile / ATLAS_COLS;
        let u0 = col as f32 / ATLAS_COLS as f32;
        let v0 = row as f32 / ATLAS_ROWS as f32;
        let u1 = (col + 1) as f32 / ATLAS_COLS as f32;
        let v1 = (row + 1) as f32 / ATLAS_ROWS as f32;
        let shade = if dim {
            match depth {
                0 => 0xB0,
                1 => 0x90,
                _ => 0x70,
            }
        } else {
            0xFF
        };
        let tint = (shade << 24) | (shade << 16) | (shade << 8) | 0xFF;
        Self {
            cell,
            atlas_uv: [u0, v0, u1, v1],
            tint,
            flags: (dim as u32) | ((depth.clamp(0, 7) as u32) << 1),
        }
    }
}

/// D7：破坏进度 `p ∈ 0..1` 对应的裂纹阶段（0=无裂纹，1..=4 线条密度递增）。
#[inline]
pub fn crack_stage(progress: f32) -> u32 {
    if progress <= 0.0 {
        0
    } else {
        ((progress.clamp(0.0, 1.0) * 4.0).ceil() as u32).max(1).min(4)
    }
}

/// D7：单格内黑色裂纹像素掩码（对角主干 + 分叉，按阶段增加线条密度）。
/// 纯程序化，不新增图集资源；只在命中的屏幕格内生效。
#[inline]
fn crack_mask(dx: usize, dy: usize, tile: usize, stage: u32) -> bool {
    let n = tile.max(1) as f32;
    let x = (dx as f32 + 0.5) / n;
    let y = (dy as f32 + 0.5) / n;
    let line = |a: f32, b: f32, w: f32| -> bool { (a - b).abs() <= w };
    let w = 0.045;
    // 阶段 1：从左上到右下的主对角裂纹
    if line(x, y, w) {
        return true;
    }
    if stage >= 2 {
        // 主裂纹中段分叉向右上 + 左下短枝
        if (0.35..=0.72).contains(&x) && line(x + y, 1.05, w) {
            return true;
        }
        if (0.25..=0.6).contains(&x) && line(x + y, 0.42, w) {
            return true;
        }
    }
    if stage >= 3 {
        // 第二条斜向裂纹 + 短横枝
        if line(x + y, 0.78, w * 0.85) {
            return true;
        }
        if (0.15..=0.45).contains(&y) && line(x, 0.55, w * 0.85) {
            return true;
        }
    }
    if stage >= 4 {
        // 密集网状裂纹
        if (0.45..=0.9).contains(&y) && line(x - y, -0.05, w * 0.8) {
            return true;
        }
        if (0.55..=0.9).contains(&x) && line(x + y, 1.42, w * 0.8) {
            return true;
        }
        if (0.65..=0.9).contains(&y) && line(x, 0.25, w * 0.8) {
            return true;
        }
    }
    false
}

const SHADER: &str = r#"
struct TileInstance {
    cell: vec2<i32>,
    uv: vec4<f32>,
    tint: u32,
    flags: u32,
};
struct Camera {
    half_w: i32,
    half_h: i32,
    tile_px: f32,
    atlas_cols: f32,
    atlas_rows: f32,
    _pad: f32,
};
@group(0) @binding(0) var atlas_tex: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@group(0) @binding(2) var<uniform> camera: Camera;
@group(0) @binding(3) var<storage, read> tile_instances: array<TileInstance>;

struct VSOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) tint: vec4<f32>,
};

@vertex
fn vs(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VSOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
    );
    let c = corners[vi];
    let inst = tile_instances[ii];
    let px = (f32(inst.cell.x - camera.half_w) + c.x) * camera.tile_px;
    let py = (f32(inst.cell.y - camera.half_h) + c.y) * camera.tile_px;
    // 屏幕像素 -> NDC，y 向下为正
    let clip = vec2<f32>(px / 640.0 - 1.0, 1.0 - py / 360.0);
    var out: VSOut;
    out.pos = vec4<f32>(clip, 0.0, 1.0);
    let u = mix(inst.uv.x, inst.uv.z, c.x);
    let v = mix(inst.uv.y, inst.uv.w, c.y);
    out.uv = vec2<f32>(u, v);
    let t = inst.tint;
    out.tint = vec4<f32>(
        f32((t >> 16u) & 255u) / 255.0,
        f32((t >> 8u) & 255u) / 255.0,
        f32(t & 255u) / 255.0,
        f32((t >> 24u) & 255u) / 255.0
    );
    return out;
}

@fragment
fn fs(in: VSOut) -> @location(0) vec4<f32> {
    let tex = textureSample(atlas_tex, atlas_sampler, in.uv);
    return tex * in.tint;
}
"#;

/// 内嵌的 Anima 材质包（`assets/atlas_anima_128x128.rgba`，128×128 RGBA 原始像素）。
/// 由 `tools/anima_texture/build_atlas_anima.py` 生成：8×8 格 × 16px，顶面 tile 0–31、
/// 侧面 tile 32–63，编号与程序化图集完全一致。图集只存纯材质、不烘焙边框；边缘倒角
/// 与同种方块合并由 [`FrameBuffer::draw_slice_with_fog`] 在绘制时按邻接与深度实时计算。
static ATLAS_ANIMA_RGBA: &[u8] = include_bytes!("../assets/atlas_anima_128x128.rgba");

/// 128×128 RGBA 图集的字节数（8×8 格 × 16px × 4 通道）。
pub const ATLAS_RGBA_LEN: usize = (ATLAS_SIZE * TILE_PX * ATLAS_ROWS) as usize * 4;

/// 生成 128×128 RGBA 像素图集（16 顶面 + 16 侧面，每格 16×16）。
///
/// 数据源优先级：
/// 1. 环境变量 `VOXEL_ATLAS_RGBA` 指向的原始 RGBA 文件（字节数必须等于 `ATLAS_RGBA_LEN`），
///    可在不重新编译的情况下替换材质包；
/// 2. 内嵌的 Anima 材质包（`assets/atlas_anima_128x128.rgba`，默认）。
///
/// 旧的程序化图集保留为 [`build_atlas_rgba_procedural`]，可直接调用回退。
pub fn build_atlas_rgba() -> Vec<u8> {
    if let Some(path) = std::env::var_os("VOXEL_ATLAS_RGBA") {
        match std::fs::read(&path) {
            Ok(bytes) if bytes.len() == ATLAS_RGBA_LEN => return bytes,
            Ok(bytes) => eprintln!(
                "VOXEL_ATLAS_RGBA: {} 字节数 {} != {}，改用内嵌 Anima 材质包",
                path.to_string_lossy(),
                bytes.len(),
                ATLAS_RGBA_LEN
            ),
            Err(err) => eprintln!(
                "VOXEL_ATLAS_RGBA: 读取 {} 失败（{err}），改用内嵌 Anima 材质包",
                path.to_string_lossy()
            ),
        }
    }
    ATLAS_ANIMA_RGBA.to_vec()
}

/// 旧版程序化图集（128×128 RGBA）：16 顶面 + 16 侧面（星露谷风格低饱和手绘感）。
/// 每格 16x16，程序化生成，不依赖外部图片资源；保留作对比与回退。
pub fn build_atlas_rgba_procedural() -> Vec<u8> {
    let w = ATLAS_SIZE as usize;
    let h = (TILE_PX * ATLAS_ROWS) as usize;
    let mut buf = vec![0u8; w * h * 4];
    let palette_top: [[u8; 3]; 32] = [
        [0, 0, 0],       // 0 air
        [134, 96, 67],   // 1 dirt
        [96, 152, 84],   // 2 grass
        [126, 130, 134], // 3 stone
        [122, 84, 56],   // 4 wood
        [176, 136, 86],  // 5 plank
        [140, 140, 144], // 6 cobble
        [214, 198, 146], // 7 sand
        [84, 148, 194],  // 8 water
        [132, 136, 140], // 9 ore iron
        [178, 126, 82],  // 10 ore copper
        [92, 92, 96],    // 11 ore coal
        [116, 112, 108], // 12 furnace
        [160, 128, 78],  // 13 conveyor
        [148, 106, 64],  // 14 chest
        [52, 52, 56],    // 15 bedrock
        [146, 108, 66],  // 16 ladder
        [78, 148, 82],   // 17 sapling
        [58, 128, 66],   // 18 leaves
        [70, 140, 72],   // 19 berry bush
        [236, 190, 70],  // 20 torch
        [110, 78, 52],   // 21 farmland
        [120, 190, 90],  // 22 crop
        [150, 116, 80],  // 23 fence
        [146, 104, 66],  // 24 door
        [0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0],
        [0, 0, 0], [0, 0, 0], [0, 0, 0],
    ];
    for tile in 0..64u32 {
        let base = palette_top[(tile % 32) as usize];
        let tx = (tile % ATLAS_COLS) as usize * TILE_PX as usize;
        let ty = (tile / ATLAS_COLS) as usize * TILE_PX as usize;
        for py in 0..TILE_PX as usize {
            for px in 0..TILE_PX as usize {
                let n = ((px * 37 + py * 91 + tile as usize * 53) % 17) as i32 - 8;
                let side_shade = if tile >= 32 { -18 } else { 0 };
                let border = if px == 0 || py == 0 || px == 15 || py == 15 { -14 } else { 0 };
                let vein = if tile >= 32 + 9 && tile <= 32 + 11 && (px + py * 2) % 7 == 0 { 45 } else { 0 };
                let ladder = (tile % 32 == 16 || tile % 32 == 32 + 16)
                    && (px == 3 || px == 12 || (py % 5 == 0 && px >= 3 && px <= 12));
                let i = ((ty + py) * w + (tx + px)) * 4;
                for c in 0..3 {
                    let v = if ladder && base[c] > 30 { 210 } else {
                        (base[c] as i32 + n + side_shade + border + vein).clamp(0, 255) as u8
                    };
                    buf[i + c] = v;
                }
                buf[i + 3] = 255;
            }
        }
    }
    buf
}

pub fn shader_source() -> &'static str {
    SHADER
}

/// 贴图内某像素（`ax` 列 / `ay` 行，0..TILE_PX）在给定露边状态下的倒角亮度系数。
///
/// 左上光源、1 texel 宽的倒角：上/左露边提亮、下/右露边压暗；上边与左边同时暴露的左上角
/// 取更强的受光系数，下边与右边同时暴露的右下角取更强的背光系数；水平边（上/下）优先于
/// 垂直边（左/右），所以右上角跟随上边提亮、左下角跟随下边压暗。未落在露边上的像素返回 1.0。
///
/// 「露边」由调用方按邻接关系判定（第九轮 D2）：某侧邻居屏幕格的第一命中方块
/// `is_solid()` 为真时该侧合并、不画倒角；否则（空气/无命中/水/梯/树苗/浆果丛/视口外）露边。
/// 不再要求同 BlockId 或同投影深度——任意相邻的不可穿过方块接缝消失、连成一整块。
pub fn bevel_factor(ax: usize, ay: usize, top: bool, left: bool, bottom: bool, right: bool) -> f32 {
    let last = TILE_PX as usize - 1;
    let on_top = top && ay == 0;
    let on_bottom = bottom && ay == last;
    let on_left = left && ax == 0;
    let on_right = right && ax == last;
    if on_top {
        return if on_left { BEVEL_CORNER_HIGHLIGHT } else { BEVEL_HIGHLIGHT };
    }
    if on_bottom {
        return if on_right { BEVEL_CORNER_SHADOW } else { BEVEL_SHADOW };
    }
    if on_left {
        return BEVEL_HIGHLIGHT;
    }
    if on_right {
        return BEVEL_SHADOW;
    }
    1.0
}

/// 计算 viewport 覆盖的格子数（用于调试与性能预算）。
pub fn viewport_cells(half_w: i32, half_h: i32) -> usize {
    ((half_w * 2) as usize).saturating_mul((half_h * 2) as usize)
}

pub fn instance_buffer_bytes(count: u32) -> u64 {
    count as u64 * std::mem::size_of::<TileInstance>() as u64
}

/// D3：把任意每格像素夹取到唯一合法的三档 `{32, 48, 64}`。
pub fn clamp_tile_px(px: u32) -> u32 {
    if px <= MIN_TILE_PX {
        MIN_TILE_PX
    } else if px <= TILE_PX_LEVELS[1] {
        // 33..=48 归到 48（更接近用户选择的较大档）
        TILE_PX_LEVELS[1]
    } else {
        MAX_TILE_PX
    }
}

/// 缩放倍率（D3 默认 48px/格 == 1.0x；32px 为 2/3x，64px 为 4/3x）。
pub fn zoom_factor(tile_px: u32) -> f32 {
    tile_px as f32 / DEFAULT_TILE_PX as f32
}

/// D3：相对缩放，沿 `{32, 48, 64}` 三档步进：delta > 0 放大、delta < 0 缩小，钳制在两端。
pub fn zoom_step(tile_px: u32, delta: i32) -> u32 {
    let cur = clamp_tile_px(tile_px);
    let idx = TILE_PX_LEVELS.iter().position(|&v| v == cur).unwrap_or(1);
    let next = (idx as i32).saturating_add(delta).clamp(0, TILE_PX_LEVELS.len() as i32 - 1);
    TILE_PX_LEVELS[next as usize]
}

/// 视口与缩放共同决定可见格半径（每侧至少 1 格，避免 0 尺寸视口相除/空绘制）。
pub fn viewport_half_extents(viewport_w: u32, viewport_h: u32, tile_px: u32) -> (i32, i32) {
    let tile_px = clamp_tile_px(tile_px).max(1);
    (
        ((viewport_w / tile_px) / 2).max(1) as i32,
        ((viewport_h / tile_px) / 2).max(1) as i32,
    )
}

/// 屏幕像素 -> 屏幕格坐标（渲染与拾取共用同一套换算）。
pub fn screen_pixel_to_cell(x: f64, y: f64, tile_px: u32) -> (i32, i32) {
    let t = clamp_tile_px(tile_px) as f64;
    ((x / t).floor() as i32, (y / t).floor() as i32)
}

/// 屏幕格坐标 -> 该格左上角屏幕像素。
pub fn cell_to_screen_pixel(sx: i32, sy: i32, tile_px: u32) -> (u32, u32) {
    let t = clamp_tile_px(tile_px) as i32;
    (sx.saturating_mul(t).max(0) as u32, sy.saturating_mul(t).max(0) as u32)
}

/// 缩放时锚定某个像素点（通常是鼠标光标）：先换算到世界平面格，再用新缩放
/// 让该格仍落在同一像素位置，从而保证视野/指向格不漂移。
/// 返回新的相机中心平面格坐标。
pub fn center_for_zoom_anchor(
    center: [i32; 2],
    half_w: i32,
    half_h: i32,
    anchor_px: (f64, f64),
    old_tile_px: u32,
    new_tile_px: u32,
) -> [i32; 2] {
    let old_t = clamp_tile_px(old_tile_px) as f64;
    let new_tile_px = clamp_tile_px(new_tile_px);
    let new_t = new_tile_px as f64;
    // 新视口由原视口像素尺寸 / 新每格像素推出，保持渲染与鼠标共用 half_extents。
    let (new_half_w, new_half_h) = viewport_half_extents(
        (half_w.max(1) as u32) * clamp_tile_px(old_tile_px) * 2,
        (half_h.max(1) as u32) * clamp_tile_px(old_tile_px) * 2,
        new_tile_px,
    );
    let (ax, ay) = anchor_px;
    // 锚点像素所属的平面格 = center + floor(ax/old_t) - half_w
    let u = center[0] as f64 + (ax / old_t).floor() - half_w as f64;
    let v = center[1] as f64 + (ay / old_t).floor() - half_h as f64;
    // 新中心让该格在新缩放下仍处于同一格像素位置
    let cx = u + new_half_w as f64 - (ax / new_t).floor();
    let cy = v + new_half_h as f64 - (ay / new_t).floor();
    [cx.round() as i32, cy.round() as i32]
}

/// CPU 侧 2D 切片帧缓冲：与 GPU 管线使用同一套 atlas 与投影规则。
/// 既可做窗口像素呈现，也可在接入 wgpu 前用于无头验收与调试导出。
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub tile_px: u32,
    pub rgb: Vec<u8>,
}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self::with_tile_px(width, height, DEFAULT_TILE_PX)
    }

    pub fn with_tile_px(width: u32, height: u32, tile_px: u32) -> Self {
        let tile_px = clamp_tile_px(tile_px);
        Self {
            width,
            height,
            tile_px,
            rgb: vec![0; width as usize * height as usize * 3],
        }
    }

    pub fn clear(&mut self) {
        self.rgb.fill(0);
    }

    /// 缩放/视口变化时调整缓冲；仅在尺寸或每格像素真正变化时才重新分配。
    pub fn resize(&mut self, width: u32, height: u32, tile_px: u32) {
        let tile_px = clamp_tile_px(tile_px);
        if (self.width, self.height, self.tile_px) == (width, height, tile_px) {
            return;
        }
        *self = Self::with_tile_px(width, height, tile_px);
    }

    /// 当前视口 + 缩放对应的可见格半径。
    pub fn half_extents(&self) -> (i32, i32) {
        viewport_half_extents(self.width, self.height, self.tile_px)
    }

    /// 把 camera.sample 得到的可见格直接写入 RGB 缓冲。
    pub fn draw_slice(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
    ) {
        self.draw_slice_with_marker(world, camera, half_w, half_h, atlas, None, None);
    }

    /// 在投影画面之上叠加玩家碰撞体积（`player: Option<[f32; 3]>` = 足底中心浮点世界坐标），
    /// 方便无头验收与调试。使用默认雾化参数（D7：Quad 曲线、D_MAX=48、σ_max=1.5）。
    /// `zoom` 传 Some((tile_px, half_w, half_h)) 时按运行时缩放绘制；None 沿用 `self.tile_px`。
    /// `half_w/half_h` 为相机中心格半径（与 `camera.screen_cell_to_plane` 一致），
    /// `zoom.1/zoom.2` 为当前视口与缩放对应的可见格半径。
    ///
    /// 绘制流程（「以玩家平面为起点的投影、雾化与剖开面」）：
    /// 1. 每格取 `camera.sample` 的命中块。仅**垂直侧视** `depth == 0` 且 `is_solid()` 的实心块被剖开：
    ///    从暴露边界格（平面内四邻非实心剖开块，曼哈顿距离 `dist = 0`）起按
    ///    `cutout_depth_shade(dist)` 逐格向内变黑，第 5 格（`dist >= 4`）起完全黑不可见；
    ///    剖开层实心块无论 `dist` 是否为 0 都按邻接关系画倒角（第十轮修正：邻格第一命中
    ///    `is_solid()` 则合并，否则露边画倒角）；
    ///    **水平俯视**的 `d=0` 本层即玩家脚下支撑层，其 `+Y` 为空气（本身就是顶面），
    ///    故不参与向内变黑，按图集原色 + 倒角绘制（修复记录 `docs/decisions-round8-fix.md` D1）；
    ///    `d=0` 的透明块（水/梯/树苗/浆果丛）按图集绘制（水以半透明蓝叠加于后方地形）；
    ///    `depth != 0` 的所有命中块统一乘 `OFF_PLANE_SHADE = 0.55`，按纵深做雾化（颜色向浅灰淡出）
    ///    并只对这些像素做可分离高斯模糊（σ 随 d 和 tile_px 增大）。
    /// 2. 玩家碰撞体与物理同源（足底所在列、高 `PLAYER_HEIGHT - PLAYER_HEIGHT_EPS`、宽 0.6 格），
    ///    恒为亮黄色实心正交投影；不再画遮挡态。
    /// 3. 选中框/斜线/`+` 填充/掉落物/背包由调用方在其后叠加，不参与模糊。
    /// 视口外的部分自动裁剪，不 panic。
    pub fn draw_slice_with_marker(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
        player: Option<[f32; 3]>,
        zoom: Option<(u32, i32, i32)>,
    ) {
        self.draw_slice_with_fog(world, camera, half_w, half_h, atlas, player, zoom, None);
    }

    /// 与 `draw_slice_with_marker` 相同，但允许覆盖雾化/模糊参数（曲线、d_max、近/远雾色、σ_max）。
    /// 供 game/settings 接线：把 `Settings` 的 `fog_curve`、`fog_d_max`、`fog_near`、`fog_far`、
    /// `fog_sigma_max` 映射到 `FogParams` 后传入即可。
    /// `zoom.0` 未传时沿用 `self.tile_px`；雾化 σ 随 `tile_px` 线性缩放。
    pub fn draw_slice_with_fog(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
        player: Option<[f32; 3]>,
        zoom: Option<(u32, i32, i32)>,
        fog: Option<FogParams>,
    ) {
        self.draw_slice_with_visual(world, camera, half_w, half_h, atlas, player, zoom, fog, None, None);
    }

    /// D5/D7 完整视觉入口：在 `draw_slice_with_fog` 基础上接入昼夜/用户亮度与破坏进度裂纹。
    /// * `light = Some(WorldLight)`：世界地形与雾色的最终 RGB 乘 `day_night * brightness` 并 clamp 255；
    ///   玩家标记、选中框、掉落物、背包 HUD 均不受影响。
    /// * `cracks = Some(&HashMap<[i32; 3], f32>)`：按命中块的世界坐标查破坏进度 `p ∈ 0..1`，
    ///   仅在该屏幕格内叠加黑色裂纹（按阶段增加密度，不参与模糊，不覆盖玩家标记/选中框）。
    pub fn draw_slice_with_visual(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
        player: Option<[f32; 3]>,
        zoom: Option<(u32, i32, i32)>,
        fog: Option<FogParams>,
        light: Option<WorldLight>,
        cracks: Option<&std::collections::HashMap<[i32; 3], f32>>,
    ) {
        let params = fog.unwrap_or_default();
        let light = light.unwrap_or_default().clamped();
        let light_gain = light.gain();
        let (tile_px, view_half_w, view_half_h) =
            zoom.unwrap_or((self.tile_px, half_w, half_h));
        let tile_px = clamp_tile_px(tile_px);
        let stride = (ATLAS_SIZE * 4) as usize;
        let tile = tile_px as usize;
        let w = self.width as usize;
        let h = self.height as usize;
        let cols = (view_half_w * 2).max(0) as usize;
        let rows = (view_half_h * 2).max(0) as usize;
        if cols == 0 || rows == 0 || w == 0 || h == 0 {
            return;
        }

        // 第 1 步：逐屏幕格采样，收集命中块（图集 tile、纵深 d、是否实心剖开块）。
        // 像素画布只覆盖可见格区域；视口比 tile 网格大/小的边距像素保持 clear 的黑色。
        // 第八轮修复 D1：水平俯视本层是「顶面」，+Y 为空气，不再套用方块级向内变黑；
        // 仅垂直侧视保留剖开实心块的曼哈顿向内变黑。
        let cutout_enabled = camera.mode == core_slice::SliceMode::Vertical;
        let cw = cols * tile;
        let ch = rows * tile;
        let mut layer_cutout: Vec<bool> = Vec::with_capacity(cols * rows);
        let mut hits: Vec<Option<core_slice::Sample>> = Vec::with_capacity(cols * rows);
        for sy in 0..rows {
            for sx in 0..cols {
                let [u, v] = camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                let s = camera.sample(world, u, v);
                layer_cutout.push(
                    cutout_enabled && matches!(s, Some(h) if h.depth == 0 && h.block.is_solid()),
                );
                hits.push(s);
            }
        }

        // D2/D4：对剖开层实心块求到最近暴露边界格的平面内曼哈顿距离。
        // 暴露边界格（四邻有非剖开实心/空气/无命中/视口外）dist = 0，向内逐格 +1。
        // 使用行列两次线性扫描求曼哈顿距离变换（多源 BFS 的精确等价），O(cols*rows)。
        let cutout_dist = cutout_manhattan_distance(&layer_cutout, cols, rows);

        // 第 1.5 步：平面层透明水下面的第一命中（d≥1）作为水的底色，提前收集，
        // 既供第 2 步叠色，也供倒角判邻（水下的地形同样要按自己的邻居决定是否合并）。
        let mut bg_hits: Vec<Option<core_slice::Sample>> = vec![None; cols * rows];
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                if let Some(s) = hits[idx] {
                    if s.depth == 0
                        && !s.block.is_solid()
                        && s.block == core_world::BlockId::Water
                    {
                        let [u, v] =
                            camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                        bg_hits[idx] = deeper_hit(world, camera, u, v, 1);
                    }
                }
            }
        }

        // 第 2 步：按纵深做雾化，得到每列的「最前可见层」。
        // * 垂直侧视 `d=0` 且 `is_solid()`：实心剖开块，按 `cutout_depth_shade(dist)` 写入图集色×系数（dist>=4 全黑）；
        // * 水平俯视 `d=0` 且 `is_solid()`：本层顶面，按图集原色+倒角绘制（不渐暗、不模糊）；
        // * `d=0` 且透明（水/梯/树苗/浆果丛）：按图集绘制；水以半透明蓝叠加于后方地形；
        // * `d>0`：所有命中块（含透明块）按纵深雾化，之后参与高斯模糊。
        // `front[idx] != 0` 表示该列有可见图集像素（d=0 透明或 d>0 命中）。
        let mut fogged: Vec<f32> = vec![0.0; cw * ch * 3];
        let mut cutout_shade: Vec<f32> = vec![0.0; cols * rows];
        let mut front: Vec<u8> = vec![0; cols * rows];
        let mut blurred_mask: Vec<bool> = vec![false; cols * rows];
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                let Some(s) = hits[idx] else {
                    if layer_cutout[idx] {
                        let shade = cutout_depth_shade(cutout_dist[idx]);
                        cutout_shade[idx] = shade;
                        front[idx] = u8::from(shade > 0.0);
                    }
                    continue;
                };
                // 若平面层为透明水，先把后方第一命中（d>0）作为底色写入，再叠加水。
                // 若平面层为实心剖开块，按方块级向内变黑系数绘制，不写后方地形；其它情况只画 s 本身。
                let background = bg_hits[idx];
                let layers = background.into_iter().chain(std::iter::once(s));
                for s in layers {
                    let solid = s.block.is_solid();
                    let draw_atlas = s.depth > 0 || !solid || !cutout_enabled;
                    front[idx] = u8::from(draw_atlas);
                    if !draw_atlas {
                        // 剖开实心块：整格同色系数（按平面内曼哈顿距离向内变黑），
                        // 暴露边界格保留材质色 + 倒角，向内逐格递减，dist>=4 全黑。
                        let shade = cutout_depth_shade(cutout_dist[idx]);
                        cutout_shade[idx] = shade;
                        front[idx] = u8::from(shade > 0.0);
                        if shade <= 0.0 {
                            continue;
                        }
                        let t = s.tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
                        let px = (t % ATLAS_COLS) as usize * TILE_PX as usize;
                        let py = (t / ATLAS_COLS) as usize * TILE_PX as usize;
                        // 剖开层实心块一律按邻接关系画倒角（第十轮修正：取消「暴露边界格不画倒角」的旧规则）：
                        // 某侧邻居屏幕格的第一命中方块 `is_solid()` 为真 → 该侧合并；
                        // 否则（空气/无命中/非 solid/视口外）该侧露边画倒角。
                        // 这样剖开地面贴着空气（地表顶面、地形断口）的一侧也会显示受光/背光倒角。
                        let same_cutout = |dx: i32, dy: i32| -> bool {
                            let nx = sx as i32 + dx;
                            let ny = sy as i32 + dy;
                            if nx < 0 || nx >= cols as i32 || ny < 0 || ny >= rows as i32 {
                                return false;
                            }
                            hits[ny as usize * cols + nx as usize]
                                .as_ref()
                                .is_some_and(|h| h.block.is_solid())
                        };
                        let (top_open, bottom_open, left_open, right_open) = (
                            !same_cutout(0, -1),
                            !same_cutout(0, 1),
                            !same_cutout(-1, 0),
                            !same_cutout(1, 0),
                        );
                        for dy in 0..tile {
                            let ay = dy * TILE_PX as usize / tile;
                            for dx in 0..tile {
                                let ax = dx * TILE_PX as usize / tile;
                                let ai = (py + ay) * stride + (px + ax) * 4;
                                let o = (sy * tile + dy) * cw * 3 + (sx * tile + dx) * 3;
                                let bevel = bevel_factor(ax, ay, top_open, left_open, bottom_open, right_open);
                                for c in 0..3 {
                                    fogged[o + c] = atlas[ai + c] as f32 * bevel * shade;
                                }
                            }
                        }
                        continue;
                    }
                    blurred_mask[idx] = s.depth > 0;
                    let alpha = if s.depth > 0 {
                        fog_alpha_curve(params.curve, s.depth as f32, params.d_max)
                    } else {
                        0.0
                    };
                    // D1：取消分层阶梯与深度等高线；凡 ray_depth != 0 统一压暗 OFF_PLANE_SHADE。
                    let off_plane_shade = if s.depth != 0 { OFF_PLANE_SHADE } else { 1.0 };
                    let fog_c = [
                        params.near[0] as f32 + (params.far[0] as f32 - params.near[0] as f32) * alpha,
                        params.near[1] as f32 + (params.far[1] as f32 - params.near[1] as f32) * alpha,
                        params.near[2] as f32 + (params.far[2] as f32 - params.near[2] as f32) * alpha,
                    ];
                    let blend = if s.depth == 0 && s.block == core_world::BlockId::Water {
                        0.65
                    } else {
                        1.0
                    };
                    let t = s.tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
                    let px = (t % ATLAS_COLS) as usize * TILE_PX as usize;
                    let py = (t / ATLAS_COLS) as usize * TILE_PX as usize;
                    // 倒角判邻（第九轮 D2）：看四邻屏幕格当前显示的方块（`hits[ni]` 第一命中）
                    // 是否 `is_solid()`。任意不可穿过方块（同种/异种、同深度/异深度）相邻 →
                    // 该侧合并且不画倒角（连成一整块）；空气/无命中/水/梯/树苗/浆果丛/视口外 → 露边。
                    let solid_neighbor_at = |dx: i32, dy: i32| -> bool {
                        let nx = sx as i32 + dx;
                        let ny = sy as i32 + dy;
                        if nx < 0 || nx >= cols as i32 || ny < 0 || ny >= rows as i32 {
                            return false;
                        }
                        let ni = ny as usize * cols + nx as usize;
                        hits[ni].as_ref().is_some_and(|h| h.block.is_solid())
                    };
                    let top_open = !solid_neighbor_at(0, -1);
                    let bottom_open = !solid_neighbor_at(0, 1);
                    let left_open = !solid_neighbor_at(-1, 0);
                    let right_open = !solid_neighbor_at(1, 0);
                    for dy in 0..tile {
                        let ay = dy * TILE_PX as usize / tile;
                        for dx in 0..tile {
                            let ax = dx * TILE_PX as usize / tile;
                            let ai = (py + ay) * stride + (px + ax) * 4;
                            let ox = sx * tile + dx;
                            let oy = sy * tile + dy;
                            let o = (oy * cw + ox) * 3;
                            let bevel = bevel_factor(ax, ay, top_open, left_open, bottom_open, right_open);
                            for c in 0..3 {
                                // 材质包倒角与 D1 非本层统一变暗同时生效（本地第七轮语义优先）。
                                let base = atlas[ai + c] as f32 * if alpha == 0.0 && blend < 1.0 { 1.0 } else { bevel };
                                let shaded = base * off_plane_shade;
                                let col = shaded + (fog_c[c] - shaded) * alpha;
                                fogged[o + c] = if blend < 1.0 {
                                    col * blend + fogged[o + c] * (1.0 - blend)
                                } else {
                                    col
                                };
                            }
                        }
                    }
                }
            }
        }

        // 第 3 步：只对雾化地形做高斯模糊。σ 随该格纵深 d 与 tile_px 增大（按像素权重），
        // 可分离两遍：先水平、后垂直。邻域采样源是第 2 步的 `fogged`（剖开格/无命中格为黑 0）。
        // 只处理存在 d>0 命中的屏幕格；剖开格（d=0 实心）与玩家/选中框不参与。
        let any_blur = blurred_mask.iter().any(|&b| b);
        if any_blur {
            let mut tmp: Vec<f32> = vec![0.0; cw * ch * 3];
            // 水平遍：每个屏幕格按其纵深 d 对应的 σ 生成归一化 kernel，邻域可跨格取 `fogged`。
            for sy in 0..rows {
                for sx in 0..cols {
                    let idx = sy * cols + sx;
                    let Some(s) = hits[idx] else { continue };
                    if s.depth <= 0 {
                        continue;
                    }
                    let sigma = fog_sigma_with_params(s.depth, &params, tile_px).max(0.0);
                    if sigma <= 0.0 {
                        for dy in 0..tile {
                            let oy = sy * tile + dy;
                            for dx in 0..tile {
                                let ox = sx * tile + dx;
                                let o = (oy * cw + ox) * 3;
                                tmp[o..o + 3].copy_from_slice(&fogged[o..o + 3]);
                            }
                        }
                        continue;
                    }
                    let rr = (3.0 * sigma).ceil() as i32;
                    let mut kern: Vec<f32> = Vec::with_capacity((2 * rr + 1) as usize);
                    let mut ks = 0.0f32;
                    for k in -rr..=rr {
                        let v = (-(k * k) as f32 / (2.0 * sigma * sigma)).exp();
                        kern.push(v);
                        ks += v;
                    }
                    for v in kern.iter_mut() {
                        *v /= ks;
                    }
                    for dy in 0..tile {
                        let oy = sy * tile + dy;
                        for dx in 0..tile {
                            let ox = sx * tile + dx;
                            let mut acc = [0.0f32; 3];
                            for (ki, &kv) in kern.iter().enumerate() {
                                let k = ki as i32 - rr;
                                let nx = (ox as i32 + k).clamp(0, cw as i32 - 1) as usize;
                                let no = (oy * cw + nx) * 3;
                                for c in 0..3 {
                                    acc[c] += fogged[no + c] * kv;
                                }
                            }
                            let o = (oy * cw + ox) * 3;
                            tmp[o..o + 3].copy_from_slice(&acc);
                        }
                    }
                }
            }
            // 垂直遍：对 `tmp` 做同样处理，写回 `fogged` 后统一落盘。
            for sy in 0..rows {
                for sx in 0..cols {
                    let idx = sy * cols + sx;
                    let Some(s) = hits[idx] else { continue };
                    if s.depth <= 0 {
                        continue;
                    }
                    let sigma = fog_sigma_with_params(s.depth, &params, tile_px).max(0.0);
                    if sigma <= 0.0 {
                        continue;
                    }
                    let rr = (3.0 * sigma).ceil() as i32;
                    let mut kern: Vec<f32> = Vec::with_capacity((2 * rr + 1) as usize);
                    let mut ks = 0.0f32;
                    for k in -rr..=rr {
                        let v = (-(k * k) as f32 / (2.0 * sigma * sigma)).exp();
                        kern.push(v);
                        ks += v;
                    }
                    for v in kern.iter_mut() {
                        *v /= ks;
                    }
                    for dy in 0..tile {
                        let oy = sy * tile + dy;
                        for dx in 0..tile {
                            let ox = sx * tile + dx;
                            let mut acc = [0.0f32; 3];
                            for (ki, &kv) in kern.iter().enumerate() {
                                let k = ki as i32 - rr;
                                let ny = (oy as i32 + k).clamp(0, ch as i32 - 1) as usize;
                                let no = (ny * cw + ox) * 3;
                                for c in 0..3 {
                                    acc[c] += tmp[no + c] * kv;
                                }
                            }
                            let o = (oy * cw + ox) * 3;
                            fogged[o..o + 3].copy_from_slice(&acc);
                        }
                    }
                }
            }
        }

        // 第 4 步：把雾化+模糊后的地形写入 RGB 缓冲，并应用 D5 昼夜/亮度与 D7 破坏裂纹。
        // 只写有可见图集的屏幕格：d>0 命中、d=0 透明块、水平 d=0 顶面与 dist<=3 的实心剖开格；
        // dist>=4 的实心剖开格与无命中格保持黑色。
        // D5 世界亮度乘在地形/雾色上并 clamp 255；玩家标记/选中框/掉落物在此之后绘制，不受影响。
        // D7 裂纹按该屏幕格命中块的世界坐标查进度 p，仅在该格内叠加黑色纹理，不参与第 3 步模糊。
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                if front[idx] == 0 {
                    continue;
                }
                let progress: f32 = cracks
                    .and_then(|m| hits[idx].as_ref().and_then(|s| m.get(&s.world_pos).copied()))
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let stage = crack_stage(progress);
                for dy in 0..tile {
                    let oy = sy * tile + dy;
                    if oy >= h {
                        continue;
                    }
                    for dx in 0..tile {
                        let ox = sx * tile + dx;
                        if ox >= w {
                            continue;
                        }
                        let o = (oy * cw + ox) * 3;
                        let d = (oy * w + ox) * 3;
                        let mut rgb = [
                            (fogged[o] * light_gain).round().clamp(0.0, 255.0) as u8,
                            (fogged[o + 1] * light_gain).round().clamp(0.0, 255.0) as u8,
                            (fogged[o + 2] * light_gain).round().clamp(0.0, 255.0) as u8,
                        ];
                        if stage > 0 && crack_mask(dx, dy, tile, stage) {
                            // 裂纹为黑色，随阶段/进度略微加深；只压暗该屏幕格像素
                            let darkness = (0.85 + 0.15 * progress).clamp(0.0, 1.0);
                            for c in 0..3 {
                                rgb[c] = ((rgb[c] as f32) * (1.0 - darkness)).round() as u8;
                            }
                        }
                        self.rgb[d..d + 3].copy_from_slice(&rgb);
                    }
                }
            }
        }

        // 第 6 步：玩家碰撞体积。与 `game::Game::body_cells` / `collides` 严格同源——
        // 占足底所在列 `(floor(px), floor(pz))`，宽度 `PLAYER_WIDTH = 0.6` 格
        // （中心 ±PLAYER_HALF_W = ±0.3），第九轮 D3 起 `PLAYER_HEIGHT = 1.0`：垂直竖矩形
        // 画满 `[py, py + PLAYER_HEIGHT]`（一格高，不再减 `PLAYER_HEIGHT_EPS`）。
        // 坐标换算与 `core_slice::SliceCamera::world_to_plane` 一致：
        // * 水平俯视：平面格 `(u, v) = (x, z)`，取所在列中心 `(cx+0.5, cz+0.5)`，
        //   绘制 0.6×0.6 格小方块；
        // * 垂直侧视：平面格 `(u, v) = (x, -y)`（South）或 `(z, -y)`（West），
        //   水平中心仍为所在列中心，脚底 `v = -py`、上界 `v = -(py + H)`；
        //   因屏幕 y 向下递增，`v_to_px(v_top) < v_to_px(v_bot)`，故脚底在下、头顶在上。
        // 玩家永远在最前层：恒为亮黄色 `[255,220,80]` 实心，不受昼夜/亮度影响。
        if let Some(p) = player {
            let half = PLAYER_WIDTH * 0.5;
            let tile = tile_px as f32;
            // 平面坐标 u → 屏幕像素 x：u 所在格 k 的屏幕格为 k - center + view_half。
            let u_to_px = |u: f32| -> f32 { (u - camera.center[0] as f32 + view_half_w as f32) * tile };
            let v_to_px = |v: f32| -> f32 { (v - camera.center[1] as f32 + view_half_h as f32) * tile };
            let cx = p[0].floor() as i32;
            let cz = p[2].floor() as i32;
            let py = p[1];
            // 玩家在平面上的占格中心：水平取所在列中心 (cx+0.5, cz+0.5)；垂直水平轴同理。
            let (u_mid, v_mid, v_top, v_bot) = match camera.mode {
                core_slice::SliceMode::Horizontal => {
                    // 水平俯视：黄色碰撞块取玩家所在列中心 (cx+0.5, cz+0.5)，0.6×0.6 格
                    // （core_slice::world_to_plane 的水平投影为 [x, z]，与高度无关）。
                    (cx as f32 + 0.5, cz as f32 + 0.5, 0.0, 0.0)
                }
                core_slice::SliceMode::Vertical => {
                    let axis = match camera.facing {
                        core_slice::Facing::South => cx as f32 + 0.5,
                        core_slice::Facing::West => cz as f32 + 0.5,
                    };
                    (axis, 0.0, -(py + PLAYER_HEIGHT), -py)
                }
            };
            let (x0, x1, y0, y1) = match camera.mode {
                core_slice::SliceMode::Horizontal => (
                    u_to_px(u_mid - half),
                    u_to_px(u_mid + half),
                    v_to_px(v_mid - half),
                    v_to_px(v_mid + half),
                ),
                core_slice::SliceMode::Vertical => (
                    u_to_px(u_mid - half),
                    u_to_px(u_mid + half),
                    v_to_px(v_top),
                    v_to_px(v_bot),
                ),
            };
            let color = [255, 220, 80];
            let (ix0, iy0) = (x0.round() as i32, y0.round() as i32);
            let (ix1, iy1) = (x1.round() as i32, y1.round() as i32);
            for oy in iy0..iy1 {
                if oy < 0 || oy >= self.height as i32 {
                    continue;
                }
                for ox in ix0..ix1 {
                    if ox < 0 || ox >= self.width as i32 {
                        continue;
                    }
                    let o = (oy as usize * self.width as usize + ox as usize) * 3;
                    self.rgb[o..o + 3].copy_from_slice(&color);
                }
            }
        }
    }

    /// 旧版选中样式（仅保留兼容，第九轮 D1 起 main.rs 不再调用）：在屏幕格 (sx,sy) 画一圈高亮边框。
    pub fn draw_outline(&mut self, sx: i32, sy: i32, color: [u8; 3]) {
        self.draw_outline_marked(sx, sy, color, false, false);
    }

    /// 旧版选中样式（仅保留兼容，第九轮 D1 起 main.rs 不再调用）：在屏幕格 (sx,sy) 画选中框；`hatched = true` 时边框内叠加 45° 斜线填充，
    /// 表示不可操作（超距 / 被实体方块阻挡 / 无投影命中）。斜线与红框同色，不参与地形模糊。
    pub fn draw_outline_hatched(&mut self, sx: i32, sy: i32, color: [u8; 3], hatched: bool) {
        self.draw_outline_marked(sx, sy, color, hatched, false);
    }

    /// D3：在 `draw_outline_hatched` 基础上，当 `plus = true` 时在框内画多个 `+` 号
    /// （同色，间距 `max(4, tile_px / 4)`），表示跨平面操作；与斜线填充可叠加。
    /// `draw_outline` / `draw_outline_hatched` 均委托本函数（plus=false），行为不变。
    pub fn draw_outline_marked(
        &mut self,
        sx: i32,
        sy: i32,
        color: [u8; 3],
        hatched: bool,
        plus: bool,
    ) {
        if sx < 0 || sy < 0 {
            return;
        }
        let tile_px = self.tile_px;
        let x0 = sx as usize * tile_px as usize;
        let y0 = sy as usize * tile_px as usize;
        let edge = tile_px as usize - 1;
        let spacing = hatch_spacing(tile_px);
        let width = hatch_width(tile_px);
        for k in 0..tile_px as usize {
            for &(ox, oy) in &[(k, 0), (k, tile_px as usize - 1), (0, k), (tile_px as usize - 1, k)] {
                let (x, y) = (x0 + ox, y0 + oy);
                if x < self.width as usize && y < self.height as usize {
                    let o = (y * self.width as usize + x) * 3;
                    self.rgb[o..o + 3].copy_from_slice(&color);
                }
            }
        }
        if hatched {
            // 45° 斜线：(dx + dy) % spacing < width，只画边框内部。
            for dy in 1..edge {
                for dx in 1..edge {
                    if (dx + dy) % spacing >= width {
                        continue;
                    }
                    let (x, y) = (x0 + dx, y0 + dy);
                    if x < self.width as usize && y < self.height as usize {
                        let o = (y * self.width as usize + x) * 3;
                        self.rgb[o..o + 3].copy_from_slice(&color);
                    }
                }
            }
        }
        if plus {
            let step = plus_mark_spacing(tile_px);
            let mut cy = step;
            while cy < edge {
                let mut cx = step;
                while cx < edge {
                    for k in -1..=1 {
                        for &(ox, oy) in &[(cx as i32 + k, cy as i32), (cx as i32, cy as i32 + k)] {
                            if ox <= 0 || ox >= tile_px as i32 - 1
                                || oy <= 0 || oy >= tile_px as i32 - 1
                            {
                                continue;
                            }
                            let (x, y) = (x0 + ox as usize, y0 + oy as usize);
                            if x < self.width as usize && y < self.height as usize {
                                let o = (y * self.width as usize + x) * 3;
                                self.rgb[o..o + 3].copy_from_slice(&color);
                            }
                        }
                    }
                    cx += step;
                }
                cy += step;
            }
        }
    }

    /// 第九轮 D1：选中光标改为左右两半图标（完全取代旧的外框/斜线/`+`，main.rs 只调用本函数）。
    /// * 左半格 `x ∈ [0, tile/2)`：**小锤子**图标。绿色 ⇔ `mine_ok`（可破坏）；红色 ⇔ 不可破坏。
    /// * 右半格 `x ∈ [tile/2, tile)`：**小方块**图标。绿色 ⇔ `place_ok`（可放置）；红色 ⇔ 不可放置。
    ///
    /// 图标用 16×16 归一化掩码按比例坐标绘制，适配 32/48/64 px 三档；超出画面自动裁剪；
    /// 两半各自只画在自己的半格内，互不串色；背景像素保持透明（不覆盖地形）。
    pub fn draw_selection_glyphs(&mut self, sx: i32, sy: i32, mine_ok: bool, place_ok: bool) {
        if sx < 0 || sy < 0 {
            return;
        }
        let tile = self.tile_px as usize;
        if tile == 0 {
            return;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        let x0 = sx as usize * tile;
        let y0 = sy as usize * tile;
        let mine_color = if mine_ok { GLYPH_GREEN } else { GLYPH_RED };
        let place_color = if place_ok { GLYPH_GREEN } else { GLYPH_RED };
        let half = (tile / 2).max(1);
        let t = TILE_PX as usize;
        for dy in 0..tile {
            let y = y0 + dy;
            if y >= h {
                break;
            }
            let ty = (dy * t / tile).min(t - 1);
            let row_mask = HAMMER_MASK[ty];
            for dx in 0..tile {
                let x = x0 + dx;
                if x >= w {
                    break;
                }
                let color = if dx < half {
                    let tx = (dx * t / half).min(t - 1);
                    if row_mask & (1u16 << (t - 1 - tx)) == 0 {
                        continue;
                    }
                    mine_color
                } else {
                    let tx = ((dx - half) * t / (tile - half).max(1)).min(t - 1);
                    if !cube_mask(tx, ty) {
                        continue;
                    }
                    place_color
                };
                let o = (y * w + x) * 3;
                self.rgb[o..o + 3].copy_from_slice(&color);
            }
        }
    }

    /// 在屏幕格 (sx,sy) 叠加一个缩小的方块图案（掉落物图标）。
    /// 取图集中对应 tile 的中心像素并缩放到 10x10，外圈加亮/暗像素描边，
    /// 与底层方块区分开；超出画面自动裁剪。支持运行时缩放 `tile_px`。
    pub fn draw_drop_icon_px(
        &mut self,
        sx: i32,
        sy: i32,
        tile: u16,
        atlas: &[u8],
        horizontal: bool,
        tile_px: i32,
    ) {
        let tile_px = tile_px.max(4) as usize;
        let icon_px = (tile_px * 10 / 16).max(4);
        if sx < 0 || sy < 0 {
            return;
        }
        let scaled_tile = (tile as u32) % (ATLAS_COLS * ATLAS_ROWS);
        let tx = (scaled_tile % ATLAS_COLS) as usize * TILE_PX as usize;
        let ty = (scaled_tile / ATLAS_COLS) as usize * TILE_PX as usize;
        let x0 = sx as usize * tile_px + ((tile_px - icon_px) / 2);
        let y0 = sy as usize * tile_px + ((tile_px - icon_px) / 2);
        for dy in 0..icon_px {
            let oy = y0 + dy;
            if oy >= self.height as usize {
                continue;
            }
            let ay = ty + 3 + dy * 10 / icon_px;
            for dx in 0..icon_px {
                let ox = x0 + dx;
                if ox >= self.width as usize {
                    continue;
                }
                let o = (oy * self.width as usize + ox) * 3;
                if dx == 0 || dy == 0 || dx == icon_px - 1 || dy == icon_px - 1 {
                    // 深色描边让浅色掉落物（如沙子）也能辨认
                    self.rgb[o..o + 3].copy_from_slice(&[24, 22, 20]);
                    continue;
                }
                let ax = tx + 3 + dx * 10 / icon_px;
                let ai = (ay * ATLAS_SIZE as usize + ax) * 4;
                // 轻微提亮 + 暖色描边感，突出「可拾取」而非地形本身
                for c in 0..3 {
                    self.rgb[o + c] = (atlas[ai + c] as f32 * if horizontal { 1.12 } else { 1.18 })
                        .min(255.0) as u8;
                }
            }
        }
    }

    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgb.len() + 32);
        out.extend_from_slice(format!("P6\n{} {}\n255\n", self.width, self.height).as_bytes());
        out.extend_from_slice(&self.rgb);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_size_is_32_bytes() {
        assert_eq!(std::mem::size_of::<TileInstance>(), 32);
        assert_eq!(instance_buffer_bytes(100_000), 3_200_000);
    }

    #[test]
    fn atlas_uv_matches_tile_index() {
        let a = TileInstance::new([1, 2], 0, false, 0);
        assert_eq!(a.atlas_uv, [0.0, 0.0, 0.125, 0.125]);
        let b = TileInstance::new([1, 2], 9, true, 2);
        assert_eq!(b.atlas_uv, [0.125, 0.125, 0.25, 0.25]);
        assert_eq!(b.flags & 1, 1);
    }

    #[test]
    fn atlas_rgba_has_correct_size() {
        let buf = build_atlas_rgba();
        assert_eq!(buf.len(), ATLAS_SIZE as usize * (TILE_PX * ATLAS_ROWS) as usize * 4);
        assert!(buf.iter().any(|&b| b != 0));
    }

    #[test]
    fn embedded_anima_atlas_is_full_size_and_pure_material() {
        use core_world::BlockId;
        assert_eq!(ATLAS_ANIMA_RGBA.len(), ATLAS_RGBA_LEN);
        assert!(ATLAS_ANIMA_RGBA.chunks_exact(4).all(|p| p[3] == 255), "atlas is fully opaque");
        let atlas = build_atlas_rgba();
        // 草方块顶面(2)与侧面(34)不同：侧面是上绿下土的断面
        assert_ne!(
            atlas_px(&atlas, BlockId::Grass.atlas_tile(true), 8, 8),
            atlas_px(&atlas, BlockId::Grass.atlas_tile(false), 8, 8),
        );
        // 图集只存纯材质：倒角由渲染时按邻居/深度实时叠加，边缘不再烘焙统一暗边
        assert_eq!(atlas, ATLAS_ANIMA_RGBA.to_vec());
        // 未使用槽位保持纯黑不透明（与旧图集约定一致）
        assert_eq!(atlas_px(&atlas, 12, 8, 8), [0, 0, 0]);
    }

    #[test]
    fn bevel_factor_follows_top_left_light_and_horizontal_priority() {
        // 非边缘像素（含次外圈）不受影响
        assert_eq!(bevel_factor(8, 8, true, true, true, true), 1.0);
        assert_eq!(bevel_factor(7, 7, true, true, true, true), 1.0);
        assert_eq!(bevel_factor(14, 8, true, true, true, true), 1.0, "only the outer 1 texel is beveled");
        assert_eq!(bevel_factor(8, 14, true, true, true, true), 1.0);
        // 上/左受光提亮、下/右背光压暗
        assert_eq!(bevel_factor(0, 8, false, true, false, false), BEVEL_HIGHLIGHT);
        assert_eq!(bevel_factor(8, 0, true, false, false, false), BEVEL_HIGHLIGHT);
        assert_eq!(bevel_factor(15, 8, false, false, false, true), BEVEL_SHADOW);
        assert_eq!(bevel_factor(8, 15, false, false, true, false), BEVEL_SHADOW);
        // 左上角 / 右下角更强调
        assert_eq!(bevel_factor(0, 0, true, true, false, false), BEVEL_CORNER_HIGHLIGHT);
        assert_eq!(bevel_factor(15, 15, false, false, true, true), BEVEL_CORNER_SHADOW);
        // 水平边优先于垂直边：右上角跟随上边提亮，左下角跟随下边压暗
        assert_eq!(bevel_factor(15, 0, true, false, false, true), BEVEL_HIGHLIGHT);
        assert_eq!(bevel_factor(0, 15, false, true, true, false), BEVEL_SHADOW);
        // 被同种同深度邻居合并的一侧（未暴露）不画倒角
        assert_eq!(bevel_factor(0, 0, false, false, false, false), 1.0);
        assert_eq!(bevel_factor(15, 8, false, false, false, false), 1.0);
        assert_eq!(bevel_factor(0, 8, false, false, false, false), 1.0);
    }

    fn tinted(p: [u8; 3], k: f32) -> [u8; 3] {
        [0, 1, 2].map(|c| (p[c] as f32 * k).round().clamp(0.0, 255.0) as u8)
    }

    #[test]
    fn same_block_same_depth_neighbors_merge_and_exposed_or_different_blocks_keep_bevel() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 第九轮 D3：水平 y_plane = player[1]；玩家 y=2 → y_plane=2。
        // 本层放 [石头][石头][木板]（相邻均为实心 → 第九轮 D2 一律合并去倒角），
        // 最右侧 x=3 留空气 → 露边。再用非实心（梯子）单测「非 solid 邻居不合并」。
        world.set_block(0, 2, 0, BlockId::Stone);
        world.set_block(1, 2, 0, BlockId::Stone);
        world.set_block(2, 2, 0, BlockId::Plank);
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 2, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params));
        let px_at = |fb: &FrameBuffer, u: i32, v: i32, dx: usize, dy: usize| -> [u8; 3] {
            let [sx, sy] = cam.plane_to_screen_cell(u, v, 8, 6);
            fb_px(fb, sx as usize * MIN_TILE_PX as usize + dx, sy as usize * MIN_TILE_PX as usize + dy)
        };
        let stone = BlockId::Stone.atlas_tile(true);
        let plank = BlockId::Plank.atlas_tile(true);
        let raw = |p: [u8; 3]| p;
        // 1) 同种实心相邻（石头|石头）：接缝两侧都不画倒角，直接用材质原色连接
        assert_eq!(px_at(&fb, 0, 0, 30, 16), raw(atlas_px(&atlas, stone, 15, 8)), "merged seam: left tile right column");
        assert_eq!(px_at(&fb, 1, 0, 2, 16), raw(atlas_px(&atlas, stone, 1, 8)), "merged seam: right tile left column");
        assert_eq!(px_at(&fb, 0, 0, 16, 16), raw(atlas_px(&atlas, stone, 8, 8)), "merged interior untouched");
        // 2) 异种实心相邻（石头|木板，第九轮 D2）：同样合并去倒角，各自接缝侧回到原色
        assert_eq!(px_at(&fb, 1, 0, 31, 16), raw(atlas_px(&atlas, stone, 15, 8)), "stone right side merged with plank");
        assert_eq!(px_at(&fb, 2, 0, 0, 16), raw(atlas_px(&atlas, plank, 0, 8)), "plank left side merged with stone");
        // 3) 合并体的外轮廓仍露边：左上受光提亮、右下背光压暗（木板右邻空气 → 露边）
        assert_eq!(px_at(&fb, 0, 0, 0, 16), raw(tinted(atlas_px(&atlas, stone, 0, 8), BEVEL_HIGHLIGHT)), "outer left lit");
        assert_eq!(px_at(&fb, 0, 0, 16, 0), raw(tinted(atlas_px(&atlas, stone, 8, 0), BEVEL_HIGHLIGHT)), "top exposed lit");
        assert_eq!(px_at(&fb, 0, 0, 16, 31), raw(tinted(atlas_px(&atlas, stone, 8, 15), BEVEL_SHADOW)), "bottom exposed shadowed");
        assert_eq!(px_at(&fb, 2, 0, 31, 16), raw(tinted(atlas_px(&atlas, plank, 15, 8), BEVEL_SHADOW)), "right side facing air shadowed");
        // 4) 非实心邻居（梯子）不参与合并：实心方块的接缝侧仍露边
        let mut w2 = VoxelWorld::new();
        w2.set_block(0, 2, 0, BlockId::Stone);
        w2.set_block(1, 2, 0, BlockId::Ladder);
        let mut fb2 = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb2.draw_slice_with_fog(&w2, &cam, 8, 6, &atlas, None, None, Some(FogParams { sigma_max: 0.0, ..FogParams::default() }));
        let ladder = BlockId::Ladder.atlas_tile(true);
        assert_eq!(px_at(&fb2, 0, 0, 31, 16), raw(tinted(atlas_px(&atlas, stone, 15, 8), BEVEL_SHADOW)), "stone next to non-solid ladder keeps shadow edge");
        // 梯子左侧邻居是实心石头 → 该侧合并（无倒角）；右侧为空气 → 露边压暗。
        assert_eq!(px_at(&fb2, 1, 0, 0, 16), raw(atlas_px(&atlas, ladder, 0, 8)), "ladder left side merged with solid stone");
        assert_eq!(px_at(&fb2, 1, 0, 31, 16), raw(tinted(atlas_px(&atlas, ladder, 15, 8), BEVEL_SHADOW)), "ladder right side facing air keeps shadow edge");
    }

    #[test]
    fn same_block_at_different_depth_keeps_bevel_edge() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 第九轮 D2：只要屏幕格四邻的第一命中方块 `is_solid()` 就合并去倒角，
        // 不再要求「同 BlockId 且同 depth」——异种、异深度台阶相邻也视为连成一体。
        // 玩家 y=3 → y_plane=3。x<=0 的石头在 y=1（depth=2），x>=1 的石头抬高到 y=2（depth=1）。
        for x in -6..=6 {
            for z in -6..=6 {
                if x <= 0 {
                    world.set_block(x, 1, z, BlockId::Stone);
                } else {
                    world.set_block(x, 2, z, BlockId::Plank);
                }
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 3, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params.clone()));
        // 第九轮 D2：x=1 列（depth=1 木板）左邻是 depth=2 石头，二者均 solid → 合并去倒角。
        // tile_px=32 时像素 dx=0,dy=8 采样图集 (ax,ay)=(0,4)；σ=0 无模糊，期望 = 原色×0.55（无倒角）。
        let [sx, sy] = cam.plane_to_screen_cell(1, 0, 8, 6);
        let plank = BlockId::Plank.atlas_tile(true);
        let merged = fogged_pixel(atlas_px(&atlas, plank, 0, 4), 1, &params, true);
        assert_near(
            fb_px(&fb, sx as usize * MIN_TILE_PX as usize, sy as usize * MIN_TILE_PX as usize + 8),
            merged,
            3,
            "different block/depth solid neighbour merges: no bevel on shared seam",
        );
        // 对照：最右列 x=6 的右邻视口外 → 露边压暗
        let [sx2, sy2] = cam.plane_to_screen_cell(6, 0, 8, 6);
        let lit = tinted(atlas_px(&atlas, plank, 15, 4), BEVEL_SHADOW);
        assert_near(
            fb_px(&fb, sx2 as usize * MIN_TILE_PX as usize + 31, sy2 as usize * MIN_TILE_PX as usize + 8),
            fogged_pixel(lit, 1, &params, true),
            3,
            "exposed right edge keeps shadow bevel",
        );
    }

    #[test]
    fn zoom_clamp_and_step_bounds() {
        assert_eq!(MIN_TILE_PX, 32);
        assert_eq!(DEFAULT_TILE_PX, 48);
        assert_eq!(MAX_TILE_PX, 64);
        assert_eq!(TILE_PX_LEVELS, [32, 48, 64]);
        assert_eq!(clamp_tile_px(0), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(8), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(31), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(32), 32);
        assert_eq!(clamp_tile_px(33), 48);
        assert_eq!(clamp_tile_px(47), 48);
        assert_eq!(clamp_tile_px(48), 48);
        assert_eq!(clamp_tile_px(49), 64);
        assert_eq!(clamp_tile_px(63), 64);
        assert_eq!(clamp_tile_px(64), 64);
        assert_eq!(clamp_tile_px(DEFAULT_TILE_PX), DEFAULT_TILE_PX);
        assert_eq!(clamp_tile_px(999), MAX_TILE_PX);
        assert_eq!(zoom_factor(DEFAULT_TILE_PX), 1.0);
        assert!((zoom_factor(MIN_TILE_PX) - 32.0 / 48.0).abs() < 1e-6);
        assert!((zoom_factor(MAX_TILE_PX) - 64.0 / 48.0).abs() < 1e-6);
        assert_eq!(zoom_step(MIN_TILE_PX, 1), DEFAULT_TILE_PX);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, 1), MAX_TILE_PX);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, -1), MIN_TILE_PX);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, 100), MAX_TILE_PX);
        assert_eq!(zoom_step(MIN_TILE_PX, -100), MIN_TILE_PX);
        assert_eq!(zoom_step(MAX_TILE_PX, 100), MAX_TILE_PX);
        assert_eq!(zoom_step(49, -1), DEFAULT_TILE_PX);
        // 量化保证任意档位都落在合法集合内
        for px in 0..=128 {
            let c = clamp_tile_px(px);
            assert!(TILE_PX_LEVELS.contains(&c));
        }
    }

    #[test]
    fn screen_pixel_and_cell_roundtrip() {
        for tile_px in TILE_PX_LEVELS {
            for (sx, sy) in [(0, 0), (1, 3), (29, 17), (100, 60)] {
                let (x, y) = cell_to_screen_pixel(sx, sy, tile_px);
                assert_eq!(screen_pixel_to_cell(x as f64, y as f64, tile_px), (sx, sy));
                assert_eq!(
                    screen_pixel_to_cell(x as f64 + tile_px as f64 - 1.0, y as f64 + tile_px as f64 - 1.0, tile_px),
                    (sx, sy)
                );
            }
        }
        assert_eq!(screen_pixel_to_cell(-1.0, -1.0, MIN_TILE_PX), (-1, -1));
        assert_eq!(screen_pixel_to_cell(0.0, MIN_TILE_PX as f64 - 1.0, MIN_TILE_PX), (0, 0));
        assert_eq!(screen_pixel_to_cell(MIN_TILE_PX as f64, MIN_TILE_PX as f64, MIN_TILE_PX), (1, 1));
    }

    #[test]
    fn viewport_half_extents_shrink_when_zooming_in() {
        assert_eq!(viewport_half_extents(960, 576, 8), (15, 9), "clamped to 32px min");
        assert_eq!(viewport_half_extents(960, 576, 32), (15, 9));
        assert_eq!(viewport_half_extents(960, 576, DEFAULT_TILE_PX), (10, 6));
        assert_eq!(viewport_half_extents(960, 576, 64), (7, 4));
        assert_eq!(viewport_half_extents(960, 576, 48), (10, 6));
        assert_eq!(viewport_half_extents(0, 0, DEFAULT_TILE_PX), (1, 1));
    }

    #[test]
    fn zoom_anchor_keeps_pointed_cell_stable() {
        let (half_w, half_h) = viewport_half_extents(960, 576, 32);
        let center0 = [100, -40];
        let anchor = (320.0, 180.0);
        let (ax, ay) = screen_pixel_to_cell(anchor.0, anchor.1, 32);
        let plane0 = [center0[0] + ax - half_w, center0[1] + ay - half_h];
        let center1 = center_for_zoom_anchor(center0, half_w, half_h, anchor, 32, 48);
        let (half_w1, half_h1) = viewport_half_extents(960, 576, 48);
        let (ax1, ay1) = screen_pixel_to_cell(anchor.0, anchor.1, 48);
        let plane1 = [center1[0] + ax1 - half_w1, center1[1] + ay1 - half_h1];
        assert_eq!(plane0, plane1);
        // 再缩回默认档，中心回到原处
        let center2 = center_for_zoom_anchor(center1, half_w1, half_h1, anchor, 48, 32);
        assert_eq!(center2, center0);
    }

    #[test]
    fn framebuffer_resize_reallocates_only_on_change() {
        let mut fb = FrameBuffer::with_tile_px(960, 576, DEFAULT_TILE_PX);
        let len = fb.rgb.len();
        fb.resize(960, 576, DEFAULT_TILE_PX);
        assert_eq!(fb.rgb.len(), len);
        fb.resize(960, 576, MAX_TILE_PX);
        assert_eq!(fb.rgb.len(), len);
        assert_eq!(fb.tile_px, MAX_TILE_PX);
        assert_eq!(fb.half_extents(), (7, 4));
        fb.resize(960, 576, 8);
        assert_eq!(fb.tile_px, MIN_TILE_PX, "cannot shrink below 32px");
        fb.resize(100, 80, MIN_TILE_PX);
        assert_eq!((fb.width, fb.height), (100, 80));
        assert_eq!(fb.rgb.len(), 100 * 80 * 3);
    }

    #[test]
    fn draw_drop_icon_renders_inside_cell_bounds() {
        let atlas = build_atlas_rgba();
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px((3 * t) as u32, (2 * t) as u32, MIN_TILE_PX);
        let before = fb.rgb.clone();
        fb.draw_drop_icon_px(2, 1, core_world::BlockId::Stone.atlas_tile(true), &atlas, true, MIN_TILE_PX as i32);
        assert_ne!(fb.rgb, before, "drop icon should paint pixels");
        // 图标外的像素应保持原样
        for y in 0..2 * t {
            for x in 0..3 * t {
                if !(2 * t..3 * t).contains(&x) || !(t..2 * t).contains(&y)
                {
                    let o = (y * 3 * t + x) * 3;
                    assert_eq!(&fb.rgb[o..o + 3], &before[o..o + 3]);
                }
            }
        }
        // 越界坐标不应 panic
        fb.draw_drop_icon_px(-1, 99, 999, &atlas, false, MIN_TILE_PX as i32);
        // 缩放 64px 时也应正常绘制且不越界
        let mut big = FrameBuffer::new(960, 576);
        big.resize(960, 576, MAX_TILE_PX);
        big.draw_drop_icon_px(2, 1, core_world::BlockId::Stone.atlas_tile(true), &atlas, true, MAX_TILE_PX as i32);
        assert!(big.rgb.iter().any(|&b| b != 0));
    }

    /// 期望的图集像素（不压暗）：tile 的 (dx,dy) 处 RGB。
    fn atlas_px(atlas: &[u8], tile: u16, dx: usize, dy: usize) -> [u8; 3] {
        let t = tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
        let px = (t % ATLAS_COLS) as usize * TILE_PX as usize + dx;
        let py = (t / ATLAS_COLS) as usize * TILE_PX as usize + dy;
        let i = (py * ATLAS_SIZE as usize + px) * 4;
        [atlas[i], atlas[i + 1], atlas[i + 2]]
    }

    fn fb_px(fb: &FrameBuffer, x: usize, y: usize) -> [u8; 3] {
        let o = (y * fb.width as usize + x) * 3;
        [fb.rgb[o], fb.rgb[o + 1], fb.rgb[o + 2]]
    }

    /// 与第 2 步同源的雾化像素（不含高斯模糊；测试取大片均匀区域中心，边界影响可忽略）。
    /// D1：`depth != 0` 统一乘 `OFF_PLANE_SHADE = 0.55`，无分层阶梯。
    fn fogged_pixel(base: [u8; 3], depth: i32, params: &FogParams, _horizontal: bool) -> [u8; 3] {
        let a = fog_alpha_curve(params.curve, depth as f32, params.d_max);
        let fog_c = [
            params.near[0] as f32 + (params.far[0] as f32 - params.near[0] as f32) * a,
            params.near[1] as f32 + (params.far[1] as f32 - params.near[1] as f32) * a,
            params.near[2] as f32 + (params.far[2] as f32 - params.near[2] as f32) * a,
        ];
        let off_plane_shade = if depth != 0 { OFF_PLANE_SHADE } else { 1.0 };
        [
            ((base[0] as f32 * off_plane_shade) + (fog_c[0] - base[0] as f32 * off_plane_shade) * a).round().clamp(0.0, 255.0) as u8,
            ((base[1] as f32 * off_plane_shade) + (fog_c[1] - base[1] as f32 * off_plane_shade) * a).round().clamp(0.0, 255.0) as u8,
            ((base[2] as f32 * off_plane_shade) + (fog_c[2] - base[2] as f32 * off_plane_shade) * a).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// 与 D2 方块级剖开渐暗同源的期望像素：整格 `cutout_depth_shade(dist)` × 倒角 × 图集色。
    fn expected_cutout_px(
        atlas: &[u8],
        tile: u16,
        dx: usize,
        dy: usize,
        tile_px: u32,
        dist: u32,
        left_open: bool,
        right_open: bool,
        top_open: bool,
        bottom_open: bool,
    ) -> [u8; 3] {
        let shade = cutout_depth_shade(dist);
        let t = tile_px as usize;
        let ax = dx * TILE_PX as usize / t;
        let ay = dy * TILE_PX as usize / t;
        let bevel = bevel_factor(ax, ay, top_open, left_open, bottom_open, right_open);
        let base = atlas_px(atlas, tile, ax, ay);
        [0, 1, 2].map(|c| (base[c] as f32 * bevel * shade).round().clamp(0.0, 255.0) as u8)
    }

    fn assert_near(actual: [u8; 3], expected: [u8; 3], tol: i32, ctx: &str) {
        for c in 0..3 {
            assert!(
                (actual[c] as i32 - expected[c] as i32).abs() <= tol,
                "{ctx}: channel {c} actual {} expected {} ±{tol}",
                actual[c],
                expected[c]
            );
        }
    }

    #[test]
    fn fog_curve_default_is_quad_d7_and_all_curves_have_exact_endpoints() {
        assert_eq!(FOG_D_MAX, 48.0);
        assert_eq!(FOG_SIGMA_MAX, 1.5);
        assert_eq!(FOG_NEAR, [170.0, 170.0, 170.0]);
        assert_eq!(FOG_FAR, [205.0, 205.0, 205.0]);
        assert_eq!(FogCurve::default(), FogCurve::Quad);
        assert_eq!(FogParams::default().curve, FogCurve::Quad);
        assert_eq!(FogParams::default().d_max, FOG_D_MAX);
        assert_eq!(FogParams::default().near, [170, 170, 170]);
        assert_eq!(FogParams::default().far, [205, 205, 205]);
        assert_eq!(FogParams::default().sigma_max, FOG_SIGMA_MAX);
        assert_eq!(fog_alpha(0), 0.0);
        assert!((fog_alpha(12) - 0.0625).abs() < 1e-6, "Quad at d=12: (12/48)^2");
        assert!((fog_alpha(24) - 0.25).abs() < 1e-6, "Quad at d=24: (24/48)^2");
        assert_eq!(fog_alpha(48), 1.0);
        assert_eq!(fog_alpha(100), 1.0);
        assert_eq!(fog_sigma(0), 0.0);
        assert!((fog_sigma(48) - FOG_SIGMA_MAX).abs() < 1e-6);
        let mut prev = 0.0;
        for d in 1..=48 {
            let a = fog_alpha(d);
            assert!(a > prev);
            prev = a;
        }
        // 线性 / 对数 / 二次三条曲线的端点与严格单调性
        for curve in [FogCurve::Linear, FogCurve::Log, FogCurve::Quad] {
            assert_eq!(fog_alpha_curve(curve, -1.0, FOG_D_MAX), 0.0);
            assert_eq!(fog_alpha_curve(curve, 0.0, FOG_D_MAX), 0.0);
            assert_eq!(fog_alpha_curve(curve, FOG_D_MAX, FOG_D_MAX), 1.0);
            assert_eq!(fog_alpha_curve(curve, 100.0, FOG_D_MAX), 1.0);
            let mut prev = 0.0;
            for i in 1..=100 {
                let a = fog_alpha_curve(curve, i as f32 * FOG_D_MAX / 100.0, FOG_D_MAX);
                assert!(a > prev, "{curve:?} must be strictly increasing");
                assert!((0.0..=1.0).contains(&a));
                prev = a;
            }
        }
        // 中点形状区分：线性 0.5、对数 > 0.5（与 game::settings::FogCurve::Log 同式）、二次 0.25
        assert!((fog_alpha_curve(FogCurve::Linear, 24.0, FOG_D_MAX) - 0.5).abs() < 1e-6);
        assert!((fog_alpha_curve(FogCurve::Log, 24.0, FOG_D_MAX) - 25.0_f32.ln() / 49.0_f32.ln()).abs() < 1e-5);
        assert!(fog_alpha_curve(FogCurve::Log, 24.0, FOG_D_MAX) > 0.5);
        assert!((fog_alpha_curve(FogCurve::Quad, 24.0, FOG_D_MAX) - 0.25).abs() < 1e-6);

        assert_eq!(OFF_PLANE_SHADE, 0.55);
        assert_eq!(cutout_fade_px(16), 4.0);
        assert_eq!(cutout_fade_px(32), 6.0);
        assert_eq!(cutout_fade_px(48), 6.0);
        assert_eq!(cutout_line_width(16), 4);
        assert_eq!(plus_mark_spacing(16), 4);
        assert_eq!(plus_mark_spacing(32), 8);
        assert_eq!(hatch_spacing(16), 5);
        assert_eq!(hatch_width(16), 1);
    }

    #[test]
    fn draw_horizontal_starts_at_foot_support_layer_with_fog_and_cutout() {
        use core_slice::{Facing, SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 4, z, BlockId::Stone);
            }
        }
        // D1/D3：玩家 y=10 → y_plane = operation_plane_y = 10（玩家当前层）；地面 y=4 → depth=6。
        // 柱子在 y=9（本层之下，不显示）、y=10（本层顶面 depth=0）与 y=11..20、y=21 树叶（之上，不显示）。
        for y in 9..=20 {
            world.set_block(3, y, 0, BlockId::Wood);
        }
        world.set_block(3, 21, 0, BlockId::Leaves);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 10, 0]); // y_plane = 10
        assert_eq!(cam.horizontal_plane_y(), cam.operation_plane_y());
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX); // half_w=8, half_h=6 @ 32px
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        // 柱格 (3,0) -> 屏幕 (11,6)，depth=0 水平本层顶面（D1 修复）：材质色 + 左上光源倒角，不渐暗。
        // 第九轮 D2：左/上邻格是实心地面（depth=6，仍 solid）→ 合并去倒角，左/上缘回到材质原色。
        assert_eq!(cam.plane_to_screen_cell(3, 0, 8, 6), [11, 6]);
        let wood_tile = BlockId::Wood.atlas_tile(true);
        let t = MIN_TILE_PX as usize;
        assert_eq!(
            fb_px(&fb, 11 * t + t / 2, 6 * t + t / 2),
            atlas_px(&atlas, wood_tile, 8, 8),
            "horizontal top-layer block keeps full atlas color"
        );
        assert_eq!(
            fb_px(&fb, 11 * t, 6 * t + t / 2),
            atlas_px(&atlas, wood_tile, 0, 8),
            "left edge merged with solid ground neighbour: no bevel"
        );
        assert_eq!(
            fb_px(&fb, 11 * t + t / 2, 6 * t),
            atlas_px(&atlas, wood_tile, 8, 0),
            "top edge merged with solid ground neighbour: no bevel"
        );
        assert_ne!(
            fb_px(&fb, 11 * t + t / 2, 6 * t + t / 2),
            atlas_px(&atlas, BlockId::Leaves.atlas_tile(true), 8, 8),
            "leaves above foot support layer must be invisible"
        );
        // 地面格 (-4,0) -> 屏幕 (4,6)，命中 y=4，depth=6：Quad 默认曲线浅灰雾化
        let gcell = cam.plane_to_screen_cell(-4, 0, 8, 6);
        assert_eq!(gcell, [4, 6]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        assert_near(
            fb_px(&fb, gcell[0] as usize * t + t / 2, gcell[1] as usize * t + t / 2),
            fogged_pixel(stone, 5, &FogParams::default(), true),
            3,
            "fogged ground at depth 6",
        );
        // 朝向不影响俯视画面（仅 cave_mode 提示）
        let before = fb.rgb.clone();
        for facing in [Facing::South, Facing::West] {
            cam.facing = facing;
            cam.sync_to_player();
            fb.draw_slice(&world, &cam, 8, 6, &atlas);
            assert_eq!(fb.rgb, before, "top-down picture must not depend on facing ({facing:?})");
        }
    }

    #[test]
    fn draw_vertical_starts_at_player_depth_with_fog_and_cutout() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 朝南（相机在 +Z），玩家 z=0 → 平面层 z=0，向 -Z 扫视。
        // z=0 的木板墙在平面层（depth=0，被剖开）；z=-3 的石墙 depth=3（雾化）。
        for x in -3..=3 {
            for y in 4..=9 {
                world.set_block(x, y, 0, BlockId::Plank);
            }
        }
        for x in -5..=5 {
            for y in 4..=9 {
                world.set_block(x, y, -3, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 6, 0]);
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        // 相机中心 x=2、half_w=8：右边缘格 (3,6,0) -> 屏幕 (9,8)，暴露边界格 dist=0 保留纯材质色
        assert_eq!(cam.plane_to_screen_cell(2, -6, 8, 6), [8, 8]);
        assert_eq!(cam.plane_to_screen_cell(3, -6, 8, 6), [9, 8]);
        assert_eq!(
            fb_px(&fb, 9 * t + t / 2, 8 * t + t / 2),
            atlas_px(&atlas, BlockId::Plank.atlas_tile(false), 8, 8),
            "exposed boundary cutout keeps atlas color"
        );
        assert_eq!(
            fb_px(&fb, 9 * t + t - 1, 8 * t + t / 2),
            atlas_px(&atlas, BlockId::Plank.atlas_tile(false), 15, 8),
            "right exposed edge retains pure atlas color"
        );
        // 近墙之外 (x=5, y=6)：射线向 -Z 命中 z=-3 石墙，depth=3 → 雾化
        let [u, v] = cam.world_to_plane(5, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(cell, [11, 8]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2),
            fogged_pixel(stone, 3, &FogParams::default(), false),
            3,
            "fogged stone at depth 3",
        );
        // 完全没有命中的列 (x=7, y=6)：保持黑色
        let [u, v] = cam.world_to_plane(7, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2), [0, 0, 0]);
        assert_eq!(fb_px(&fb, 1, 1), [0, 0, 0]);
    }

    #[test]
    fn draw_marker_is_always_yellow_solid_without_occluded_state() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        // 水平 D1：玩家脚下支撑层 y=5，地面 y=3（depth=2）在脚下层已被雾化为地形；
        // 玩家碰撞体与脚下地面同层，恒为亮黄实心 0.6×0.6 格
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]); // y_plane=7
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None);
        let c = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&fb, c[0] as usize * t + t / 2, c[1] as usize * t + t / 2), [255, 220, 80]);
        // 玩家在地下（y=1 → y_plane=0，地面 y=3 在扫描起点之上不可见）仍画黄色实心，无橙色描边
        cam.player = [0, 1, 0];
        cam.sync_to_player();
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 1.0, 0.5]), None);
        assert_eq!(fb_px(&fb, c[0] as usize * t + t / 2, c[1] as usize * t + t / 2), [255, 220, 80]);
        // 0.6 格宽：中心 ±0.3*t，格内距中心 0.4*t 处（x=0.1*t）在碰撞体外
        assert_ne!(fb_px(&fb, c[0] as usize * t + t / 10, c[1] as usize * t + t / 2), [255, 220, 80]);

        // 垂直：玩家 (0,6,0) 朝南，z=0 的墙在平面层被剖开；玩家仍恒为黄色实心竖矩形
        let mut vworld = VoxelWorld::new();
        for x in -3..=3 {
            for y in 4..=9 {
                vworld.set_block(x, y, 0, BlockId::Plank);
            }
        }
        let vcam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let cell = vcam.plane_to_screen_cell(0, -6, 8, 6);
        assert_eq!(cell, [8, 8]);
        fb.draw_slice_with_marker(&vworld, &vcam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None);
        // 第九轮 D3：H=1.0，竖矩形画满 [py, py+H] = [6.0, 7.0]；相机中心 v=-(py+2)=-8，tile_px=32，
        // 脚底屏幕 y=(-6+8+6)*32=256，上界 y=(-7+8+6)*32=224 → 竖矩形画 y=224..255；
        // y=223 是上边界外第一行，y=256 是脚底外第一行。
        for y in 224..256 {
            assert_eq!(fb_px(&fb, 8 * t + t / 2, y), [255, 220, 80], "vertical player body y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * t + t / 2, 223), [255, 220, 80], "top edge at py + H exactly");
        assert_ne!(fb_px(&fb, 8 * t + t / 2, 256), [255, 220, 80], "bottom edge aligned to foot");
        // 竖矩形宽度 0.6 格：格内距中心 0.4*t 处（x=0.1*t）在碰撞体外
        assert_ne!(fb_px(&fb, 8 * t + t / 10, 240), [255, 220, 80]);
    }

    #[test]
    fn draw_outline_hatched_paints_45_degree_lines_only_when_requested() {
        let red = HATCH_COLOR;
        let t = MIN_TILE_PX as usize;
        let mut plain = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, MIN_TILE_PX);
        plain.draw_outline(2, 1, red);
        let mut hatched = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, MIN_TILE_PX);
        hatched.draw_outline_hatched(2, 1, red, true);
        let spacing = hatch_spacing(MIN_TILE_PX);
        let width = hatch_width(MIN_TILE_PX);
        let mut hatch_px = 0;
        for dy in 1..t - 1 {
            for dx in 1..t - 1 {
                let p = fb_px(&hatched, 2 * t + dx, t + dy);
                let q = fb_px(&plain, 2 * t + dx, t + dy);
                if (dx + dy) % spacing < width {
                    assert_eq!(p, red, "hatch at ({dx},{dy})");
                    assert_eq!(q, [0, 0, 0], "plain outline has no hatch at ({dx},{dy})");
                    hatch_px += 1;
                } else {
                    assert_eq!(p, [0, 0, 0], "no hatch at ({dx},{dy})");
                }
            }
        }
        assert!(hatch_px > 0);
        assert_eq!(fb_px(&hatched, 2 * t, t), red, "border top-left");
        assert_eq!(fb_px(&hatched, 3 * t - 1, 2 * t - 1), red, "border bottom-right");
    }

    #[test]
    fn draw_marker_outside_viewport_does_not_panic() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::VoxelWorld;
        let atlas = build_atlas_rgba();
        let world = VoxelWorld::new();
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let cam = SliceCamera::new(mode, [0, 6, 0]);
            let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
            // 基准：不画标记
            fb.draw_slice(&world, &cam, 8, 6, &atlas);
            let baseline = fb.rgb.clone();
            // 缩放后可见半径小于相机中心半径：标记格为负屏幕坐标 → 跳过
            fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((MIN_TILE_PX, 100, 100)));
            assert_eq!(fb.rgb, baseline, "{mode:?}");
            // 标记格的屏幕坐标落在视口外（负坐标或超出右下边界）→ 跳过
            let markers: &[[i32; 3]] = match mode {
                SliceMode::Horizontal => &[[-500, 6, 0], [0, 6, -500], [500, 6, 0], [0, 6, 500]],
                SliceMode::Vertical => &[
                    // 垂直投影只看 (u, v)：u=x=±500 或 v=−y=±500 落在视口外；
                    // 深度 z=±500 不影响屏幕格（[0,6,±500] 与玩家投影到同一格，属视口内）。
                    [-500, 6, 0],
                    [500, 6, 0],
                    [500, 6, 500],
                    [0, 500, 0],
                    [0, -500, 0],
                    [0, 500, 500],
                ],
            };
            for &marker in markers {
                fb.draw_slice_with_marker(
                    &world,
                    &cam,
                    8,
                    6,
                    &atlas,
                    Some([marker[0] as f32, marker[1] as f32, marker[2] as f32]),
                    Some((MIN_TILE_PX, 8, 6)),
                );
                assert_eq!(fb.rgb, baseline, "{mode:?} marker {marker:?}");
            }
            // 大缩放档（64px）下在视口内的标记正常绘制
            let mut big = FrameBuffer::with_tile_px(16 * MAX_TILE_PX, 12 * MAX_TILE_PX, MAX_TILE_PX);
            big.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((MAX_TILE_PX, 8, 6)));
            assert!(big.rgb.iter().any(|&b| b != 0), "{mode:?}");
        }
    }

    #[test]
    fn transparent_blocks_at_cutout_layer_draw_atlas_without_black_or_bright_edges() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 平面层 z=0：x=-3..=3 为实体木板，x=0 为透明水；后方 z=-3 为石头。
        for x in -3..=3 {
            for y in 4..=9 {
                world.set_block(x, y, 0, BlockId::Plank);
            }
        }
        for x in -5..=5 {
            for y in 4..=9 {
                world.set_block(x, y, -3, BlockId::Stone);
            }
        }
        world.set_block(0, 6, 0, BlockId::Water);
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 6, 0]);
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);

        let [u, v] = cam.world_to_plane(0, 6, 0).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let water_center = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        // 水在 d=0 以 0.65 不透明度叠加于后方地形（先写背景，再写前景）。
        let stone_behind = fogged_pixel(
            atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8),
            3,
            &FogParams::default(),
            false,
        );
        let expected_water = [
            (water_center[0] as f32 * 0.65 + stone_behind[0] as f32 * 0.35).round() as u8,
            (water_center[1] as f32 * 0.65 + stone_behind[1] as f32 * 0.35).round() as u8,
            (water_center[2] as f32 * 0.65 + stone_behind[2] as f32 * 0.35).round() as u8,
        ];
        assert_near(
            fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2),
            expected_water,
            4,
            "d=0 transparent water blends over fogged terrain behind, not black"
        );
        let water_base = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        // 水材质左缘 0.65 叠加后方雾化石头；倒角受光系数上限 BEVEL_CORNER_HIGHLIGHT，
        // 不得超过「水原色按 0.65 叠加 + 倒角上限」的剖开块亮边阈值。
        let water_edge = fb_px(&fb, cell[0] as usize * t, cell[1] as usize * t + t / 2);
        let lit_max = tinted(water_base, BEVEL_CORNER_HIGHLIGHT);
        let expected_water_edge = [
            (lit_max[0] as f32 * 0.65 + stone_behind[0] as f32 * 0.35).round() as u8,
            (lit_max[1] as f32 * 0.65 + stone_behind[1] as f32 * 0.35).round() as u8,
            (lit_max[2] as f32 * 0.65 + stone_behind[2] as f32 * 0.35).round() as u8,
        ];
        assert!(
            water_edge[0] <= expected_water_edge[0] + 12
                && water_edge[1] <= expected_water_edge[1] + 2
                && water_edge[2] <= expected_water_edge[2] + 2,
            "d=0 transparent block has no bright cutout edge beyond bevel, got {water_edge:?} max {expected_water_edge:?}"
        );
        // 相邻实心剖开块朝水的一侧：水不是实心 → 露边画倒角（第十轮修正：取消 dist==0 不画倒角的旧规则），
        // 右缘整列（ay=8 处不受上下角影响）取背光系数 BEVEL_SHADOW。
        let [pu, pv] = cam.world_to_plane(-1, 6, 0).unwrap();
        let pcell = cam.plane_to_screen_cell(pu, pv, 8, 6);
        let plank_edge = atlas_px(&atlas, BlockId::Plank.atlas_tile(false), 15, 8);
        assert_eq!(
            fb_px(&fb, pcell[0] as usize * t + t - 1, pcell[1] as usize * t + t / 2),
            tinted(plank_edge, BEVEL_SHADOW),
            "solid cutout boundary cell facing water shows shadowed bevel"
        );
    }

    #[test]
    fn transparent_blocks_at_depth_are_fogged_and_blurred() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 平面层 z=0 全空；z=-24 是一大片水（d=24，透明命中，须参与雾化/模糊）。
        for x in -6..=6 {
            for y in 2..=10 {
                world.set_block(x, y, -24, BlockId::Water);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(FogParams {
            sigma_max: 0.0,
            ..FogParams::default()
        }));
        let [u, v] = cam.world_to_plane(0, 6, -24).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let water = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        let expected = fogged_pixel(water, 24, &FogParams::default(), false);
        assert_near(
            fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2),
            expected,
            3,
            "d>0 transparent block is fogged like solid terrain",
        );
        // sigma_max > 0 时应产生跨格模糊（与 0 sigma 的画面不同）。
        let no_blur = fb.rgb.clone();
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(FogParams::default()));
        assert_ne!(fb.rgb, no_blur, "d>0 transparent block participates in gaussian blur");
    }

    #[test]
    fn fog_params_override_curve_and_colors() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for y in 2..=10 {
                world.set_block(x, y, -6, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let params = FogParams {
            curve: FogCurve::Quad,
            d_max: 12.0,
            near: [10, 20, 30],
            far: [200, 210, 220],
            sigma_max: 0.0,
        };
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params));
        let [u, v] = cam.world_to_plane(0, 6, -6).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2),
            fogged_pixel(stone, 6, &params, false),
            3,
            "overridden quad curve/d_max/near/far applied",
        );
    }

    #[test]
    fn player_marker_is_always_yellow_at_scaled_tile_px() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 5, 0]);
        for tile_px in TILE_PX_LEVELS {
            let (hw, hh) = viewport_half_extents(512, 384, tile_px);
            let mut fb = FrameBuffer::with_tile_px(512, 384, tile_px);
            fb.draw_slice_with_marker(&world, &cam, hw, hh, &atlas, Some([0.5, 6.0, 0.5]), None);
            let [sx, sy] = cam.plane_to_screen_cell(0, 0, hw, hh);
            let cx = sx as usize * tile_px as usize + tile_px as usize / 2;
            let cy = sy as usize * tile_px as usize + tile_px as usize / 2;
            assert_eq!(fb_px(&fb, cx, cy), [255, 220, 80], "tile_px={tile_px}: yellow solid");
            // 0.6 格宽：中心 ±0.3*tile_px，格内距中心 0.4*tile_px 处应在碰撞体外。
            let outside = cx - (tile_px as f32 * 0.4) as usize;
            assert_ne!(fb_px(&fb, outside, cy), [255, 220, 80], "tile_px={tile_px}: 0.6 width");
        }
    }

    #[test]
    fn uniform_off_plane_shade_without_layer_steps_or_contours() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 同一块石头的两个纵深：d=2 (z=-8..2, y=2) 与 d=1 (z=3..8, y=2)，
        // 均为 depth>0 的雾化地形（平面层 y_plane=3 全空，不产生剖开格），统一 0.55 压暗。
        // D1：玩家 y=4 → y_plane=3；地面 y=2 命中 depth=1/2。
        for x in -8..=8 {
            for z in -8..=8 {
                world.set_block(x, 2, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]); // y_plane=3
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params));
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let [s3x, s3y] = cam.plane_to_screen_cell(0, 2, 8, 6);
        let want_d2 = fogged_pixel(base, 2, &FogParams::default(), true);
        assert_near(fb_px(&fb, s3x as usize * t + t / 2, s3y as usize * t + t / 2), want_d2, 3, "d=2 off-plane shade 0.55");
        let [s3x2, s3y2] = cam.plane_to_screen_cell(0, 4, 8, 6); // z=4 → depth=1
        let want_d1 = fogged_pixel(base, 1, &FogParams::default(), true);
        assert_near(fb_px(&fb, s3x2 as usize * t + t / 2, s3y2 as usize * t + t / 2), want_d1, 3, "d=1 off-plane shade 0.55");
        // 无等高线：d=2 格下边缘来自相邻 d=1 格雾化（而非 CONTOUR_COLOR 亮线）
        let edge = fb_px(&fb, s3x as usize * t + t / 2, s3y as usize * t + t - 1);
        assert!(edge[0] <= want_d2[0] + 3, "no bright contour at depth boundary, got {edge:?}");
        // 0.55 的压暗不应被 0.82^i 阶梯叠乘
        assert_eq!(OFF_PLANE_SHADE, 0.55);
        assert!(want_d2[0] <= (base[0] as f32 * OFF_PLANE_SHADE).round() as u8 + 12);
    }

    #[test]
    fn day_night_factor_matches_30_minute_cosine_cycle() {
        assert!((day_night_factor(0.0) - 1.0).abs() < 1e-6);
        assert!((day_night_factor(900.0) - 0.15).abs() < 1e-6);
        assert!((day_night_factor(1800.0) - 1.0).abs() < 1e-6);
        assert!((day_night_factor(3600.0) - 1.0).abs() < 1e-6);
        assert!((day_night_factor(450.0) - 0.575).abs() < 1e-5);
        assert!((day_night_factor(1350.0) - 0.575).abs() < 1e-5);
        for t in [0.0, 100.0, 450.0, 900.0, 1350.0, 1799.9, 1800.0, 2700.0] {
            let f = day_night_factor(t);
            assert!((DAY_NIGHT_MIN..=DAY_NIGHT_MAX).contains(&f), "t={t} f={f}");
        }
        let light = WorldLight { day_night: 0.15, brightness: 1.5 }.clamped();
        assert!((light.gain() - 0.225).abs() < 1e-6);
        assert_eq!(WorldLight { day_night: 0.01, brightness: 9.0 }.clamped().gain(), 0.15 * 2.0);
    }

    #[test]
    fn world_light_affects_terrain_but_not_player_marker_or_outline() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]); // y_plane=5, ground y=3 at d=2
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let t = MIN_TILE_PX as usize;
        let mut bright = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let mut dark = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let light = WorldLight { day_night: day_night_factor(900.0), brightness: 0.5 };
        bright.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        dark.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), Some(light), None);
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let plain = fogged_pixel(base, 2, &FogParams::default(), true);
        let [gx, gy] = cam.plane_to_screen_cell(4, 4, 8, 6); // away from player marker
        assert_near(fb_px(&bright, gx as usize * t + t / 2, gy as usize * t + t / 2), plain, 3, "default light=1.0");
        let want = [
            (plain[0] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
            (plain[1] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
            (plain[2] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
        ];
        assert_near(fb_px(&dark, gx as usize * t + t / 2, gy as usize * t + t / 2), want, 3, "terrain scaled by day_night*brightness");
        // 玩家标记与选中框不受影响
        let [mx, my] = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&dark, mx as usize * t + t / 2, my as usize * t + t / 2), [255, 220, 80]);
        dark.draw_outline_marked(mx, my, [90, 230, 120], false, true);
        assert_eq!(fb_px(&dark, mx as usize * t, my as usize * t), [90, 230, 120]);
    }

    #[test]
    fn cutout_depth_shade_is_manhattan_and_black_by_fifth_block() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 垂直平面层 z=0：x=-8..=5, y=0..=13 为实心石头；相机中心 x=2、half_w=8，
        // 视口 x=-6..=9，其中 x=6 的空气是视口内暴露边界（dist=0）。
        // 从 x=6 向左逐格 dist=0,1,2,3...，第 5 格（dist>=4）全黑。
        for x in -8..=5 {
            for y in 0..=13 {
                world.set_block(x, y, 0, BlockId::Stone);
            }
        }
        // 16 列视口（cols=16）：dx=0..=11 对应世界 x=-6..=5 实心，dx=12 对应 x=6 空气，
        // 其余 dx=13..=15 为世界 x=7..=9 空气（视口内非剖开格，均 u32::MAX）。
        let cutout: Vec<bool> = (0..12 * 16).map(|i| i % 16 < 12).collect();
        let dist = cutout_manhattan_distance(&cutout, 16, 12);
        for dy in 0..12 {
            for dx in 0..16 {
                let want = if dx < 12 { (11 - dx) as u32 } else { u32::MAX };
                assert_eq!(dist[dy * 16 + dx], want, "manhattan dist at ({dx},{dy})");
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 6, 0]);
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        let tile = BlockId::Stone.atlas_tile(false);
        // x=5→dist=0（暴露边界格）、x=4→dist=1、x=3→dist=2、x=2→dist=3、
        // x=1 即第 5 列 dist=4 全黑；同一格内所有像素 shade 一致，非像素级渐暗。
        // 测试用 cutout 与生产 layer_cutout 精确一致：cols=16, dx=0..=11 实心，dx=12..=15 空气。
        let half_w = 8;
        let cell_of = |x: i32, y: i32| -> (usize, usize) {
            let [sx, sy] = cam.plane_to_screen_cell(x, y, half_w, 6);
            (sx as usize, sy as usize)
        };
        // 与生产剖开分支的 same_cutout 完全一致（第九轮 D2）：邻格 `hits[ni]` 第一命中方块
        // `is_solid()` 即合并。本场景 dx=0..=11 命中石头（solid），dx=12..=15 无命中（非 solid）。
        let same_cutout_at = |csx: i32, csy: i32| -> bool {
            if csx < 0 || csx >= 16 || csy < 0 || csy >= 12 {
                return false;
            }
            cutout[csy as usize * 16 + csx as usize]
        };
        for x in 1..=5 {
            let (sx, sy) = cell_of(x, -6);
            let i = dist[sy * 16 + sx];
            let open = [(0i32, -1i32), (0, 1), (-1, 0), (1, 0)]
                .map(|(dx, dy)| !same_cutout_at(sx as i32 + dx, sy as i32 + dy));
            // 第十轮修正：剖开层不再对 dist==0 的暴露边界格整体取消倒角——露边侧一律画倒角。
            for dy in (0..t).step_by(8) {
                for dx in (0..t).step_by(8) {
                    let want = expected_cutout_px(
                        &atlas, tile, dx, dy, MIN_TILE_PX, i as u32,
                        open[2], open[3], open[0], open[1],
                    );
                    assert_eq!(
                        fb_px(&fb, sx as usize * t + dx, sy as usize * t + dy),
                        want,
                        "x={x} dist={i} want_shade={} px=({dx},{dy})",
                        cutout_depth_shade(i)
                    );
                }
            }
        }
        // 暴露边界格 x=5 右邻空气：最右一列像素应带背光倒角（BEVEL_SHADOW），不再是纯材质色。
        {
            let (sx, sy) = cell_of(5, -6);
            let right = expected_cutout_px(&atlas, tile, t - 1, t / 2, MIN_TILE_PX, 0, false, true, false, false);
            assert_eq!(
                fb_px(&fb, sx as usize * t + t - 1, sy as usize * t + t / 2),
                right,
                "cutout boundary cell facing air keeps its right shadow bevel"
            );
            // 同一格最左列（邻格 x=4 仍为实心剖开块）合并，无左倒角，回到纯材质色。
            let left = expected_cutout_px(&atlas, tile, 0, t / 2, MIN_TILE_PX, 0, false, false, false, false);
            assert_eq!(
                fb_px(&fb, sx as usize * t, sy as usize * t + t / 2),
                left,
                "cutout boundary cell merged with inner solid neighbor has no left bevel"
            );
        }
        // dist=0/1/2/3/4 的逐格系数与定义精确一致，第 5 格（dist>=4）全黑。
        assert_eq!(cutout_depth_shade(0), 1.0);
        assert_eq!(cutout_depth_shade(1), 0.75);
        assert_eq!(cutout_depth_shade(2), 0.5);
        assert_eq!(cutout_depth_shade(3), 0.25);
        assert_eq!(cutout_depth_shade(4), 0.0);
        let (fx, fy) = cell_of(1, -6);
        assert_eq!(dist[fy * 16 + fx], 4);
        // 更深处（x=1，dist=4）全黑；外缘颜色绝不超过图集原色（无 CUTOUT_LINE_GAIN 提亮）
        for dy in 0..t {
            for dx in 0..t {
                assert_eq!(fb_px(&fb, fx as usize * t + dx, fy as usize * t + dy), [0, 0, 0], "dist>=4 black");
            }
        }
        let raw = atlas_px(&atlas, tile, 8, 8);
        let (ex, ey) = cell_of(5, -6);
        assert_eq!(fb_px(&fb, ex as usize * t + t / 2, ey as usize * t + t / 2), raw);
        // 视口外不算暴露边界：全实心 2×2 的剖开层没有任何边界源 ⇒ 全黑
        assert_eq!(cutout_manhattan_distance(&[true; 4], 2, 2), vec![u32::MAX; 4]);
    }

    #[test]
    fn horizontal_top_layer_is_never_faded_inward() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 第九轮 D3：水平本层 y_plane = player[1]。玩家 y=5 → 本层 y=5 铺满石头，+Y 方向 y=6 为空气（顶面）。
        for x in -16..=16 {
            for z in -16..=16 {
                world.set_block(x, 5, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 5, 0]);
        assert_eq!(cam.horizontal_plane_y(), 5);
        let t = MIN_TILE_PX;
        let mut fb = FrameBuffer::with_tile_px(16 * t, 12 * t, MIN_TILE_PX);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        let tile = BlockId::Stone.atlas_tile(true);
        let raw = atlas_px(&atlas, tile, 8, 8);
        // 中央与远离暴露边界的格都必须是材质原色，不得渐暗或全黑
        for (u, v) in [(0, 0), (5, 0), (7, 0), (7, 5), (-7, -5)] {
            let [sx, sy] = cam.plane_to_screen_cell(u, v, 8, 6);
            assert_eq!(
                fb_px(&fb, sx as usize * t as usize + t as usize / 2, sy as usize * t as usize + t as usize / 2),
                raw,
                "horizontal top-layer cell ({u},{v}) must keep full material color"
            );
        }
    }

    #[test]
    fn crack_overlay_marks_only_cracked_cells_and_not_player_or_outline() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        use std::collections::HashMap;
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        // D1：玩家 y=6 → y_plane=5，地面 y=3 命中 depth=2（裂纹键 [3,3,3]）
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut cracks = HashMap::new();
        cracks.insert([3, 3, 3], 0.9f32);
        cracks.insert([0, 3, 0], 0.9f32); // 与玩家投影格重叠：裂纹不得覆盖玩家标记
        let t = MIN_TILE_PX as usize;
        let mut plain = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let mut cracked = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        plain.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        cracked.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, Some(&cracks));
        let [cx, cy] = cam.plane_to_screen_cell(3, 3, 8, 6);
        let mut darkened = 0;
        for dy in 0..t {
            for dx in 0..t {
                let a = fb_px(&plain, cx as usize * t + dx, cy as usize * t + dy);
                let b = fb_px(&cracked, cx as usize * t + dx, cy as usize * t + dy);
                assert!(b.iter().zip(a).all(|(x, y)| *x <= y), "cracks only darken");
                if b != a { darkened += 1; }
            }
        }
        assert!(darkened > 100, "crack texture must be visible, got {darkened} px");
        // 未破坏的屏幕格保持原样
        let [ox, oy] = cam.plane_to_screen_cell(-3, 3, 8, 6);
        assert_eq!(fb_px(&plain, ox as usize * t + t / 2, oy as usize * t + t / 2), fb_px(&cracked, ox as usize * t + t / 2, oy as usize * t + t / 2));
        // 玩家标记与选中框在裂纹之上
        let [px, py] = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&cracked, px as usize * t + t / 2, py as usize * t + t / 2), [255, 220, 80]);
        cracked.draw_outline_marked(px, py, [90, 230, 120], false, true);
        assert_eq!(fb_px(&cracked, px as usize * t, py as usize * t), [90, 230, 120]);
        assert_eq!(crack_stage(0.0), 0);
        assert_eq!(crack_stage(0.01), 1);
        assert_eq!(crack_stage(1.0), 4);
    }

    #[test]
    fn vertical_player_box_aligns_with_physics_top_and_bottom() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::VoxelWorld;
        let atlas = build_atlas_rgba();
        let world = VoxelWorld::new();
        let mut cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        cam.center[1] = -6; // 令玩家脚底 v=-6 恰好落在屏幕中心格，便于核对上下边界
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let py = 6.0f32;
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, py, 0.5]), None);
        // 中心格 sy=6 对应平面 v=-6，故脚底 v=-py=-6 → 格 6 上边界 y=6*t；
        // 第九轮 D3：竖矩形画满 [py, py+H]（H=1.0，不再减 eps）→ 上界 v=-(py+1)=-7 → 屏幕 y=6*t - t = 160。
        let foot_y = ((-py - cam.center[1] as f32 + 6.0) * t as f32).round() as usize;
        let head_y = ((-(py + PLAYER_HEIGHT) - cam.center[1] as f32 + 6.0) * t as f32).round() as usize;
        assert_eq!(foot_y, 6 * t);
        assert_eq!(head_y, 160);
        for y in head_y..foot_y {
            assert_eq!(fb_px(&fb, 8 * t + t / 2, y), [255, 220, 80], "y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * t + t / 2, foot_y), [255, 220, 80], "no pixel below foot");
        assert_ne!(fb_px(&fb, 8 * t + t / 2, head_y - 1), [255, 220, 80], "no extra height above H");
        // 水平偏移正确：列中心 (cx+0.5) 对齐屏幕格中心（宽 0.6 格）
        assert_eq!(fb_px(&fb, 8 * t + t / 2, 180), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * t + t / 10, 180), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * t + t - t / 10, 180), [255, 220, 80]);
    }

    #[test]
    fn draw_outline_marked_paints_multiple_plus_signs() {
        let green = [90, 230, 120];
        let red = HATCH_COLOR;
        let t = MIN_TILE_PX as usize;
        let mut plain = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, MIN_TILE_PX);
        let mut plus = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, MIN_TILE_PX);
        let mut both = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, MIN_TILE_PX);
        plain.draw_outline_hatched(2, 1, green, false);
        plus.draw_outline_marked(2, 1, green, false, true);
        both.draw_outline_marked(2, 1, red, true, true);
        let step = plus_mark_spacing(MIN_TILE_PX);
        assert_eq!(step, 8);
        let mut plus_px = 0;
        for dy in 1..t - 1 {
            for dx in 1..t - 1 {
                let p = fb_px(&plus, 2 * t + dx, t + dy);
                let q = fb_px(&plain, 2 * t + dx, t + dy);
                if p == green {
                    assert_eq!(q, [0, 0, 0], "plus-only outline has no hatch at ({dx},{dy})");
                    plus_px += 1;
                }
                // plus 与 hatched 叠加：所有 plus 像素也应出现在 both 中
                if p == green {
                    assert_eq!(fb_px(&both, 2 * t + dx, t + dy), red, "plus survives hatched overlay");
                }
            }
        }
        assert!(plus_px >= 12, "multiple plus signs must be drawn, got {plus_px} px");
        // 边框不变
        assert_eq!(fb_px(&plus, 2 * t, t), green);
        assert_eq!(fb_px(&plus, 3 * t - 1, 2 * t - 1), green);
    }

    #[test]
    fn selection_glyphs_paint_hammer_left_and_cube_right_in_four_state_combinations() {
        for tile_px in TILE_PX_LEVELS {
            let t = tile_px as usize;
            for (mine_ok, place_ok) in [(true, true), (true, false), (false, true), (false, false)] {
                let mine_color = if mine_ok { GLYPH_GREEN } else { GLYPH_RED };
                let place_color = if place_ok { GLYPH_GREEN } else { GLYPH_RED };
                // 3×2 格画布，选中格放在 (1,0)；四周留白便于检查越界与串色
                let mut fb = FrameBuffer::with_tile_px(3 * tile_px as u32, 2 * tile_px as u32, tile_px);
                fb.draw_selection_glyphs(1, 0, mine_ok, place_ok);
                let mut left_px = 0usize;
                let mut right_px = 0usize;
                for dy in 0..t {
                    for dx in 0..t {
                        let p = fb_px(&fb, t + dx, dy);
                        if dx < t / 2 {
                            if p == [0, 0, 0] {
                                continue;
                            }
                            assert_eq!(p, mine_color, "tile_px={tile_px} left half must be hammer color at ({dx},{dy})");
                            left_px += 1;
                        } else if p != [0, 0, 0] {
                            assert_eq!(p, place_color, "tile_px={tile_px} right half must be cube color at ({dx},{dy})");
                            right_px += 1;
                        }
                    }
                }
                assert!(left_px > 0 && right_px > 0, "both glyphs must paint pixels (tile_px={tile_px})");
                // 不画外框：四角与相邻格保持透明
                assert_eq!(fb_px(&fb, t, 0), [0, 0, 0], "no frame at top-left corner");
                assert_eq!(fb_px(&fb, 2 * t - 1, t - 1), [0, 0, 0], "no frame at bottom-right corner");
                assert_eq!(fb_px(&fb, t - 1, 0), [0, 0, 0], "left neighbor cell untouched");
                assert_eq!(fb_px(&fb, 2 * t, 0), [0, 0, 0], "right neighbor cell untouched");
            }
        }
    }

    #[test]
    fn selection_glyphs_are_different_shapes_and_clip_at_edges() {
        let t = DEFAULT_TILE_PX as usize;
        // 两半形状不同：左半是锤子（非对称），右半是实心小方块
        let mut fb = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, DEFAULT_TILE_PX);
        fb.draw_selection_glyphs(1, 0, true, true);
        let mut left_rows = Vec::new();
        let mut right_rows = Vec::new();
        for dy in 0..t {
            let mut l = String::new();
            let mut r = String::new();
            for dx in 0..t {
                let p = fb_px(&fb, t + dx, dy);
                if dx < t / 2 {
                    l.push(if p == GLYPH_GREEN { '#' } else { '.' });
                } else {
                    r.push(if p == GLYPH_GREEN { '#' } else { '.' });
                }
            }
            left_rows.push(l);
            right_rows.push(r);
        }
        assert_ne!(left_rows, right_rows, "hammer and cube must not be the same mask");
        // 右半是小方块：中心像素被填充，四个角为空
        let center_right = fb_px(&fb, t + t * 3 / 4, t / 2);
        assert_eq!(center_right, GLYPH_GREEN);
        assert_eq!(fb_px(&fb, t + t / 2, 0), [0, 0, 0], "cube top-left corner is empty");
        assert_eq!(fb_px(&fb, 2 * t - 1, t - 1), [0, 0, 0], "cube bottom-right corner is empty");
        // 越界不 panic：整格在画布外、以及贴右下角只露一部分
        let mut fb2 = FrameBuffer::with_tile_px(3 * t as u32, 2 * t as u32, DEFAULT_TILE_PX);
        fb2.draw_selection_glyphs(-1, 0, true, true);
        fb2.draw_selection_glyphs(3, 0, true, true);
        fb2.draw_selection_glyphs(0, -1, true, true);
        fb2.draw_selection_glyphs(0, 2, true, true);
        assert_eq!(fb_px(&fb2, 0, 0), [0, 0, 0], "off-canvas cells draw nothing");
        fb2.draw_selection_glyphs(2, 1, true, true);
        // 画布内仍应有点亮像素（右上部分可见）
        let mut lit = 0;
        for y in 0..2 * t {
            for x in 0..3 * t {
                if fb_px(&fb2, x, y) != [0, 0, 0] {
                    lit += 1;
                }
            }
        }
        assert!(lit > 0, "clipped glyph at bottom-right corner still paints visible pixels");
    }
}
