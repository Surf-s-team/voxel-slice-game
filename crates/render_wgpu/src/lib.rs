//! 单 atlas + 单次 instanced draw call 的 2D 投影渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。
//! CPU 侧 `FrameBuffer` 与 GPU 管线共用同一套 atlas 与 `core_slice::SliceCamera::sample`
//! 投影规则：投影平面以玩家为起点——水平 = 从玩家头部层向下（−Y）到 y=0 的第一命中；
//! 垂直 = 从玩家深度层向世界内部的第一命中（详见 `core_slice` 模块文档）。
//!
//! `FrameBuffer` 的绘制流程（「以玩家平面为起点的投影、雾化与剖开面」）：
//! 1. 平面层上的实心命中块（depth == 0 且 `is_solid()`）被剖开：从暴露边（平面内四邻居
//!    非实心剖开块）向方块内部逐像素渐暗至黑，外缘约 3–4px 保留材质色，不提亮；
//!    平面层透明块（水/梯/树苗/浆果丛）按图集绘制（水为半透明蓝，叠加于后方地形）；
//! 2. 凡 `ray_depth != 0` 的采样面统一乘 `OFF_PLANE_SHADE = 0.55`（第七轮 D1，取消分层阶梯与
//!    深度等高线），再按纵深 d 做雾化（默认线性曲线，颜色向浅灰白淡出，
//!    可选 `FogCurve::{Linear, Log, Quad}` 与 `FogParams` 覆盖），透明块同样参与；
//! 3. 只对雾化地形做高斯模糊（σ 随 d 与 tile_px 增大，可分离两遍），剖开格、玩家标记、
//!    选中框、背包不参与；
//! 4. 世界地形与雾色的最终 RGB 可乘 `day_night_factor * brightness`（D5，仅地形与雾色，
//!    玩家标记/选中框/掉落物/背包 HUD 不受影响）；破坏进度裂纹在第 4 步之后叠加（D7，
//!    不参与模糊，不覆盖标记）；
//! 5. 玩家碰撞体与物理同源，恒为亮黄色实心投影；选中框/斜线/`+` 标记由
//!    `draw_outline_hatched` / `draw_outline_marked` 叠加。

use bytemuck::{Pod, Zeroable};

pub const TILE_PX: u32 = 16;
/// 运行时缩放的每格像素范围与默认档（16..=48，步长 4；16 为默认 1.0x，只放大）。
pub const MIN_TILE_PX: u32 = 16;
pub const MAX_TILE_PX: u32 = 48;
pub const TILE_PX_STEP: u32 = 4;
pub const DEFAULT_TILE_PX: u32 = 16;
pub const ATLAS_COLS: u32 = 8;
pub const ATLAS_ROWS: u32 = 8;
pub const ATLAS_SIZE: u32 = TILE_PX * ATLAS_COLS; // 128x128
pub const MAX_INSTANCES: u32 = 200_000;
/// 玩家碰撞体积高度（格），与 `game::PLAYER_HEIGHT` 一致。
pub const PLAYER_HEIGHT: f32 = 1.7;
/// 玩家碰撞体宽度（格），与 `game::PLAYER_HALF_W * 2` 一致。
pub const PLAYER_WIDTH: f32 = 0.6;
/// 碰撞高度判定的容差（格），与 `game` 侧 `y + PLAYER_HEIGHT - 0.25` 的取整规则一致。
pub const PLAYER_HEIGHT_EPS: f32 = 0.25;

// ───────────────────────── 第四轮：雾化 / 剖开面 / 斜线填充 常量 ─────────────────────────
/// 雾色近端（α→0）：浅灰白。
pub const FOG_NEAR: [f32; 3] = [170.0, 170.0, 170.0];
/// 雾色远端（α→1）：更白。
pub const FOG_FAR: [f32; 3] = [245.0, 245.0, 245.0];
/// 雾化曲线的最大纵深：d ≥ FOG_D_MAX 时 α = 1。
pub const FOG_D_MAX: f32 = 24.0;
/// 高斯模糊的最大标准差（像素，默认 16px 档位下）；σ(d) = FOG_SIGMA_MAX * α(d) * (tile_px / 16)。
pub const FOG_SIGMA_MAX: f32 = 2.5;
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
/// D6：剖开块外缘保留材质色并向内渐暗至黑的衰减宽度（像素）：`tile_px/4` 夹到 3..=6。
#[inline]
pub fn cutout_fade_px(tile_px: u32) -> f32 {
    ((tile_px as f32) / 4.0).max(3.0).min(6.0)
}
/// D3：跨平面 `+` 标记的间距（像素）：`max(4, tile_px / 4)`。
#[inline]
pub fn plus_mark_spacing(tile_px: u32) -> usize {
    ((tile_px / 4) as usize).max(4)
}
/// 不可操作斜线的颜色（与红框同色）。
pub const HATCH_COLOR: [u8; 3] = [240, 70, 70];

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

/// 雾化曲线族：默认线性；结构与 `game::settings::FogCurve` 一致，
/// lead 接线时可直接按变体名映射（例如 `Settings::fog_alpha(curve, depth, d_max)`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FogCurve {
    /// α(d) = d / d_max（默认）
    #[default]
    Linear,
    /// α(d) = ln(1+d) / ln(1+d_max)
    Log,
    /// α(d) = (d / d_max)^2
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
            curve: FogCurve::Linear,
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

/// 默认曲线（线性）下的雾化系数。
#[inline]
pub fn fog_alpha(depth: i32) -> f32 {
    fog_alpha_curve(FogCurve::Linear, depth as f32, FOG_D_MAX)
}

/// 纵深 d 对应的高斯标准差（像素）：σ(d, tile_px) = sigma_max * α(d) * (tile_px / 16)。
/// d = 0 时为 0（不模糊）。
#[inline]
pub fn fog_sigma(depth: i32) -> f32 {
    FOG_SIGMA_MAX * fog_alpha(depth)
}

/// 指定雾化参数与缩放档位下的高斯标准差（像素）。
#[inline]
pub fn fog_sigma_with_params(depth: i32, params: &FogParams, tile_px: u32) -> f32 {
    params.sigma_max
        * fog_alpha_curve(params.curve, depth as f32, params.d_max)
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
            let y_plane = camera.horizontal_plane_y();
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

/// D6 剖开块外缘渐暗宽度（像素）：`cutout_fade_px(tile_px)`，保留旧函数名兼容。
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
/// 「露边」由调用方按邻接关系判定：邻居不是「同 BlockId 且同投影深度」时该侧才裸露；
/// 合并侧不画倒角，多个同种方块相邻时接缝消失、连成一整块。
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

/// 把任意每格像素夹取并量化到合法的缩放档位。
pub fn clamp_tile_px(px: u32) -> u32 {
    let px = px.clamp(MIN_TILE_PX, MAX_TILE_PX);
    let steps = (px - MIN_TILE_PX) / TILE_PX_STEP;
    (MIN_TILE_PX + steps * TILE_PX_STEP).min(MAX_TILE_PX)
}

/// 缩放倍率（默认 16px/格 == 1.0x）。
pub fn zoom_factor(tile_px: u32) -> f32 {
    tile_px as f32 / DEFAULT_TILE_PX as f32
}

/// 相对缩放：delta > 0 放大、delta < 0 缩小；夹取到 [MIN_TILE_PX, MAX_TILE_PX]。
pub fn zoom_step(tile_px: u32, delta: i32) -> u32 {
    let cur = clamp_tile_px(tile_px) as i32;
    let next = cur.saturating_add(delta.saturating_mul(TILE_PX_STEP as i32));
    clamp_tile_px(next.max(0) as u32)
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
    /// 方便无头验收与调试。使用默认雾化参数（线性曲线、D_MAX=24、σ_max=2.5）。
    /// `zoom` 传 Some((tile_px, half_w, half_h)) 时按运行时缩放绘制；None 沿用 `self.tile_px`。
    /// `half_w/half_h` 为相机中心格半径（与 `camera.screen_cell_to_plane` 一致），
    /// `zoom.1/zoom.2` 为当前视口与缩放对应的可见格半径。
    ///
    /// 绘制流程（「以玩家平面为起点的投影、雾化与剖开面」）：
    /// 1. 每格取 `camera.sample` 的命中块。仅 `depth == 0` 且 `is_solid()` 的实心块被剖开：
    ///    从暴露边（平面内四邻居非实心剖开块）向内部逐像素渐暗至黑，外缘保留材质色，
    ///    衰减宽度 `cutout_fade_px(tile_px)`；`d=0` 的透明块（水/梯/树苗/浆果丛）
    ///    按图集绘制（水以半透明蓝叠加于后方地形）；`depth != 0` 的所有命中块统一乘
    ///    `OFF_PLANE_SHADE = 0.55`，按纵深做雾化（颜色向浅灰白淡出）并只对这些像素做
    ///    可分离高斯模糊（σ 随 d 和 tile_px 增大）。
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
        let cw = cols * tile;
        let ch = rows * tile;
        let mut layer_cutout: Vec<bool> = Vec::with_capacity(cols * rows);
        let mut hits: Vec<Option<core_slice::Sample>> = Vec::with_capacity(cols * rows);
        for sy in 0..rows {
            for sx in 0..cols {
                let [u, v] = camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                let s = camera.sample(world, u, v);
                layer_cutout.push(matches!(s, Some(h) if h.depth == 0 && h.block.is_solid()));
                hits.push(s);
            }
        }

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
        // * `d=0` 且 `is_solid()`：实心剖开块，内部纯黑（不写 fogged）；
        // * `d=0` 且透明（水/梯/树苗/浆果丛）：按图集绘制；水以半透明蓝叠加于后方地形；
        // * `d>0`：所有命中块（含透明块）按纵深雾化，之后参与高斯模糊。
        // `front[idx] != 0` 表示该列有可见图集像素（d=0 透明或 d>0 命中）。
        let mut fogged: Vec<f32> = vec![0.0; cw * ch * 3];
        let mut front: Vec<u8> = vec![0; cols * rows];
        let mut blurred_mask: Vec<bool> = vec![false; cols * rows];
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                let Some(s) = hits[idx] else { continue };
                // 若平面层为透明水，先把后方第一命中（d>0）作为底色写入，再叠加水。
                // 若平面层为实心剖开块，整格保持纯黑，不写后方地形；其它情况只画 s 本身。
                let background = bg_hits[idx];
                let layers = background.into_iter().chain(std::iter::once(s));
                for s in layers {
                    let solid = s.block.is_solid();
                    let draw_atlas = s.depth > 0 || !solid;
                    front[idx] = u8::from(draw_atlas);
                    if !draw_atlas {
                        continue; // 实心剖开块：内部纯黑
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
                    // 倒角判邻：四邻是否也有「同 BlockId 且同 depth」的可见层。
                    // 同种同深度 → 该侧合并且不画倒角（多块连成一整块）；异种/异深度/越界/无命中 → 露边。
                    let same_layer_at = |dx: i32, dy: i32| -> bool {
                        let nx = sx as i32 + dx;
                        let ny = sy as i32 + dy;
                        if nx < 0 || nx >= cols as i32 || ny < 0 || ny >= rows as i32 {
                            return false;
                        }
                        let ni = ny as usize * cols + nx as usize;
                        let visible = |h: &core_slice::Sample| -> bool {
                            (h.depth > 0 || !h.block.is_solid())
                                && h.block == s.block
                                && h.depth == s.depth
                        };
                        hits[ni].as_ref().is_some_and(visible)
                            || bg_hits[ni]
                                .as_ref()
                                .is_some_and(|b| b.block == s.block && b.depth == s.depth)
                    };
                    let top_open = !same_layer_at(0, -1);
                    let bottom_open = !same_layer_at(0, 1);
                    let left_open = !same_layer_at(-1, 0);
                    let right_open = !same_layer_at(1, 0);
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
        // 只写有可见图集的屏幕格：d>0 命中与 d=0 透明块；实心剖开格与无命中格保持黑色。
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

        // 第 5 步（D6）：平面层（d=0）实心剖开块的外缘材质色渐暗至黑，不画任何提亮线。
        // 某边暴露 = 平面内该方向邻居不是实心剖开块（空气/透明/越界）。
        // 对每个像素求到最近暴露边的距离 dist，fade = (1 - dist / fade_px).clamp(0,1)，
        // 合并四边取 max(fade)，图集原色 × fade 写入；内部自然为黑。
        let fade_px = cutout_fade_px(tile_px);
        let is_cutout = |u: i32, v: i32| -> bool {
            if u < 0 || u >= cols as i32 || v < 0 || v >= rows as i32 {
                return false;
            }
            layer_cutout[(v as usize) * cols + (u as usize)]
        };
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                if !layer_cutout[idx] {
                    continue;
                }
                let tile_id = hits[idx].unwrap().tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
                let px = (tile_id % ATLAS_COLS) as usize * TILE_PX as usize;
                let py = (tile_id / ATLAS_COLS) as usize * TILE_PX as usize;
                let left_open = !is_cutout(sx as i32 - 1, sy as i32);
                let right_open = !is_cutout(sx as i32 + 1, sy as i32);
                let top_open = !is_cutout(sx as i32, sy as i32 - 1);
                let bottom_open = !is_cutout(sx as i32, sy as i32 + 1);
                let x0 = sx * tile;
                let y0 = sy * tile;
                for dy in 0..tile {
                    let oy = y0 + dy;
                    if oy >= h {
                        continue;
                    }
                    for dx in 0..tile {
                        let ox = x0 + dx;
                        if ox >= w {
                            continue;
                        }
                        let mut fade = 0.0f32;
                        if left_open {
                            fade = fade.max(1.0 - (dx as f32) / fade_px);
                        }
                        if right_open {
                            fade = fade.max(1.0 - ((tile - 1 - dx) as f32) / fade_px);
                        }
                        if top_open {
                            fade = fade.max(1.0 - (dy as f32) / fade_px);
                        }
                        if bottom_open {
                            fade = fade.max(1.0 - ((tile - 1 - dy) as f32) / fade_px);
                        }
                        fade = fade.clamp(0.0, 1.0);
                        if fade <= 0.0 {
                            continue;
                        }
                        let ai = (py + dy * TILE_PX as usize / tile) * stride
                            + (px + dx * TILE_PX as usize / tile) * 4;
                        let o = (oy * w + ox) * 3;
                        for c in 0..3 {
                            self.rgb[o + c] = ((atlas[ai + c] as f32) * fade).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }

        // 第 6 步：玩家碰撞体积。与 `game::Game::body_cells` / `collides` 严格同源——
        // 占足底所在列 `(floor(px), floor(pz))`，宽度 `PLAYER_WIDTH = 0.6` 格
        // （中心 ±PLAYER_HALF_W = ±0.3），垂直高度 `[py, py + PLAYER_HEIGHT - PLAYER_HEIGHT_EPS]`
        // （`game` 侧 `y + PLAYER_HEIGHT - 0.25` 的碰撞判定上界，故屏幕竖矩形不再偏高）。
        // 坐标换算与 `core_slice::SliceCamera::world_to_plane` 一致：
        // * 水平俯视：平面格 `(u, v) = (x, z)`，取所在列中心 `(cx+0.5, cz+0.5)`，
        //   绘制 0.6×0.6 格小方块；
        // * 垂直侧视：平面格 `(u, v) = (x, -y)`（South）或 `(z, -y)`（West），
        //   水平中心仍为所在列中心，脚底 `v = -py`、上界 `v = -(py + H - eps)`；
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
                core_slice::SliceMode::Horizontal => (cx as f32 + 0.5, cz as f32 + 0.5, 0.0, 0.0),
                core_slice::SliceMode::Vertical => {
                    let axis = match camera.facing {
                        core_slice::Facing::South => cx as f32 + 0.5,
                        core_slice::Facing::West => cz as f32 + 0.5,
                    };
                    (axis, 0.0, -(py + PLAYER_HEIGHT - PLAYER_HEIGHT_EPS), -py)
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

    /// 在屏幕格 (sx,sy) 画一圈高亮边框，用于鼠标拾取反馈。
    pub fn draw_outline(&mut self, sx: i32, sy: i32, color: [u8; 3]) {
        self.draw_outline_marked(sx, sy, color, false, false);
    }

    /// 在屏幕格 (sx,sy) 画选中框；`hatched = true` 时边框内叠加 45° 斜线填充，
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
        // 玩家 y=4 → y_plane=5；在头层放 [梯子][梯子][树苗]（非实心、depth=0、直接按图集绘制不雾化）
        world.set_block(0, 5, 0, BlockId::Ladder);
        world.set_block(1, 5, 0, BlockId::Ladder);
        world.set_block(2, 5, 0, BlockId::Sapling);
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]);
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        let px_at = |fb: &FrameBuffer, u: i32, v: i32, dx: usize, dy: usize| -> [u8; 3] {
            let [sx, sy] = cam.plane_to_screen_cell(u, v, 8, 6);
            fb_px(fb, sx as usize * 16 + dx, sy as usize * 16 + dy)
        };
        let ladder = BlockId::Ladder.atlas_tile(true);
        let sapling = BlockId::Sapling.atlas_tile(true);
        // 1) 同种同深度相邻：接缝两侧都不画倒角，直接用材质原色连接（像一个整体大块）
        assert_eq!(px_at(&fb, 0, 0, 15, 8), atlas_px(&atlas, ladder, 15, 8), "merged seam: left tile right column");
        assert_eq!(px_at(&fb, 1, 0, 0, 8), atlas_px(&atlas, ladder, 0, 8), "merged seam: right tile left column");
        assert_eq!(px_at(&fb, 0, 0, 8, 8), atlas_px(&atlas, ladder, 8, 8), "merged interior untouched");
        // 2) 合并体的外轮廓仍露边：左上受光提亮、右下背光压暗
        assert_eq!(px_at(&fb, 0, 0, 0, 8), tinted(atlas_px(&atlas, ladder, 0, 8), BEVEL_HIGHLIGHT), "outer left lit");
        assert_eq!(px_at(&fb, 0, 0, 8, 0), tinted(atlas_px(&atlas, ladder, 8, 0), BEVEL_HIGHLIGHT), "top exposed lit");
        assert_eq!(px_at(&fb, 0, 0, 8, 15), tinted(atlas_px(&atlas, ladder, 8, 15), BEVEL_SHADOW), "bottom exposed shadowed");
        assert_eq!(px_at(&fb, 1, 0, 15, 8), tinted(atlas_px(&atlas, ladder, 15, 8), BEVEL_SHADOW), "right side facing sapling shadowed");
        // 3) 异种相邻：各自画自己的暴露边 —— 梯子右侧暗边 + 树苗左侧亮边
        assert_eq!(px_at(&fb, 2, 0, 0, 8), tinted(atlas_px(&atlas, sapling, 0, 8), BEVEL_HIGHLIGHT), "sapling left lit");
        assert_eq!(px_at(&fb, 2, 0, 15, 8), tinted(atlas_px(&atlas, sapling, 15, 8), BEVEL_SHADOW), "sapling right shadowed");
    }

    #[test]
    fn same_block_at_different_depth_keeps_bevel_edge() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 玩家 y=4 → y_plane=5。x<=0 的石头在 y=3（depth=2），x>=1 的石头抬高到 y=4（depth=1）：
        // 屏幕平面上相邻且同为石头，但深度不同（台阶）→ 不合并，交界处保留倒角。
        for x in -6..=6 {
            for z in -6..=6 {
                if x <= 0 {
                    world.set_block(x, 3, z, BlockId::Stone);
                } else {
                    world.set_block(x, 4, z, BlockId::Stone);
                }
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params.clone()));
        // depth=1 的石头在 x=1 列，其左侧邻居是 depth=2 的同类石头：不同深度 → 露边提亮
        let [sx, sy] = cam.plane_to_screen_cell(1, 0, 8, 6);
        let stone = BlockId::Stone.atlas_tile(true);
        let lit = tinted(atlas_px(&atlas, stone, 0, 8), BEVEL_HIGHLIGHT);
        assert_near(
            fb_px(&fb, sx as usize * 16, sy as usize * 16 + 8),
            fogged_pixel(lit, 1, &params, true),
            3,
            "depth-step edge keeps lit bevel",
        );
        // 同一 depth 内部（x=2 的左侧邻居 x=1 同 depth）不画倒角：像素回到材质原色×分层/雾化
        let [sx2, sy2] = cam.plane_to_screen_cell(2, 0, 8, 6);
        assert_near(
            fb_px(&fb, sx2 as usize * 16, sy2 as usize * 16 + 8),
            fogged_pixel(atlas_px(&atlas, stone, 0, 8), 1, &params, true),
            3,
            "same-depth neighbour merged: no bevel on shared seam",
        );
    }

    #[test]
    fn zoom_clamp_and_step_bounds() {
        assert_eq!(clamp_tile_px(0), MIN_TILE_PX);
        assert_eq!(MIN_TILE_PX, 16, "one block must be at least 16x16 px");
        assert_eq!(clamp_tile_px(8), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(15), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(DEFAULT_TILE_PX), DEFAULT_TILE_PX);
        assert_eq!(clamp_tile_px(999), MAX_TILE_PX);
        assert_eq!(zoom_factor(DEFAULT_TILE_PX), 1.0);
        assert_eq!(zoom_factor(MAX_TILE_PX), 3.0);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, 1), 20);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, -1), DEFAULT_TILE_PX, "zoom only magnifies");
        assert_eq!(zoom_step(MIN_TILE_PX, -100), MIN_TILE_PX);
        assert_eq!(zoom_step(MAX_TILE_PX, 100), MAX_TILE_PX);
        assert_eq!(zoom_step(20, -10), MIN_TILE_PX);
        // 量化保证任意档位都落在合法集合内
        for px in 0..=128 {
            let c = clamp_tile_px(px);
            assert!(c >= MIN_TILE_PX && c <= MAX_TILE_PX);
            assert_eq!((c - MIN_TILE_PX) % TILE_PX_STEP, 0);
        }
    }

    #[test]
    fn screen_pixel_and_cell_roundtrip() {
        for tile_px in (MIN_TILE_PX..=MAX_TILE_PX).step_by(TILE_PX_STEP as usize) {
            for (sx, sy) in [(0, 0), (1, 3), (29, 17), (100, 60)] {
                let (x, y) = cell_to_screen_pixel(sx, sy, tile_px);
                assert_eq!(screen_pixel_to_cell(x as f64, y as f64, tile_px), (sx, sy));
                assert_eq!(
                    screen_pixel_to_cell(x as f64 + tile_px as f64 - 1.0, y as f64 + tile_px as f64 - 1.0, tile_px),
                    (sx, sy)
                );
            }
        }
        assert_eq!(screen_pixel_to_cell(-1.0, -1.0, 16), (-1, -1));
        assert_eq!(screen_pixel_to_cell(0.0, 15.0, 16), (0, 0));
        assert_eq!(screen_pixel_to_cell(16.0, 16.0, 16), (1, 1));
    }

    #[test]
    fn viewport_half_extents_shrink_when_zooming_in() {
        assert_eq!(viewport_half_extents(960, 576, 8), (30, 18), "clamped to 16px min");
        assert_eq!(viewport_half_extents(960, 576, 16), (30, 18));
        assert_eq!(viewport_half_extents(960, 576, 48), (10, 6));
        assert_eq!(viewport_half_extents(0, 0, 16), (1, 1));
    }

    #[test]
    fn zoom_anchor_keeps_pointed_cell_stable() {
        let (half_w, half_h) = viewport_half_extents(960, 576, 16);
        let center0 = [100, -40];
        let anchor = (320.0, 180.0);
        let (ax, ay) = screen_pixel_to_cell(anchor.0, anchor.1, 16);
        let plane0 = [center0[0] + ax - half_w, center0[1] + ay - half_h];
        let center1 = center_for_zoom_anchor(center0, half_w, half_h, anchor, 16, 32);
        let (half_w1, half_h1) = viewport_half_extents(960, 576, 32);
        let (ax1, ay1) = screen_pixel_to_cell(anchor.0, anchor.1, 32);
        let plane1 = [center1[0] + ax1 - half_w1, center1[1] + ay1 - half_h1];
        assert_eq!(plane0, plane1);
        // 再缩回默认档，中心回到原处
        let center2 = center_for_zoom_anchor(center1, half_w1, half_h1, anchor, 32, 16);
        assert_eq!(center2, center0);
    }

    #[test]
    fn framebuffer_resize_reallocates_only_on_change() {
        let mut fb = FrameBuffer::with_tile_px(960, 576, 16);
        let len = fb.rgb.len();
        fb.resize(960, 576, 16);
        assert_eq!(fb.rgb.len(), len);
        fb.resize(960, 576, 32);
        assert_eq!(fb.rgb.len(), len);
        assert_eq!(fb.tile_px, 32);
        assert_eq!(fb.half_extents(), (15, 9));
        fb.resize(960, 576, 8);
        assert_eq!(fb.tile_px, MIN_TILE_PX, "cannot shrink below 16px");
        fb.resize(100, 80, 32);
        assert_eq!((fb.width, fb.height), (100, 80));
        assert_eq!(fb.rgb.len(), 100 * 80 * 3);
    }

    #[test]
    fn draw_drop_icon_renders_inside_cell_bounds() {
        let atlas = build_atlas_rgba();
        let mut fb = FrameBuffer::new(64, 32);
        let before = fb.rgb.clone();
        fb.draw_drop_icon_px(2, 1, core_world::BlockId::Stone.atlas_tile(true), &atlas, true, 16);
        assert_ne!(fb.rgb, before, "drop icon should paint pixels");
        // 图标外的像素应保持原样
        for y in 0..16usize {
            for x in 0..32usize {
                if !(32..48).contains(&x) || !(16..32).contains(&y) {
                    let o = (y * 64 + x) * 3;
                    assert_eq!(&fb.rgb[o..o + 3], &before[o..o + 3]);
                }
            }
        }
        // 越界坐标不应 panic
        fb.draw_drop_icon_px(-1, 99, 999, &atlas, false, 16);
        // 缩放 32px 时也应正常绘制且不越界
        let mut big = FrameBuffer::new(960, 576);
        big.resize(960, 576, 32);
        big.draw_drop_icon_px(2, 1, core_world::BlockId::Stone.atlas_tile(true), &atlas, true, 32);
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

    /// 与第 5 步（D6）同源的剖开块外缘渐暗像素期望值。
    fn expected_cutout_px(
        atlas: &[u8],
        tile: u16,
        dx: usize,
        dy: usize,
        tile_px: u32,
        left_open: bool,
        right_open: bool,
        top_open: bool,
        bottom_open: bool,
    ) -> [u8; 3] {
        let fade_px = cutout_fade_px(tile_px);
        let t = tile_px as usize;
        let mut fade = 0.0f32;
        if left_open { fade = fade.max(1.0 - dx as f32 / fade_px); }
        if right_open { fade = fade.max(1.0 - (t - 1 - dx) as f32 / fade_px); }
        if top_open { fade = fade.max(1.0 - dy as f32 / fade_px); }
        if bottom_open { fade = fade.max(1.0 - (t - 1 - dy) as f32 / fade_px); }
        fade = fade.clamp(0.0, 1.0);
        let base = atlas_px(atlas, tile, dx * TILE_PX as usize / t, dy * TILE_PX as usize / t);
        [
            (base[0] as f32 * fade).round() as u8,
            (base[1] as f32 * fade).round() as u8,
            (base[2] as f32 * fade).round() as u8,
        ]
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
    fn fog_curve_default_is_linear_and_all_curves_have_exact_endpoints() {
        assert_eq!(FOG_D_MAX, 24.0);
        assert_eq!(FOG_SIGMA_MAX, 2.5);
        assert_eq!(FOG_NEAR, [170.0, 170.0, 170.0]);
        assert_eq!(FOG_FAR, [245.0, 245.0, 245.0]);
        assert_eq!(FogParams::default().curve, FogCurve::Linear);
        assert_eq!(fog_alpha(0), 0.0);
        assert!((fog_alpha(1) - 1.0 / 24.0).abs() < 1e-6);
        assert!((fog_alpha(12) - 0.5).abs() < 1e-6);
        assert_eq!(fog_alpha(24), 1.0);
        assert_eq!(fog_alpha(100), 1.0);
        assert_eq!(fog_sigma(0), 0.0);
        assert!((fog_sigma(24) - FOG_SIGMA_MAX).abs() < 1e-6);
        let mut prev = 0.0;
        for d in 1..=24 {
            let a = fog_alpha(d);
            assert!(a > prev);
            prev = a;
        }
        // 线性 / 对数 / 二次三条曲线的端点与严格单调性
        for curve in [FogCurve::Linear, FogCurve::Log, FogCurve::Quad] {
            assert_eq!(fog_alpha_curve(curve, -1.0, 24.0), 0.0);
            assert_eq!(fog_alpha_curve(curve, 0.0, 24.0), 0.0);
            assert_eq!(fog_alpha_curve(curve, 24.0, 24.0), 1.0);
            assert_eq!(fog_alpha_curve(curve, 100.0, 24.0), 1.0);
            let mut prev = 0.0;
            for i in 1..=100 {
                let a = fog_alpha_curve(curve, i as f32 * 24.0 / 100.0, 24.0);
                assert!(a > prev, "{curve:?} must be strictly increasing");
                assert!((0.0..=1.0).contains(&a));
                prev = a;
            }
        }
        // 中点形状区分：线性 0.5、对数 > 0.5（与 game::settings::FogCurve::Log 同式）、二次 0.25
        assert!((fog_alpha_curve(FogCurve::Linear, 12.0, 24.0) - 0.5).abs() < 1e-6);
        assert!((fog_alpha_curve(FogCurve::Log, 12.0, 24.0) - 13.0_f32.ln() / 25.0_f32.ln()).abs() < 1e-5);
        assert!(fog_alpha_curve(FogCurve::Log, 12.0, 24.0) > 0.5);
        assert!((fog_alpha_curve(FogCurve::Quad, 12.0, 24.0) - 0.25).abs() < 1e-6);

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
    fn draw_horizontal_starts_at_head_layer_with_fog_and_cutout() {
        use core_slice::{Facing, SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        for x in -6..=6 {
            for z in -6..=6 {
                world.set_block(x, 3, z, BlockId::Stone);
            }
        }
        // 远处高柱：顶部树叶在 y=21（玩家头顶层之上，不显示）；y=11 正好在平面层。
        for y in 4..=20 {
            world.set_block(3, y, 0, BlockId::Wood);
        }
        world.set_block(3, 21, 0, BlockId::Leaves);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 10, 0]); // y_plane = 11
        let mut fb = FrameBuffer::new(256, 192); // half_w=8, half_h=6 @ 16px
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        // 柱格 (3,0) -> 屏幕 (11,6)，depth=0 剖开：内部纯黑，四边外缘材质色渐暗至黑
        assert_eq!(cam.plane_to_screen_cell(3, 0, 8, 6), [11, 6]);
        let wood_tile = BlockId::Wood.atlas_tile(true);
        assert_eq!(fb_px(&fb, 11 * 16 + 8, 6 * 16 + 8), [0, 0, 0], "cutout interior is black");
        assert_eq!(
            fb_px(&fb, 11 * 16, 6 * 16 + 8),
            expected_cutout_px(&atlas, wood_tile, 0, 8, 16, true, true, true, true),
            "left exposed edge retains atlas color"
        );
        assert_eq!(
            fb_px(&fb, 11 * 16 + 8, 6 * 16),
            expected_cutout_px(&atlas, wood_tile, 8, 0, 16, true, true, true, true),
            "top exposed edge retains atlas color"
        );
        assert_eq!(fb_px(&fb, 11 * 16 + 6, 6 * 16 + 6), [0, 0, 0], "no bright line inward");
        assert_ne!(
            fb_px(&fb, 11 * 16 + 8, 6 * 16 + 8),
            atlas_px(&atlas, BlockId::Leaves.atlas_tile(true), 8, 8),
            "leaves above head layer must be invisible"
        );
        // 地面格 (-4,0) -> 屏幕 (4,6)，命中 y=3，depth=8：向浅灰白雾化
        let gcell = cam.plane_to_screen_cell(-4, 0, 8, 6);
        assert_eq!(gcell, [4, 6]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        assert_near(
            fb_px(&fb, gcell[0] as usize * 16 + 8, gcell[1] as usize * 16 + 8),
            fogged_pixel(stone, 8, &FogParams::default(), true),
            3,
            "fogged ground at depth 8",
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
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        // 墙内部格 (0,6,0) -> 屏幕 (8,8)：四邻都是剖开块，整格全黑
        assert_eq!(cam.plane_to_screen_cell(0, -6, 8, 6), [8, 8]);
        assert_eq!(fb_px(&fb, 8 * 16 + 8, 8 * 16 + 8), [0, 0, 0], "interior cutout is black");
        // 右边缘格 (3,6,0) -> 屏幕 (11,8)：右侧邻接非剖开列 → 右边外缘保留材质色并渐暗
        assert_eq!(cam.plane_to_screen_cell(3, -6, 8, 6), [11, 8]);
        assert_eq!(fb_px(&fb, 11 * 16 + 8, 8 * 16 + 8), [0, 0, 0]);
        assert_eq!(
            fb_px(&fb, 11 * 16 + 15, 8 * 16 + 8),
            expected_cutout_px(&atlas, BlockId::Plank.atlas_tile(false), 15, 8, 16, false, true, true, true),
            "right exposed edge retains atlas color"
        );
        // 近墙之外 (x=5, y=6)：射线向 -Z 命中 z=-3 石墙，depth=3 → 雾化
        let [u, v] = cam.world_to_plane(5, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(cell, [13, 8]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8),
            fogged_pixel(stone, 3, &FogParams::default(), false),
            3,
            "fogged stone at depth 3",
        );
        // 完全没有命中的列 (x=7, y=6)：保持黑色
        let [u, v] = cam.world_to_plane(7, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8), [0, 0, 0]);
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
        // 水平：玩家无论头顶层是否命中，碰撞体都是亮黄实心 0.6×0.6 格
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]); // y_plane=7
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None);
        let c = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&fb, c[0] as usize * 16 + 8, c[1] as usize * 16 + 8), [255, 220, 80]);
        // 玩家在地面之下（y=1，y_plane=2，地面 y=3 在头顶层之上）仍画黄色实心，无橙色描边
        cam.player = [0, 1, 0];
        cam.sync_to_player();
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 1.0, 0.5]), None);
        assert_eq!(fb_px(&fb, c[0] as usize * 16 + 8, c[1] as usize * 16 + 8), [255, 220, 80]);
        // 0.6 格宽：中心 ±4.8px → 格内 x=3..12 为碰撞体，x=2 在外侧，不应是黄色
        assert_ne!(fb_px(&fb, c[0] as usize * 16 + 2, c[1] as usize * 16 + 8), [255, 220, 80]);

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
        // 物理碰撞体 [py, py + H - eps] = [6.0, 7.45]；相机中心 v=-(py+2)=-8，
        // 故脚底屏幕 y=(-6+8+6)*16=128，上界 y=(-7.45+8+6)*16=104.8 → iy0=round=105（半开区间），
        // 碰撞体画 y=105..127；y=104 是上边界外第一行（旧偏高实现会画 y=88..127）。
        for y in 105..128 {
            assert_eq!(fb_px(&fb, 8 * 16 + 8, y), [255, 220, 80], "vertical player body y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * 16 + 8, 95), [255, 220, 80], "top edge aligned to H-eps, not H");
        assert_ne!(fb_px(&fb, 8 * 16 + 8, 129), [255, 220, 80], "bottom edge aligned to foot");
        // 竖矩形宽度 0.6 格（格内 x=3..12）：x=8*16+2 在碰撞体外
        assert_ne!(fb_px(&fb, 8 * 16 + 2, 116), [255, 220, 80]);
    }

    #[test]
    fn draw_outline_hatched_paints_45_degree_lines_only_when_requested() {
        let red = HATCH_COLOR;
        let mut plain = FrameBuffer::new(64, 32);
        plain.draw_outline(2, 1, red);
        let mut hatched = FrameBuffer::new(64, 32);
        hatched.draw_outline_hatched(2, 1, red, true);
        let spacing = hatch_spacing(16);
        let width = hatch_width(16);
        let mut hatch_px = 0;
        for dy in 1..15 {
            for dx in 1..15 {
                let p = fb_px(&hatched, 32 + dx, 16 + dy);
                let q = fb_px(&plain, 32 + dx, 16 + dy);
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
        assert_eq!(fb_px(&hatched, 32, 16), red, "border top-left");
        assert_eq!(fb_px(&hatched, 47, 31), red, "border bottom-right");
    }

    #[test]
    fn draw_marker_outside_viewport_does_not_panic() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::VoxelWorld;
        let atlas = build_atlas_rgba();
        let world = VoxelWorld::new();
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let cam = SliceCamera::new(mode, [0, 6, 0]);
            let mut fb = FrameBuffer::new(256, 192);
            // 基准：不画标记
            fb.draw_slice(&world, &cam, 8, 6, &atlas);
            let baseline = fb.rgb.clone();
            // 缩放后可见半径小于相机中心半径：标记格为负屏幕坐标 → 跳过
            fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((16, 100, 100)));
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
                    Some((16, 8, 6)),
                );
                assert_eq!(fb.rgb, baseline, "{mode:?} marker {marker:?}");
            }
            // 大缩放档（32px）下在视口内的标记正常绘制
            let mut big = FrameBuffer::with_tile_px(512, 384, 32);
            big.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), Some((32, 8, 6)));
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
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let mut fb = FrameBuffer::new(256, 192);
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
            fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8),
            expected_water,
            4,
            "d=0 transparent water blends over fogged terrain behind, not black"
        );
        let water_base = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        // 水材质左缘 0.65 叠加后方雾化石头；倒角受光系数上限 BEVEL_CORNER_HIGHLIGHT，
        // 不得超过「水原色按 0.65 叠加 + 倒角上限」的剖开块亮边阈值。
        let water_edge = fb_px(&fb, cell[0] as usize * 16, cell[1] as usize * 16 + 8);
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
        // 相邻实心剖开块朝水的一侧是暴露边：外缘保留材质色并渐暗，不提亮。
        let [pu, pv] = cam.world_to_plane(-1, 6, 0).unwrap();
        let pcell = cam.plane_to_screen_cell(pu, pv, 8, 6);
        let plank_edge = expected_cutout_px(
            &atlas, BlockId::Plank.atlas_tile(false), 15, 8, 16, false, true, true, true,
        );
        assert_eq!(
            fb_px(&fb, pcell[0] as usize * 16 + 15, pcell[1] as usize * 16 + 8),
            plank_edge,
            "solid cutout neighbor edge facing water fades from atlas color"
        );
    }

    #[test]
    fn transparent_blocks_at_depth_are_fogged_and_blurred() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 平面层 z=0 全空；z=-3 是一大片水（d=3，透明命中，须参与雾化/模糊）。
        for x in -6..=6 {
            for y in 2..=10 {
                world.set_block(x, y, -3, BlockId::Water);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [0, 6, 0]);
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(FogParams {
            sigma_max: 0.0,
            ..FogParams::default()
        }));
        let [u, v] = cam.world_to_plane(0, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let water = atlas_px(&atlas, BlockId::Water.atlas_tile(false), 8, 8);
        let expected = fogged_pixel(water, 3, &FogParams::default(), false);
        assert_near(
            fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8),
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
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params));
        let [u, v] = cam.world_to_plane(0, 6, -6).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8),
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
        for tile_px in [16u32, 32, 48] {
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
        // 同一块石头的两个纵深：d=1 (y=4) 与 d=3 (y=2)，仅雾化强度不同，统一 0.55 压暗。
        for x in -8..=8 {
            for z in -8..=8 {
                world.set_block(x, 2, z, BlockId::Stone);
            }
        }
        for x in -8..=8 {
            for z in 3..=8 {
                world.set_block(x, 4, z, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 4, 0]); // y_plane=5
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice_with_fog(&world, &cam, 8, 6, &atlas, None, None, Some(params));
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let want_d1 = fogged_pixel(base, 1, &FogParams::default(), true);
        let want_d3 = fogged_pixel(base, 3, &FogParams::default(), true);
        let [s1x, s1y] = cam.plane_to_screen_cell(0, 4, 8, 6);
        let [s3x, s3y] = cam.plane_to_screen_cell(0, 2, 8, 6);
        assert_near(fb_px(&fb, s1x as usize * 16 + 8, s1y as usize * 16 + 8), want_d1, 3, "d=1 off-plane shade 0.55");
        assert_near(fb_px(&fb, s3x as usize * 16 + 8, s3y as usize * 16 + 8), want_d3, 3, "d=3 off-plane shade 0.55");
        // 无等高线：d=1 格下边缘来自相邻 d=3 格雾化模糊（而非 CONTOUR_COLOR 亮线）
        let edge = fb_px(&fb, s1x as usize * 16 + 8, s1y as usize * 16 + 15);
        assert!(edge[0] < 150, "no light-grey contour line at depth boundary, got {edge:?}");
        assert!(edge[0] <= want_d1[0] + 3, "no bright contour at depth boundary, got {edge:?}");
        // 0.55 的压暗不应被 0.82^i 阶梯叠乘
        assert_eq!(OFF_PLANE_SHADE, 0.55);
        assert!(want_d1[0] <= (base[0] as f32 * OFF_PLANE_SHADE).round() as u8 + 12);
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
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]); // y_plane=7, ground at d=4
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut bright = FrameBuffer::new(256, 192);
        let mut dark = FrameBuffer::new(256, 192);
        let light = WorldLight { day_night: day_night_factor(900.0), brightness: 0.5 };
        bright.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        dark.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), Some(light), None);
        let base = atlas_px(&atlas, BlockId::Stone.atlas_tile(true), 8, 8);
        let plain = fogged_pixel(base, 4, &FogParams::default(), true);
        let [gx, gy] = cam.plane_to_screen_cell(4, 4, 8, 6); // away from player marker
        assert_near(fb_px(&bright, gx as usize * 16 + 8, gy as usize * 16 + 8), plain, 3, "default light=1.0");
        let want = [
            (plain[0] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
            (plain[1] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
            (plain[2] as f32 * light.gain()).round().clamp(0.0, 255.0) as u8,
        ];
        assert_near(fb_px(&dark, gx as usize * 16 + 8, gy as usize * 16 + 8), want, 3, "terrain scaled by day_night*brightness");
        // 玩家标记与选中框不受影响
        let [mx, my] = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&dark, mx as usize * 16 + 8, my as usize * 16 + 8), [255, 220, 80]);
        dark.draw_outline_marked(mx, my, [90, 230, 120], false, true);
        assert_eq!(fb_px(&dark, mx as usize * 16, my as usize * 16), [90, 230, 120]);
    }

    #[test]
    fn cutout_fade_darkens_to_black_without_bright_edges() {
        use core_slice::{SliceCamera, SliceMode};
        use core_world::{BlockId, VoxelWorld};
        let atlas = build_atlas_rgba();
        let mut world = VoxelWorld::new();
        // 垂直平面层 z=0：x=0..=4 为实心石头；其余为空
        for x in 0..=4 {
            for y in 4..=9 {
                world.set_block(x, y, 0, BlockId::Stone);
            }
        }
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 6, 0]);
        let mut fb = FrameBuffer::new(256, 192);
        fb.draw_slice(&world, &cam, 8, 6, &atlas);
        let tile = BlockId::Stone.atlas_tile(false);
        // 内部格 x=2,y=6 四邻都是剖开块 → 全黑
        let [ix, iy] = cam.plane_to_screen_cell(2, -6, 8, 6);
        for dy in 0..16 {
            for dx in 0..16 {
                assert_eq!(fb_px(&fb, ix as usize * 16 + dx, iy as usize * 16 + dy), [0, 0, 0]);
            }
        }
        // 左边缘格 x=0 仅左暴露：沿 dx 递增逐像素渐暗，外缘不提亮
        let [lx, ly] = cam.plane_to_screen_cell(0, -6, 8, 6);
        let fade_px = cutout_fade_px(16);
        assert_eq!(fade_px, 4.0);
        for dx in 0..16 {
            let got = fb_px(&fb, lx as usize * 16 + dx, ly as usize * 16 + 8);
            let want = expected_cutout_px(&atlas, tile, dx, 8, 16, true, false, true, true);
            assert_near(got, want, 0, "cutout fade dx={dx}");
            if dx > 0 {
                let prev = fb_px(&fb, lx as usize * 16 + dx - 1, ly as usize * 16 + 8);
                assert!(got[0] <= prev[0] + 1, "fade must decrease inward at dx={dx}");
            }
        }
        assert_eq!(fb_px(&fb, lx as usize * 16 + 4, ly as usize * 16 + 8), [0, 0, 0]);
        // 外缘颜色绝不超过图集原色（无 CUTOUT_LINE_GAIN 提亮）
        let raw = atlas_px(&atlas, tile, 0, 8);
        assert_eq!(fb_px(&fb, lx as usize * 16, ly as usize * 16 + 8), raw);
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
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        let params = FogParams { sigma_max: 0.0, ..FogParams::default() };
        let mut cracks = HashMap::new();
        cracks.insert([3, 3, 3], 0.9f32);
        cracks.insert([0, 3, 0], 0.9f32); // 与玩家重叠：裂纹不得覆盖玩家标记
        let mut plain = FrameBuffer::new(256, 192);
        let mut cracked = FrameBuffer::new(256, 192);
        plain.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, None);
        cracked.draw_slice_with_visual(&world, &cam, 8, 6, &atlas, Some([0.5, 6.0, 0.5]), None, Some(params), None, Some(&cracks));
        let [cx, cy] = cam.plane_to_screen_cell(3, 3, 8, 6);
        let mut darkened = 0;
        for dy in 0..16 {
            for dx in 0..16 {
                let a = fb_px(&plain, cx as usize * 16 + dx, cy as usize * 16 + dy);
                let b = fb_px(&cracked, cx as usize * 16 + dx, cy as usize * 16 + dy);
                assert!(b.iter().zip(a).all(|(x, y)| *x <= y), "cracks only darken");
                if b != a { darkened += 1; }
            }
        }
        assert!(darkened > 50, "crack texture must be visible, got {darkened} px");
        // 未破坏的屏幕格保持原样
        let [ox, oy] = cam.plane_to_screen_cell(-3, 3, 8, 6);
        assert_eq!(fb_px(&plain, ox as usize * 16 + 8, oy as usize * 16 + 8), fb_px(&cracked, ox as usize * 16 + 8, oy as usize * 16 + 8));
        // 玩家标记与选中框在裂纹之上
        let [px, py] = cam.plane_to_screen_cell(0, 0, 8, 6);
        assert_eq!(fb_px(&cracked, px as usize * 16 + 8, py as usize * 16 + 8), [255, 220, 80]);
        cracked.draw_outline_marked(px, py, [90, 230, 120], false, true);
        assert_eq!(fb_px(&cracked, px as usize * 16, py as usize * 16), [90, 230, 120]);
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
        let mut fb = FrameBuffer::new(256, 192);
        let py = 6.0f32;
        fb.draw_slice_with_marker(&world, &cam, 8, 6, &atlas, Some([0.5, py, 0.5]), None);
        // 中心格 sy=6 对应平面 v=-6，故脚底 v=-py=-6 → 格 6 上边界 y=96；
        // 物理上界 v=-(py+H-eps)=-7.45 → 屏幕 y=96 - (1.7-0.25)*16 = 72.8 → 73。
        let foot_y = ((-py - cam.center[1] as f32 + 6.0) * 16.0).round() as usize;
        let head_y = ((-(py + PLAYER_HEIGHT - PLAYER_HEIGHT_EPS) - cam.center[1] as f32 + 6.0) * 16.0).round() as usize;
        assert_eq!(foot_y, 6 * 16);
        assert_eq!(head_y, 73);
        for y in head_y..foot_y {
            assert_eq!(fb_px(&fb, 8 * 16 + 8, y), [255, 220, 80], "y={y}");
        }
        assert_ne!(fb_px(&fb, 8 * 16 + 8, foot_y), [255, 220, 80], "no pixel below foot");
        assert_ne!(fb_px(&fb, 8 * 16 + 8, head_y - 1), [255, 220, 80], "no extra height above H-eps");
        // 水平偏移正确：列中心 (cx+0.5) 对齐屏幕格中心（宽 0.6 格）
        assert_eq!(fb_px(&fb, 8 * 16 + 8, 84), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * 16 + 2, 84), [255, 220, 80]);
        assert_ne!(fb_px(&fb, 8 * 16 + 13, 84), [255, 220, 80]);
    }

    #[test]
    fn draw_outline_marked_paints_multiple_plus_signs() {
        let green = [90, 230, 120];
        let red = HATCH_COLOR;
        let mut plain = FrameBuffer::new(64, 32);
        let mut plus = FrameBuffer::new(64, 32);
        let mut both = FrameBuffer::new(64, 32);
        plain.draw_outline_hatched(2, 1, green, false);
        plus.draw_outline_marked(2, 1, green, false, true);
        both.draw_outline_marked(2, 1, red, true, true);
        let step = plus_mark_spacing(16);
        assert_eq!(step, 4);
        let mut plus_px = 0;
        for dy in 1..15 {
            for dx in 1..15 {
                let p = fb_px(&plus, 32 + dx, 16 + dy);
                let q = fb_px(&plain, 32 + dx, 16 + dy);
                if p == green {
                    assert_eq!(q, [0, 0, 0], "plus-only outline has no hatch at ({dx},{dy})");
                    plus_px += 1;
                }
                // plus 与 hatched 叠加：所有 plus 像素也应出现在 both 中
                if p == green {
                    assert_eq!(fb_px(&both, 32 + dx, 16 + dy), red, "plus survives hatched overlay");
                }
            }
        }
        assert!(plus_px >= 12, "multiple plus signs must be drawn, got {plus_px} px");
        // 边框不变
        assert_eq!(fb_px(&plus, 32, 16), green);
        assert_eq!(fb_px(&plus, 47, 31), green);
    }
}
