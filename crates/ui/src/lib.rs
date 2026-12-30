//! UI 布局描述（桌面 / 移动双布局）。纯数据，渲染器按布局绘制。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutKind {
    Desktop,
    Mobile,
}

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct HudLayout {
    pub kind: LayoutKind,
    pub hotbar: Rect,
    pub mode_indicator: Rect,
    pub touch_controls: Option<Rect>,
}

pub fn compute_hud(viewport_w: f32, viewport_h: f32, touch: bool) -> HudLayout {
    if touch {
        HudLayout {
            kind: LayoutKind::Mobile,
            hotbar: Rect { x: 8.0, y: viewport_h - 64.0, w: viewport_w - 16.0, h: 56.0 },
            mode_indicator: Rect { x: viewport_w - 130.0, y: 12.0, w: 118.0, h: 36.0 },
            touch_controls: Some(Rect { x: 12.0, y: viewport_h - 200.0, w: 120.0, h: 120.0 }),
        }
    } else {
        HudLayout {
            kind: LayoutKind::Desktop,
            hotbar: Rect {
                x: (viewport_w - 480.0).max(8.0) * 0.5,
                y: viewport_h - 60.0,
                w: 480.0,
                h: 48.0,
            },
            mode_indicator: Rect { x: viewport_w - 180.0, y: 12.0, w: 164.0, h: 36.0 },
            touch_controls: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mobile_has_touch_controls() {
        let h = compute_hud(390.0, 844.0, true);
        assert_eq!(h.kind, LayoutKind::Mobile);
        assert!(h.touch_controls.is_some());
        assert!(h.hotbar.y > 0.0 && h.hotbar.y < 844.0);
    }
    #[test]
    fn desktop_hotbar_centered() {
        let h = compute_hud(1280.0, 720.0, false);
        assert_eq!(h.kind, LayoutKind::Desktop);
        assert!(h.touch_controls.is_none());
        assert!((h.hotbar.x + h.hotbar.w / 2.0 - 640.0).abs() < 0.01);
    }
}

