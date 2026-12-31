//! 最小可用背包 UI：在 CPU 帧缓冲上绘制半透明面板、物品缩略图与选中高亮。
//! 布局常量公开给 `main.rs` 用于鼠标命中检测，保证绘制与点击一致。

use crate::inventory::{Inventory, SlotArea, BACKPACK_SLOTS, HOTBAR_SLOTS};
pub use crate::settings::GuiScale;
use core_world::BlockId;

pub const TILE_PX: u32 = 16;
pub const SLOT_PX: u32 = 32;
pub const PAD: u32 = 12;
pub const GAP: u32 = 4;
pub const HOTBAR_COLS: u32 = HOTBAR_SLOTS as u32;
pub const BACKPACK_COLS: u32 = 9;
pub const BACKPACK_ROWS: u32 = (BACKPACK_SLOTS as u32 + BACKPACK_COLS - 1) / BACKPACK_COLS;

/// 某档位下的 HUD 布局尺寸（全部为屏幕像素整数，绘制与点击命中共用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HudMetrics {
    pub slot_px: u32,
    pub pad: u32,
    pub gap: u32,
    pub icon_px: u32,
    pub text_px: u32,
}

/// 以 1.0x 为基准按比例缩放并四舍五入，0.75x 下各字段仍为正整数。
pub fn hud_metrics(scale: GuiScale) -> HudMetrics {
    let f = scale.factor();
    let s = |base: u32| -> u32 { ((base as f32 * f) + 0.5).floor() as u32 };
    HudMetrics {
        slot_px: s(SLOT_PX),
        pad: s(PAD),
        gap: s(GAP),
        icon_px: s(TILE_PX),
        text_px: s(2).max(1),
    }
}

fn panel_size(cols: u32, rows: u32, m: HudMetrics) -> (u32, u32) {
    (
        cols * m.slot_px + (cols - 1) * m.gap + m.pad * 2,
        rows * m.slot_px + (rows - 1) * m.gap + m.pad * 2,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotHit {
    Hotbar(usize),
    Backpack(usize),
}

impl SlotHit {
    pub fn area(self) -> SlotArea {
        match self {
            SlotHit::Hotbar(_) => SlotArea::Hotbar,
            SlotHit::Backpack(_) => SlotArea::Backpack,
        }
    }
    pub fn index(self) -> usize {
        match self {
            SlotHit::Hotbar(i) | SlotHit::Backpack(i) => i,
        }
    }
}

/// 快捷栏面板左上角（屏幕像素）。
pub fn hotbar_panel_origin(view_w: u32, view_h: u32) -> (u32, u32) {
    hotbar_panel_origin_with_scale(view_w, view_h, GuiScale::S100)
}

/// 指定 GUI 缩放档位下的快捷栏面板左上角（屏幕像素）。
pub fn hotbar_panel_origin_with_scale(view_w: u32, view_h: u32, scale: GuiScale) -> (u32, u32) {
    let m = hud_metrics(scale);
    let (panel_w, panel_h) = panel_size(HOTBAR_COLS, 1, m);
    (
        view_w.saturating_sub(panel_w) / 2,
        view_h.saturating_sub(panel_h + m.pad),
    )
}

/// 背包面板左上角（屏幕像素，位于快捷栏上方）。
pub fn backpack_panel_origin(view_w: u32, view_h: u32) -> (u32, u32) {
    backpack_panel_origin_with_scale(view_w, view_h, GuiScale::S100)
}

/// 指定 GUI 缩放档位下的背包面板左上角（屏幕像素）。
pub fn backpack_panel_origin_with_scale(view_w: u32, view_h: u32, scale: GuiScale) -> (u32, u32) {
    let m = hud_metrics(scale);
    let (panel_w, panel_h) = panel_size(BACKPACK_COLS, BACKPACK_ROWS, m);
    let (_, hotbar_y) = hotbar_panel_origin_with_scale(view_w, view_h, scale);
    (
        view_w.saturating_sub(panel_w) / 2,
        hotbar_y.saturating_sub(panel_h + m.gap),
    )
}

fn slot_xy_with_scale(origin: (u32, u32), idx: usize, cols: u32, scale: GuiScale) -> (u32, u32) {
    let m = hud_metrics(scale);
    let col = idx as u32 % cols;
    let row = idx as u32 / cols;
    (
        origin.0 + m.pad + col * (m.slot_px + m.gap),
        origin.1 + m.pad + row * (m.slot_px + m.gap),
    )
}

/// 将屏幕像素坐标转换为命中的背包格（含快捷栏）。
pub fn slot_at(view_w: u32, view_h: u32, px: u32, py: u32, inventory_open: bool) -> Option<SlotHit> {
    slot_at_with_scale(view_w, view_h, px, py, inventory_open, GuiScale::S100)
}

/// 指定 GUI 缩放档位下的屏幕像素 → 背包格命中。
pub fn slot_at_with_scale(
    view_w: u32,
    view_h: u32,
    px: u32,
    py: u32,
    inventory_open: bool,
    scale: GuiScale,
) -> Option<SlotHit> {
    let slot_px = hud_metrics(scale).slot_px;
    if inventory_open {
        let bp_origin = backpack_panel_origin_with_scale(view_w, view_h, scale);
        for i in 0..BACKPACK_SLOTS {
            let (x, y) = slot_xy_with_scale(bp_origin, i, BACKPACK_COLS, scale);
            if px >= x && px < x + slot_px && py >= y && py < y + slot_px {
                return Some(SlotHit::Backpack(i));
            }
        }
    }
    let hb_origin = hotbar_panel_origin_with_scale(view_w, view_h, scale);
    for i in 0..HOTBAR_SLOTS {
        let (x, y) = slot_xy_with_scale(hb_origin, i, HOTBAR_COLS, scale);
        if px >= x && px < x + slot_px && py >= y && py < y + slot_px {
            return Some(SlotHit::Hotbar(i));
        }
    }
    None
}

/// 鼠标像素相对面板的命中（用于判断点击是否落在面板范围内，避免穿透到世界）。
pub fn click_in_panel(view_w: u32, view_h: u32, px: u32, py: u32, inventory_open: bool) -> bool {
    click_in_panel_with_scale(view_w, view_h, px, py, inventory_open, GuiScale::S100)
}

/// 指定 GUI 缩放档位下的面板范围命中。
pub fn click_in_panel_with_scale(
    view_w: u32,
    view_h: u32,
    px: u32,
    py: u32,
    inventory_open: bool,
    scale: GuiScale,
) -> bool {
    let m = hud_metrics(scale);
    let (hx, hy) = hotbar_panel_origin_with_scale(view_w, view_h, scale);
    let (hw, hh) = panel_size(HOTBAR_COLS, 1, m);
    if px >= hx && px < hx + hw && py >= hy && py < hy + hh {
        return true;
    }
    if inventory_open {
        let (bx, by) = backpack_panel_origin_with_scale(view_w, view_h, scale);
        let (bw, bh) = panel_size(BACKPACK_COLS, BACKPACK_ROWS, m);
        if px >= bx && px < bx + bw && py >= by && py < by + bh {
            return true;
        }
    }
    false
}

fn blend_rect(buf: &mut [u8], width: u32, height: u32, x: u32, y: u32, w: u32, h: u32, color: [u8; 3], alpha: f32) {
    for py in y..y + h {
        if py >= height {
            continue;
        }
        for px in x..x + w {
            if px >= width {
                continue;
            }
            let o = (py as usize * width as usize + px as usize) * 3;
            for c in 0..3 {
                buf[o + c] = (buf[o + c] as f32 * (1.0 - alpha) + color[c] as f32 * alpha) as u8;
            }
        }
    }
}

fn border_rect(buf: &mut [u8], width: u32, height: u32, x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
    blend_rect(buf, width, height, x, y, w, 1, color, 1.0);
    blend_rect(buf, width, height, x, y + h - 1, w, 1, color, 1.0);
    blend_rect(buf, width, height, x, y, 1, h, color, 1.0);
    blend_rect(buf, width, height, x + w - 1, y, 1, h, color, 1.0);
}

fn draw_atlas_tile(
    buf: &mut [u8],
    width: u32,
    height: u32,
    atlas: &[u8],
    block: BlockId,
    x: u32,
    y: u32,
    icon_px: u32,
) {
    if block == BlockId::Air {
        return;
    }
    let tile = block.atlas_tile(true) as u32;
    let cols = 8u32;
    let tx = (tile % cols) as usize * TILE_PX as usize;
    let ty = (tile / cols) as usize * TILE_PX as usize;
    let stride = (cols * TILE_PX) as usize * 4;
    for dy in 0..icon_px as usize {
        let oy = y as usize + dy;
        if oy >= height as usize || dy >= icon_px as usize {
            continue;
        }
        let sy = (dy * TILE_PX as usize / icon_px as usize).min(TILE_PX as usize - 1);
        for dx in 0..icon_px as usize {
            let ox = x as usize + dx;
            if ox >= width as usize || dx >= icon_px as usize {
                continue;
            }
            let sx = (dx * TILE_PX as usize / icon_px as usize).min(TILE_PX as usize - 1);
            let ai = (ty + sy) * stride + (tx + sx) * 4;
            let o = (oy * width as usize + ox) * 3;
            // 独立图标视为四周全暴露的方块，套用同一套左上光源倒角
            let bevel = render_wgpu::bevel_factor(sx, sy, true, true, true, true);
            for c in 0..3 {
                buf[o + c] = (atlas[ai + c] as f32 * bevel).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// 画一个格子：背景 + 方块缩略图 + 数量角标 + 选中/持物高亮。
fn draw_slot(
    buf: &mut [u8],
    width: u32,
    height: u32,
    atlas: &[u8],
    x: u32,
    y: u32,
    stack: crate::inventory::ItemStack,
    highlight: bool,
    m: HudMetrics,
) {
    let s = m.slot_px;
    blend_rect(buf, width, height, x, y, s, s, [28, 30, 36], 0.82);
    border_rect(buf, width, height, x, y, s, s, [110, 106, 96]);
    if !stack.is_empty() {
        let icon = m.icon_px.min(s);
        draw_atlas_tile(
            buf,
            width,
            height,
            atlas,
            stack.block,
            x + (s - icon) / 2,
            y + (s - icon) / 2,
            icon,
        );
        // 右下角数量条（低像素风格，不依赖字体）：高度/单格像素随 text_px 缩放。
        let t = m.text_px;
        let bar_w = (((stack.count as u32 + 1) / 2).saturating_mul(t).min(s.saturating_sub(2 * t))).max(t);
        let color = if stack.count >= 999 { [255, 220, 90] } else { [235, 235, 225] };
        blend_rect(buf, width, height, x + t, y + s.saturating_sub(2 * t), bar_w, t, color, 1.0);
    }
    if highlight {
        border_rect(buf, width, height, x, y, s, s, [255, 214, 84]);
    }
}

/// 在帧缓冲上绘制快捷栏；背包打开时同时绘制 27 格背包与鼠标持物缩略图。
pub fn draw_inventory(
    buf: &mut [u8],
    width: u32,
    height: u32,
    atlas: &[u8],
    inv: &Inventory,
    cursor_px: Option<(u32, u32)>,
) {
    draw_inventory_with_scale(buf, width, height, atlas, inv, cursor_px, GuiScale::S100);
}

/// 指定 GUI 缩放档位下绘制快捷栏/背包；槽位坐标与 `slot_at_with_scale` 同源。
pub fn draw_inventory_with_scale(
    buf: &mut [u8],
    width: u32,
    height: u32,
    atlas: &[u8],
    inv: &Inventory,
    cursor_px: Option<(u32, u32)>,
    scale: GuiScale,
) {
    let m = hud_metrics(scale);
    let (hx, hy) = hotbar_panel_origin_with_scale(width, height, scale);
    let (hw, hh) = panel_size(HOTBAR_COLS, 1, m);
    blend_rect(buf, width, height, hx, hy, hw, hh, [18, 20, 26], 0.78);
    border_rect(buf, width, height, hx, hy, hw, hh, [168, 146, 106]);
    for i in 0..HOTBAR_SLOTS {
        let (x, y) = slot_xy_with_scale((hx, hy), i, HOTBAR_COLS, scale);
        draw_slot(buf, width, height, atlas, x, y, inv.hotbar[i], i == inv.selected, m);
    }

    if inv.open {
        let (bx, by) = backpack_panel_origin_with_scale(width, height, scale);
        let (bw, bh) = panel_size(BACKPACK_COLS, BACKPACK_ROWS, m);
        blend_rect(buf, width, height, bx, by, bw, bh, [18, 20, 26], 0.82);
        border_rect(buf, width, height, bx, by, bw, bh, [168, 146, 106]);
        for i in 0..BACKPACK_SLOTS {
            let (x, y) = slot_xy_with_scale((bx, by), i, BACKPACK_COLS, scale);
            draw_slot(buf, width, height, atlas, x, y, inv.backpack[i], false, m);
        }
        if let (Some(held), Some((cx, cy))) = (inv.cursor, cursor_px) {
            let icon = m.icon_px;
            draw_atlas_tile(
                buf,
                width,
                height,
                atlas,
                held.block,
                cx.saturating_sub(icon / 2),
                cy.saturating_sub(icon / 2),
                icon,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_SCALES: [GuiScale; 5] = [
        GuiScale::S075,
        GuiScale::S100,
        GuiScale::S125,
        GuiScale::S150,
        GuiScale::S200,
    ];

    fn test_atlas() -> Vec<u8> {
        // 8x8 图集：每格用固定纯色 [160,161,162]，避免像素索引与选中高亮色撞色。
        let mut atlas = vec![0u8; (8 * TILE_PX) as usize * (8 * TILE_PX) as usize * 4];
        for pixel in atlas.chunks_exact_mut(4) {
            pixel[0] = 160;
            pixel[1] = 161;
            pixel[2] = 162;
            pixel[3] = 255;
        }
        atlas
    }

    #[test]
    fn slot_hit_matches_panel_layout() {
        let (w, h) = (960, 576);
        let (hx, hy) = hotbar_panel_origin(w, h);
        assert_eq!(slot_at(w, h, hx + PAD + 2, hy + PAD + 2, false), Some(SlotHit::Hotbar(0)));
        assert_eq!(slot_at(w, h, hx + PAD + 2, hy + PAD + 2, true), Some(SlotHit::Hotbar(0)));
        let (bx, by) = backpack_panel_origin(w, h);
        assert_eq!(slot_at(w, h, bx + PAD + 2, by + PAD + 2, true), Some(SlotHit::Backpack(0)));
        assert_eq!(slot_at(w, h, bx + PAD + 2, by + PAD + 2, false), None);
        assert_eq!(slot_at(w, h, 0, 0, true), None);
    }

    #[test]
    fn last_backpack_slot_is_hittable() {
        let (w, h) = (960, 576);
        let (bx, by) = backpack_panel_origin(w, h);
        let (x, y) = slot_xy_with_scale((bx, by), BACKPACK_SLOTS - 1, BACKPACK_COLS, GuiScale::S100);
        assert_eq!(slot_at(w, h, x + SLOT_PX / 2, y + SLOT_PX / 2, true), Some(SlotHit::Backpack(BACKPACK_SLOTS - 1)));
    }

    #[test]
    fn gui_scale_metrics_match_factors() {
        assert_eq!(GuiScale::default(), GuiScale::S100);
        assert_eq!(GuiScale::S075.factor(), 0.75);
        assert_eq!(GuiScale::S100.factor(), 1.0);
        assert_eq!(GuiScale::S125.factor(), 1.25);
        assert_eq!(GuiScale::S150.factor(), 1.5);
        assert_eq!(GuiScale::S200.factor(), 2.0);
        assert_eq!(hud_metrics(GuiScale::S100), HudMetrics {
            slot_px: SLOT_PX, pad: PAD, gap: GAP, icon_px: TILE_PX, text_px: 2,
        });
        assert_eq!(hud_metrics(GuiScale::S200), HudMetrics {
            slot_px: 64, pad: 24, gap: 8, icon_px: 32, text_px: 4,
        });
        for scale in ALL_SCALES {
            let m = hud_metrics(scale);
            assert!(m.slot_px >= m.icon_px && m.slot_px > 2 * m.text_px);
            assert!(m.pad >= m.text_px && m.gap >= 1);
        }
    }

    #[test]
    fn legacy_wrappers_equal_s100_scaled_apis() {
        let (w, h) = (960, 576);
        assert_eq!(hotbar_panel_origin(w, h), hotbar_panel_origin_with_scale(w, h, GuiScale::S100));
        assert_eq!(backpack_panel_origin(w, h), backpack_panel_origin_with_scale(w, h, GuiScale::S100));
        for py in (0..h).step_by(17) {
            for px in (0..w).step_by(19) {
                for open in [false, true] {
                    assert_eq!(slot_at(w, h, px, py, open), slot_at_with_scale(w, h, px, py, open, GuiScale::S100));
                    assert_eq!(click_in_panel(w, h, px, py, open), click_in_panel_with_scale(w, h, px, py, open, GuiScale::S100));
                }
            }
        }
        let atlas = test_atlas();
        let mut inv = Inventory::default();
        inv.open = true;
        let mut a = vec![0u8; (w * h * 3) as usize];
        let mut b = vec![0u8; (w * h * 3) as usize];
        draw_inventory(&mut a, w, h, &atlas, &inv, Some((480, 288)));
        draw_inventory_with_scale(&mut b, w, h, &atlas, &inv, Some((480, 288)), GuiScale::S100);
        assert_eq!(a, b);
    }

    #[test]
    fn all_scales_hotbar_and_backpack_fit_960x576() {
        let (w, h) = (960, 576);
        for scale in ALL_SCALES {
            let m = hud_metrics(scale);
            let (hx, hy) = hotbar_panel_origin_with_scale(w, h, scale);
            let (hw, hh) = panel_size(HOTBAR_COLS, 1, m);
            assert!(hx + hw <= w, "{scale:?} hotbar right edge {} > {w}", hx + hw);
            assert!(hy + hh <= h, "{scale:?} hotbar bottom edge {} > {h}", hy + hh);
            let (bx, by) = backpack_panel_origin_with_scale(w, h, scale);
            let (bw, bh) = panel_size(BACKPACK_COLS, BACKPACK_ROWS, m);
            assert!(bx + bw <= w, "{scale:?} backpack right edge {} > {w}", bx + bw);
            assert!(by + bh <= h, "{scale:?} backpack bottom edge {} > {h}", by + bh);
            assert!(by + bh < hy, "{scale:?} backpack overlaps hotbar");
            for i in 0..HOTBAR_SLOTS {
                let (x, y) = slot_xy_with_scale((hx, hy), i, HOTBAR_COLS, scale);
                assert!(x + m.slot_px <= hx + hw - m.pad && y + m.slot_px <= hy + hh - m.pad, "{scale:?} hotbar slot {i} outside panel");
            }
            for i in 0..BACKPACK_SLOTS {
                let (x, y) = slot_xy_with_scale((bx, by), i, BACKPACK_COLS, scale);
                assert!(x + m.slot_px <= bx + bw - m.pad && y + m.slot_px <= by + bh - m.pad, "{scale:?} backpack slot {i} outside panel");
            }
        }
    }

    #[test]
    fn scaled_slot_hit_matches_drawn_slot_rect() {
        let (w, h) = (960, 576);
        let atlas = test_atlas();
        let mut inv = Inventory::default();
        inv.open = true;
        for scale in ALL_SCALES {
            let m = hud_metrics(scale);
            let mut buf = vec![0u8; (w * h * 3) as usize];
            draw_inventory_with_scale(&mut buf, w, h, &atlas, &inv, None, scale);
            let (hx, hy) = hotbar_panel_origin_with_scale(w, h, scale);
            let (bx, by) = backpack_panel_origin_with_scale(w, h, scale);
            for i in 0..HOTBAR_SLOTS {
                let (x, y) = slot_xy_with_scale((hx, hy), i, HOTBAR_COLS, scale);
                assert_eq!(slot_at_with_scale(w, h, x, y, true, scale), Some(SlotHit::Hotbar(i)), "{scale:?} hotbar {i} top-left");
                assert_eq!(slot_at_with_scale(w, h, x + m.slot_px - 1, y + m.slot_px - 1, true, scale), Some(SlotHit::Hotbar(i)), "{scale:?} hotbar {i} bottom-right");
                // 槽位左上角像素由 draw_slot 写入（非选中为普通边框，选中为高亮边框）
                let expected = if i == inv.selected { [255, 214, 84] } else { [110, 106, 96] };
                assert_eq!(&buf[(y as usize * w as usize + x as usize) * 3..][..3], &expected, "{scale:?} hotbar {i} drawn border");
                assert!(click_in_panel_with_scale(w, h, x, y, true, scale), "{scale:?} hotbar {i} panel hit");
            }
            for i in 0..BACKPACK_SLOTS {
                let (x, y) = slot_xy_with_scale((bx, by), i, BACKPACK_COLS, scale);
                assert_eq!(slot_at_with_scale(w, h, x, y, true, scale), Some(SlotHit::Backpack(i)), "{scale:?} backpack {i} top-left");
                assert_eq!(slot_at_with_scale(w, h, x + m.slot_px - 1, y + m.slot_px - 1, true, scale), Some(SlotHit::Backpack(i)), "{scale:?} backpack {i} bottom-right");
                assert_eq!(&buf[(y as usize * w as usize + x as usize) * 3..][..3], &[110, 106, 96], "{scale:?} backpack {i} drawn border");
                assert!(click_in_panel_with_scale(w, h, x, y, true, scale), "{scale:?} backpack {i} panel hit");
            }
            assert_eq!(slot_at_with_scale(w, h, 0, 0, true, scale), None);
        }
    }

    #[test]
    fn icon_and_count_bar_scale_with_metrics() {
        let (w, h) = (960, 576);
        let atlas = test_atlas();
        let mut inv = Inventory::default();
        inv.hotbar[0] = crate::inventory::ItemStack::new(BlockId::Dirt, 40);
        for scale in ALL_SCALES {
            let m = hud_metrics(scale);
            let mut buf = vec![0u8; (w * h * 3) as usize];
            draw_inventory_with_scale(&mut buf, w, h, &atlas, &inv, None, scale);
            let (hx, hy) = hotbar_panel_origin_with_scale(w, h, scale);
            let (x, y) = slot_xy_with_scale((hx, hy), 0, HOTBAR_COLS, scale);
            assert_eq!(x, hx + m.pad, "{scale:?} icon slot x uses pad");
            assert_eq!(y, hy + m.pad, "{scale:?} icon slot y uses pad");
            let icon = m.icon_px;
            let ix = x + (m.slot_px - icon) / 2;
            let iy = y + (m.slot_px - icon) / 2;
            // 独立图标四周全暴露：左上角受光提亮、内部保持材质原色、右下角背光压暗
            // （缩略图按最近邻取样，缩小时最外一圈贴图像素可能取样不到，按实际映射取期望值）
            let base = [160u8, 161, 162];
            let tinted = |k: f32| -> [u8; 3] {
                [0, 1, 2].map(|c| (base[c] as f32 * k).round().clamp(0.0, 255.0) as u8)
            };
            let map = |d: u32| (d * TILE_PX / icon) as usize;
            let tl = tinted(render_wgpu::bevel_factor(map(0), map(0), true, true, true, true));
            let mid = tinted(render_wgpu::bevel_factor(map(icon / 2), map(icon / 2), true, true, true, true));
            let br = tinted(render_wgpu::bevel_factor(map(icon - 1), map(icon - 1), true, true, true, true));
            assert_eq!(&buf[(iy as usize * w as usize + ix as usize) * 3..][..3], &tl, "{scale:?} icon top-left bevel highlight");
            assert_eq!(
                &buf[((iy + icon / 2) as usize * w as usize + (ix + icon / 2) as usize) * 3..][..3],
                &mid,
                "{scale:?} icon interior keeps base color"
            );
            assert_eq!(
                &buf[((iy + icon - 1) as usize * w as usize + (ix + icon - 1) as usize) * 3..][..3],
                &br,
                "{scale:?} icon bottom-right bevel shadow"
            );
            let bar_w = ((40u32 + 1) / 2 * m.text_px).min(m.slot_px - 2 * m.text_px).max(m.text_px);
            let bx = x + m.text_px;
            let by = y + m.slot_px - 2 * m.text_px;
            assert_eq!(&buf[(by as usize * w as usize + bx as usize) * 3..][..3], &[235, 235, 225], "{scale:?} count bar start");
            assert_eq!(&buf[((by + m.text_px - 1) as usize * w as usize + (bx + bar_w - 1) as usize) * 3..][..3], &[235, 235, 225], "{scale:?} count bar scaled end");
        }
    }
}
