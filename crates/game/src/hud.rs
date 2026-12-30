//! 最小可用背包 UI：在 CPU 帧缓冲上绘制半透明面板、物品缩略图与选中高亮。
//! 布局常量公开给 `main.rs` 用于鼠标命中检测，保证绘制与点击一致。

use crate::inventory::{Inventory, SlotArea, BACKPACK_SLOTS, HOTBAR_SLOTS};
use core_world::BlockId;

pub const TILE_PX: u32 = 16;
pub const SLOT_PX: u32 = 32;
pub const PAD: u32 = 12;
pub const GAP: u32 = 4;
pub const HOTBAR_COLS: u32 = HOTBAR_SLOTS as u32;
pub const BACKPACK_COLS: u32 = 9;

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
    let panel_w = (HOTBAR_COLS * SLOT_PX) + (HOTBAR_COLS - 1) * GAP + PAD * 2;
    let panel_h = SLOT_PX + PAD * 2;
    ((view_w - panel_w) / 2, view_h.saturating_sub(panel_h + PAD))
}

/// 背包面板左上角（屏幕像素，位于快捷栏上方）。
pub fn backpack_panel_origin(view_w: u32, view_h: u32) -> (u32, u32) {
    let rows = (BACKPACK_SLOTS as u32 + BACKPACK_COLS - 1) / BACKPACK_COLS;
    let panel_w = (BACKPACK_COLS * SLOT_PX) + (BACKPACK_COLS - 1) * GAP + PAD * 2;
    let panel_h = rows * SLOT_PX + (rows - 1) * GAP + PAD * 2;
    let (_, hotbar_y) = hotbar_panel_origin(view_w, view_h);
    ((view_w - panel_w) / 2, hotbar_y.saturating_sub(panel_h + GAP))
}

fn slot_xy(origin: (u32, u32), idx: usize, cols: u32) -> (u32, u32) {
    let col = idx as u32 % cols;
    let row = idx as u32 / cols;
    (
        origin.0 + PAD + col * (SLOT_PX + GAP),
        origin.1 + PAD + row * (SLOT_PX + GAP),
    )
}

/// 将屏幕像素坐标转换为命中的背包格（含快捷栏）。
pub fn slot_at(view_w: u32, view_h: u32, px: u32, py: u32, inventory_open: bool) -> Option<SlotHit> {
    if inventory_open {
        let bp_origin = backpack_panel_origin(view_w, view_h);
        for i in 0..BACKPACK_SLOTS {
            let (x, y) = slot_xy(bp_origin, i, BACKPACK_COLS);
            if px >= x && px < x + SLOT_PX && py >= y && py < y + SLOT_PX {
                return Some(SlotHit::Backpack(i));
            }
        }
    }
    let hb_origin = hotbar_panel_origin(view_w, view_h);
    for i in 0..HOTBAR_SLOTS {
        let (x, y) = slot_xy(hb_origin, i, HOTBAR_COLS);
        if px >= x && px < x + SLOT_PX && py >= y && py < y + SLOT_PX {
            return Some(SlotHit::Hotbar(i));
        }
    }
    None
}

/// 鼠标像素相对面板的命中（用于判断点击是否落在面板范围内，避免穿透到世界）。
pub fn click_in_panel(view_w: u32, view_h: u32, px: u32, py: u32, inventory_open: bool) -> bool {
    let (hx, hy) = hotbar_panel_origin(view_w, view_h);
    let hw = (HOTBAR_COLS * SLOT_PX) + (HOTBAR_COLS - 1) * GAP + PAD * 2;
    let hh = SLOT_PX + PAD * 2;
    if px >= hx && px < hx + hw && py >= hy && py < hy + hh {
        return true;
    }
    if inventory_open {
        let rows = (BACKPACK_SLOTS as u32 + BACKPACK_COLS - 1) / BACKPACK_COLS;
        let (bx, by) = backpack_panel_origin(view_w, view_h);
        let bw = (BACKPACK_COLS * SLOT_PX) + (BACKPACK_COLS - 1) * GAP + PAD * 2;
        let bh = rows * SLOT_PX + (rows - 1) * GAP + PAD * 2;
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
) {
    if block == BlockId::Air {
        return;
    }
    let tile = block.atlas_tile(true) as u32;
    let cols = 8u32;
    let tx = (tile % cols) as usize * TILE_PX as usize;
    let ty = (tile / cols) as usize * TILE_PX as usize;
    let stride = (cols * TILE_PX) as usize * 4;
    for dy in 0..TILE_PX as usize {
        let oy = y as usize + dy;
        if oy >= height as usize {
            continue;
        }
        for dx in 0..TILE_PX as usize {
            let ox = x as usize + dx;
            if ox >= width as usize {
                continue;
            }
            let ai = (ty + dy) * stride + (tx + dx) * 4;
            let o = (oy * width as usize + ox) * 3;
            buf[o..o + 3].copy_from_slice(&atlas[ai..ai + 3]);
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
) {
    blend_rect(buf, width, height, x, y, SLOT_PX, SLOT_PX, [28, 30, 36], 0.82);
    border_rect(buf, width, height, x, y, SLOT_PX, SLOT_PX, [110, 106, 96]);
    if !stack.is_empty() {
        draw_atlas_tile(
            buf,
            width,
            height,
            atlas,
            stack.block,
            x + (SLOT_PX - TILE_PX) / 2,
            y + (SLOT_PX - TILE_PX) / 2,
        );
        // 右下角数量条（低像素风格，不依赖字体）：每 2 单位 1 像素，满堆用亮色。
        let bar_w = (((stack.count as u32 + 1) / 2).min(SLOT_PX - 4)).max(1);
        let color = if stack.count >= 999 { [255, 220, 90] } else { [235, 235, 225] };
        blend_rect(buf, width, height, x + 2, y + SLOT_PX - 4, bar_w, 2, color, 1.0);
    }
    if highlight {
        border_rect(buf, width, height, x, y, SLOT_PX, SLOT_PX, [255, 214, 84]);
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
    let (hx, hy) = hotbar_panel_origin(width, height);
    let hw = (HOTBAR_COLS * SLOT_PX) + (HOTBAR_COLS - 1) * GAP + PAD * 2;
    let hh = SLOT_PX + PAD * 2;
    blend_rect(buf, width, height, hx, hy, hw, hh, [18, 20, 26], 0.78);
    border_rect(buf, width, height, hx, hy, hw, hh, [168, 146, 106]);
    for i in 0..HOTBAR_SLOTS {
        let (x, y) = slot_xy((hx, hy), i, HOTBAR_COLS);
        draw_slot(buf, width, height, atlas, x, y, inv.hotbar[i], i == inv.selected);
    }

    if inv.open {
        let rows = (BACKPACK_SLOTS as u32 + BACKPACK_COLS - 1) / BACKPACK_COLS;
        let (bx, by) = backpack_panel_origin(width, height);
        let bw = (BACKPACK_COLS * SLOT_PX) + (BACKPACK_COLS - 1) * GAP + PAD * 2;
        let bh = rows * SLOT_PX + (rows - 1) * GAP + PAD * 2;
        blend_rect(buf, width, height, bx, by, bw, bh, [18, 20, 26], 0.82);
        border_rect(buf, width, height, bx, by, bw, bh, [168, 146, 106]);
        for i in 0..BACKPACK_SLOTS {
            let (x, y) = slot_xy((bx, by), i, BACKPACK_COLS);
            draw_slot(buf, width, height, atlas, x, y, inv.backpack[i], false);
        }
        if let (Some(held), Some((cx, cy))) = (inv.cursor, cursor_px) {
            draw_atlas_tile(
                buf,
                width,
                height,
                atlas,
                held.block,
                cx.saturating_sub(TILE_PX / 2),
                cy.saturating_sub(TILE_PX / 2),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (x, y) = slot_xy((bx, by), BACKPACK_SLOTS - 1, BACKPACK_COLS);
        assert_eq!(slot_at(w, h, x + SLOT_PX / 2, y + SLOT_PX / 2, true), Some(SlotHit::Backpack(BACKPACK_SLOTS - 1)));
    }
}
