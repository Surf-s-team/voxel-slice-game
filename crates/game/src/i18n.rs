//! 界面文案中英双语表：设置菜单、窗口标题与操作提示共用。
//! 中文字符由内置 12×12 点阵字库绘制，英文沿用 5×7 ASCII 字库。

use crate::settings::{BindingId, Language};

pub const SETTINGS_HEADER_ZH: &str = "设置  方向键:选择/修改  回车:绑定  ESC:关闭";

pub const SETTINGS_HEADER_EN: &str = "SETTINGS  ARROWS:SELECT/CHANGE  ENTER:BIND  ESC:CLOSE";
pub const FOOT_SAVED_EN: &str = "SAVED";
pub const FOOT_SAVED_ZH: &str = "已保存";
pub const FOOT_BOUND_EN: &str = "KEY BOUND";
pub const FOOT_BOUND_ZH: &str = "按键已绑定";
pub const FOOT_CONFLICT_EN: &str = "CONFLICT! ESC FIXED";
pub const FOOT_CONFLICT_ZH: &str = "冲突! ESC 为固定键";
pub const FOOT_CANCELLED_EN: &str = "CANCELLED";
pub const FOOT_CANCELLED_ZH: &str = "已取消";
pub const FOOT_PRESS_EN: &str = "PRESS A NEW KEY";
pub const FOOT_PRESS_ZH: &str = "请按新按键";
pub const FOOT_CLOSE_EN: &str = "ESC:CLOSE";
pub const FOOT_CLOSE_ZH: &str = "ESC:关闭";

pub fn foot(lang: Language, key: FootKey) -> &'static str {
    match lang {
        Language::Zh => match key {
            FootKey::Saved => FOOT_SAVED_ZH,
            FootKey::Bound => FOOT_BOUND_ZH,
            FootKey::Conflict => FOOT_CONFLICT_ZH,
            FootKey::Cancelled => FOOT_CANCELLED_ZH,
            FootKey::Press => FOOT_PRESS_ZH,
            FootKey::Close => FOOT_CLOSE_ZH,
        },
        Language::En => match key {
            FootKey::Saved => FOOT_SAVED_EN,
            FootKey::Bound => FOOT_BOUND_EN,
            FootKey::Conflict => FOOT_CONFLICT_EN,
            FootKey::Cancelled => FOOT_CANCELLED_EN,
            FootKey::Press => FOOT_PRESS_EN,
            FootKey::Close => FOOT_CLOSE_EN,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FootKey {
    Saved,
    Bound,
    Conflict,
    Cancelled,
    Press,
    Close,
}

pub fn header(lang: Language) -> &'static str {
    match lang {
        Language::Zh => SETTINGS_HEADER_ZH,
        Language::En => SETTINGS_HEADER_EN,
    }
}

/// 参数行标签（按 settings_ui 的行号顺序）。
pub fn param_label(lang: Language, row: usize) -> &'static str {
    match lang {
        Language::Zh => match row {
            0 => "雾化曲线",
            1 => "雾化深度",
            2 => "近雾颜色",
            3 => "远雾颜色",
            4 => "雾化模糊",
            5 => "加载半径",
            6 => "界面缩放",
            7 => "界面语言",
            8 => "自动跳格",
            9 => "仅限本平面",
            10 => "世界亮度",
            _ => "",
        },
        Language::En => match row {
            0 => "FOG CURVE",
            1 => "FOG D MAX",
            2 => "FOG NEAR",
            3 => "FOG FAR",
            4 => "FOG BLUR",
            5 => "LOAD RADIUS",
            6 => "GUI SCALE",
            7 => "LANGUAGE",
            8 => "AUTO STEP",
            9 => "PLANE ONLY",
            10 => "WORLD BRIGHT",
            _ => "",
        },
    }
}

pub fn on_off(lang: Language, on: bool) -> &'static str {
    match (lang, on) {
        (Language::Zh, true) => "开启",
        (Language::Zh, false) => "关闭",
        (Language::En, true) => "ON",
        (Language::En, false) => "OFF",
    }
}

pub fn key_label(lang: Language, id: BindingId) -> &'static str {
    match lang {
        Language::En => match id {
            BindingId::MoveUp => "MOVE_UP",
            BindingId::MoveDown => "MOVE_DOWN",
            BindingId::MoveLeft => "MOVE_LEFT",
            BindingId::MoveRight => "MOVE_RIGHT",
            BindingId::Jump => "JUMP",
            BindingId::Interact => "INTERACT",
            BindingId::Mine => "MINE",
            BindingId::Place => "PLACE",
            BindingId::ToggleSliceMode => "TOGGLE_SLICE_MODE",
            BindingId::RotateFacing => "ROTATE_FACING",
            BindingId::SliceUp => "SLICE_UP",
            BindingId::SliceDown => "SLICE_DOWN",
            BindingId::SelectPrev => "SELECT_PREV",
            BindingId::SelectNext => "SELECT_NEXT",
            BindingId::Inventory => "INVENTORY",
            BindingId::Pause => "PAUSE",
            BindingId::Save => "SAVE",
            BindingId::Load => "LOAD",
            BindingId::ZoomReset => "ZOOM_RESET",
            BindingId::ZoomIn => "ZOOM_IN",
            BindingId::ZoomOut => "ZOOM_OUT",
            BindingId::ScrollZoom => "SCROLL_ZOOM",
        },
        Language::Zh => match id {
            BindingId::MoveUp => "向前",
            BindingId::MoveDown => "向后",
            BindingId::MoveLeft => "向左",
            BindingId::MoveRight => "向右",
            BindingId::Jump => "跳跃",
            BindingId::Interact => "互动",
            BindingId::Mine => "挖掘",
            BindingId::Place => "放置",
            BindingId::ToggleSliceMode => "切换视图",
            BindingId::RotateFacing => "旋转朝向",
            BindingId::SliceUp => "剖切上",
            BindingId::SliceDown => "剖切下",
            BindingId::SelectPrev => "上一物品",
            BindingId::SelectNext => "下一物品",
            BindingId::Inventory => "背包",
            BindingId::Pause => "暂停",
            BindingId::Save => "保存",
            BindingId::Load => "读取",
            BindingId::ZoomReset => "重置缩放",
            BindingId::ZoomIn => "放大",
            BindingId::ZoomOut => "缩小",
            BindingId::ScrollZoom => "滚轮缩放",
        },
    }
}

pub fn window_title(lang: Language, tile_px: u32, gui_scale: f32) -> String {
    let zoom = tile_px as f32 / 16.0;
    match lang {
        Language::Zh => format!(
            "体素切片 - 俯视/侧视投影 | 缩放 {:.2}x ({}px/格) | GUI {:.2}x | Tab 切换视图, R 旋转, +/- 或滚轮缩放, F10 重置, Esc 设置",
            zoom, tile_px, gui_scale
        ),
        Language::En => format!(
            "Voxel Slice - Top-Down/Side Projection | Zoom {:.2}x ({}px/tile) | GUI {:.2}x | Tab view, R rotate, +/- or wheel zoom, F10 reset, Esc settings",
            zoom, tile_px, gui_scale
        ),
    }
}
