//! 单 atlas + 单次 instanced draw call 的 2D 切片渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。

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

    /// 在切片之上叠加玩家标记，方便无头验收与调试。
    /// `zoom` 传 Some((tile_px, half_w, half_h)) 时按运行时缩放绘制；None 保持旧 16px 行为。
    /// `half_w/half_h` 为相机中心格半径（与 `camera.screen_cell_to_plane` 一致），
    /// `zoom.1/zoom.2` 为当前视口与缩放对应的可见格半径。
    pub fn draw_slice_with_marker(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
        marker: Option<[i32; 3]>,
        zoom: Option<(u32, i32, i32)>,
    ) {
        let (tile_px, view_half_w, view_half_h) = zoom.unwrap_or((TILE_PX, half_w, half_h));
        let tile_px = clamp_tile_px(tile_px);
        let stride = (ATLAS_SIZE * 4) as usize;
        for sy in 0..view_half_h * 2 {
            for sx in 0..view_half_w * 2 {
                let [u, v] = camera.screen_cell_to_plane(sx, sy, half_w, half_h);
                let Some(s) = camera.sample(world, u, v) else { continue };
                let tile = s.tile as u32 % (ATLAS_COLS * ATLAS_ROWS);
                let px = (tile % ATLAS_COLS) as usize * TILE_PX as usize;
                let py = (tile / ATLAS_COLS) as usize * TILE_PX as usize;
                let shade = if s.dim {
                    match s.depth {
                        0 => 0.72,
                        1 => 0.62,
                        _ => 0.52,
                    }
                } else {
                    1.0
                };
                for dy in 0..tile_px as usize {
                    let oy = sy as usize * tile_px as usize + dy;
                    if oy >= self.height as usize {
                        continue;
                    }
                    for dx in 0..tile_px as usize {
                        let ox = sx as usize * tile_px as usize + dx;
                        if ox >= self.width as usize {
                            continue;
                        }
                        let ai = (py + dy * TILE_PX as usize / tile_px as usize) * stride
                            + (px + dx * TILE_PX as usize / tile_px as usize) * 4;
                        let o = (oy * self.width as usize + ox) * 3;
                        self.rgb[o] = (atlas[ai] as f32 * shade) as u8;
                        self.rgb[o + 1] = (atlas[ai + 1] as f32 * shade) as u8;
                        self.rgb[o + 2] = (atlas[ai + 2] as f32 * shade) as u8;
                    }
                }
            }
        }
        // 玩家标记：水平俯视投影到玩家 (x,z) 屏幕格；垂面按切片层投影，
        // 不在当前切片层时用亮边提示玩家在剖面之外。
        if let Some(p) = marker {
            let plane = camera.world_to_plane(p[0], p[1], p[2]);
            let [mu, mv] = match plane {
                Some(uv) => uv,
                None => match camera.mode {
                    core_slice::SliceMode::Horizontal => [p[0], p[2]],
                    core_slice::SliceMode::Vertical => [p[0], -p[1]],
                },
            };
            let mx = mu - camera.center[0] + view_half_w;
            let my = mv - camera.center[1] + view_half_h;
            let on_slice = plane.is_some();
            let color = if on_slice { [255, 220, 80] } else { [255, 120, 60] };
            let x0 = mx as usize * tile_px as usize;
            let y0 = my as usize * tile_px as usize;
            let inset = (tile_px / 8).max(1) as usize;
            let edge_w = (tile_px / 4).max(1) as usize;
            for dy in inset..tile_px as usize - inset {
                for dx in inset..tile_px as usize - inset {
                    let oy = y0 + dy;
                    let ox = x0 + dx;
                    if oy >= self.height as usize || ox >= self.width as usize {
                        continue;
                    }
                    let edge = dy < inset + edge_w || dy >= tile_px as usize - inset - edge_w
                        || dx < inset + edge_w || dx >= tile_px as usize - inset - edge_w;
                    let o = (oy * self.width as usize + ox) * 3;
                    if on_slice || edge {
                        self.rgb[o..o + 3].copy_from_slice(&color);
                    } else {
                        for c in 0..3 {
                            self.rgb[o + c] = (self.rgb[o + c] as f32 * 1.35) as u8;
                        }
                    }
                }
            }
        }
    }

    /// 在屏幕格 (sx,sy) 画一圈高亮边框，用于鼠标拾取反馈。
    pub fn draw_outline(&mut self, sx: i32, sy: i32, color: [u8; 3]) {
        let tile_px = self.tile_px;
        let x0 = sx as usize * tile_px as usize;
        let y0 = sy as usize * tile_px as usize;
        for k in 0..tile_px as usize {
            for &(ox, oy) in &[(k, 0), (k, tile_px as usize - 1), (0, k), (tile_px as usize - 1, k)] {
                let (x, y) = (x0 + ox, y0 + oy);
                if x < self.width as usize && y < self.height as usize {
                    let o = (y * self.width as usize + x) * 3;
                    self.rgb[o..o + 3].copy_from_slice(&color);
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
}
