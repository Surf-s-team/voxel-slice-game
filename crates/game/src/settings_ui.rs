//! 设置菜单：在 CPU 帧缓冲上绘制可调参数、语言与按键绑定，并持久化到 settings.toml。
//! 无外部字体/UI 依赖：英文用内置 5×7 ASCII 点阵字，中文用内置 12×12 点阵字。

use crate::cjk_font::CJK_FONT;
use crate::i18n::{self, FootKey};
use crate::settings::{BindingId, FogCurve, GuiScale, Language, Settings};

/// 5×7 点阵字（每行 5 bit，bit4 为最左列）。
const FONT: &[(u8, [u8; 7])] = &[
    (b' ', [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]),
    (b'A', [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
    (b'B', [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E]),
    (b'C', [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E]),
    (b'D', [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E]),
    (b'E', [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F]),
    (b'F', [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10]),
    (b'G', [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F]),
    (b'H', [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11]),
    (b'I', [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E]),
    (b'J', [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C]),
    (b'K', [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]),
    (b'L', [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F]),
    (b'M', [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11]),
    (b'N', [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11]),
    (b'O', [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]),
    (b'P', [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10]),
    (b'Q', [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D]),
    (b'R', [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11]),
    (b'S', [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E]),
    (b'T', [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
    (b'U', [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E]),
    (b'V', [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04]),
    (b'W', [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11]),
    (b'X', [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11]),
    (b'Y', [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04]),
    (b'Z', [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F]),
    (b'0', [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E]),
    (b'1', [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E]),
    (b'2', [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F]),
    (b'3', [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E]),
    (b'4', [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02]),
    (b'5', [0x1F, 0x10, 0x10, 0x1E, 0x01, 0x01, 0x1E]),
    (b'6', [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E]),
    (b'7', [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08]),
    (b'8', [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E]),
    (b'9', [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E]),
    (b'.', [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C]),
    (b':', [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00]),
    (b'/', [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10]),
    (b'-', [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00]),
    (b'+', [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00]),
    (b'=', [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00]),
    (b'<', [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02]),
    (b'>', [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08]),
    (b'[', [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E]),
    (b']', [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E]),
    (b'!', [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04]),
    (b'_', [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F]),
];

/// 设置菜单状态。
#[derive(Clone, Debug)]
pub struct SettingsUi {
    /// 当前选中的行（见 `row_text`）
    pub selected: usize,
    /// 正在等待捕获新按键（绑定行按 Enter 进入）
    pub capturing: bool,
    /// 最近一次操作提示键（`None` 表示显示默认 ESC 提示）
    pub message: Option<FootKey>,
}

impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            selected: 0,
            capturing: false,
            message: None,
        }
    }
}

impl SettingsUi {
    pub fn set_message(&mut self, key: FootKey) {
        self.message = Some(key);
    }
}

/// 总行数：12 个参数行 + 18 个绑定行。
pub const ROW_COUNT: usize = PARAM_ROWS + BindingId::ALL.len();
pub const PARAM_ROWS: usize = 12;
const VISIBLE_ROWS: usize = 14;

/// 两列排版常量：左列标签、右列 `< 值 >`；按 960×576 与 GUI 缩放自适应。
const TEXT_SCALE: u32 = 2;
const HEADER_H: u32 = 40;
const FOOTER_H: u32 = 36;
const ROW_PAD_X: u32 = 14;
const ARROW_W: u32 = 30;
const ROW_W: u32 = 700;

fn glyph(ch: u8) -> Option<[u8; 7]> {
    FONT.iter().find(|(c, _)| *c == ch).map(|(_, g)| *g)
}

fn cjk_glyph(ch: char) -> Option<[u16; 12]> {
    CJK_FONT.iter().find(|(c, _)| *c == ch).map(|(_, g)| *g)
}

fn draw_char(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, ch: u8, scale: u32, color: [u8; 3]) {
    let Some(rows) = glyph(ch.to_ascii_uppercase()) else { return };
    for gy in 0..7u32 {
        for gx in 0..5 {
            if rows[gy as usize] & (1 << (4 - gx)) == 0 {
                continue;
            }
            for sy in 0..scale {
                for sx in 0..scale {
                    let px = x + gx * scale + sx;
                    let py = y + gy * scale + sy;
                    if px < w && py < h {
                        let o = (py as usize * w as usize + px as usize) * 3;
                        buf[o..o + 3].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

fn draw_cjk_char(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, ch: char, scale: u32, color: [u8; 3]) {
    let Some(rows) = cjk_glyph(ch) else { return };
    for gy in 0..12u32 {
        for gx in 0..12 {
            if rows[gy as usize] & (1 << (11 - gx)) == 0 {
                continue;
            }
            for sy in 0..scale {
                for sx in 0..scale {
                    let px = x + gx * scale + sx;
                    let py = y + gy * scale + sy;
                    if px < w && py < h {
                        let o = (py as usize * w as usize + px as usize) * 3;
                        buf[o..o + 3].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

/// 混合绘制：ASCII 用 5×7，中文/全角用 12×12，统一基线对齐。
fn draw_text(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, text: &str, scale: u32, color: [u8; 3]) {
    let mut cx = x;
    for ch in text.chars() {
        if ch.is_ascii() {
            draw_char(buf, w, h, cx, y, ch as u8, scale, color);
            cx += 6 * scale;
        } else {
            draw_cjk_char(buf, w, h, cx, y.saturating_sub(5 * scale), ch, scale, color);
            cx += 13 * scale;
        }
    }
}

fn fill_rect(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, rw: u32, rh: u32, color: [u8; 3], alpha: f32) {
    for py in y..y.saturating_add(rh).min(h) {
        for px in x..x.saturating_add(rw).min(w) {
            let o = (py as usize * w as usize + px as usize) * 3;
            for c in 0..3 {
                buf[o + c] = (buf[o + c] as f32 * (1.0 - alpha) + color[c] as f32 * alpha) as u8;
            }
        }
    }
}

fn border_rect(buf: &mut [u8], w: u32, h: u32, x: u32, y: u32, rw: u32, rh: u32, color: [u8; 3]) {
    fill_rect(buf, w, h, x, y, rw, 1, color, 1.0);
    fill_rect(buf, w, h, x, y + rh - 1, rw, 1, color, 1.0);
    fill_rect(buf, w, h, x, y, 1, rh, color, 1.0);
    fill_rect(buf, w, h, x + rw - 1, y, 1, rh, color, 1.0);
}

const FOG_CURVES: [FogCurve; 3] = [FogCurve::Linear, FogCurve::Log, FogCurve::Quad];
const GUI_SCALES: [GuiScale; 5] = [
    GuiScale::S075,
    GuiScale::S100,
    GuiScale::S125,
    GuiScale::S150,
    GuiScale::S200,
];

/// `draw`、`hit_test` 共用的布局参数（全部为像素坐标）。
#[derive(Clone, Copy, Debug)]
struct PanelGeometry {
    x0: u32,
    y0: u32,
    panel_w: u32,
    panel_h: u32,
    row_h: u32,
    row_y0: u32,
    scale: u32,
    label_x: u32,
    left_arrow_x0: u32,
    right_arrow_x0: u32,
    arrow_w: u32,
}

impl PanelGeometry {
    fn row_y(&self, visible_index: usize) -> u32 {
        self.row_y0 + visible_index as u32 * self.row_h
    }
}

/// 文本视觉宽度（ASCII 1 单位，中文/全角 2 单位），用于对齐与裁切。
fn visual_width(text: &str) -> usize {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// 按视觉宽度上限截断文本（保证两列不重叠）。
fn clamp_visual(text: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = if ch.is_ascii() { 1 } else { 2 };
        if used + w > max_units {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

impl SettingsUi {
    /// 面板几何：随 `width/height` 与 `settings.gui_scale` 缩放，保证 960×576 下不溢出。
    fn panel_geometry(width: u32, height: u32, settings: &Settings) -> PanelGeometry {
        let factor = settings.gui_scale.factor();
        let scale = ((TEXT_SCALE as f32 * factor).round() as u32).clamp(1, 4);
        let raw_line_h = (scale * 12 + 10).max(24);
        let content_h = raw_line_h * VISIBLE_ROWS as u32 + HEADER_H + FOOTER_H;
        let max_h = height.saturating_sub(16).max(1);
        let panel_h = content_h.min(max_h);
        let panel_w = (ROW_W * scale / TEXT_SCALE + ROW_PAD_X * 2)
            .min(width.saturating_sub(16).max(1));
        let x0 = width.saturating_sub(panel_w) / 2;
        let y0 = height.saturating_sub(panel_h) / 2;
        let row_h = raw_line_h
            .min((panel_h.saturating_sub(HEADER_H + FOOTER_H)) / VISIBLE_ROWS as u32)
            .max(1);
        let row_y0 = y0 + HEADER_H;
        let value_right = x0 + panel_w.saturating_sub(ROW_PAD_X);
        let raw_arrow_w = (ARROW_W * scale / TEXT_SCALE).max(8);
        let right_arrow_x0 = value_right.saturating_sub(raw_arrow_w);
        let left_arrow_x0 = x0
            + ROW_PAD_X
            + (panel_w.saturating_sub(ROW_PAD_X * 2)) / 2
            + 40 * scale / TEXT_SCALE;
        let left_arrow_x0 = left_arrow_x0.min(right_arrow_x0.saturating_sub(raw_arrow_w * 2));
        let arrow_w = raw_arrow_w.min(right_arrow_x0.saturating_sub(left_arrow_x0)).max(1);
        PanelGeometry {
            x0, y0, panel_w, panel_h, row_h, row_y0, scale,
            label_x: x0 + ROW_PAD_X,
            left_arrow_x0, right_arrow_x0, arrow_w,
        }
    }

    fn scroll_offset(&self) -> usize {
        self.selected
            .saturating_sub(VISIBLE_ROWS - 2)
            .min(ROW_COUNT.saturating_sub(VISIBLE_ROWS))
    }

    /// 返回指定行的 `(label_text, value_text)`，按 `settings.language` 本地化。
    /// 左列纯标签、右列纯值，由 `draw` 分两列绘制，避免中英文长度差异造成错位。
    pub fn row_layout(&self, settings: &Settings, eff_radius: i32, row: usize) -> (String, String) {
        if row < PARAM_ROWS {
            let label = i18n::param_label(settings.language, row).to_string();
            let value = match row {
                0 => settings.fog_curve.name().to_string(),
                1 => format!("{}", settings.fog_d_max.round() as i32),
                2 => format!("{},{},{}", settings.fog_near[0], settings.fog_near[1], settings.fog_near[2]),
                3 => format!("{},{},{}", settings.fog_far[0], settings.fog_far[1], settings.fog_far[2]),
                4 => format!("{}", settings.fog_sigma_max),
                5 => match settings.language {
                    Language::Zh => format!("{}×16 个方块", eff_radius),
                    Language::En => format!("{}×16 BLOCKS", eff_radius),
                },
                6 => format!("{:.2}X", settings.gui_scale.factor()),
                7 => match settings.language {
                    Language::Zh => "中文".to_string(),
                    Language::En => "EN".to_string(),
                },
                8 => i18n::on_off(settings.language, settings.auto_step).to_string(),
                9 => i18n::on_off(settings.language, settings.plane_only).to_string(),
                10 => format!("{}%", (settings.world_brightness * 100.0).round() as i32),
                11 => format!("{}PX", settings.zoom_px),
                _ => String::new(),
            };
            (label, value)
        } else if let Some(&id) = BindingId::ALL.get(row - PARAM_ROWS) {
            (i18n::key_label(settings.language, id).to_string(), settings.key_of(id).to_string())
        } else {
            (String::new(), String::new())
        }
    }

    /// 兼容旧接口：返回当前选中行的单行展示文本（标签 + 值）。
    pub fn row_text(&self, settings: &Settings, eff_radius: i32, row: usize) -> String {
        let (label, value) = self.row_layout(settings, eff_radius, row);
        let pad = 14usize.saturating_sub(visual_width(&label));
        format!("{}{}: {}", label, " ".repeat(pad), value)
    }

    /// 左右键改值；返回是否改了需要保存的设置。
    pub fn adjust(&mut self, settings: &mut Settings, dir: i32) -> bool {
        if self.capturing || dir == 0 {
            return false;
        }
        let dir = dir.signum();
        if self.selected >= PARAM_ROWS {
            return false;
        }
        let changed = match self.selected {
            0 => {
                let i = FOG_CURVES.iter().position(|&c| c == settings.fog_curve).unwrap_or(0);
                let next = (i as i32 + dir).rem_euclid(FOG_CURVES.len() as i32) as usize;
                settings.fog_curve = FOG_CURVES[next];
                true
            }
            1 => {
                settings.fog_d_max = (settings.fog_d_max + dir as f32 * 2.0).clamp(4.0, 64.0);
                true
            }
            2 | 3 => {
                let c = if self.selected == 2 { &mut settings.fog_near } else { &mut settings.fog_far };
                for v in c.iter_mut() {
                    *v = (*v as i32 + dir * 8).clamp(0, 255) as u8;
                }
                true
            }
            4 => {
                settings.fog_sigma_max =
                    ((settings.fog_sigma_max + dir as f32 * 0.5) * 2.0).round() / 2.0;
                settings.fog_sigma_max = settings.fog_sigma_max.clamp(0.0, 8.0);
                true
            }
            5 => {
                settings.load_radius = (settings.load_radius + dir).clamp(1, 8);
                true
            }
            6 => {
                let i = GUI_SCALES.iter().position(|&s| s == settings.gui_scale).unwrap_or(1);
                let next = (i as i32 + dir).rem_euclid(GUI_SCALES.len() as i32) as usize;
                settings.gui_scale = GUI_SCALES[next];
                true
            }
            7 => {
                settings.language = settings.language.toggle();
                true
            }
            8 => {
                settings.auto_step = !settings.auto_step;
                true
            }
            9 => {
                settings.plane_only = !settings.plane_only;
                true
            }
            10 => {
                settings.world_brightness = Settings::clamp_world_brightness(
                    ((settings.world_brightness * 100.0).round() + dir as f32 * 10.0) / 100.0,
                );
                true
            }
            11 => {
                settings.zoom_px = Settings::zoom_step(settings.zoom_px, dir);
                true
            }
            _ => false,
        };
        if changed {
            self.message = Some(FootKey::Saved);
        }
        changed
    }

    /// 上下键移动选中行。
    pub fn move_selection(&mut self, dir: i32) {
        if self.capturing {
            return;
        }
        self.selected = (self.selected as i32 + dir.signum())
            .rem_euclid(ROW_COUNT as i32) as usize;
    }

    /// 键盘事件处理：返回 `(consumed, settings_changed)`；`key` 为规范键名（如 `KeyW`/`F5`），
    /// `Escape` 由调用方先行处理，不传到这里。
    pub fn handle_key(&mut self, settings: &mut Settings, key: &str) -> (bool, bool) {
        if self.capturing {
            self.capturing = false;
            let id = BindingId::ALL[self.selected - PARAM_ROWS];
            let ok = settings.bind(id, key);
            if ok {
                self.message = Some(FootKey::Bound);
                return (true, true);
            }
            self.message = Some(FootKey::Conflict);
            return (true, false);
        }
        match key {
            "ArrowUp" => {
                self.move_selection(-1);
                (true, false)
            }
            "ArrowDown" => {
                self.move_selection(1);
                (true, false)
            }
            "ArrowLeft" => (true, self.adjust(settings, -1)),
            "ArrowRight" => (true, self.adjust(settings, 1)),
            "Enter" | "NumpadEnter" if self.selected >= PARAM_ROWS => {
                self.capturing = true;
                self.message = Some(FootKey::Press);
                (true, false)
            }
            _ => (true, false),
        }
    }

    /// 鼠标命中测试：返回 `(row, dir)`，dir=-1 左箭头、+1 右箭头、0 行中间；
    /// 面板外返回 `None`。
    pub fn hit_test(
        &self,
        width: u32,
        height: u32,
        settings: &Settings,
        eff_radius: i32,
        px: u32,
        py: u32,
    ) -> Option<(usize, i32)> {
        let _ = eff_radius;
        let geo = Self::panel_geometry(width, height, settings);
        if px < geo.x0 || px >= geo.x0 + geo.panel_w
            || py < geo.row_y0 || py >= geo.row_y0 + geo.row_h * VISIBLE_ROWS as u32
        {
            return None;
        }
        let visible = ((py - geo.row_y0) / geo.row_h) as usize;
        if visible >= VISIBLE_ROWS {
            return None;
        }
        let row = self.scroll_offset() + visible;
        if row >= ROW_COUNT {
            return None;
        }
        let dir = if px >= geo.left_arrow_x0 && px < geo.left_arrow_x0 + geo.arrow_w {
            -1
        } else if px >= geo.right_arrow_x0 && px < geo.right_arrow_x0 + geo.arrow_w {
            1
        } else {
            0
        };
        Some((row, dir))
    }

    /// 鼠标点击处理：返回 `(consumed, settings_changed)`。
    /// 参数行点左右箭头调值，点中间仅选中；绑定行点中间进入按键捕获。
    /// `gui_scale` 用于按当前 GUI 缩放命中面板（与绘制一致）。
    pub fn handle_click(
        &mut self,
        settings: &mut Settings,
        eff_radius: i32,
        width: u32,
        height: u32,
        px: u32,
        py: u32,
        gui_scale: crate::settings::GuiScale,
    ) -> (bool, bool) {
        let scale_settings = Settings { gui_scale, ..settings.clone() };
        let Some((row, dir)) = self.hit_test(width, height, &scale_settings, eff_radius, px, py) else {
            return (false, false);
        };
        if self.capturing {
            return (true, false);
        }
        self.selected = row;
        if row < PARAM_ROWS {
            if dir != 0 {
                (true, self.adjust(settings, dir))
            } else {
                (true, false)
            }
        } else if dir == 0 {
            self.capturing = true;
            self.message = Some(FootKey::Press);
            (true, false)
        } else {
            (true, false)
        }
    }

    /// 在 CPU 帧缓冲上绘制设置菜单（覆盖在世界之上）。
    pub fn draw(
        &self,
        buf: &mut [u8],
        width: u32,
        height: u32,
        settings: &Settings,
        eff_radius: i32,
    ) {
        let geo = Self::panel_geometry(width, height, settings);
        let px = geo.scale;
        fill_rect(buf, width, height, geo.x0, geo.y0, geo.panel_w, geo.panel_h, [18, 20, 26], 0.94);
        border_rect(buf, width, height, geo.x0, geo.y0, geo.panel_w, geo.panel_h, [215, 190, 130]);

        draw_text(
            buf, width, height, geo.label_x, geo.y0 + 8,
            i18n::header(settings.language), px, [255, 225, 150],
        );
        let scroll = self.scroll_offset();
        for i in 0..VISIBLE_ROWS {
            let row = scroll + i;
            if row >= ROW_COUNT {
                break;
            }
            let ry = geo.row_y(i);
            let sel = row == self.selected;
            if sel {
                fill_rect(
                    buf, width, height,
                    geo.x0 + 6, ry.saturating_sub(2),
                    geo.panel_w.saturating_sub(12), geo.row_h.saturating_sub(2),
                    [60, 90, 70], 0.75,
                );
            }
            let (label, value) = self.row_layout(settings, eff_radius, row);
            let color = if sel { [255, 240, 160] } else { [220, 222, 218] };
            let arrow_color = if sel { [255, 225, 150] } else { [170, 178, 170] };
            let label_max = (geo.left_arrow_x0.saturating_sub(geo.label_x) / (6 * px.max(1))).max(1) as usize;
            let value_max = (geo.right_arrow_x0.saturating_sub(geo.left_arrow_x0 + geo.arrow_w) / (6 * px.max(1))).max(1) as usize;
            let label_text = clamp_visual(&label, label_max);
            let label_y = ry + (geo.row_h.saturating_sub(12 * px) / 2);
            draw_text(buf, width, height, geo.label_x, label_y, &label_text, px, color);
            draw_text(buf, width, height, geo.left_arrow_x0 + 2, ry, "<", px, arrow_color);
            let val_text = clamp_visual(&value, value_max);
            let val_w = (visual_width(&val_text) * 6 * px as usize) as u32;
            let val_slot = geo.right_arrow_x0.saturating_sub(geo.left_arrow_x0 + geo.arrow_w);
            let val_x = geo.left_arrow_x0 + geo.arrow_w + val_slot.saturating_sub(val_w) / 2;
            draw_text(buf, width, height, val_x, label_y, &val_text, px, color);
            draw_text(buf, width, height, geo.right_arrow_x0 + 2, ry, ">", px, arrow_color);
        }
        let foot = geo.y0 + geo.panel_h - FOOTER_H + 6;
        let foot_key = if let Some(k) = self.message {
            k
        } else if self.capturing {
            FootKey::Press
        } else {
            FootKey::Close
        };
        draw_text(buf, width, height, geo.label_x, foot, i18n::foot(settings.language, foot_key), px, [255, 150, 120]);
        let indicator = format!("{}/{}", scroll + 1, ROW_COUNT);
        let ind_w = visual_width(&indicator) * 6 * px as usize;
        let ind_x = (geo.x0 + geo.panel_w).saturating_sub(ROW_PAD_X + ind_w as u32);
        draw_text(buf, width, height, ind_x, foot, &indicator, px, [170, 178, 170]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit_arrow(
        ui: &SettingsUi,
        settings: &Settings,
        w: u32,
        h: u32,
        row: usize,
        dir: i32,
    ) -> (u32, u32) {
        let geo = SettingsUi::panel_geometry(w, h, settings);
        let visible = row - ui.scroll_offset();
        let y = geo.row_y(visible) + geo.row_h / 2;
        let x = if dir < 0 {
            geo.left_arrow_x0 + geo.arrow_w / 2
        } else if dir > 0 {
            geo.right_arrow_x0 + geo.arrow_w / 2
        } else {
            geo.left_arrow_x0 + geo.arrow_w + 20
        };
        (x, y)
    }

    #[test]
    fn row_count_and_labels_cover_all_settings() {
        assert_eq!(PARAM_ROWS, 12);
        assert_eq!(ROW_COUNT, 12 + BindingId::ALL.len());
        assert_eq!(ROW_COUNT, 30);
        let s = Settings { language: Language::En, ..Settings::default() };
        let ui = SettingsUi::default();
        assert_eq!(ui.row_layout(&s, 2, 0), ("FOG CURVE".into(), "Quad".into()));
        assert_eq!(ui.row_layout(&s, 5, 5), ("LOAD RADIUS".into(), "5×16 BLOCKS".into()));
        assert_eq!(ui.row_layout(&s, 2, 7), ("LANGUAGE".into(), "EN".into()));
        assert_eq!(ui.row_layout(&s, 2, 8), ("AUTO STEP".into(), "ON".into()));
        assert_eq!(ui.row_layout(&s, 2, 9), ("PLANE ONLY".into(), "ON".into()));
        assert_eq!(ui.row_layout(&s, 2, 10), ("WORLD BRIGHT".into(), "100%".into()));
        assert_eq!(ui.row_layout(&s, 2, 11), ("ZOOM".into(), "48PX".into()));
        assert_eq!(ui.row_layout(&s, 2, 12).0, "MOVE_UP");
        assert_eq!(ui.row_layout(&s, 2, 12).1, "KeyW");
        for row in 0..PARAM_ROWS {
            let (label, value) = ui.row_layout(&s, 3, row);
            assert!(!label.contains("EFF") && !value.contains("EFF"), "row {row} must not show EFF");
        }
    }

    #[test]
    fn chinese_labels_render_with_cjk_glyphs() {
        let mut s = Settings::default();
        s.language = Language::Zh;
        let ui = SettingsUi::default();
        assert_eq!(ui.row_layout(&s, 2, 7), ("界面语言".into(), "中文".into()));
        assert_eq!(ui.row_layout(&s, 2, 8), ("自动跳格".into(), "开启".into()));
        assert_eq!(ui.row_layout(&s, 5, 5), ("加载半径".into(), "5×16 个方块".into()));
        assert_eq!(ui.row_layout(&s, 2, 9), ("仅限本平面".into(), "开启".into()));
        assert_eq!(ui.row_layout(&s, 2, 10), ("世界亮度".into(), "100%".into()));
        assert_eq!(ui.row_layout(&s, 2, 11), ("缩放".into(), "48PX".into()));
        for row in 0..PARAM_ROWS {
            let text = ui.row_text(&s, 3, row);
            assert!(!text.contains("EFF"), "row {row} must not show EFF");
            for ch in text.chars().filter(|c| !c.is_ascii()) {
                assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in row {row}");
            }
        }
        // 全量中文文案遍历校验：所有 i18n 中文文案与两列参数值均有点阵字
        let all_zh = [
            i18n::SETTINGS_HEADER_ZH,
            i18n::FOOT_SAVED_ZH,
            i18n::FOOT_BOUND_ZH,
            i18n::FOOT_CONFLICT_ZH,
            i18n::FOOT_CANCELLED_ZH,
            i18n::FOOT_PRESS_ZH,
            i18n::FOOT_CLOSE_ZH,
            &i18n::window_title(Language::Zh, 48, 1.0),
        ];
        for text in all_zh {
            for ch in text.chars().filter(|c| !c.is_ascii()) {
                assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in '{text}'");
            }
        }
        for row in 0..PARAM_ROWS {
            for ch in i18n::param_label(Language::Zh, row).chars().filter(|c| !c.is_ascii()) {
                assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in zh param {row}");
            }
            for radius in [1, 3, 8] {
                let (_, value) = ui.row_layout(&s, radius, row);
                for ch in value.chars().filter(|c| !c.is_ascii()) {
                    assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in zh value {row}");
                }
            }
        }
        for id in BindingId::ALL {
            for ch in i18n::key_label(Language::Zh, id).chars().filter(|c| !c.is_ascii()) {
                assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in {:?}", id);
            }
        }
        // 中文渲染必须真的画出像素
        let mut buf = vec![0u8; 320 * 200 * 3];
        ui.draw(&mut buf, 320, 200, &s, 2);
        assert!(buf.iter().any(|&b| b != 0));
    }

    #[test]
    fn adjust_changes_fog_and_load_and_gui_and_new_options() {
        let mut s = Settings::default();
        let mut ui = SettingsUi::default();
        assert_eq!(s.fog_curve, FogCurve::Quad);
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.fog_curve, FogCurve::Linear);
        ui.selected = 5;
        assert!(ui.adjust(&mut s, 2));
        assert_eq!(s.load_radius, 3);
        ui.selected = 6;
        assert!(ui.adjust(&mut s, -1));
        assert_eq!(s.gui_scale, GuiScale::S075);
        ui.selected = 7;
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.language, Language::En);
        assert!(ui.adjust(&mut s, -1));
        assert_eq!(s.language, Language::Zh);
        ui.selected = 8;
        assert!(ui.adjust(&mut s, 1));
        assert!(!s.auto_step);
        assert!(ui.adjust(&mut s, -1));
        assert!(s.auto_step);
        ui.selected = 9;
        assert!(ui.adjust(&mut s, 1));
        assert!(!s.plane_only);
        assert!(ui.adjust(&mut s, -1));
        assert!(s.plane_only);
        ui.selected = 10;
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.world_brightness, 1.1);
        assert!(ui.adjust(&mut s, -1));
        assert_eq!(s.world_brightness, 1.0);
        for _ in 0..20 {
            ui.adjust(&mut s, -1);
        }
        assert_eq!(s.world_brightness, 0.5, "clamp lower bound");
        for _ in 0..30 {
            ui.adjust(&mut s, 1);
        }
        assert_eq!(s.world_brightness, 2.0, "clamp upper bound");
        ui.selected = 11;
        assert_eq!(s.zoom_px, 48);
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.zoom_px, 64);
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.zoom_px, 64);
        assert!(ui.adjust(&mut s, -1));
        assert_eq!(s.zoom_px, 48);
        assert!(ui.adjust(&mut s, -1));
        assert_eq!(s.zoom_px, 32);
    }

    #[test]
    fn hit_test_and_handle_click_drive_two_column_mouse_ui() {
        let mut s = Settings::default();
        let mut ui = SettingsUi::default();
        let (w, h) = (960, 576);
        let gui_scale = s.gui_scale;
        assert_eq!(ui.hit_test(w, h, &s, 3, 0, 0), None);
        let (x, y) = hit_arrow(&ui, &s, w, h, 11, 1);
        assert_eq!(ui.hit_test(w, h, &s, 3, x, y), Some((11, 1)));
        assert_eq!(ui.handle_click(&mut s, 3, w, h, x, y, gui_scale), (true, true));
        assert_eq!(s.zoom_px, 64);
        assert_eq!(ui.selected, 11);
        let (x, y) = hit_arrow(&ui, &s, w, h, 11, -1);
        assert_eq!(ui.handle_click(&mut s, 3, w, h, x, y, gui_scale), (true, true));
        assert_eq!(s.zoom_px, 48);
        // 点参数行中间只选中，不调值
        let (x, y) = hit_arrow(&ui, &s, w, h, 11, 0);
        assert_eq!(ui.hit_test(w, h, &s, 3, x, y), Some((11, 0)));
        assert_eq!(ui.handle_click(&mut s, 3, w, h, x, y, gui_scale), (true, false));
        assert_eq!(s.zoom_px, 48);
        // 点绑定行中间进入按键捕获
        let (x, y) = hit_arrow(&ui, &s, w, h, PARAM_ROWS, 0);
        assert_eq!(ui.hit_test(w, h, &s, 3, x, y), Some((PARAM_ROWS, 0)));
        assert_eq!(ui.handle_click(&mut s, 3, w, h, x, y, gui_scale), (true, false));
        assert!(ui.capturing);
        assert_eq!(ui.handle_key(&mut s, "KeyZ"), (true, true));
        assert_eq!(s.key_of(BindingId::MoveUp), "KeyZ");
        // 滚动后的行号命中正确
        ui.selected = ROW_COUNT - 1;
        let (x, y) = hit_arrow(&ui, &s, w, h, ui.selected, 0);
        assert_eq!(ui.hit_test(w, h, &s, 3, x, y), Some((ROW_COUNT - 1, 0)));
    }

    #[test]
    fn two_column_layout_adapts_to_gui_scale_without_overlap() {
        for scale in [GuiScale::S075, GuiScale::S100, GuiScale::S125, GuiScale::S150, GuiScale::S200] {
            let mut s = Settings { gui_scale: scale, ..Settings::default() };
            for lang in [Language::Zh, Language::En] {
                s.language = lang;
                let geo = SettingsUi::panel_geometry(960, 576, &s);
                assert!(geo.x0 >= 8 && geo.x0 + geo.panel_w <= 960 - 8);
                assert!(geo.y0 >= 8 && geo.y0 + geo.panel_h <= 576 - 8);
                assert!(geo.label_x + 200 < geo.left_arrow_x0, "label column must not overlap arrows");
                assert!(geo.right_arrow_x0 + geo.arrow_w <= geo.x0 + geo.panel_w - ROW_PAD_X);
                let ui = SettingsUi::default();
                let mut buf = vec![0u8; 960 * 576 * 3];
                ui.draw(&mut buf, 960, 576, &s, 3);
                assert!(buf.iter().any(|&b| b != 0));
            }
        }
    }

    #[test]
    fn capture_binds_key_and_rejects_conflict() {
        let mut s = Settings::default();
        let mut ui = SettingsUi { selected: PARAM_ROWS, ..Default::default() };
        assert_eq!(ui.handle_key(&mut s, "Enter"), (true, false));
        assert!(ui.capturing);
        assert_eq!(ui.handle_key(&mut s, "KeyZ"), (true, true));
        assert_eq!(s.key_of(BindingId::MoveUp), "KeyZ");
        assert!(!ui.capturing);
        assert_eq!(ui.handle_key(&mut s, "Enter"), (true, false));
        assert_eq!(ui.handle_key(&mut s, "Escape"), (true, false));
        assert_eq!(s.key_of(BindingId::MoveUp), "KeyZ");
    }

    #[test]
    fn draw_settings_paints_panel_without_panic() {
        let mut buf = vec![0u8; 320 * 200 * 3];
        let s = Settings::default();
        let ui = SettingsUi::default();
        ui.draw(&mut buf, 320, 200, &s, 2);
        assert!(buf.iter().any(|&b| b != 0));
    }
}
