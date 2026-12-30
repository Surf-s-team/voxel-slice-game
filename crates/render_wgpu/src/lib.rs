//! 单 atlas + 单次 instanced draw call 的 2D 投影渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。
//! CPU 侧 `FrameBuffer` 与 GPU 管线共用同一套 atlas 与 `core_slice::SliceCamera::sample`
//! 投影规则：投影平面以玩家为起点——水平 = 从玩家头部层向下（−Y）到 y=0 的第一命中；
//! 垂直 = 从玩家深度层向世界内部的第一命中（详见 `core_slice` 模块文档）。
//!
//! `FrameBuffer` 的绘制流程（第四轮「以玩家平面为起点的投影、雾化与剖开面」）：
//! 1. 平面层上的命中块（depth == 0）被剖开：内部纯黑，稍后只画朝向非剖开邻居的暴露边线；
//! 2. 平面层之后的命中块（depth > 0）按纵深 d 做对数雾化（颜色向浅灰白淡出）；
//! 3. 只对雾化地形做高斯模糊（σ 随 d 增大，可分离两遍），剖开格、玩家标记、选中框、背包不参与；
//! 4. 玩家碰撞体恒为亮黄色实心投影；选中框/斜线填充由 `draw_outline_hatched` 叠加。

use bytemuck::{Pod, Zeroable};

pub const TILE_PX: u32 = 16;
/// 运行时缩放的每格像素范围与默认档（8..=48，步长 4；16 为默认 1.0x）。
pub const MIN_TILE_PX: u32 = 8;
pub const MAX_TILE_PX: u32 = 48;
pub const TILE_PX_STEP: u32 = 4;
pub const DEFAULT_TILE_PX: u32 = 16;
pub const ATLAS_COLS: u32 = 8;
pub const ATLAS_ROWS: u32 = 8;
pub const ATLAS_SIZE: u32 = TILE_PX * ATLAS_COLS; // 128x64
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
/// 对数雾曲线的最大纵深：d ≥ FOG_D_MAX 时 α = 1。
pub const FOG_D_MAX: f32 = 24.0;
/// 高斯模糊的最大标准差（像素，默认 16px 档位下）；σ(d) = FOG_SIGMA_MAX * α(d)。
pub const FOG_SIGMA_MAX: f32 = 2.5;
/// 剖开面线框的提亮倍数（tile 平均色 × 该值，clamp 到 255）。
pub const CUTOUT_LINE_GAIN: f32 = 1.45;
/// 不可操作斜线的颜色（与红框同色）。
pub const HATCH_COLOR: [u8; 3] = [240, 70, 70];

/// 纵深 d 的对数雾化系数：α(d) = ln(1+d)/ln(1+D_MAX)，d ≥ D_MAX 取 1，d ≤ 0 取 0。
#[inline]
pub fn fog_alpha(depth: i32) -> f32 {
    if depth <= 0 {
        return 0.0;
    }
    let d = (depth as f32).min(FOG_D_MAX);
    (1.0 + d).ln() / (1.0 + FOG_D_MAX).ln()
}

/// 纵深 d 对应的高斯标准差（像素）：σ(d) = FOG_SIGMA_MAX * α(d)。d = 0 时为 0（不模糊）。
#[inline]
pub fn fog_sigma(depth: i32) -> f32 {
    FOG_SIGMA_MAX * fog_alpha(depth)
}

/// 剖开面线框宽度（像素）：max(1, tile_px / 8)，随缩放加粗。
#[inline]
pub fn cutout_line_width(tile_px: u32) -> usize {
    ((tile_px / 8) as usize).max(1)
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

/// 生成 128x64 RGBA 像素图集：16 顶面 + 16 侧面（星露谷风格低饱和手绘感）。
/// 每格 16x16，程序化生成，不依赖外部图片资源。
pub fn build_atlas_rgba() -> Vec<u8> {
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
    /// 方便无头验收与调试。
    /// `zoom` 传 Some((tile_px, half_w, half_h)) 时按运行时缩放绘制；None 保持旧 16px 行为。
    /// `half_w/half_h` 为相机中心格半径（与 `camera.screen_cell_to_plane` 一致），
    /// `zoom.1/zoom.2` 为当前视口与缩放对应的可见格半径。
    ///
    /// 绘制流程（第四轮「以玩家平面为起点的投影、雾化与剖开面」）：
    /// 1. 每格取 `camera.sample` 的命中块。`depth == 0` 的平面层命中块被剖开：
    ///    内部纯黑，随后只画它真正邻接空气（平面内四邻居不是剖开块）的暴露边线（方块本色提亮，
    ///    线宽 `cutout_line_width(tile_px)` 随缩放加粗）；`depth > 0` 的命中块按纵深做对数雾化
    ///    （颜色向浅灰白淡出），并只对这些像素做可分离高斯模糊（σ 随 d 增大）。
    /// 2. 玩家碰撞体与物理同源（足底所在列、高 1.7 格、宽 0.6 格），恒为亮黄色实心正交投影：
    ///    水平 0.6×0.6 格小方块、垂直 0.6×1.7 格竖矩形；不再画遮挡态。
    /// 3. 选中框/斜线填充/掉落物/背包由调用方在其后叠加，不参与模糊。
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
        let (tile_px, view_half_w, view_half_h) = zoom.unwrap_or((TILE_PX, half_w, half_h));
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

        // 第 1 步：逐屏幕格采样，收集命中块（图集 tile、纵深 d、是否平面层剖开块）。
        // 像素画布只覆盖可见格区域；视口比 tile 网格大/小的边距像素保持 clear 的黑色。
        let cw = cols * tile;
        let ch = rows * tile;
        let mut layer_tile: Vec<u16> = vec![0; cols * rows];
        let mut layer_depth: Vec<i32> = vec![-1; cols * rows]; // -1 = 该列无命中
        let mut hits: Vec<Option<core_slice::Sample>> = Vec::with_capacity(cols * rows);
        for sy in 0..rows {
            for sx in 0..cols {
                let [u, v] = camera.screen_cell_to_plane(sx as i32, sy as i32, half_w, half_h);
                let s = camera.sample(world, u, v);
                let idx = sy * cols + sx;
                if let Some(s) = s {
                    layer_tile[idx] = s.tile;
                    layer_depth[idx] = s.depth;
                }
                hits.push(s);
            }
        }

        // 第 2 步：按纵深做对数雾化。平面层（d=0）命中块被剖开：内部纯黑。
        // 雾化后的颜色先写入 `fogged`（只含 d>0 的像素；其余保持 0）。
        let mut fogged: Vec<f32> = vec![0.0; cw * ch * 3];
        let mut blurred_mask: Vec<bool> = vec![false; cols * rows];
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                let Some(s) = hits[idx] else { continue };
                if s.depth <= 0 {
                    continue; // 平面层：剖开，内部纯黑
                }
                blurred_mask[idx] = true;
                let alpha = fog_alpha(s.depth);
                let t = s.tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
                let px = (t % ATLAS_COLS) as usize * TILE_PX as usize;
                let py = (t / ATLAS_COLS) as usize * TILE_PX as usize;
                for dy in 0..tile {
                    for dx in 0..tile {
                        let ai = (py + dy * TILE_PX as usize / tile) * stride
                            + (px + dx * TILE_PX as usize / tile) * 4;
                        let ox = sx * tile + dx;
                        let oy = sy * tile + dy;
                        let o = (oy * cw + ox) * 3;
                        for c in 0..3 {
                            let base = atlas[ai + c] as f32;
                            let fog_c = FOG_NEAR[c] + (FOG_FAR[c] - FOG_NEAR[c]) * alpha;
                            fogged[o + c] = base + (fog_c - base) * alpha;
                        }
                    }
                }
            }
        }

        // 第 3 步：只对雾化地形做高斯模糊。σ 随该格纵深 d 增大（按像素权重），
        // 可分离两遍：先水平、后垂直。邻域采样源是第 2 步的 `fogged`（剖开格/无命中格为黑 0）。
        // 只处理存在 d>0 命中的屏幕格；剖开格（d=0）与玩家/选中框不参与。
        let sigma_max = FOG_SIGMA_MAX * ((tile as f32) / (TILE_PX as f32)); // 随缩放加粗 σ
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
                    let alpha = fog_alpha(s.depth);
                    let sigma = (sigma_max * alpha).max(0.0);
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
                    let alpha = fog_alpha(s.depth);
                    let sigma = (sigma_max * alpha).max(0.0);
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

        // 第 4 步：把雾化+模糊后的地形写入 RGB 缓冲（只写有 d>0 命中的屏幕格；剖开格与无命中格保持黑色）。
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                if !blurred_mask[idx] {
                    continue;
                }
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
                        self.rgb[d] = fogged[o].round().clamp(0.0, 255.0) as u8;
                        self.rgb[d + 1] = fogged[o + 1].round().clamp(0.0, 255.0) as u8;
                        self.rgb[d + 2] = fogged[o + 2].round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }

        // 第 5 步：平面层（d=0）剖开块的暴露面线框。
        // 内部已经是黑色（clear/未写）。某边暴露 = 平面内该方向邻居不是剖开块
        // （空气/水/梯子/树苗/越界，或该列无命中）。线色 = 该方块图集 tile 平均色 × 1.45。
        let line_w = cutout_line_width(tile_px);
        let is_cutout = |u: i32, v: i32| -> bool {
            let [mu, mv] = camera.screen_cell_to_plane(u, v, half_w, half_h);
            // 屏幕格 (u,v) 处的采样是否为 depth==0 的平面层剖开块。
            matches!(camera.sample(world, mu, mv), Some(s) if s.depth == 0)
        };
        for sy in 0..rows {
            for sx in 0..cols {
                let idx = sy * cols + sx;
                if layer_depth[idx] != 0 {
                    continue;
                }
                let tile_id = layer_tile[idx] as u32 % (ATLAS_COLS * ATLAS_ROWS);
                let px = (tile_id % ATLAS_COLS) as usize * TILE_PX as usize;
                let py = (tile_id / ATLAS_COLS) as usize * TILE_PX as usize;
                let mut sum = [0u32; 3];
                for ty in 0..TILE_PX as usize {
                    for tx in 0..TILE_PX as usize {
                        let ai = ((py + ty) * stride) + (px + tx) * 4;
                        for c in 0..3 {
                            sum[c] += atlas[ai + c] as u32;
                        }
                    }
                }
                let n = (TILE_PX * TILE_PX) as f32;
                let line_color: [u8; 3] = [
                    ((sum[0] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
                    ((sum[1] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
                    ((sum[2] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
                ];
                let left_open = !is_cutout(sx as i32 - 1, sy as i32);
                let right_open = !is_cutout(sx as i32 + 1, sy as i32);
                let top_open = !is_cutout(sx as i32, sy as i32 - 1);
                let bottom_open = !is_cutout(sx as i32, sy as i32 + 1);
                let x0 = sx * tile;
                let y0 = sy * tile;
                let put = |fb: &mut FrameBuffer, x: usize, y: usize| {
                    if x < w && y < h {
                        let o = (y * w + x) * 3;
                        fb.rgb[o..o + 3].copy_from_slice(&line_color);
                    }
                };
                if left_open {
                    for k in 0..line_w {
                        for yy in 0..tile {
                            put(self, x0 + k, y0 + yy);
                        }
                    }
                }
                if right_open {
                    for k in 0..line_w {
                        for yy in 0..tile {
                            put(self, x0 + tile - 1 - k, y0 + yy);
                        }
                    }
                }
                if top_open {
                    for k in 0..line_w {
                        for xx in 0..tile {
                            put(self, x0 + xx, y0 + k);
                        }
                    }
                }
                if bottom_open {
                    for k in 0..line_w {
                        for xx in 0..tile {
                            put(self, x0 + xx, y0 + tile - 1 - k);
                        }
                    }
                }
            }
        }

        // 第 6 步：玩家碰撞体积。与 game::Game 的占格碰撞同源——占足底所在列 (floor(px), floor(pz))，
        // 高度 [py, py + PLAYER_HEIGHT]。绘制的是该碰撞体的正交投影：
        // * 水平俯视：该列中心、边长 PLAYER_WIDTH=0.6 的方块（0.6×0.6 格）；
        // * 垂直侧视：宽 0.6 格、高 1.7 格的竖矩形（脚底到头顶）。
        // 玩家永远在最前层：恒为亮黄色实心，不再画遮挡态（橙色描边已移除）。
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
                        core_slice::Facing::South | core_slice::Facing::North => cx as f32 + 0.5,
                        core_slice::Facing::East | core_slice::Facing::West => cz as f32 + 0.5,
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

    /// 在屏幕格 (sx,sy) 画一圈高亮边框，用于鼠标拾取反馈。
    pub fn draw_outline(&mut self, sx: i32, sy: i32, color: [u8; 3]) {
        self.draw_outline_hatched(sx, sy, color, false);
    }

    /// 在屏幕格 (sx,sy) 画选中框；`hatched = true` 时边框内叠加 45° 斜线填充，
    /// 表示不可操作（超距 / 被实体方块阻挡 / 无投影命中）。斜线与红框同色，不参与地形模糊。
    pub fn draw_outline_hatched(&mut self, sx: i32, sy: i32, color: [u8; 3], hatched: bool) {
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
    fn zoom_clamp_and_step_bounds() {
        assert_eq!(clamp_tile_px(0), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(10), MIN_TILE_PX);
        assert_eq!(clamp_tile_px(DEFAULT_TILE_PX), DEFAULT_TILE_PX);
        assert_eq!(clamp_tile_px(999), MAX_TILE_PX);
        assert_eq!(zoom_factor(DEFAULT_TILE_PX), 1.0);
        assert_eq!(zoom_factor(MAX_TILE_PX), 3.0);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, 1), 20);
        assert_eq!(zoom_step(DEFAULT_TILE_PX, -1), 12);
        assert_eq!(zoom_step(MIN_TILE_PX, -100), MIN_TILE_PX);
        assert_eq!(zoom_step(MAX_TILE_PX, 100), MAX_TILE_PX);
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
        assert_eq!(viewport_half_extents(960, 576, 8), (60, 36));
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

    /// 与 `FrameBuffer::draw_slice_with_marker` 第 5 步同源的剖开面线色。
    fn expected_line_color(atlas: &[u8], tile: u16) -> [u8; 3] {
        let t = tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
        let px = (t % ATLAS_COLS) as usize * TILE_PX as usize;
        let py = (t / ATLAS_COLS) as usize * TILE_PX as usize;
        let stride = (ATLAS_SIZE * 4) as usize;
        let mut sum = [0u32; 3];
        for ty in 0..TILE_PX as usize {
            for tx in 0..TILE_PX as usize {
                let ai = (py + ty) * stride + (px + tx) * 4;
                for c in 0..3 {
                    sum[c] += atlas[ai + c] as u32;
                }
            }
        }
        let n = (TILE_PX * TILE_PX) as f32;
        [
            ((sum[0] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
            ((sum[1] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
            ((sum[2] as f32 / n) * CUTOUT_LINE_GAIN).round().clamp(0.0, 255.0) as u8,
        ]
    }

    /// 与第 2 步同源的雾化像素（不含高斯模糊；测试取大片均匀区域中心，边界影响可忽略）。
    fn fogged_pixel(base: [u8; 3], depth: i32) -> [u8; 3] {
        let a = fog_alpha(depth);
        let fog_c = [
            FOG_NEAR[0] + (FOG_FAR[0] - FOG_NEAR[0]) * a,
            FOG_NEAR[1] + (FOG_FAR[1] - FOG_NEAR[1]) * a,
            FOG_NEAR[2] + (FOG_FAR[2] - FOG_NEAR[2]) * a,
        ];
        [
            (base[0] as f32 + (fog_c[0] - base[0] as f32) * a).round().clamp(0.0, 255.0) as u8,
            (base[1] as f32 + (fog_c[1] - base[1] as f32) * a).round().clamp(0.0, 255.0) as u8,
            (base[2] as f32 + (fog_c[2] - base[2] as f32) * a).round().clamp(0.0, 255.0) as u8,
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
    fn fog_curve_is_logarithmic_and_sigma_scales_with_depth() {
        assert_eq!(fog_alpha(0), 0.0);
        assert!((fog_alpha(1) - 2.0_f32.ln() / 25.0_f32.ln()).abs() < 1e-6);
        assert!((fog_alpha(12) - 13.0_f32.ln() / 25.0_f32.ln()).abs() < 1e-6);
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
        assert_eq!(cutout_line_width(16), 2);
        assert_eq!(cutout_line_width(32), 4);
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
        // 柱格 (3,0) -> 屏幕 (11,6)，depth=0 剖开：内部纯黑，四边暴露面提亮线框
        assert_eq!(cam.plane_to_screen_cell(3, 0, 8, 6), [11, 6]);
        let wood_line = expected_line_color(&atlas, BlockId::Wood.atlas_tile(true));
        assert_eq!(fb_px(&fb, 11 * 16 + 8, 6 * 16 + 8), [0, 0, 0], "cutout interior is black");
        assert_eq!(fb_px(&fb, 11 * 16, 6 * 16 + 8), wood_line, "left exposed edge");
        assert_eq!(fb_px(&fb, 11 * 16 + 8, 6 * 16), wood_line, "top exposed edge");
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
            fogged_pixel(stone, 8),
            3,
            "fogged ground at depth 8",
        );
        // 朝向不影响俯视画面（仅 cave_mode 提示）
        let before = fb.rgb.clone();
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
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
        // 右边缘格 (3,6,0) -> 屏幕 (11,8)：右侧邻接非剖开列 → 右边暴露、画提亮线
        assert_eq!(cam.plane_to_screen_cell(3, -6, 8, 6), [11, 8]);
        let plank_line = expected_line_color(&atlas, BlockId::Plank.atlas_tile(false));
        assert_eq!(fb_px(&fb, 11 * 16 + 8, 8 * 16 + 8), [0, 0, 0]);
        assert_eq!(fb_px(&fb, 11 * 16 + 15, 8 * 16 + 8), plank_line, "right exposed edge");
        // 近墙之外 (x=5, y=6)：射线向 -Z 命中 z=-3 石墙，depth=3 → 雾化
        let [u, v] = cam.world_to_plane(5, 6, -3).unwrap();
        let cell = cam.plane_to_screen_cell(u, v, 8, 6);
        assert_eq!(cell, [13, 8]);
        let stone = atlas_px(&atlas, BlockId::Stone.atlas_tile(false), 8, 8);
        assert_near(
            fb_px(&fb, cell[0] as usize * 16 + 8, cell[1] as usize * 16 + 8),
            fogged_pixel(stone, 3),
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
        assert_eq!(fb_px(&fb, 8 * 16 + 8, 8 * 16 - 20), [255, 220, 80]);
        assert_eq!(fb_px(&fb, 8 * 16 + 8, 8 * 16 - 8), [255, 220, 80], "player body extends up to head");
        // 竖矩形宽度 0.6 格（格内 x=3..12）：x=8*16+2 在碰撞体外
        assert_ne!(fb_px(&fb, 8 * 16 + 2, 8 * 16 - 20), [255, 220, 80]);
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
}
