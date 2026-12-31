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

/// 总行数：11 个参数行 + 22 个绑定行。
pub const ROW_COUNT: usize = 11 + BindingId::ALL.len();
pub const PARAM_ROWS: usize = 11;
const VISIBLE_ROWS: usize = 14;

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

impl SettingsUi {
    /// 返回当前选中行的展示文本（标签 + 值），按 `settings.language` 本地化。
    pub fn row_text(&self, settings: &Settings, eff_radius: i32, row: usize) -> String {
        let lang = settings.language;
        if row < PARAM_ROWS {
            let (label, value) = match row {
                0 => (i18n::param_label(lang, row), settings.fog_curve.name().to_string()),
                1 => (i18n::param_label(lang, row), format!("{}", settings.fog_d_max.round() as i32)),
                2 => (
                    i18n::param_label(lang, row),
                    format!("{},{},{}", settings.fog_near[0], settings.fog_near[1], settings.fog_near[2]),
                ),
                3 => (
                    i18n::param_label(lang, row),
                    format!("{},{},{}", settings.fog_far[0], settings.fog_far[1], settings.fog_far[2]),
                ),
                4 => (i18n::param_label(lang, row), format!("{}", settings.fog_sigma_max)),
                5 => (
                    i18n::param_label(lang, row),
                    match lang {
                        Language::Zh => format!("{} 个方块", eff_radius),
                        Language::En => format!("{} BLOCKS", eff_radius),
                    },
                ),
                6 => (i18n::param_label(lang, row), format!("{:.2}X", settings.gui_scale.factor())),
                7 => (
                    i18n::param_label(lang, row),
                    match settings.language {
                        Language::Zh => "中文".to_string(),
                        Language::En => "EN".to_string(),
                    },
                ),
                8 => (i18n::param_label(lang, row), i18n::on_off(lang, settings.auto_step).to_string()),
                9 => (i18n::param_label(lang, row), i18n::on_off(lang, settings.plane_only).to_string()),
                10 => (
                    i18n::param_label(lang, row),
                    format!("{}%", (settings.world_brightness * 100.0).round() as i32),
                ),
                _ => unreachable!(),
            };
            // 中文 12px 比英文 5px 宽，标签列按视觉宽度补空格对齐
            let label_w = label.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>();
            let pad = 14usize.saturating_sub(label_w);
            format!("{}{}: {}", label, " ".repeat(pad), value)
        } else {
            let id = BindingId::ALL[row - PARAM_ROWS];
            let label = i18n::key_label(lang, id);
            let label_w = label.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum::<usize>();
            let pad = 14usize.saturating_sub(label_w);
            format!("{}{}: {}", label, " ".repeat(pad), settings.key_of(id))
        }
    }

    /// 左右键改值；返回是否改了需要保存的设置。
    pub fn adjust(&mut self, settings: &mut Settings, dir: i32) -> bool {
        if self.capturing || dir == 0 {
            return false;
        }
        let dir = dir.signum();
        let changed = if self.selected < PARAM_ROWS {
            match self.selected {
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
                _ => false,
            }
        } else {
            false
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
            let ok = if id == BindingId::ScrollZoom {
                settings.bindings.scroll_zoom = key.to_string();
                true
            } else {
                settings.bind(id, key)
            };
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
            "ArrowLeft" => (true, self.adjust(settings, -1) || {
                if self.selected >= PARAM_ROWS
                    && BindingId::ALL[self.selected - PARAM_ROWS] == BindingId::ScrollZoom
                {
                    settings.bindings.scroll_zoom = "ScrollDown".to_string();
                    true
                } else { false }
            }),
            "ArrowRight" => (true, self.adjust(settings, 1) || {
                if self.selected >= PARAM_ROWS
                    && BindingId::ALL[self.selected - PARAM_ROWS] == BindingId::ScrollZoom
                {
                    settings.bindings.scroll_zoom = "ScrollUp".to_string();
                    true
                } else { false }
            }),
            "Enter" | "NumpadEnter" if self.selected >= PARAM_ROWS => {
                self.capturing = true;
                self.message = Some(FootKey::Press);
                (true, false)
            }
            _ => (true, false),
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
        let px = match settings.gui_scale {
            GuiScale::S075 => 2,
            GuiScale::S100 | GuiScale::S125 => 2,
            GuiScale::S150 | GuiScale::S200 => 3,
        };
        let line_h = (12 * px + 6).max(7 * px + 6);
        let panel_w = (58 * 6 * px + 24).min(width.saturating_sub(16));
        let panel_h = (line_h * (VISIBLE_ROWS + 3) as u32 + 16).min(height.saturating_sub(16));
        let x0 = width.saturating_sub(panel_w) / 2;
        let y0 = height.saturating_sub(panel_h) / 2;
        fill_rect(buf, width, height, x0, y0, panel_w, panel_h, [18, 20, 26], 0.92);
        border_rect(buf, width, height, x0, y0, panel_w, panel_h, [215, 190, 130]);

        let tx = x0 + 12;
        draw_text(
            buf, width, height, tx, y0 + 8,
            i18n::header(settings.language), px, [255, 225, 150],
        );
        let scroll = self.selected.saturating_sub(VISIBLE_ROWS - 2).min(ROW_COUNT - VISIBLE_ROWS);
        for i in 0..VISIBLE_ROWS {
            let row = scroll + i;
            if row >= ROW_COUNT {
                break;
            }
            let ry = y0 + 8 + line_h + i as u32 * line_h;
            let sel = row == self.selected;
            if sel {
                fill_rect(buf, width, height, tx - 4, ry - 2, panel_w - 16, line_h - 2, [60, 90, 70], 0.75);
            }
            let text = self.row_text(settings, eff_radius, row);
            let color = if sel { [255, 240, 160] } else { [220, 222, 218] };
            draw_text(buf, width, height, tx, ry, &text, px, color);
        }
        let foot = y0 + panel_h - line_h;
        let foot_key = if let Some(k) = self.message {
            k
        } else if self.capturing {
            FootKey::Press
        } else {
            FootKey::Close
        };
        draw_text(buf, width, height, tx, foot, i18n::foot(settings.language, foot_key), px, [255, 150, 120]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_count_and_labels_cover_all_settings() {
        assert_eq!(PARAM_ROWS, 11);
        assert_eq!(ROW_COUNT, 11 + BindingId::ALL.len());
        assert_eq!(ROW_COUNT, 33);
        let s = Settings { language: Language::En, ..Settings::default() };
        let ui = SettingsUi::default();
        assert_eq!(ui.row_text(&s, 2, 0), "FOG CURVE     : Linear");
        assert_eq!(ui.row_text(&s, 5, 5), "LOAD RADIUS   : 5 BLOCKS");
        assert_eq!(ui.row_text(&s, 2, 7), "LANGUAGE      : EN");
        assert_eq!(ui.row_text(&s, 2, 8), "AUTO STEP     : ON");
        assert_eq!(ui.row_text(&s, 2, 9), "PLANE ONLY    : ON");
        assert_eq!(ui.row_text(&s, 2, 10), "WORLD BRIGHT  : 100%");
        assert!(ui.row_text(&s, 2, 11).starts_with("MOVE_UP"));
        for row in 0..PARAM_ROWS {
            assert!(!ui.row_text(&s, 3, row).contains("EFF"), "row {row} must not show EFF");
        }
    }

    #[test]
    fn chinese_labels_render_with_cjk_glyphs() {
        let mut s = Settings::default();
        s.language = Language::Zh;
        let ui = SettingsUi::default();
        let row = ui.row_text(&s, 2, 7);
        assert!(row.contains("语言") && row.contains("中文"), "{row}");
        assert!(row.contains("自动跳格") || ui.row_text(&s, 2, 8).contains("自动跳格"));
        assert_eq!(ui.row_text(&s, 5, 5), "加载半径      : 5 个方块");
        assert_eq!(ui.row_text(&s, 2, 9), "仅限本平面    : 开启");
        assert_eq!(ui.row_text(&s, 2, 10), "世界亮度      : 100%");
        for row in 0..PARAM_ROWS {
            let text = ui.row_text(&s, 3, row);
            assert!(!text.contains("EFF"), "row {row} must not show EFF");
            for ch in text.chars().filter(|c| !c.is_ascii()) {
                assert!(cjk_glyph(ch).is_some(), "missing glyph for '{ch}' in row {row}");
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
        assert_eq!(s.fog_curve, FogCurve::Linear);
        assert!(ui.adjust(&mut s, 1));
        assert_eq!(s.fog_curve, FogCurve::Log);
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
