//! 单 atlas + 单次 instanced draw call 的 2D 切片渲染器（wgpu）。
//! 32 字节/实例；10 万可见格 ≈ 3.2MB 上传，SVG 风格像素贴图图集由 game 侧提供。

use bytemuck::{Pod, Zeroable};

pub const TILE_PX: u32 = 16;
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

/// CPU 侧 2D 切片帧缓冲：与 GPU 管线使用同一套 atlas 与投影规则。
/// 既可做窗口像素呈现，也可在接入 wgpu 前用于无头验收与调试导出。
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgb: vec![0; width as usize * height as usize * 3],
        }
    }

    pub fn clear(&mut self) {
        self.rgb.fill(0);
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
        self.draw_slice_with_marker(world, camera, half_w, half_h, atlas, None);
    }

    /// 在切片之上叠加玩家标记，方便无头验收与调试。
    pub fn draw_slice_with_marker(
        &mut self,
        world: &core_world::VoxelWorld,
        camera: &core_slice::SliceCamera,
        half_w: i32,
        half_h: i32,
        atlas: &[u8],
        marker: Option<[i32; 3]>,
    ) {
        let horizontal = camera.mode == core_slice::SliceMode::Horizontal;
        let stride = (ATLAS_SIZE * 4) as usize;
        for sy in 0..half_h * 2 {
            for sx in 0..half_w * 2 {
                let [u, v] = camera.screen_cell_to_plane(sx, sy, half_w, half_h);
                let Some(s) = camera.sample(world, u, v) else { continue };
                let tile = s.block.atlas_tile(horizontal) as u32 % (ATLAS_COLS * ATLAS_ROWS);
                let px = (tile % ATLAS_COLS) as usize * TILE_PX as usize;
                let py = (tile / ATLAS_COLS) as usize * TILE_PX as usize;
                let shade = if s.dim { 0.55 } else { 1.0 };
                for dy in 0..TILE_PX as usize {
                    let oy = sy as usize * TILE_PX as usize + dy;
                    if oy >= self.height as usize {
                        continue;
                    }
                    for dx in 0..TILE_PX as usize {
                        let ox = sx as usize * TILE_PX as usize + dx;
                        if ox >= self.width as usize {
                            continue;
                        }
                        let ai = (py + dy) * stride + (px + dx) * 4;
                        let o = (oy * self.width as usize + ox) * 3;
                        self.rgb[o] = (atlas[ai] as f32 * shade) as u8;
                        self.rgb[o + 1] = (atlas[ai + 1] as f32 * shade) as u8;
                        self.rgb[o + 2] = (atlas[ai + 2] as f32 * shade) as u8;
                    }
                }
            }
        }
        // 玩家标记：始终画在「所在切片层的玩家坐标」上；若玩家层 != 剖切层，
        // 则用亮边提示玩家在下方几格（水平剖切时常见）。
        if let Some(p) = marker {
            let plane = camera.world_to_plane(p[0], p[1], p[2]);
            let [mu, mv] = match plane {
                Some(uv) => uv,
                None => match camera.mode {
                    core_slice::SliceMode::Horizontal => [p[0], p[2]],
                    core_slice::SliceMode::Vertical => [p[0], -p[1]],
                },
            };
            let mx = mu - camera.center[0] + half_w;
            let my = mv - camera.center[1] + half_h;
            let on_slice = plane.is_some();
            let color = if on_slice { [255, 220, 80] } else { [255, 120, 60] };
            let x0 = mx as usize * TILE_PX as usize;
            let y0 = my as usize * TILE_PX as usize;
            for dy in 2..TILE_PX as usize - 2 {
                for dx in 2..TILE_PX as usize - 2 {
                    let oy = y0 + dy;
                    let ox = x0 + dx;
                    if oy >= self.height as usize || ox >= self.width as usize {
                        continue;
                    }
                    let edge = dy < 4 || dy >= TILE_PX as usize - 4
                        || dx < 4 || dx >= TILE_PX as usize - 4;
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
        let x0 = sx as usize * TILE_PX as usize;
        let y0 = sy as usize * TILE_PX as usize;
        for k in 0..TILE_PX as usize {
            for &(ox, oy) in &[(k, 0), (k, TILE_PX as usize - 1), (0, k), (TILE_PX as usize - 1, k)] {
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
    /// 与底层方块区分开；超出画面自动裁剪。
    pub fn draw_drop_icon(
        &mut self,
        sx: i32,
        sy: i32,
        tile: u16,
        atlas: &[u8],
        horizontal: bool,
    ) {
        const ICON_PX: usize = 10;
        if sx < 0 || sy < 0 {
            return;
        }
        let scaled_tile = (tile as u32) % (ATLAS_COLS * ATLAS_ROWS);
        let tx = (scaled_tile % ATLAS_COLS) as usize * TILE_PX as usize;
        let ty = (scaled_tile / ATLAS_COLS) as usize * TILE_PX as usize;
        let x0 = sx as usize * TILE_PX as usize + ((TILE_PX as usize - ICON_PX) / 2);
        let y0 = sy as usize * TILE_PX as usize + ((TILE_PX as usize - ICON_PX) / 2);
        for dy in 0..ICON_PX {
            let oy = y0 + dy;
            if oy >= self.height as usize {
                continue;
            }
            let ay = ty + 3 + dy / 2;
            for dx in 0..ICON_PX {
                let ox = x0 + dx;
                if ox >= self.width as usize {
                    continue;
                }
                let o = (oy * self.width as usize + ox) * 3;
                if dx == 0 || dy == 0 || dx == ICON_PX - 1 || dy == ICON_PX - 1 {
                    // 深色描边让浅色掉落物（如沙子）也能辨认
                    self.rgb[o..o + 3].copy_from_slice(&[24, 22, 20]);
                    continue;
                }
                let ax = tx + 3 + dx / 2;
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
    fn draw_drop_icon_renders_inside_cell_bounds() {
        let atlas = build_atlas_rgba();
        let mut fb = FrameBuffer::new(64, 32);
        let before = fb.rgb.clone();
        fb.draw_drop_icon(2, 1, core_world::BlockId::Stone.atlas_tile(true), &atlas, true);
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
        fb.draw_drop_icon(-1, 99, 999, &atlas, false);
    }
}
