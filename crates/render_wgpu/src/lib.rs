//! 单 atlas + 单次 instanced draw call 的 2D 投影渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。
//! CPU 侧 `FrameBuffer` 与 GPU 管线共用同一套 atlas 与 `core_slice::SliceCamera::sample`
//! 投影规则：投影平面以玩家为起点——水平 = 从玩家**当前所在格层**
//! `camera.operation_plane_y()`（第九轮 D3，= `player[1]`，与 `horizontal_plane_y()` 一致）
//! 向下（−Y）到 y=0 的第一命中；垂直 = 从玩家深度层向世界内部的第一命中（详见 `core_slice` 模块文档）。
//!
//! `FrameBuffer` 的绘制流程（「以玩家平面为起点的投影、雾化与剖开面」）：
//! 1. 所有命中块的天光亮度来自 `core_world::VoxelWorld::sky_light`（MC 式 BFS，0..=15），
//!    调制系数 `sky_light_shade = 0.03 + 0.97 * (level / 15)`（`SKY_LIGHT_BASE = 0.03`：
//!    露天 15 → 1.0，全遮蔽 0 → 接近纯黑 0.03）；先乘图集材质色与倒角，再乘 `OFF_PLANE_SHADE = 0.55`
//!    （depth != 0）和纵深雾化。第十一轮废弃并移除垂直侧视剖开实心块的曼哈顿距离向内变黑
//!    （`cutout_depth_shade` / `cutout_manhattan_distance`），剖开面与俯视面同用天光公式；
//!    剖开层实心块一律按邻接关系画倒角；
//!    平面层透明块（水/梯/树苗/浆果丛）按图集绘制（水为半透明蓝，叠加于后方地形）；
//! 2. 凡 `ray_depth != 0` 的采样面统一乘 `OFF_PLANE_SHADE = 0.55`（第七轮 D1，取消分层阶梯与
//!    深度等高线；第十一轮 Q3B 明确保留），再按纵深 d 做雾化（D7 默认二次缓起 `Quad`，
//!    颜色向浅灰淡出，可选 `FogCurve::{Linear, Log, Quad}` 与 `FogParams` 覆盖），透明块同样参与；
//!    倒角（第九轮 D2，第十一轮批 3 职责划分）：倒角只负责轮廓提示——某侧邻居屏幕格的第一
//!    命中方块 `is_solid()` 为真 → 该侧不画倒角（连成一体，同种/异种、同深度/异深度均合并）；
//!    邻居为空气/无命中/水/梯/树苗/浆果丛/视口外 → 该侧露边画倒角。实心邻格深度不同（台阶
//!    落差）的立体感由第 5 步 `apply_step_sidewall_and_ao` 的侧壁带/接触 AO 负责，同一条边
//!    只被调制一次；
//! 3. 只对雾化地形做高斯模糊（σ 随 d 与 tile_px 增大，可分离两遍），剖开格、玩家标记、
//!    选中框、背包不参与；
//! 4. 世界地形与雾色的最终 RGB 可乘 `day_night_factor * brightness`（D5，仅地形与雾色，
//!    玩家标记/选中框/掉落物/背包 HUD 不受影响）；破坏进度裂纹在第 4 步之后叠加（D7，
//!    不参与模糊，不覆盖标记）；随后对可见实心格施加台阶侧壁带（1–3px）与接触 AO
//!    （`apply_step_sidewall_and_ao`，水平+垂直双模式）；
//! 5. 玩家碰撞体与物理同源（第十一轮批 2：连续浮点 AABB，足底中心 `p[1]`、宽 0.6 格、
//!    高 `PLAYER_HEIGHT = 1.0`，垂直竖矩形画满 `[p[1], p[1] + 1.0]`，不再按整格吸附），
//!    恒为亮黄色实心投影；选中光标由 `draw_selection_glyphs` 绘制：
//!    左半格小锤子（绿=可破坏/红=不可破坏）、右半格小方块（绿=可放置/红=不可放置）。
//!    旧外框/斜线/`+` 选中样式（`draw_outline*`）与旧剖开渐暗/程序化图集等遗留 API
//!    已在第十一轮批 4 清除。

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
/// 第十一轮 Q3 方案 B：MC 式天光亮度调制的下限系数。
/// `sky_light_shade(level) = SKY_LIGHT_BASE + (1.0 - SKY_LIGHT_BASE) * (level / 15)`，
/// 即 `0.03 + 0.97 * (level / 15)`；`level = 15` 露天为 1.0，`level = 0` 全遮蔽接近纯黑
/// （保留 3% 亮度让洞穴轮廓勉强可辨——完全 0 会让玩家无法区分「这里黑」与「这里没加载」）。
pub const SKY_LIGHT_BASE: f32 = 0.03;

/// 天光亮度级上限（与 `core_world::SKY_LIGHT_MAX` 一致）。
pub const SKY_LIGHT_LEVELS: u8 = 15;

/// 把天光亮度级（0..=15）转换为地形颜色的线性调制系数。
#[inline]
pub fn sky_light_shade(level: u8) -> f32 {
    let t = (level.min(SKY_LIGHT_LEVELS) as f32) / (SKY_LIGHT_LEVELS as f32);
    SKY_LIGHT_BASE + (1.0 - SKY_LIGHT_BASE) * t
}
/// 第九轮 D1：选中光标左右两半图标颜色——绿色 = 可操作，红色 = 不可操作。
/// （`game` 侧只返回 `(mine_ok, place_ok)` 状态布尔值，颜色只在渲染层定义一份。）
pub const GLYPH_GREEN: [u8; 3] = [90, 230, 120];
pub const GLYPH_RED: [u8; 3] = [240, 70, 70];
/// 当前层轮廓单色（2027-01-02 用户反馈：连续外边缘 + 鼠标方格框统一亮白，屏幕叠层不受光照影响）。
pub const OUTLINE_COLOR: [u8; 3] = [235, 240, 245];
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

/// 雾化曲线族：D7 默认二次缓起 `Quad`。全工程唯一定义（第十一轮批 4 去重）：
/// `game::settings::FogCurve` 直接 `pub use render_wgpu::FogCurve`，`main.rs` 不再手工映射。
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

impl FogCurve {
    /// 设置文件里的曲线名（不区分大小写）：`linear` / `log` / `quad`。
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "linear" => Some(Self::Linear),
            "log" => Some(Self::Log),
            "quad" => Some(Self::Quad),
            _ => None,
        }
    }

    /// 写回设置文件的曲线名。
    pub fn name(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Log => "Log",
            Self::Quad => "Quad",
        }
    }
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
        world: &mut core_world::VoxelWorld,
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
                    sky_light: world.sky_light(u, y, v),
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
                    sky_light: world.sky_light(pos[0], pos[1], pos[2]),
                })
            })
        }
    }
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

/// 缩放时锚定某个像素点：先换算到世界平面连续坐标，再用新缩放让该点仍落在
/// 同一像素位置，从而保证视野/指向不漂移。返回新的相机中心连续坐标 `[f32;2]`；
/// 调用方负责据此回写 `SliceCamera::center_f` 与 floor 的 `center`。
pub fn center_for_zoom_anchor(
    center_f: [f32; 2],
    half_w: i32,
    half_h: i32,
    anchor_px: (f64, f64),
    old_tile_px: u32,
    new_tile_px: u32,
) -> [f32; 2] {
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
    // 锚点像素对应的平面连续坐标 = center_f + ax/old_t - half_w（保留小数，不取整格）
    let u = center_f[0] as f64 + ax / old_t - half_w as f64;
    let v = center_f[1] as f64 + ay / old_t - half_h as f64;
    // 新中心让该连续点在新缩放下仍处于同一像素位置
    let cx = u + new_half_w as f64 - ax / new_t;
    let cy = v + new_half_h as f64 - ay / new_t;
    [cx as f32, cy as f32]
}

/// CPU 侧 2D 切片帧缓冲：与 GPU 管线使用同一套 atlas 与投影规则。
/// 既可做窗口像素呈现，也可在接入 wgpu 前用于无头验收与调试导出。
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub tile_px: u32,
    pub rgb: Vec<u8>,
    /// 最近一次 `draw_slice_with_visual` 第 1 步采出的采样格网（行优先 cols×rows，
    /// 比可见视口格多右侧 1 列与下方 1 行，用于覆盖亚格平移后新露出的边缘），
    /// 供 `draw_layer_outline` 直接复用，保证轮廓与地形采样完全同源。
    pub last_hits: Vec<Option<core_slice::Sample>>,
    pub last_cols: i32,
    pub last_rows: i32,
    /// 最近一次地形绘制时整格采样网格相对视口左上角的像素偏移 `[shift_x, shift_y]`（均 ≤ 0）。
    /// 相机连续中心 `center_f` 的小数部分使整格网格整体平移，地形因此随玩家平滑移动；
    /// 鼠标拾取、轮廓与选中图标都叠加同一偏移，保证它们与所指采样格像素级对齐。
    pub view_shift_px: [i32; 2],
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
            last_hits: Vec::new(),
            last_cols: 0,
            last_rows: 0,
            view_shift_px: [0, 0],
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
        world: &mut core_world::VoxelWorld,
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
    /// 1. 每格取 `camera.sample` 的命中块与其 `sky_light`（MC 式天光 BFS，0..=15）。
    ///    地形颜色统一乘 `sky_light_shade(level) = 0.03 + 0.97 * (level / 15)`，
    ///    再乘倒角与 `OFF_PLANE_SHADE`（`depth != 0` 为 0.55）后进入纵深雾化；
    ///    第十一轮废弃并移除垂直侧视剖开实心块的曼哈顿距离向内变黑，剖开面与俯视面同用天光公式；
    ///    实心块仍按邻接关系画倒角（邻格第一命中 `is_solid()` 则合并，否则露边画倒角）；
    ///    `d=0` 的透明块（水/梯/树苗/浆果丛）按图集绘制（水以半透明蓝叠加于后方地形）；
    ///    `depth != 0` 的所有命中块统一乘 `OFF_PLANE_SHADE = 0.55`，按纵深做雾化（颜色向浅灰淡出）
    ///    并只对这些像素做可分离高斯模糊（σ 随 d 和 tile_px 增大）。
    /// 2. 玩家碰撞体与物理同源（足底所在列、高 `PLAYER_HEIGHT - PLAYER_HEIGHT_EPS`、宽 0.6 格），
    ///    恒为亮黄色实心正交投影；不再画遮挡态。
    /// 3. 选中框/斜线/`+` 填充/掉落物/背包由调用方在其后叠加，不参与模糊。
    /// 视口外的部分自动裁剪，不 panic。
    pub fn draw_slice_with_marker(
        &mut self,
        world: &mut core_world::VoxelWorld,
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
        world: &mut core_world::VoxelWorld,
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
        world: &mut core_world::VoxelWorld,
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
        // 连续相机（2027-01-02 反馈）：整格采样网格锚定在整数格 `camera.center`（= floor(center_f)），
        // 相机连续中心的小数部分折算成整格网格的整体像素平移 `view_shift_px`（∈ (-tile, 0]）。
        // 玩家在格内移动时网格平滑滚动、不再整格跳变；采样格仍与 `screen_cell_to_plane`
        // （交互/轮廓/选中图标）完全同源。为覆盖平移后新露出的右/下边缘，多采 1 列与 1 行。
        let frac_x = camera.center[0] as f32 - camera.center_f[0];
        let frac_y = camera.center[1] as f32 - camera.center_f[1];
        let shift_x = (frac_x * tile_px as f32).round() as i32;
        let shift_y = (frac_y * tile_px as f32).round() as i32;
        self.view_shift_px = [shift_x, shift_y];
        let gcols = cols + 1;
        let grows = rows + 1;

        // 第 1 步：逐屏幕格采样，收集命中块（图集 tile、纵深 d、天光亮度 sky_light）。
        // 像素画布只覆盖可见格区域；视口比 tile 网格大/小的边距像素保持 clear 的黑色。
        world.refresh_sky_light();
        let cw = gcols * tile;
        let ch = grows * tile;
        let mut hits: Vec<Option<core_slice::Sample>> = Vec::with_capacity(gcols * grows);
        for sy in 0..grows {
            for sx in 0..gcols {
                let [u, v] = camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                hits.push(camera.sample(world, u, v));
            }
        }
        // 留存第 1 步格网供 `draw_layer_outline` 复用（与地形采样同源，见结构体字段注释）。
        self.last_hits = hits.clone();
        self.last_cols = gcols as i32;
        self.last_rows = grows as i32;

        // 第 1.5 步：平面层透明水下面的第一命中（d≥1）作为水的底色，提前收集，
        // 既供第 2 步叠色，也供倒角判邻（水下的地形同样要按自己的邻居决定是否合并）。
        let mut bg_hits: Vec<Option<core_slice::Sample>> = vec![None; gcols * grows];
        for sy in 0..grows {
            for sx in 0..gcols {
                let idx = sy * gcols + sx;
                if let Some(s) = hits[idx] {
                    if s.depth == 0
                        && !s.block.is_solid()
                        && s.block == core_world::BlockId::Water
                    {
                        let [u, v] = camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                        bg_hits[idx] = deeper_hit(world, camera, u, v, 1);
                    }
                }
            }
        }

        // 第 2 步：按纵深做雾化，得到每列的「最前可见层」。
        // * 所有命中块按 `sky_light_shade(s.sky_light)` 调制图集色与倒角（不再按曼哈顿距离变黑）；
        // * `d=0` 且透明（水/梯/树苗/浆果丛）：按图集绘制；水以半透明蓝叠加于后方地形；
        // * `d>0`：所有命中块（含透明块）统一乘 `OFF_PLANE_SHADE = 0.55`、按纵深雾化并高斯模糊。
        // `front[idx] != 0` 表示该列有可见图集像素。
        let mut fogged: Vec<f32> = vec![0.0; cw * ch * 3];
        let mut front: Vec<u8> = vec![0; gcols * grows];
        let mut blurred_mask: Vec<bool> = vec![false; gcols * grows];
        for sy in 0..grows {
            for sx in 0..gcols {
                let idx = sy * gcols + sx;
                let Some(s) = hits[idx] else { continue };
                // 若平面层为透明水，先把后方第一命中（d>0）作为底色写入，再叠加水。
                let background = bg_hits[idx];
                let layers = background.into_iter().chain(std::iter::once(s));
                for s in layers {
                    front[idx] = 1;
                    blurred_mask[idx] = s.depth > 0;
                    let alpha = if s.depth > 0 {
                        fog_alpha_curve(params.curve, s.depth as f32, params.d_max)
                    } else {
                        0.0
                    };
                    // D1：取消分层阶梯与深度等高线；凡 ray_depth != 0 统一压暗 OFF_PLANE_SHADE。
                    let off_plane_shade = if s.depth != 0 { OFF_PLANE_SHADE } else { 1.0 };
                    let sky = sky_light_shade(s.sky_light);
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
                    // 倒角判邻（第九轮 D2 + 第十一轮批 3 职责划分）：
                    // * 倒角只负责「轮廓提示」——四邻屏幕格第一命中 `is_solid()` 即视为连成一体、合并去倒角；
                    //   只有邻居是空气/非实心/视口外时才露边画倒角高光或阴影。
                    // * 邻格是实心但投影深度不同（台阶/凸出/凹进）时，倒角不重复提亮，改由第 5 步
                    //   `apply_step_sidewall_and_ao` 统一处理：邻格更深（本格凸出）→ 落差边画 1..=3px 侧壁带；
                    //   邻格更近（本格凹进）→ 凹边画柔和接触 AO。这样同一条边只会被调制一次。
                    // * 水平俯视里本层方块旁边是空气、邻列第一命中是更深处下层地面（实心且 depth 更大）时，
                    //   走的正是「凸出 → 侧壁带」，因此本层暴露边一定有可见的立体边（第十一轮批 1B/批 3）。
                    let solid_neighbor_at = |dx: i32, dy: i32| -> bool {
                        let nx = sx as i32 + dx;
                        let ny = sy as i32 + dy;
                        if nx < 0 || nx >= gcols as i32 || ny < 0 || ny >= grows as i32 {
                            return false;
                        }
                        let ni = ny as usize * gcols + nx as usize;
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
                                // 天光 → 倒角 → 非本层压暗 → 纵深雾化；水保持 D6 半透明叠加语义。
                                let base = atlas[ai + c] as f32 * sky
                                    * if alpha == 0.0 && blend < 1.0 { 1.0 } else { bevel };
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
            for sy in 0..grows {
                for sx in 0..gcols {
                    let idx = sy * gcols + sx;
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
            for sy in 0..grows {
                for sx in 0..gcols {
                    let idx = sy * gcols + sx;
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
        // 先落到整格网格画布 `grid_rgb`（cw×ch），第 5 步侧壁/AO 也作用于它，
        // 最后按 `view_shift_px` 平移 blit 到帧缓冲，实现连续相机下的亚格平滑滚动。
        let mut grid_rgb: Vec<u8> = vec![0; cw * ch * 3];
        for sy in 0..grows {
            for sx in 0..gcols {
                let idx = sy * gcols + sx;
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
                    for dx in 0..tile {
                        let ox = sx * tile + dx;
                        let o = (oy * cw + ox) * 3;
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
                        grid_rgb[o..o + 3].copy_from_slice(&rgb);
                    }
                }
            }
        }

        // 第 5 步：台阶侧壁高光/阴影带 + 接触 AO（第十一轮批 3，Q4/Q6 双模式启用）。
        // 仅作用于整格网格画布上可见实心格边缘 1..=3px；玩家黄色矩形、选中图标、掉落物
        // 均在之后绘制，不受影响。
        for sy in 0..grows {
            for sx in 0..gcols {
                apply_step_sidewall_and_ao(&mut grid_rgb, cw, ch, gcols, grows, tile, sx, sy, &hits);
            }
        }

        // 第 5.5 步：把整格网格画布按相机连续小数偏移 blit 到帧缓冲（越界部分裁剪）。
        for gy in 0..ch {
            let oy = gy as i32 + shift_y;
            if oy < 0 || oy >= h as i32 {
                continue;
            }
            let oy = oy as usize;
            for gx in 0..cw {
                let ox = gx as i32 + shift_x;
                if ox < 0 || ox >= w as i32 {
                    continue;
                }
                let ox = ox as usize;
                let s = (gy * cw + gx) * 3;
                let d = (oy * w + ox) * 3;
                self.rgb[d..d + 3].copy_from_slice(&grid_rgb[s..s + 3]);
            }
        }

        // 第 6 步：玩家碰撞体积。与 `game::Game::body_cells` / `collides` 严格同源——
        // 第十一轮批 2：连续浮点 AABB，足底中心 `p`、宽 `PLAYER_WIDTH = 0.6` 格
        // （`p[0] ± 0.3`、`p[2] ± 0.3`）、高 `PLAYER_HEIGHT = 1.0` 格（`[p[1], p[1] + 1.0]`）；
        // 不再按整格中心/整格底边吸附。坐标换算与 `core_slice::SliceCamera::world_to_plane` 一致：
        // * 水平俯视：平面坐标 `(u, v) = (x, z)` 直接取 `p[0]`、`p[2]`；
        // * 垂直侧视：屏幕格 sy 对应平面 v = -y；**地形格 y 的像素带是
        //   [v_to_px(-y), v_to_px(-y) + tile)**（`draw_slice_with_visual` 第 1-4 步按离散约定把
        //   世界格 y 画在该带）。玩家身体占用物理格 [py, py+1)，即世界格 `y = py`（足底格），
        //   因此垂直矩形画在世界格 py 的像素带：v_top = -py、v_bot = -py + H。
        //   （若沿用连续区间 [-(py+H), -py]，矩形会落在地形格 py 的上一格像素带，
        //   视觉上「高出一格」——这正是第十一轮批 4 前的老 bug。）
        // 玩家永远在最前层：恒为亮黄色 `[255,220,80]` 实心，不受昼夜/亮度影响。
        if let Some(p) = player {
            let half = PLAYER_WIDTH * 0.5;
            let tile = tile_px as f32;
            // 平面坐标 u → 屏幕像素 x：u 所在格 k 的屏幕格为 k - center + view_half。
            let u_to_px = |u: f32| -> f32 { (u - camera.center_f[0] + view_half_w as f32) * tile };
            let v_to_px = |v: f32| -> f32 { (v - camera.center_f[1] + view_half_h as f32) * tile };
            let py = p[1];
            // 玩家在平面上的中心：水平取连续坐标 (p[0], p[2])；垂直水平轴取 p[0]（South）或 p[2]（West）。
            let (u_mid, v_mid, v_top, v_bot) = match camera.mode {
                core_slice::SliceMode::Horizontal => {
                    // 水平俯视：黄色碰撞块以连续 (p[0], p[2]) 为中心，0.6×0.6 格
                    // （core_slice::world_to_plane 的水平投影为 [x, z]，与高度无关）。
                    (p[0], p[2], 0.0, 0.0)
                }
                core_slice::SliceMode::Vertical => {
                    let axis = match camera.facing {
                        core_slice::Facing::South => p[0],
                        core_slice::Facing::West => p[2],
                    };
                    // 地形格 y 的像素带为 [v_to_px(-y), v_to_px(-y)+tile)；玩家身体格是
                    // 足底格 y=py（连续区间 [py, py+1)），故 v_top=-py、v_bot=-py+H
                    // 恰好落回世界格 py 的像素带，与地形/物理采样约定对齐。
                    (axis, 0.0, -py, -py + PLAYER_HEIGHT)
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
        // 连续相机：整格网格已按 `view_shift_px` 平移，图标格随之平移（可为负 → 裁剪）。
        let x0 = sx * tile as i32 + self.view_shift_px[0];
        let y0 = sy * tile as i32 + self.view_shift_px[1];
        let mine_color = if mine_ok { GLYPH_GREEN } else { GLYPH_RED };
        let place_color = if place_ok { GLYPH_GREEN } else { GLYPH_RED };
        let half = (tile / 2).max(1);
        let t = TILE_PX as usize;
        for dy in 0..tile {
            let y = y0 + dy as i32;
            if y < 0 || y >= h as i32 {
                continue;
            }
            let y = y as usize;
            let ty = (dy * t / tile).min(t - 1);
            let row_mask = HAMMER_MASK[ty];
            for dx in 0..tile {
                let x = x0 + dx as i32;
                if x < 0 || x >= w as i32 {
                    continue;
                }
                let x = x as usize;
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

    /// 当前层轮廓（2027-01-02 用户反馈三点后新增）：
    /// 1) 沿当前操作层的实心格画**连续外边缘**——只描实心区域与空气的边界（含四角对角缝），
    ///    实心邻格一律合并、绝不描内部缝；
    /// 2) 在鼠标所在屏幕格画一个**鼠标方格框**（空心 1px 矩形，无填充）。
    /// 两者统一单色 `OUTLINE_COLOR`（亮白 [235,240,245]），覆盖写入像素（语义：屏幕叠层，不受世界光照影响）。
    ///
    /// `hits` 是 `draw_slice_with_visual` 第 1 步采出的格网（行优先 cols×rows）；
    /// `(sx, sy)` 是 `draw_selection_glyphs` 同款屏幕格坐标（pointer_cell 结果）。
    /// `hit_solid` 是与 `hits` 等长的判定闭包（返回该格是否画进实心区域）。
    pub fn draw_layer_outline(
        &mut self,
        hits: &[Option<core_slice::Sample>],
        cols: i32,
        rows: i32,
        sx: i32,
        sy: i32,
        hit_solid: impl Fn(&core_slice::Sample) -> bool,
    ) {
        let cols = cols.max(0) as usize;
        let rows = rows.max(0) as usize;
        if cols == 0 || rows == 0 || hits.len() < cols * rows {
            return;
        }
        let tile = self.tile_px as usize;
        if tile == 0 {
            return;
        }
        let w = self.width as usize;
        let solid_at = |cx: usize, cy: usize| -> bool {
            hits[cy * cols + cx].as_ref().map(&hit_solid).unwrap_or(false)
        };
        // 边缘宽度：1px 已足够清晰；zoom 64 时可到 2px（与倒角宽度量级一致）。
        let edge = (tile / 32).clamp(1, 2) as i32;
        let tile_i = tile as i32;
        let w_i = self.width as i32;
        let h_i = self.height as i32;
        // 连续相机：地形整格网格已按 `view_shift_px` 平移，轮廓/鼠标框叠加同一偏移（负坐标裁剪）。
        let [shift_x, shift_y] = self.view_shift_px;
        let paint = |fb: &mut Self, px: i32, py: i32| {
            if px >= 0 && py >= 0 && px < w_i && py < h_i {
                let o = (py as usize * w + px as usize) * 3;
                fb.rgb[o..o + 3].copy_from_slice(&OUTLINE_COLOR);
            }
        };
        // 鼠标方格框：空心 1px 矩形。
        {
            let x0 = sx * tile_i + shift_x;
            let y0 = sy * tile_i + shift_y;
            for d in 0..tile_i {
                for (px, py) in [
                    (x0 + d, y0),
                    (x0 + d, y0 + tile_i - 1),
                    (x0, y0 + d),
                    (x0 + tile_i - 1, y0 + d),
                ] {
                    paint(self, px, py);
                }
            }
        }
        // 连续外边缘：对每个实心格，检查 4 邻 + 4 对角；邻/对角为空气（或界外）→ 在对应边缘条画 OUTLINE_COLOR。
        // 对角缝特例：正邻都是实心但对角是空气 → 在该角 1~edge px 方块补笔（八连通外轮廓不断线）。
        for cy in 0..rows {
            for cx in 0..cols {
                if !solid_at(cx, cy) {
                    continue;
                }
                let x0 = cx as i32 * tile_i + shift_x;
                let y0 = cy as i32 * tile_i + shift_y;
                let up = cy > 0 && solid_at(cx, cy - 1);
                let down = cy + 1 < rows && solid_at(cx, cy + 1);
                let left = cx > 0 && solid_at(cx - 1, cy);
                let right = cx + 1 < cols && solid_at(cx + 1, cy);
                let up_left = up && left && cy > 0 && cx > 0 && solid_at(cx - 1, cy - 1);
                let up_right = up && right && cy > 0 && cx + 1 < cols && solid_at(cx + 1, cy - 1);
                let down_left = down && left && cy + 1 < rows && cx > 0 && solid_at(cx - 1, cy + 1);
                let down_right = down && right && cy + 1 < rows && cx + 1 < cols && solid_at(cx + 1, cy + 1);
                if !up {
                    for i in 0..edge {
                        for x in 0..tile_i {
                            paint(self, x0 + x, y0 + i);
                        }
                    }
                }
                if !down {
                    for i in 0..edge {
                        for x in 0..tile_i {
                            paint(self, x0 + x, y0 + tile_i - 1 - i);
                        }
                    }
                }
                if !left {
                    for i in 0..edge {
                        for y in 0..tile_i {
                            paint(self, x0 + i, y0 + y);
                        }
                    }
                }
                if !right {
                    for i in 0..edge {
                        for y in 0..tile_i {
                            paint(self, x0 + tile_i - 1 - i, y0 + y);
                        }
                    }
                }
                // 对角缝补笔：正邻全实心但对角是空气（八连通缺口）。
                for (dx, dy, seam) in [
                    (0i32, 0i32, !up_left && up && left),
                    (tile_i - 1, 0, !up_right && up && right),
                    (0, tile_i - 1, !down_left && down && left),
                    (tile_i - 1, tile_i - 1, !down_right && down && right),
                ] {
                    if seam {
                        for a in 0..edge {
                            for b in 0..edge {
                                let px = if dx == 0 { x0 + a } else { x0 + dx - a };
                                let py = if dy == 0 { y0 + b } else { y0 + dy - b };
                                paint(self, px, py);
                            }
                        }
                    }
                }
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

    /// 连续坐标版本：在屏幕连续位置 (px,py)（格单位，可为小数）中心叠加缩小图标。
    /// 供掉落物随连续坐标平滑移动；绘制与 `draw_drop_icon_px` 相同，仅锚点改为
    /// `floor(px*tile)` 的像素原点。
    pub fn draw_drop_icon_at(
        &mut self,
        px: f32,
        py: f32,
        tile: u16,
        atlas: &[u8],
        horizontal: bool,
        tile_px: i32,
    ) {
        let tile_px = tile_px.max(4) as usize;
        let pad = ((tile_px - tile_px * 10 / 16) / 2) as i32;
        let sx = (px * tile_px as f32).floor() as i32 - pad;
        let sy = (py * tile_px as f32).floor() as i32 - pad;
        self.draw_drop_icon_px(sx, sy, tile, atlas, horizontal, tile_px as i32);
    }

    pub fn to_ppm(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.rgb.len() + 32);
        out.extend_from_slice(format!("P6\n{} {}\n255\n", self.width, self.height).as_bytes());
        out.extend_from_slice(&self.rgb);
        out
    }
}

/// 第十一轮批 3（Q4/Q6 方案 1+2）：台阶侧壁带宽上限（像素）。
pub const STEP_SIDEWALL_MAX_PX: usize = 3;
/// 第十一轮批 3：接触 AO 因子下限/上限，保证凹角柔和遮蔽而不纯黑、不出现装饰光带。
pub const CONTACT_AO_MIN_FACTOR: f32 = 0.82;
pub const CONTACT_AO_MAX_FACTOR: f32 = 0.95;
/// 受光侧（上/左）高光与背光侧（下/右）阴影系数，与倒角/+Y 天光语义一致。
pub const SIDEWALL_LIT_GAIN: f32 = BEVEL_HIGHLIGHT;
pub const SIDEWALL_SHADOW_GAIN: f32 = BEVEL_SHADOW;

/// 相邻屏幕格投影深度落差 `depth_delta` 对应的侧壁带宽度（1..=3px）；无落差返回 0。
/// `tile_px` 仅做合法性校验：即使 tile 很小也至少画 1px、最多 3px。
pub fn step_sidewall_band(depth_delta: i32, tile_px: u32) -> usize {
    let _ = clamp_tile_px(tile_px);
    if depth_delta < 1 {
        return 0;
    }
    (depth_delta as usize).clamp(1, STEP_SIDEWALL_MAX_PX)
}

/// 凹角/接缝接触遮蔽因子：相邻实心格越多越暗，深度落差额外轻微压暗，
/// 结果严格落在 `[0.82, 0.95]`，平面（无实心邻格）为 1.0。
/// 四邻顺序为 `[上, 右, 下, 左]`。
pub fn contact_ao_factor(neighbor_solid: [bool; 4], depth_delta: i32) -> f32 {
    let count = neighbor_solid.iter().filter(|&&s| s).count();
    if count == 0 {
        return 1.0;
    }
    let base = match count {
        1 => 0.95,
        2 => 0.90,
        3 => 0.86,
        _ => 0.82,
    };
    let extra = (depth_delta.max(0) as f32 * 0.02).min(base - CONTACT_AO_MIN_FACTOR);
    (base - extra).clamp(CONTACT_AO_MIN_FACTOR, CONTACT_AO_MAX_FACTOR)
}

/// 对已落到帧缓冲的可见实心格施加台阶侧壁高光/阴影带与接触 AO（第十一轮批 3，Q4/Q6）。
/// * `rgb` 为整帧 RGB 缓冲，行跨度 `width_px` 像素；可见屏幕格为 `cols × rows`、每格 `tile` 像素。
/// * `hits` 按行优先 `sy * cols + sx` 排列，取每列第一命中；非实心（水/梯/树苗/浆果丛/空气）不参与。
/// * 深度语义：`Sample::depth` 越小越靠近观察者。相邻实心格比当前格**更远**（depth 更大）→
///   当前格在落差上方凸出：上/左邻更远 → 受光高光带（`SIDEWALL_LIT_GAIN`）；下/右邻更远 →
///   背光阴影带（`SIDEWALL_SHADOW_GAIN`）。相邻实心格比当前格**更近**（depth 更小）→ 当前格凹进：
///   对应边 1..=3px 接触 AO（`contact_ao_factor`）。同深度齐平、邻格非实心/无命中/视口外 → 不画。
/// * 侧壁带优先于 AO，带内像素不再叠加 AO；AO 仅作用于确有更近实心邻格的那几条边。
/// * 玩家黄色矩形与选中图标在调用顺序上位于本函数之后，不会被覆盖（双模式通用）。
#[allow(clippy::too_many_arguments)]
pub fn apply_step_sidewall_and_ao(
    rgb: &mut [u8],
    width_px: usize,
    height_px: usize,
    cols: usize,
    rows: usize,
    tile: usize,
    sx: usize,
    sy: usize,
    hits: &[Option<core_slice::Sample>],
) {
    if tile == 0 || cols == 0 || rows == 0 || sx >= cols || sy >= rows {
        return;
    }
    if width_px == 0 || height_px == 0 || rgb.len() < width_px * height_px * 3 {
        return;
    }
    let idx = sy * cols + sx;
    let Some(s) = hits.get(idx).and_then(|h| h.as_ref()) else {
        return;
    };
    if !s.block.is_solid() {
        return;
    }
    let cur_depth = s.depth;
    // 返回相邻实心格的深度；视口外、无命中或非实心返回 None。
    let neighbor = |dx: i32, dy: i32| -> Option<i32> {
        let nx = sx as i32 + dx;
        let ny = sy as i32 + dy;
        if nx < 0 || nx >= cols as i32 || ny < 0 || ny >= rows as i32 {
            return None;
        }
        let ni = ny as usize * cols + nx as usize;
        hits.get(ni)
            .and_then(|h| h.as_ref())
            .filter(|h| h.block.is_solid())
            .map(|h| h.depth)
    };
    let top = neighbor(0, -1);
    let right = neighbor(1, 0);
    let bottom = neighbor(0, 1);
    let left = neighbor(-1, 0);
    // 邻格更远（深度更大）→ 当前格凸出，落差边画侧壁带。
    let lit_top = top
        .map(|d| step_sidewall_band(d - cur_depth, tile as u32))
        .unwrap_or(0);
    let lit_left = left
        .map(|d| step_sidewall_band(d - cur_depth, tile as u32))
        .unwrap_or(0);
    let shadow_bottom = bottom
        .map(|d| step_sidewall_band(d - cur_depth, tile as u32))
        .unwrap_or(0);
    let shadow_right = right
        .map(|d| step_sidewall_band(d - cur_depth, tile as u32))
        .unwrap_or(0);
    // 邻格更近（深度更小）→ 当前格凹进，对应边画接触 AO。
    let ao_top = top.is_some_and(|d| d < cur_depth);
    let ao_right = right.is_some_and(|d| d < cur_depth);
    let ao_bottom = bottom.is_some_and(|d| d < cur_depth);
    let ao_left = left.is_some_and(|d| d < cur_depth);
    let max_nearer = [top, right, bottom, left]
        .into_iter()
        .flatten()
        .map(|d| cur_depth - d)
        .max()
        .unwrap_or(0)
        .max(0);
    let ao = contact_ao_factor([ao_top, ao_right, ao_bottom, ao_left], max_nearer);
    let any_ao = ao < 1.0;
    let has_sidewall = lit_top > 0 || lit_left > 0 || shadow_bottom > 0 || shadow_right > 0;
    if !has_sidewall && !any_ao {
        return;
    }
    let cw = (cols * tile).min(width_px);
    let ch = (rows * tile).min(height_px);
    for dy in 0..tile {
        let oy = sy * tile + dy;
        if oy >= ch {
            break;
        }
        for dx in 0..tile {
            let ox = sx * tile + dx;
            if ox >= cw {
                break;
            }
            let top_band = dy < lit_top;
            let left_band = dx < lit_left;
            let bottom_band = dy >= tile.saturating_sub(shadow_bottom);
            let right_band = dx >= tile.saturating_sub(shadow_right);
            let gain = if top_band || left_band {
                SIDEWALL_LIT_GAIN
            } else if bottom_band || right_band {
                SIDEWALL_SHADOW_GAIN
            } else {
                1.0
            };
            let on_ao_edge = (ao_top && dy < STEP_SIDEWALL_MAX_PX)
                || (ao_bottom && dy >= tile.saturating_sub(STEP_SIDEWALL_MAX_PX))
                || (ao_left && dx < STEP_SIDEWALL_MAX_PX)
                || (ao_right && dx >= tile.saturating_sub(STEP_SIDEWALL_MAX_PX));
            let ao_gain = if gain == 1.0 && any_ao && on_ao_edge {
                ao
            } else {
                1.0
            };
            if gain == 1.0 && ao_gain == 1.0 {
                continue;
            }
            let o = (oy * width_px + ox) * 3;
            let factor = gain * ao_gain;
            for c in 0..3 {
                rgb[o + c] = (rgb[o + c] as f32 * factor).round().clamp(0.0, 255.0) as u8;
            }
        }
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
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(params));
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
        fb2.draw_slice_with_fog(&mut w2, &cam, 8, 6, &atlas, None, None, Some(FogParams { sigma_max: 0.0, ..FogParams::default() }));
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
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(params.clone()));
        // 第十一轮批 3 语义：倒角只管轮廓（实心邻格一律合并去倒角），台阶落差由第 5 步侧壁带表现。
        // x=1 列（depth=1 木板）左邻是 depth=2 石头（更远）→ 本格凸出，左缘 1px 受光侧壁带（×1.18）。
        // tile_px=32 时像素 dx=0,dy=8 采样图集 (ax,ay)=(0,4)；σ=0 无模糊，期望 = 原色×0.55×1.18。
        let [sx, sy] = cam.plane_to_screen_cell(1, 0, 8, 6);
        let plank = BlockId::Plank.atlas_tile(true);
        let merged = fogged_pixel(
            tinted(atlas_px(&atlas, plank, 0, 4), SIDEWALL_LIT_GAIN),
            1,
            &params,
            15,
        );
        assert_near(
            fb_px(&fb, sx as usize * MIN_TILE_PX as usize, sy as usize * MIN_TILE_PX as usize + 8),
            merged,
            3,
            "solid neighbour merges bevel; step drop paints lit sidewall band instead",
        );
        // 对照：最右列 x=6 的右邻视口外 → 露边压暗
        let [sx2, sy2] = cam.plane_to_screen_cell(6, 0, 8, 6);
        let lit = tinted(atlas_px(&atlas, plank, 15, 4), BEVEL_SHADOW);
        assert_near(
            fb_px(&fb, sx2 as usize * MIN_TILE_PX as usize + 31, sy2 as usize * MIN_TILE_PX as usize + 8),
            fogged_pixel(lit, 1, &params, 15),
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
        let center0 = [100.0f32, -40.0];
        let anchor = (320.0, 180.0);
        // 连续锚定：锚点像素对应的平面连续坐标在缩放前后保持不变。
        let plane0 = [
            center0[0] + anchor.0 as f32 / 32.0 - half_w as f32,
            center0[1] + anchor.1 as f32 / 32.0 - half_h as f32,
        ];
        let center1 = center_for_zoom_anchor(center0, half_w, half_h, anchor, 32, 48);
        let (half_w1, half_h1) = viewport_half_extents(960, 576, 48);
        let plane1 = [
            center1[0] + anchor.0 as f32 / 48.0 - half_w1 as f32,
            center1[1] + anchor.1 as f32 / 48.0 - half_h1 as f32,
        ];
        assert!((plane0[0] - plane1[0]).abs() < 1e-4, "u point drifted: {plane0:?} vs {plane1:?}");
        assert!((plane0[1] - plane1[1]).abs() < 1e-4, "v point drifted: {plane0:?} vs {plane1:?}");
        // 再缩回默认档，中心回到原处
        let center2 = center_for_zoom_anchor(center1, half_w1, half_h1, anchor, 48, 32);
        assert!((center2[0] - center0[0]).abs() < 1e-4 && (center2[1] - center0[1]).abs() < 1e-4);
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
    /// 倒角 → `depth != 0` 统一乘 `OFF_PLANE_SHADE = 0.55` → 天光 `sky_light_shade(level)` → 纵深雾化。
    fn fogged_pixel(base: [u8; 3], depth: i32, params: &FogParams, sky_light: u8) -> [u8; 3] {
        let a = fog_alpha_curve(params.curve, depth as f32, params.d_max);
        let fog_c = [
            params.near[0] as f32 + (params.far[0] as f32 - params.near[0] as f32) * a,
            params.near[1] as f32 + (params.far[1] as f32 - params.near[1] as f32) * a,
            params.near[2] as f32 + (params.far[2] as f32 - params.near[2] as f32) * a,
        ];
        let off_plane_shade = if depth != 0 { OFF_PLANE_SHADE } else { 1.0 };
        let sky = sky_light_shade(sky_light);
        [
            ((base[0] as f32 * off_plane_shade * sky) + (fog_c[0] - base[0] as f32 * off_plane_shade * sky) * a).round().clamp(0.0, 255.0) as u8,
            ((base[1] as f32 * off_plane_shade * sky) + (fog_c[1] - base[1] as f32 * off_plane_shade * sky) * a).round().clamp(0.0, 255.0) as u8,
            ((base[2] as f32 * off_plane_shade * sky) + (fog_c[2] - base[2] as f32 * off_plane_shade * sky) * a).round().clamp(0.0, 255.0) as u8,
        ]
    }

    #[test]
    fn smoke_render_sky_light_matches_core_world() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -8..=8 {
            for z in -8..=8 {
                world.set_block(x, 2, z, BlockId::Stone);
            }
        }
        let sky = world.sky_light(0, 2, 0);
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(params));
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let [s3x, s3y] = cam.plane_to_screen_cell(0, 2, 8, 6);
        assert_eq!(sky, 15);
        assert_eq!(
            fb_px(&fb, s3x as usize * t + t / 2, s3y as usize * t + t / 2),
            fogged_pixel(base, 2, &FogParams::default(), sky)
        );
    }

    /// 与第十一轮天光剖开渲染同源的期望像素：`sky_light_shade(level)` × 倒角 × 图集色。
    fn expected_cutout_px(
        atlas: &[u8],
        tile: u16,
        dx: usize,
        dy: usize,
        tile_px: u32,
        sky_light: u8,
        left_open: bool,
        right_open: bool,
        top_open: bool,
        bottom_open: bool,
    ) -> [u8; 3] {
        let shade = sky_light_shade(sky_light);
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
        let quad = FogParams::default();
        let alpha = |d: f32| fog_alpha_curve(quad.curve, d, quad.d_max);
        assert_eq!(alpha(0.0), 0.0);
        assert!((alpha(12.0) - 0.0625).abs() < 1e-6, "Quad at d=12: (12/48)^2");
        assert!((alpha(24.0) - 0.25).abs() < 1e-6, "Quad at d=24: (24/48)^2");
        assert_eq!(alpha(48.0), 1.0);
        assert_eq!(alpha(100.0), 1.0);
        assert_eq!(fog_sigma_with_params(0, &quad, TILE_PX), 0.0);
        assert!((fog_sigma_with_params(48, &quad, TILE_PX) - FOG_SIGMA_MAX).abs() < 1e-6);
        let mut prev = 0.0;
        for d in 1..=48 {
            let a = alpha(d as f32);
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
        fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
        // 柱格 (3,0) -> 屏幕 (11,6)，depth=0 水平本层顶面（D1 修复）：材质色 + 倒角，不渐暗。
        // 第十一轮批 3 职责划分：左/上邻格是实心地面（depth=6，更远）→ 倒角合并（轮廓连成一体），
        // 台阶落差改由第 5 步侧壁带表现：本格凸出，左缘/上缘各 1..=3px 受光带（×SIDEWALL_LIT_GAIN）。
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
            tinted(atlas_px(&atlas, wood_tile, 0, 8), SIDEWALL_LIT_GAIN),
            "left edge above lower ground shows lit sidewall band"
        );
        assert_eq!(
            fb_px(&fb, 11 * t + t / 2, 6 * t),
            tinted(atlas_px(&atlas, wood_tile, 8, 0), SIDEWALL_LIT_GAIN),
            "top edge above lower ground shows lit sidewall band"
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
            fogged_pixel(stone, 5, &FogParams::default(), 15),
            3,
            "fogged ground at depth 6",
        );
        // 朝向不影响俯视画面（仅 cave_mode 提示）
        let before = fb.rgb.clone();
        for facing in [Facing::South, Facing::West] {
            cam.facing = facing;
            cam.sync_to_player();
            fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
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
        fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
        // 连续相机（2027-01-02）：垂直锚点 center_f=[u, -py+0.5]=[2,-5.5]，整格采样网格以 floor
        // 的 center=[2,-6] 为锚，故平面 (2,-6)→屏幕格 [8,6]；整格网格整体下移 shift_y=round(-0.5*t)=-16px
        // 对齐到像素画布（`view_shift_px`）。相机中心 x=2、half_w=8：右边缘格 (3,6,0) -> 格 (9,6)。
        assert_eq!(cam.plane_to_screen_cell(2, -6, 8, 6), [8, 6]);
        assert_eq!(cam.plane_to_screen_cell(3, -6, 8, 6), [9, 6]);
        let [shx, shy] = fb.view_shift_px;
        let px_at = |sx: i32, sy: i32, dx: usize, dy: usize| -> (usize, usize) {
            ((sx * t as i32 + dx as i32 + shx) as usize, (sy * t as i32 + dy as i32 + shy) as usize)
        };
        assert_eq!(
            { let (x, y) = px_at(9, 6, t / 2, t / 2); fb_px(&fb, x, y) },
            atlas_px(&atlas, BlockId::Plank.atlas_tile(false), 8, 8),
            "exposed boundary cutout keeps atlas color"
        );
        assert_eq!(
            { let (x, y) = px_at(9, 6, t - 1, t / 2); fb_px(&fb, x, y) },
            tinted(atlas_px(&atlas, BlockId::Plank.atlas_tile(false), 15, 8), BEVEL_SHADOW),
            "right exposed edge shows shadowed bevel (round10: no dist==0 exemption)"
        );
        // 近墙之外 (x=5, y=6)：射线向 -Z 命中 z=-3 石墙，depth=3 → 雾化
        let [u, v] = cam.world_to_plane(5, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(cell, [11, 6]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            { let (x, y) = px_at(cell[0], cell[1], t / 2, t / 2); fb_px(&fb, x, y) },
            fogged_pixel(stone, 3, &FogParams::default(), 15),
            3,
            "fogged stone at depth 3",
        );
        // 完全没有命中的列 (x=7, y=6)：保持黑色
        let [u, v] = cam.world_to_plane(7, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!({ let (x, y) = px_at(cell[0], cell[1], t / 2, t / 2); fb_px(&fb, x, y) }, [0, 0, 0]);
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
        fb.draw_slice_with_marker(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None);
        let c = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&fb, c[0] as usize * t + t / 2, c[1] as usize * t + t / 2), [255, 220, 80]);
        // 玩家在地下（y=1 → y_plane=0，地面 y=3 在扫描起点之上不可见）仍画黄色实心，无橙色描边
        cam.player = [0, 1, 0];
        cam.sync_to_player();
        fb.draw_slice_with_marker(&mut world, &cam, 8, 6, &atlas, Some([0.5, 1.0, 0.5]), None);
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
        assert_eq!(cell, [8, 6]);
        fb.draw_slice_with_marker(&mut vworld, &vcam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None);
        // 连续相机（2027-01-02）：垂直锚点 center_f=[0,-py+0.5]=[0,-5.5]，玩家身体
        // 占用物理格 [py, py+1) = 世界格 y=6（足底格）。像素投影 v_to_px(v)=(v-center_f[1]+half_h)*tile，
        // tile_px=32 时该格像素带 y=[f(-6), f(-5)) = [(-6+5.5+6)*32, (-5+5.5+6)*32) = 176..208；
        // y=175 是带外第一行，y=208 是足底格带下边界。玩家恒在屏幕正中（半宽半高 8*32=256, 6*32=192）。
        for y in 176..208 {
            assert_eq!(fb_px(&fb, 8 * t + t / 2, y), [255, 220, 80], "vertical player body y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * t + t / 2, 175), [255, 220, 80], "no band above foot cell");
        assert_ne!(fb_px(&fb, 8 * t + t / 2, 208), [255, 220, 80], "no pixel below foot band");
        // 竖矩形宽度 0.6 格：格内距中心 0.4*t 处（x=0.1*t）在碰撞体外
        assert_ne!(fb_px(&fb, 8 * t + t / 10, 192), [255, 220, 80]);
    }

    #[test]
    fn draw_marker_outside_viewport_does_not_panic() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::VoxelWorld;
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let cam = SliceCamera::new(mode, [0, 6, 0]);
            let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
            // 基准：不画标记
            fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
            let baseline = fb.rgb.clone();
            // 缩放后可见半径小于相机中心半径：标记格为负屏幕坐标 → 跳过
            fb.draw_slice_with_marker(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((MIN_TILE_PX, 100, 100)));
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
                    &mut world,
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
            big.draw_slice_with_marker(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((MAX_TILE_PX, 8, 6)));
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
        fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
        // 连续相机：整格网格按 `view_shift_px` 平移；下列读取都把格坐标换算到帧缓冲像素。
        let [shx, shy] = fb.view_shift_px;
        let at = |sx: usize, sy: usize, dx: usize, dy: usize| -> (i32, i32) {
            ((sx * t + dx) as i32 + shx, (sy * t + dy) as i32 + shy)
        };

        let [u, v] = cam.world_to_plane(0, 6, 0).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let water_center = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        // 水在 d=0 以 0.65 不透明度叠加于后方地形（先写背景，再写前景）。
        // 第十一轮：水格自身天光 = 露天 15 经一步传播 -1 再扣 WATER_LIGHT_PENALTY(2) = 12，
        // 水面颜色按 `sky_light_shade` 压暗；后方石头取自身实际天光，两者都不再硬编码 15。
        let water_sky = world.sky_light(0, 6, 0);
        assert_eq!(water_sky, 12, "water cell = 15 - 1 step - 2 water penalty");
        let water_shaded = water_center.map(|c| (c as f32 * sky_light_shade(water_sky)).round() as u8);
        let stone_sky = world.sky_light(0, 6, -3);
        let stone_behind = fogged_pixel(
            atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8),
            3,
            &FogParams::default(),
            stone_sky,
        );
        let expected_water = [
            (water_shaded[0] as f32 * 0.65 + stone_behind[0] as f32 * 0.35).round() as u8,
            (water_shaded[1] as f32 * 0.65 + stone_behind[1] as f32 * 0.35).round() as u8,
            (water_shaded[2] as f32 * 0.65 + stone_behind[2] as f32 * 0.35).round() as u8,
        ];
        assert_near(
            { let (x, y) = at(cell[0] as usize, cell[1] as usize, t / 2, t / 2); fb_px(&fb, x as usize, y as usize) },
            expected_water,
            4,
            "d=0 transparent water blends over fogged terrain behind, not black"
        );
        let water_base = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        // 水材质左缘 0.65 叠加后方雾化石头；倒角受光系数上限 BEVEL_CORNER_HIGHLIGHT，
        // 不得超过「水原色按 0.65 叠加 + 倒角上限」的剖开块亮边阈值。
        let water_edge = { let (x, y) = at(cell[0] as usize, cell[1] as usize, 0, t / 2); fb_px(&fb, x as usize, y as usize) };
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
            { let (x, y) = at(pcell[0] as usize, pcell[1] as usize, t - 1, t / 2); fb_px(&fb, x as usize, y as usize) },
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
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(FogParams {
            sigma_max: 0.0,
            ..FogParams::default()
        }));
        let [u, v] = cam.world_to_plane(0, 6, -24).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let water = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        let expected = fogged_pixel(water, 24, &FogParams::default(), 15);
        let [shx, shy] = fb.view_shift_px;
        let wx = cell[0] as usize * t + t / 2;
        let wy = cell[1] as usize * t + t / 2;
        let (wx, wy) = ((wx as i32 + shx) as usize, (wy as i32 + shy) as usize);
        assert_near(
            fb_px(&fb, wx, wy),
            expected,
            3,
            "d>0 transparent block is fogged like solid terrain",
        );
        // sigma_max > 0 时应产生跨格模糊（与 0 sigma 的画面不同）。
        let no_blur = fb.rgb.clone();
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(FogParams::default()));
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
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(params));
        let [u, v] = cam.world_to_plane(0, 6, -6).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * t + t / 2, cell[1] as usize * t + t / 2),
            fogged_pixel(stone, 6, &params, 15),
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
            fb.draw_slice_with_marker(&mut world, &cam, hw, hh, &atlas, Some([0.5, 6.0, 0.5]), None);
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
        fb.draw_slice_with_fog(&mut world, &cam, 8, 6, &atlas, None, None, Some(params));
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let [s3x, s3y] = cam.plane_to_screen_cell(0, 2, 8, 6);
        let want_d2 = fogged_pixel(base, 2, &FogParams::default(), 15);
        assert_near(fb_px(&fb, s3x as usize * t + t / 2, s3y as usize * t + t / 2), want_d2, 3, "d=2 off-plane shade 0.55");
        let [s3x2, s3y2] = cam.plane_to_screen_cell(0, 4, 8, 6); // z=4 → depth=1
        let want_d1 = fogged_pixel(base, 1, &FogParams::default(), 15);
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
        bright.draw_slice_with_visual(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        dark.draw_slice_with_visual(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), Some(light), None);
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let plain = fogged_pixel(base, 2, &FogParams::default(), 15);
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
        // 第十一轮批 4：旧 draw_outline* 已删除，改用现行 draw_selection_glyphs 验证选中图标不受世界光照影响
        dark.draw_selection_glyphs(mx, my, false, true);
        let (mut saw_red, mut saw_green) = (0usize, 0usize);
        for dy in 0..t {
            for dx in 0..t {
                let p = fb_px(&dark, mx as usize * t + dx, my as usize * t + dy);
                if p == GLYPH_RED { saw_red += 1; }
                if p == GLYPH_GREEN { saw_green += 1; }
            }
        }
        assert!(saw_red > 0 && saw_green > 0, "selection glyphs must be drawn in flat GLYPH colors over dark terrain: red={saw_red} green={saw_green}");
    }

    #[test]
    fn vertical_cutout_uses_sky_light_not_manhattan_distance() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 宽阔山体：x=-24..=24, y=0..=31，顶部 y=32 以上开放天空；
        // 内格距视口暴露边界的曼哈顿距离可达 20+，但天空列直达 → sky_light=15，
        // 第十一轮方案 B 不再向内变黑（全按 sky_light_shade(15)=1.0）。
        for x in -24..=24 {
            for y in 0..=31 {
                world.set_block(x, y, 0, BlockId::Stone);
            }
        }
        // 在 x=4 的 z=0 剖面上方搭一段遮蔽顶盖（由 z=1 的露天口横向漏入少量天光），
        // 制造 sky_light<15 的受遮蔽格，用于验证绘制颜色由天光而非曼哈顿距离决定。
        for x in 0..=7 {
            for z in -2..=2 {
                world.set_block(x, 24, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
        let tile = BlockId::Stone.atlas_tile(false);
        let half_w = 8;
        // 连续相机：整格网格按 `view_shift_px` 平移（垂直为半格），像素读取需叠加该偏移。
        let [shx, shy] = fb.view_shift_px;
        assert_eq!([shx, shy], [0, -16], "vertical half-cell anchor shifts the whole grid by half a tile");
        let cell_of = |x: i32, y: i32| -> (usize, usize) {
            let [sx, sy] = cam.plane_to_screen_cell(x, y, half_w, 6);
            (sx as usize, sy as usize)
        };
        // 视口内 x=-8..=7 全部为实心剖开块，仅视口外边缘有空气；
        // 同一格内所有像素只受倒角影响，无曼哈顿距离向内变黑。
        let solid_at = |csx: i32, csy: i32| -> bool {
            csx >= 0 && csx < 16 && csy >= 0 && csy < 12
        };
        // x=4 在 z=0 被 y=24 顶盖遮挡，其天光明显低于其它露天格，但距暴露边界更远。
        for x in -8..=7 {
            let level = world.sky_light(x, 6, 0);
            let (sx, sy) = cell_of(x, -6);
            let open = [(0i32, -1i32), (0, 1), (-1, 0), (1, 0)]
                .map(|(dx, dy)| !solid_at(sx as i32 + dx, sy as i32 + dy));
            for dy in (0..t).step_by(8) {
                for dx in (0..t).step_by(8) {
                    let want = expected_cutout_px(
                        &atlas, tile, dx, dy, MIN_TILE_PX, level,
                        open[2], open[3], open[0], open[1],
                    );
                    assert_eq!(
                        fb_px(&fb, ((sx * t + dx) as i32 + shx) as usize, ((sy * t + dy) as i32 + shy) as usize),
                        want,
                        "x={x} sky_light={level} px=({dx},{dy})"
                    );
                }
            }
        }
        assert_eq!(world.sky_light(-6, 6, 0), 15, "open sky column keeps level 15");
        assert!(world.sky_light(4, 6, 0) < 15, "roofed column has weaker sky light");
        // 天光调制端点：露天=1.0，全遮蔽=SKY_LIGHT_BASE=0.03（接近纯黑），中间线性。
        assert!((sky_light_shade(15) - 1.0).abs() < 1e-6);
        assert!((sky_light_shade(0) - SKY_LIGHT_BASE).abs() < 1e-6);
        assert!((sky_light_shade(7) - (SKY_LIGHT_BASE + (1.0 - SKY_LIGHT_BASE) * 7.0 / 15.0)).abs() < 1e-6);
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
        fb.draw_slice(&mut world, &cam, 8, 6, &atlas);
        let tile = BlockId::Stone.atlas_tile(true);
        let raw = atlas_px(&atlas, tile, 8, 8);
        // 中央与远离暴露边界的格都不再因曼哈顿距离变黑；整片本层 y=5 无顶盖
        // （天空 y>=32 开放，且 y=6..=31 为空气），天光恒为 15 → 材质原色。
        for (u, v) in [(0, 0), (5, 0), (7, 0), (7, 5), (-7, -5)] {
            assert_eq!(world.sky_light(u, 5, v), 15, "open top layer sky light");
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
        plain.draw_slice_with_visual(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        cracked.draw_slice_with_visual(&mut world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, Some(&cracks));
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
        cracked.draw_selection_glyphs(px, py, false, true);
        let (mut saw_red, mut saw_green) = (0usize, 0usize);
        for dy in 0..t {
            for dx in 0..t {
                let p = fb_px(&cracked, px as usize * t + dx, py as usize * t + dy);
                if p == GLYPH_RED { saw_red += 1; }
                if p == GLYPH_GREEN { saw_green += 1; }
            }
        }
        assert!(saw_red > 0 && saw_green > 0, "selection glyphs draw above cracks and player marker: red={saw_red} green={saw_green}");
        assert_eq!(crack_stage(0.0), 0);
        assert_eq!(crack_stage(0.01), 1);
        assert_eq!(crack_stage(1.0), 4);
    }

    #[test]
    fn vertical_player_box_aligns_with_physics_top_and_bottom() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::VoxelWorld;
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        let mut cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        cam.center[1] = -6; // 令玩家足底格 y=6 恰好落在屏幕中心格，便于核对上下边界
        cam.center_f[1] = -6.0;
        let t = MIN_TILE_PX as usize;
        let mut fb = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let py = 6.0f32;
        fb.draw_slice_with_marker(&mut world, &cam, 8, 6, &atlas, Some([0.5, py, 0.5]), None);
        // 地形格 y 的像素带是 [v_to_px(-y), v_to_px(-y)+tile)；玩家身体占用物理格
        // [py, py+1) 即世界格 y=py（足底格），矩形应画在该格的像素带：
        // head_y = v_to_px(-py) = (-py - center + half_h)*t = 6*t = 192，
        // foot_y = v_to_px(-py + H) = 7*t = 224。
        let head_y = ((-py - cam.center[1] as f32 + 6.0) * t as f32).round() as usize;
        let foot_y = ((-py + PLAYER_HEIGHT - cam.center[1] as f32 + 6.0) * t as f32).round() as usize;
        assert_eq!(head_y, 6 * t);
        assert_eq!(foot_y, 7 * t);
        for y in head_y..foot_y {
            assert_eq!(fb_px(&fb, 8 * t + t / 2, y), [255, 220, 80], "y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * t + t / 2, foot_y), [255, 220, 80], "no pixel below foot band");
        assert_ne!(fb_px(&fb, 8 * t + t / 2, head_y - 1), [255, 220, 80], "no extra height above H");
        // 水平偏移正确：列中心 (cx+0.5) 对齐屏幕格中心（宽 0.6 格）
        assert_eq!(fb_px(&fb, 8 * t + t / 2, 200), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * t + t / 10, 200), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * t + t - t / 10, 200), [255, 220, 80]);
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

    fn one_hot_neighbor(hot: usize) -> [bool; 4] {
        let mut mask = [false; 4];
        mask[hot] = true;
        mask
    }

    fn helper_fb(tile: usize) -> FrameBuffer {
        FrameBuffer::with_tile_px((3 * tile) as u32, (3 * tile) as u32, tile as u32)
    }

    #[test]
    fn step_sidewall_band_scales_with_depth_delta_and_ignores_flat_steps() {
        assert_eq!(step_sidewall_band(0, 32), 0);
        assert_eq!(step_sidewall_band(-2, 32), 0);
        assert_eq!(step_sidewall_band(1, 32), 1);
        assert_eq!(step_sidewall_band(2, 32), 2);
        assert_eq!(step_sidewall_band(3, 32), 3);
        assert_eq!(step_sidewall_band(9, 32), 3);
        assert_eq!(step_sidewall_band(2, 1), 2);
        assert_eq!(step_sidewall_band(1, 64), 1);
    }

    #[test]
    fn contact_ao_factor_darkens_concave_seams_within_082_to_095() {
        assert_eq!(contact_ao_factor([false; 4], 0), 1.0);
        assert_eq!(contact_ao_factor([false; 4], 4), 1.0);
        assert_eq!(contact_ao_factor(one_hot_neighbor(0), 0), 0.95);
        assert_eq!(contact_ao_factor([true, false, false, true], 0), 0.90);
        assert_eq!(contact_ao_factor([true, true, true, false], 0), 0.86);
        assert_eq!(contact_ao_factor([true; 4], 0), 0.82);
        let flat = contact_ao_factor([false; 4], 0);
        let concave = contact_ao_factor([true; 4], 0);
        assert!(concave < flat);
        assert_eq!(contact_ao_factor(one_hot_neighbor(0), 3), 0.89);
        for k in 0..4 {
            for d in 0..5 {
                let f = contact_ao_factor(one_hot_neighbor(k), d);
                assert!((0.82..=0.95).contains(&f), "AO factor out of range: {f}");
            }
        }
    }

    #[test]
    fn step_sidewall_helper_paints_lit_top_left_and_shadow_bottom_right_only_on_drops() {
        let tile = 16usize;
        let cols = 3usize;
        let rows = 3usize;
        let sx = 1usize;
        let sy = 1usize;
        let base = [60u8, 70, 80];
        let stone = core_world::BlockId::Stone;
        let sample = |depth: i32| {
            Some(core_slice::Sample {
                tile: 0,
                dim: depth > 0,
                depth,
                world_pos: [0, 0, 0],
                block: stone,
                sky_light: 15,
            })
        };
        // 当前格 depth=4；四邻都更远（depth 更大）= 当前格凸出在落差上方：
        // 上邻 +2 → 受光高光 2px；左邻 +1 → 受光高光 1px；下邻 +2 → 背光阴影 2px；右邻 +1 → 背光阴影 1px。
        // 没有任何更近的实心邻格 → 不产生接触 AO。
        let mut hits = vec![None; cols * rows];
        for (x, y, depth) in [
            (sx, sy, 4i32),
            (sx, sy - 1, 6),
            (sx - 1, sy, 5),
            (sx, sy + 1, 6),
            (sx + 1, sy, 5),
        ] {
            hits[y * cols + x] = sample(depth);
        }
        let mut fb = helper_fb(tile);
        for dy in 0..tile {
            for dx in 0..tile {
                let o = ((sy * tile + dy) * fb.width as usize + (sx * tile + dx)) * 3;
                fb.rgb[o..o + 3].copy_from_slice(&base);
            }
        }
        apply_step_sidewall_and_ao(
            &mut fb.rgb,
            fb.width as usize,
            fb.height as usize,
            cols,
            rows,
            tile,
            sx,
            sy,
            &hits,
        );
        for dy in 0..tile {
            for dx in 0..tile {
                let px = fb_px(&fb, sx * tile + dx, sy * tile + dy);
                let expected = if dy < 2 || dx < 1 {
                    tinted(base, SIDEWALL_LIT_GAIN)
                } else if dy >= tile - 2 || dx >= tile - 1 {
                    tinted(base, SIDEWALL_SHADOW_GAIN)
                } else {
                    base
                };
                assert_eq!(px, expected, "sidewall at ({dx},{dy})");
            }
        }
        // 深度齐平（无落差、无更近邻格）时什么都不画：中心与四边都保持材质原色。
        for (x, y) in [(sx, sy), (sx, sy - 1), (sx - 1, sy), (sx, sy + 1), (sx + 1, sy)] {
            hits[y * cols + x] = sample(4);
        }
        for dy in 0..tile {
            for dx in 0..tile {
                let o = ((sy * tile + dy) * fb.width as usize + (sx * tile + dx)) * 3;
                fb.rgb[o..o + 3].copy_from_slice(&base);
            }
        }
        apply_step_sidewall_and_ao(
            &mut fb.rgb,
            fb.width as usize,
            fb.height as usize,
            cols,
            rows,
            tile,
            sx,
            sy,
            &hits,
        );
        for dy in 0..tile {
            for dx in 0..tile {
                assert_eq!(fb_px(&fb, sx * tile + dx, sy * tile + dy), base, "flat cell ({dx},{dy})");
            }
        }
    }

    #[test]
    fn contact_ao_helper_darkens_only_pixel_edge_and_preserves_player_and_glyph_marks() {
        let tile = 16usize;
        let cols = 3usize;
        let rows = 3usize;
        let sx = 1usize;
        let sy = 1usize;
        let base = [100u8, 120, 140];
        let stone = core_world::BlockId::Stone;
        let sample = |depth: i32| {
            Some(core_slice::Sample {
                tile: 0,
                dim: depth > 0,
                depth,
                world_pos: [0, 0, 0],
                block: stone,
                sky_light: 15,
            })
        };
        // 当前格 depth=4；上邻 depth=2、左邻 depth=3 都比当前格更近 → 上、左两条边被柔和遮蔽（AO），
        // 下、右无邻格 → 不受影响；同深度齐平邻格不算遮蔽（见上一个测试）。
        let mut hits = vec![None; cols * rows];
        hits[sy * cols + sx] = sample(4);
        hits[(sy - 1) * cols + sx] = sample(2);
        hits[sy * cols + (sx - 1)] = sample(3);
        let expected_ao = contact_ao_factor([true, false, false, true], 2);
        let mut fb = helper_fb(tile);
        for dy in 0..tile {
            for dx in 0..tile {
                let o = ((sy * tile + dy) * fb.width as usize + (sx * tile + dx)) * 3;
                fb.rgb[o..o + 3].copy_from_slice(&base);
            }
        }
        apply_step_sidewall_and_ao(
            &mut fb.rgb,
            fb.width as usize,
            fb.height as usize,
            cols,
            rows,
            tile,
            sx,
            sy,
            &hits,
        );
        // 左边缘、上边缘被 AO 压暗，且只作用于 1..=3px 边带；中心与下/右边缘保持原色。
        assert_eq!(fb_px(&fb, sx * tile, sy * tile + tile / 2), tinted(base, expected_ao));
        assert_eq!(fb_px(&fb, sx * tile + tile / 2, sy * tile), tinted(base, expected_ao));
        assert_eq!(fb_px(&fb, sx * tile + tile - 1, sy * tile + tile / 2), base);
        assert_eq!(fb_px(&fb, sx * tile + tile / 2, sy * tile + tile - 1), base);
        assert_eq!(fb_px(&fb, sx * tile + tile / 2, sy * tile + tile / 2), base);
        assert!(
            expected_ao >= CONTACT_AO_MIN_FACTOR && expected_ao <= CONTACT_AO_MAX_FACTOR,
            "AO must stay soft within [0.82, 0.95]"
        );
        // 辅助必须用与地形渲染相同的 RGB 缓冲；玩家黄色矩形与选中图标在 helper 之后绘制，不被覆盖。
        // 用与地形实际渲染一致的标准 tile_px（helper_fb 用的是缩小的 16px）；选中图标只支持 32/48/64px。
        let mut fb2 = FrameBuffer::with_tile_px((3 * 32) as u32, (3 * 32) as u32, 32);
        let tile = 32usize;
        for dy in 0..tile {
            for dx in 0..tile {
                let o = ((sy * tile + dy) * fb2.width as usize + (sx * tile + dx)) * 3;
                fb2.rgb[o..o + 3].copy_from_slice(&base);
            }
        }
        apply_step_sidewall_and_ao(
            &mut fb2.rgb,
            fb2.width as usize,
            fb2.height as usize,
            cols,
            rows,
            tile,
            sx,
            sy,
            &hits,
        );
        fb2.rgb[0..3].copy_from_slice(&[255, 220, 80]);
        fb2.draw_selection_glyphs(sx as i32, sy as i32, true, true);
        assert_eq!(fb_px(&fb2, 0, 0), [255, 220, 80], "player yellow must stay intact");
        let mut glyph_green = 0usize;
        for dy in 0..tile {
            for dx in 0..tile {
                if fb_px(&fb2, sx * tile + dx, sy * tile + dy) == GLYPH_GREEN {
                    glyph_green += 1;
                }
            }
        }
        assert!(glyph_green > 0, "selection glyph must stay intact ({tile}px)");
    }

    /// 连续相机（2027-01-02 反馈）：玩家在格内移动时，整格采样网格锚定 floor(center_f)，
    /// 小数部分折算为整格网格的整体像素平移 `view_shift_px`——地形随玩家亚格平滑滚动，
    /// 不再整格跳变；且采样格与 `screen_cell_to_plane`（交互/轮廓/选中图标）完全同源。
    #[test]
    fn continuous_camera_fraction_shifts_grid_by_subtile_pixels() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -20..=20 {
            for z in -20..=20 {
                world.set_block(x, 3, z, BlockId::Stone);
                world.set_block(x, 4, z, BlockId::Stone);
            }
        }
        let t = MIN_TILE_PX as usize;
        let mut base = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        let cam0 = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        base.draw_slice(&mut world, &cam0, 8, 6, &atlas);
        assert_eq!(base.view_shift_px, [0, 0], "integer center_f → zero shift");
        // 采样网格比可见视口多 1 列 1 行（覆盖亚格平移后新露出的右/下边缘）。
        assert_eq!((base.last_cols, base.last_rows), (16 + 1, 12 + 1));
        assert_eq!(base.last_hits.len(), 17 * 13);

        // 玩家在格内沿 +X 走了 0.25 格：center_f=[0.25, 0]，center=floor=[0, 0]，网格整体左移 0.25*t 像素。
        let mut cam = cam0;
        cam.center_f = [0.25, 0.0];
        cam.center = [0, 0];
        let mut moved = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        moved.draw_slice(&mut world, &cam, 8, 6, &atlas);
        assert_eq!(moved.view_shift_px, [-((t / 4) as i32), 0]);
        let sh = (-moved.view_shift_px[0]) as usize;
        let w = moved.width as usize;
        let h = moved.height as usize;
        let mut compared = 0usize;
        for y in 0..h {
            for x in 0..(w - sh) {
                let a = fb_px(&moved, x, y);
                let b = fb_px(&base, x + sh, y);
                assert_eq!(a, b, "sub-tile pan must be a pure pixel shift at ({x},{y})");
                compared += 1;
            }
        }
        assert!(compared > 0);
        // 新露出的最右一列（宽 sh 像素）来自多采的第 17 列，不是黑边。
        assert_ne!(fb_px(&moved, w - 1, h / 2), [0, 0, 0], "extra sampled column covers the newly exposed right edge");
        // 采样格与整数换算同源：屏幕格 (0,0) 采到的世界格 = screen_cell_to_plane。
        let [u, v] = cam.screen_cell_to_plane(0, 0, 8, 6);
        assert_eq!(moved.last_hits[0].as_ref().map(|s| s.world_pos), Some([u, 4, v]));

        // 负坐标同理：center_f=[-0.25, 0] → center=[-1, 0]（floor），frac = -0.75，网格左移 0.75*t。
        let mut cam_neg = cam0;
        cam_neg.center_f = [-0.25, 0.0];
        cam_neg.center = [-1, 0];
        let mut neg = FrameBuffer::with_tile_px(16 * MIN_TILE_PX, 12 * MIN_TILE_PX, MIN_TILE_PX);
        neg.draw_slice(&mut world, &cam_neg, 8, 6, &atlas);
        assert_eq!(neg.view_shift_px, [-((3 * t / 4) as i32), 0]);
        // 与“世界整体右移 0.75 格”的整数画面一致：屏幕格 0 对应世界列 -1+0-8 = -9。
        let [u_neg, _] = cam_neg.screen_cell_to_plane(0, 0, 8, 6);
        assert_eq!(u_neg, -9);
        assert_eq!(neg.last_hits[0].as_ref().map(|s| s.world_pos[0]), Some(-9));
    }

    /// 轮廓、鼠标方格框与左右选中图标都叠加 `view_shift_px`（随地形一起平移），负坐标安全裁剪。
    #[test]
    fn layer_outline_and_selection_glyphs_follow_view_shift() {
        use core_slice::Sample;
        use core_world::BlockId;
        let cols = 3i32;
        let rows = 2i32;
        let tile = MIN_TILE_PX as usize;
        let solid = Sample {
            tile: 0,
            dim: false,
            depth: 0,
            world_pos: [0, 0, 0],
            block: BlockId::Stone,
            sky_light: 15,
        };
        let hits = vec![Some(solid); (cols * rows) as usize];
        let mut fb = FrameBuffer::with_tile_px(3 * MIN_TILE_PX, 2 * MIN_TILE_PX, MIN_TILE_PX);
        fb.view_shift_px = [-16, -16];
        // 鼠标落在网格格 (2,1)：像素原点 = 2*32-16=48, 1*32-16=16。
        fb.draw_layer_outline(&hits, cols, rows, 2, 1, |s| s.depth == 0 && s.block.is_solid());
        assert_eq!(fb_px(&fb, 48, 16), OUTLINE_COLOR, "mouse box follows the shifted grid");
        assert_eq!(fb_px(&fb, 47, 16), [0, 0, 0], "no stale unshifted mouse box");
        // 实心区域内部不描缝；外缘（左上角起于 -16,-16，已裁掉）在屏幕内的右/下边界仍在。
        assert_eq!(fb_px(&fb, 79, 30), OUTLINE_COLOR, "solid region right edge at 3*32-16-1");
        assert_eq!(fb_px(&fb, 30, 30), [0, 0, 0], "interior seam between solid cells is never stroked");
        // 选中图标：右半格位于 [48,80) × [16,48)。
        fb.draw_selection_glyphs(2, 1, true, true);
        assert_eq!(fb_px(&fb, 48 + tile * 3 / 4, 16 + tile / 2), GLYPH_GREEN);
        assert_eq!(fb_px(&fb, 84, 16 + tile / 2), [0, 0, 0], "glyph no longer drawn at the unshifted origin");
        // 负像素原点（格 0 + 负偏移）不 panic，且可见部分正确裁剪绘制。
        let mut clipped = FrameBuffer::with_tile_px(3 * MIN_TILE_PX, 2 * MIN_TILE_PX, MIN_TILE_PX);
        clipped.view_shift_px = [-16, -16];
        clipped.draw_layer_outline(&hits, cols, rows, 0, 0, |_| true);
        // 格 (0,0) 的像素原点为 (-16,-16)：上/左两条边在屏外被裁掉，下边 (y=15) 与右边 (x=15) 仍可见。
        assert_eq!(fb_px(&clipped, 0, 15), OUTLINE_COLOR, "bottom edge of a clipped mouse box still paints");
        assert_eq!(fb_px(&clipped, 15, 0), OUTLINE_COLOR, "right edge of a clipped mouse box still paints");
        clipped.draw_selection_glyphs(0, 0, true, true);
        let mut lit = 0usize;
        for y in 0..16 {
            for x in 0..16 {
                let p = fb_px(&clipped, x, y);
                if p == GLYPH_GREEN || p == GLYPH_RED {
                    lit += 1;
                }
            }
        }
        assert!(lit > 0, "partially visible glyph at negative pixel origin still paints");
    }
}
