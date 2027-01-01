//! 设置模块：雾化参数、GUI 缩放、加载半径、语言、自动跳格、平面操作、昼夜与亮度调节及按键绑定的持久化（settings.toml）。
//! 零新依赖：手写极简 TOML 解析/序列化。

use std::path::Path;

/// D3：世界缩放固定 3 档（px/格），默认取中间档 48。
pub const ZOOM_LEVELS: [u32; 3] = [32, 48, 64];
pub const DEFAULT_ZOOM_PX: u32 = 48;
const DEFAULT_FOG_D_MAX: f32 = 48.0;
const DEFAULT_FOG_SIGMA_MAX: f32 = 1.5;
const DEFAULT_LOAD_RADIUS: i32 = 2;
pub const DEFAULT_WORLD_BRIGHTNESS: f32 = 1.0;
pub const WORLD_BRIGHTNESS_MIN: f32 = 0.5;
pub const WORLD_BRIGHTNESS_MAX: f32 = 2.0;

/// 雾化深度曲线：线性 / 对数 / 二次。
/// 第十一轮批 4 去重：定义只在 `render_wgpu::FogCurve`，这里复用同一类型，避免两份枚举漂移。
pub use render_wgpu::FogCurve;

/// GUI 独立缩放档位（只影响 HUD/背包，与世界 tile_px 无关）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiScale {
    S075,
    S100,
    S125,
    S150,
    S200,
}

impl Default for GuiScale {
    fn default() -> Self {
        Self::S100
    }
}

impl GuiScale {
    pub fn factor(self) -> f32 {
        match self {
            Self::S075 => 0.75,
            Self::S100 => 1.0,
            Self::S125 => 1.25,
            Self::S150 => 1.5,
            Self::S200 => 2.0,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "s075" | "0.75" | "0.75x" => Some(Self::S075),
            "s100" | "1.0" | "1.0x" | "1" => Some(Self::S100),
            "s125" | "1.25" | "1.25x" => Some(Self::S125),
            "s150" | "1.5" | "1.5x" => Some(Self::S150),
            "s200" | "2.0" | "2.0x" | "2" => Some(Self::S200),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::S075 => "S075",
            Self::S100 => "S100",
            Self::S125 => "S125",
            Self::S150 => "S150",
            Self::S200 => "S200",
        }
    }
}

/// 界面语言：中文 / 英文。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Zh,
    En,
}

impl Default for Language {
    fn default() -> Self {
        Self::Zh
    }
}

impl Language {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "zh" | "zh-cn" | "cn" | "中文" => Some(Self::Zh),
            "en" | "en-us" | "english" => Some(Self::En),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Zh => "zh",
            Self::En => "en",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Zh => Self::En,
            Self::En => Self::Zh,
        }
    }
}

/// 可重新绑定的动作 ID：覆盖全部 `platform::Action` 与系统动作。
/// `Escape` 固定为设置菜单开关，不在此列表，也不允许绑定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BindingId {
    MoveUp,
    MoveDown,
    MoveLeft,
    MoveRight,
    Jump,
    Interact,
    Mine,
    Place,
    ToggleSliceMode,
    RotateFacing,
    SliceUp,
    SliceDown,
    SelectPrev,
    SelectNext,
    Inventory,
    Pause,
    Save,
    Load,
}

impl BindingId {
    /// 全部可绑定 ID（顺序即 TOML / 设置面板中的展示顺序）。
    /// D3：缩放与滚轮缩放绑定已彻底移除；滚轮固定切换快捷栏，不在绑定表中。
    pub const ALL: [Self; 18] = [
        Self::MoveUp,
        Self::MoveDown,
        Self::MoveLeft,
        Self::MoveRight,
        Self::Jump,
        Self::Interact,
        Self::Mine,
        Self::Place,
        Self::ToggleSliceMode,
        Self::RotateFacing,
        Self::SliceUp,
        Self::SliceDown,
        Self::SelectPrev,
        Self::SelectNext,
        Self::Inventory,
        Self::Pause,
        Self::Save,
        Self::Load,
    ];

    /// `settings.toml` `[bindings]` 段里的键名。
    pub fn toml_key(self) -> &'static str {
        match self {
            Self::MoveUp => "move_up",
            Self::MoveDown => "move_down",
            Self::MoveLeft => "move_left",
            Self::MoveRight => "move_right",
            Self::Jump => "jump",
            Self::Interact => "interact",
            Self::Mine => "mine",
            Self::Place => "place",
            Self::ToggleSliceMode => "toggle_slice_mode",
            Self::RotateFacing => "rotate_facing",
            Self::SliceUp => "slice_up",
            Self::SliceDown => "slice_down",
            Self::SelectPrev => "select_prev",
            Self::SelectNext => "select_next",
            Self::Inventory => "inventory",
            Self::Pause => "pause",
            Self::Save => "save",
            Self::Load => "load",
        }
    }

    pub fn from_toml_key(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.toml_key() == name)
    }

    /// 该动作在 `main.rs` 中的默认按键（winit `KeyCode` 命名）。
    pub fn default_key(self) -> &'static str {
        match self {
            Self::MoveUp => "KeyW",
            Self::MoveDown => "KeyS",
            Self::MoveLeft => "KeyA",
            Self::MoveRight => "KeyD",
            Self::Jump => "Space",
            Self::Interact => "KeyC",
            Self::Mine => "KeyF",
            Self::Place => "KeyG",
            Self::ToggleSliceMode => "Tab",
            Self::RotateFacing => "KeyR",
            // `[` / `]` 对应旧版上下剖切，现已废弃但仍保留可绑定槽位
            Self::SliceUp => "BracketRight",
            Self::SliceDown => "BracketLeft",
            Self::SelectPrev => "KeyQ",
            Self::SelectNext => "KeyE",
            Self::Inventory => "KeyI",
            Self::Pause => "KeyP",
            Self::Save => "F5",
            Self::Load => "F9",
        }
    }

    /// 同一个动作在当前 `main.rs` 中接受的等价键（供接线时复用，主绑定仍取 `Bindings`）。
    pub fn legacy_aliases(self) -> &'static [&'static str] {
        match self {
            Self::MoveUp => &["ArrowUp"],
            Self::MoveDown => &["ArrowDown"],
            Self::MoveLeft => &["ArrowLeft"],
            Self::MoveRight => &["ArrowRight"],
            Self::Inventory => &["Escape"],
            _ => &[],
        }
    }
}

/// 全部可绑定动作的当前键位（字符串键名与 winit `KeyCode` 对齐）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings {
    pub move_up: String,
    pub move_down: String,
    pub move_left: String,
    pub move_right: String,
    pub jump: String,
    pub interact: String,
    pub mine: String,
    pub place: String,
    pub toggle_slice_mode: String,
    pub rotate_facing: String,
    pub slice_up: String,
    pub slice_down: String,
    pub select_prev: String,
    pub select_next: String,
    pub inventory: String,
    pub pause: String,
    pub save: String,
    pub load: String,
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            move_up: BindingId::MoveUp.default_key().to_string(),
            move_down: BindingId::MoveDown.default_key().to_string(),
            move_left: BindingId::MoveLeft.default_key().to_string(),
            move_right: BindingId::MoveRight.default_key().to_string(),
            jump: BindingId::Jump.default_key().to_string(),
            interact: BindingId::Interact.default_key().to_string(),
            mine: BindingId::Mine.default_key().to_string(),
            place: BindingId::Place.default_key().to_string(),
            toggle_slice_mode: BindingId::ToggleSliceMode.default_key().to_string(),
            rotate_facing: BindingId::RotateFacing.default_key().to_string(),
            slice_up: BindingId::SliceUp.default_key().to_string(),
            slice_down: BindingId::SliceDown.default_key().to_string(),
            select_prev: BindingId::SelectPrev.default_key().to_string(),
            select_next: BindingId::SelectNext.default_key().to_string(),
            inventory: BindingId::Inventory.default_key().to_string(),
            pause: BindingId::Pause.default_key().to_string(),
            save: BindingId::Save.default_key().to_string(),
            load: BindingId::Load.default_key().to_string(),
        }
    }
}

impl Bindings {
    pub fn key_of(&self, id: BindingId) -> &str {
        match id {
            BindingId::MoveUp => &self.move_up,
            BindingId::MoveDown => &self.move_down,
            BindingId::MoveLeft => &self.move_left,
            BindingId::MoveRight => &self.move_right,
            BindingId::Jump => &self.jump,
            BindingId::Interact => &self.interact,
            BindingId::Mine => &self.mine,
            BindingId::Place => &self.place,
            BindingId::ToggleSliceMode => &self.toggle_slice_mode,
            BindingId::RotateFacing => &self.rotate_facing,
            BindingId::SliceUp => &self.slice_up,
            BindingId::SliceDown => &self.slice_down,
            BindingId::SelectPrev => &self.select_prev,
            BindingId::SelectNext => &self.select_next,
            BindingId::Inventory => &self.inventory,
            BindingId::Pause => &self.pause,
            BindingId::Save => &self.save,
            BindingId::Load => &self.load,
        }
    }

    fn key_mut(&mut self, id: BindingId) -> &mut String {
        match id {
            BindingId::MoveUp => &mut self.move_up,
            BindingId::MoveDown => &mut self.move_down,
            BindingId::MoveLeft => &mut self.move_left,
            BindingId::MoveRight => &mut self.move_right,
            BindingId::Jump => &mut self.jump,
            BindingId::Interact => &mut self.interact,
            BindingId::Mine => &mut self.mine,
            BindingId::Place => &mut self.place,
            BindingId::ToggleSliceMode => &mut self.toggle_slice_mode,
            BindingId::RotateFacing => &mut self.rotate_facing,
            BindingId::SliceUp => &mut self.slice_up,
            BindingId::SliceDown => &mut self.slice_down,
            BindingId::SelectPrev => &mut self.select_prev,
            BindingId::SelectNext => &mut self.select_next,
            BindingId::Inventory => &mut self.inventory,
            BindingId::Pause => &mut self.pause,
            BindingId::Save => &mut self.save,
            BindingId::Load => &mut self.load,
        }
    }
}

/// 玩家可调设置；与 `world.sav` 解耦，单独保存在 `settings.toml`。
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub fog_curve: FogCurve,
    pub fog_d_max: f32,
    pub fog_near: [u8; 3],
    pub fog_far: [u8; 3],
    pub fog_sigma_max: f32,
    pub load_radius: i32,
    pub gui_scale: GuiScale,
    pub language: Language,
    pub zoom_px: u32,
    pub auto_step: bool,
    pub plane_only: bool,
    pub layer_outline: bool,
    pub day_night_enabled: bool,
    pub world_brightness: f32,
    pub bindings: Bindings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fog_curve: FogCurve::default(),
            fog_d_max: DEFAULT_FOG_D_MAX,
            fog_near: [170, 170, 170],
            fog_far: [205, 205, 205],
            fog_sigma_max: DEFAULT_FOG_SIGMA_MAX,
            load_radius: DEFAULT_LOAD_RADIUS,
            gui_scale: GuiScale::default(),
            language: Language::default(),
            zoom_px: DEFAULT_ZOOM_PX,
            auto_step: true,
            plane_only: true,
            layer_outline: false,
            day_night_enabled: true,
            world_brightness: DEFAULT_WORLD_BRIGHTNESS,
            bindings: Bindings::default(),
        }
    }
}

impl Settings {
    /// 将世界亮度夹到可调区间 `[0.5, 2.0]`；非有限值回落默认值。
    pub fn clamp_world_brightness(v: f32) -> f32 {
        if !v.is_finite() {
            return DEFAULT_WORLD_BRIGHTNESS;
        }
        v.clamp(WORLD_BRIGHTNESS_MIN, WORLD_BRIGHTNESS_MAX)
    }

    /// D3：把任意像素值夹到最近的设置档位 `ZOOM_LEVELS`。
    pub fn clamp_zoom_px(px: u32) -> u32 {
        ZOOM_LEVELS
            .into_iter()
            .min_by_key(|&level| (level as i64 - px as i64).abs())
            .unwrap_or(DEFAULT_ZOOM_PX)
    }

    /// D3：按档位步进缩放（dir > 0 放大，dir < 0 缩小），首尾不回绕。
    pub fn zoom_step(px: u32, dir: i32) -> u32 {
        if dir == 0 {
            return Self::clamp_zoom_px(px);
        }
        let cur = ZOOM_LEVELS
            .iter()
            .position(|&level| level == Self::clamp_zoom_px(px))
            .unwrap_or(1);
        let next = (cur as i32 + dir.signum()).clamp(0, ZOOM_LEVELS.len() as i32 - 1) as usize;
        ZOOM_LEVELS[next]
    }

    /// 查询某动作的当前键位。
    pub fn key_of(&self, id: BindingId) -> &str {
        self.bindings.key_of(id)
    }

    /// 绑定新键：与已有绑定冲突或为固定设置键 `Escape` 时拒绝，且不修改任何绑定。
    pub fn bind(&mut self, id: BindingId, key: &str) -> bool {
        let key = key.trim();
        if key.is_empty() || key == "Escape" {
            return false;
        }
        if BindingId::ALL
            .into_iter()
            .any(|other| other != id && self.bindings.key_of(other) == key)
        {
            return false;
        }
        *self.bindings.key_mut(id) = key.to_string();
        true
    }

    /// 雾化曲线 α(d)：d<=0 → 0，d>=d_max → 1；区间内按曲线插值。
    /// 与渲染层 `render_wgpu::fog_alpha_curve` 同源（单一定义，不再各写一份）。
    pub fn fog_alpha(curve: FogCurve, depth: f32, d_max: f32) -> f32 {
        render_wgpu::fog_alpha_curve(curve, depth, d_max)
    }

    /// 视野联动后的实际区块加载半径：至少 `base_radius`，且覆盖
    /// `ceil((view_half_w_cells + buffer * 16) / 16)`，最小 1；`buffer` 默认 1 区块。
    pub fn effective_load_radius(base_radius: i32, view_half_w_cells: i32, buffer: i32) -> i32 {
        let span = view_half_w_cells.max(0) + buffer.max(0) * 16 + 15;
        let needed = span / 16;
        base_radius.max(needed).max(1)
    }
}

/// 默认缓冲 1 区块的便捷入口：`settings::effective_load_radius(base, half_w)`。
/// Rust 函数本身不支持默认参数，因此提供 2 参重载，与带 `buffer: i32 = 1` 的 D4 语义一致。
pub fn effective_load_radius(base_radius: i32, view_half_w_cells: i32) -> i32 {
    Settings::effective_load_radius(base_radius, view_half_w_cells, 1)
}

impl Settings {
    pub fn effective_load_radius_default(base_radius: i32, view_half_w_cells: i32) -> i32 {
        effective_load_radius(base_radius, view_half_w_cells)
    }

    /// 读取 `settings.toml`；文件不存在或整体解析失败时回落默认值，单项非法仅该项回落默认。
    pub fn from_file(path: impl AsRef<Path>) -> Self {
        let Ok(text) = std::fs::read_to_string(path.as_ref()) else {
            return Self::default();
        };
        Self::from_toml(&text)
    }

    pub fn from_toml(text: &str) -> Self {
        let mut out = Self::default();
        let mut section = String::new();
        let mut overrides: Vec<(BindingId, String)> = Vec::new();
        for raw in text.lines() {
            let line = strip_comment(raw).trim();
            if line.is_empty() {
                continue;
            }
            if let Some(head) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                section = head.trim().to_string();
                continue;
            }
            let Some((key, val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = val.trim();
            match section.as_str() {
                "fog" => match key {
                    "curve" => {
                        if let Some(s) = parse_string(val) {
                            if let Some(c) = FogCurve::from_name(&s) {
                                out.fog_curve = c;
                            }
                        }
                    }
                    "d_max" => {
                        if let Some(v) = parse_f32(val) {
                            out.fog_d_max = clamp_f32(v, 1.0, 128.0);
                        }
                    }
                    "near" => {
                        if let Some(a) = parse_rgb(val) {
                            out.fog_near = a;
                        }
                    }
                    "far" => {
                        if let Some(a) = parse_rgb(val) {
                            out.fog_far = a;
                        }
                    }
                    "sigma_max" => {
                        if let Some(v) = parse_f32(val) {
                            out.fog_sigma_max = clamp_f32(v, 0.0, 12.0);
                        }
                    }
                    _ => {}
                },
                "ui" => match key {
                    "gui_scale" => {
                        if let Some(s) = parse_string(val) {
                            if let Some(scale) = GuiScale::from_name(&s) {
                                out.gui_scale = scale;
                            }
                        }
                    }
                    "language" => {
                        if let Some(s) = parse_string(val) {
                            if let Some(lang) = Language::from_name(&s) {
                                out.language = lang;
                            }
                        }
                    }
                    "zoom_px" => {
                        if let Some(v) = parse_u32(val) {
                            out.zoom_px = Self::clamp_zoom_px(v);
                        }
                    }
                    _ => {}
                },
                "gameplay" => match key {
                    "auto_step" => {
                        if let Some(b) = parse_bool(val) {
                            out.auto_step = b;
                        }
                    }
                    "plane_only" => {
                        if let Some(b) = parse_bool(val) {
                            out.plane_only = b;
                        }
                    }
                    "layer_outline" => {
                        if let Some(b) = parse_bool(val) {
                            out.layer_outline = b;
                        }
                    }
                    "day_night_enabled" => {
                        if let Some(b) = parse_bool(val) {
                            out.day_night_enabled = b;
                        }
                    }
                    "world_brightness" => {
                        if let Some(v) = parse_f32(val) {
                            out.world_brightness = Self::clamp_world_brightness(v);
                        }
                    }
                    _ => {}
                },
                "load" if key == "radius" => {
                    if let Some(v) = parse_i32(val) {
                        out.load_radius = v.clamp(1, 8);
                    }
                }
                "bindings" => {
                    if let (Some(id), Some(key_name)) = (BindingId::from_toml_key(key), parse_string(val)) {
                        let key_name = key_name.trim();
                        if !key_name.is_empty() && key_name != "Escape" {
                            overrides.push((id, key_name.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }
        out.bindings = merge_binding_overrides(overrides);
        out
    }

    /// 序列化为可读 TOML（含 `[fog]` `[ui]` `[gameplay]` `[load]` `[bindings]` 段）。
    pub fn to_toml_string(&self) -> String {
        let mut s = String::new();
        s.push_str("# 体素切片游戏设置（settings.toml）\n");
        s.push_str("# 曲线：Linear / Log / Quad；GUI 缩放：S075 / S100 / S125 / S150 / S200；语言：zh / en\n\n");
        s.push_str("[fog]\n");
        s.push_str(&format!("curve = \"{}\"\n", self.fog_curve.name()));
        s.push_str(&format!("d_max = {}\n", fmt_f32(self.fog_d_max)));
        s.push_str(&format!("near = [{}, {}, {}]\n", self.fog_near[0], self.fog_near[1], self.fog_near[2]));
        s.push_str(&format!("far = [{}, {}, {}]\n", self.fog_far[0], self.fog_far[1], self.fog_far[2]));
        s.push_str(&format!("sigma_max = {}\n\n", fmt_f32(self.fog_sigma_max)));
        s.push_str("[ui]\n");
        s.push_str(&format!("gui_scale = \"{}\"\n", self.gui_scale.name()));
        s.push_str(&format!("language = \"{}\"\n\n", self.language.name()));
        s.push_str(&format!("zoom_px = {}\n", Self::clamp_zoom_px(self.zoom_px)));
        s.push_str("[gameplay]\n");
        s.push_str(&format!("auto_step = {}\n\n", self.auto_step));
        s.push_str("# 平面操作与昼夜/亮度调节\n");
        s.push_str(&format!("plane_only = {}\n", self.plane_only));
        s.push_str("# 当前层轮廓显示（描当前操作层方块的连续外边缘 + 鼠标方格框）\n");
        s.push_str(&format!("layer_outline = {}\n", self.layer_outline));
        s.push_str(&format!("day_night_enabled = {}\n", self.day_night_enabled));
        s.push_str(&format!("world_brightness = {}\n\n", fmt_f32(Self::clamp_world_brightness(self.world_brightness))));
        s.push_str("[load]\n");
        s.push_str(&format!("radius = {}\n\n", self.load_radius));
        s.push_str("# 按键绑定（winit KeyCode 命名；Escape 固定为设置菜单开关，不可绑定）\n");
        s.push_str("[bindings]\n");
        for &id in &BindingId::ALL {
            s.push_str(&format!("{} = \"{}\"\n", id.toml_key(), self.bindings.key_of(id)));
        }
        s
    }

    /// 保存为 `settings.toml`；父目录不存在时创建。
    pub fn save_to(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, self.to_toml_string())
    }
}

fn fmt_f32(v: f32) -> String {
    let s = format!("{v}");
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

fn clamp_f32(v: f32, lo: f32, hi: f32) -> f32 {
    if !v.is_finite() {
        return lo.clamp(lo, hi);
    }
    v.clamp(lo, hi)
}

/// 去掉引号外的 `#` 行内注释。
fn strip_comment(line: &str) -> &str {
    let mut in_string = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '#' if !in_string => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_string(val: &str) -> Option<String> {
    let inner = val.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                other => out.push(other),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

fn parse_f32(val: &str) -> Option<f32> {
    val.parse::<f32>().ok().filter(|v| v.is_finite())
}

fn parse_i32(val: &str) -> Option<i32> {
    val.parse::<i32>().ok()
}

fn parse_u32(val: &str) -> Option<u32> {
    val.parse::<u32>().ok()
}

fn parse_bool(val: &str) -> Option<bool> {
    match val.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_rgb(val: &str) -> Option<[u8; 3]> {
    let inner = val.strip_prefix('[')?.strip_suffix(']')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return None;
    }
    Some([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?])
}

/// 合并 `[bindings]` 覆盖项：重复键只取第一条，冲突项单项回落默认；支持两键互换。
fn merge_binding_overrides(overrides: Vec<(BindingId, String)>) -> Bindings {
    let mut out = Bindings::default();
    let mut unique: Vec<(BindingId, String)> = Vec::new();
    let mut used_keys: Vec<String> = Vec::new();
    for (id, key) in overrides {
        if key.is_empty() || key == "Escape" || used_keys.contains(&key) {
            continue;
        }
        used_keys.push(key.clone());
        unique.push((id, key));
    }
    for (id, key) in &unique {
        let conflict = BindingId::ALL.into_iter().any(|other| {
            if other == *id {
                return false;
            }
            let other_key = unique
                .iter()
                .find(|(o, _)| *o == other)
                .map(|(_, k)| k.as_str())
                .unwrap_or_else(|| out.key_of(other));
            other_key == key
        });
        if !conflict {
            *out.key_mut(*id) = key.clone();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("voxel_slice_settings_{}_{}.toml", name, std::process::id()))
    }

    #[test]
    fn default_bindings_cover_all_ids_without_conflicts() {
        let s = Settings::default();
        let ids = BindingId::ALL;
        assert_eq!(ids.len(), 18, "14 platform actions + 4 menu bindings");
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            let key = s.key_of(id);
            assert!(!key.is_empty(), "{id:?} has no default key");
            assert_ne!(key, "Escape", "{id:?} must not bind Escape");
            assert!(seen.insert(key), "duplicate default key {key}");
        }
        // 与 main.rs 的真实默认键位保持一致
        assert_eq!(s.key_of(BindingId::MoveUp), "KeyW");
        assert_eq!(s.key_of(BindingId::MoveDown), "KeyS");
        assert_eq!(s.key_of(BindingId::MoveLeft), "KeyA");
        assert_eq!(s.key_of(BindingId::MoveRight), "KeyD");
        assert_eq!(s.key_of(BindingId::Jump), "Space");
        assert_eq!(s.key_of(BindingId::Interact), "KeyC");
        assert_eq!(s.key_of(BindingId::Mine), "KeyF");
        assert_eq!(s.key_of(BindingId::Place), "KeyG");
        assert_eq!(s.key_of(BindingId::ToggleSliceMode), "Tab");
        assert_eq!(s.key_of(BindingId::RotateFacing), "KeyR");
        assert_eq!(s.key_of(BindingId::SelectPrev), "KeyQ");
        assert_eq!(s.key_of(BindingId::SelectNext), "KeyE");
        assert_eq!(s.key_of(BindingId::Inventory), "KeyI");
        assert_eq!(s.key_of(BindingId::Pause), "KeyP");
        assert_eq!(s.key_of(BindingId::Save), "F5");
        assert_eq!(s.key_of(BindingId::Load), "F9");
        let toml = s.to_toml_string();
        for removed in ["zoom_reset", "zoom_in", "zoom_out", "scroll_zoom"] {
            assert!(!toml.contains(removed), "removed binding {removed} must not be serialized");
        }
    }

    #[test]
    fn default_values_match_decisions() {
        let s = Settings::default();
        assert_eq!(ZOOM_LEVELS, [32, 48, 64]);
        assert_eq!(DEFAULT_ZOOM_PX, 48);
        assert_eq!(s.zoom_px, 48);
        assert_eq!(s.fog_curve, FogCurve::Quad);
        assert_eq!(s.fog_d_max, 48.0);
        assert_eq!(s.fog_near, [170, 170, 170]);
        assert_eq!(s.fog_far, [205, 205, 205]);
        assert_eq!(s.fog_sigma_max, 1.5);
        assert_eq!(s.load_radius, 2);
        assert_eq!(s.gui_scale, GuiScale::S100);
        assert_eq!(s.language, Language::Zh);
        assert!(s.auto_step);
        assert!(s.plane_only, "默认仅本平面操作");
        assert!(!s.layer_outline, "默认关闭当前层轮廓");
        assert!(s.day_night_enabled, "默认开启 30 分钟昼夜周期");
        assert_eq!(s.world_brightness, 1.0, "默认世界亮度 1.0");
        assert_eq!(WORLD_BRIGHTNESS_MIN, 0.5);
        assert_eq!(WORLD_BRIGHTNESS_MAX, 2.0);
        assert_eq!(s.gui_scale.factor(), 1.0);
        assert_eq!(GuiScale::S075.factor(), 0.75);
        assert_eq!(GuiScale::S125.factor(), 1.25);
        assert_eq!(GuiScale::S150.factor(), 1.5);
        assert_eq!(GuiScale::S200.factor(), 2.0);
    }

    #[test]
    fn zoom_levels_are_the_only_valid_steps() {
        assert_eq!(Settings::clamp_zoom_px(0), 32);
        assert_eq!(Settings::clamp_zoom_px(31), 32);
        assert_eq!(Settings::clamp_zoom_px(40), 32);
        assert_eq!(Settings::clamp_zoom_px(41), 48);
        assert_eq!(Settings::clamp_zoom_px(47), 48);
        assert_eq!(Settings::clamp_zoom_px(48), 48);
        assert_eq!(Settings::clamp_zoom_px(56), 48);
        assert_eq!(Settings::clamp_zoom_px(58), 64);
        assert_eq!(Settings::clamp_zoom_px(9999), 64);
        assert_eq!(Settings::zoom_step(32, -1), 32);
        assert_eq!(Settings::zoom_step(32, 1), 48);
        assert_eq!(Settings::zoom_step(48, 1), 64);
        assert_eq!(Settings::zoom_step(64, 1), 64);
        assert_eq!(Settings::zoom_step(64, -1), 48);
        assert_eq!(Settings::zoom_step(48, -1), 32);
        assert_eq!(Settings::from_toml("[ui]\nzoom_px = 63\n").zoom_px, 64);
        assert_eq!(Settings::from_toml("[ui]\nzoom_px = 47\n").zoom_px, 48);
        assert_eq!(Settings::from_toml("[ui]\nzoom_px = \"bad\"\n").zoom_px, 48);
    }

    #[test]
    fn toml_roundtrip_preserves_all_fields() {
        let mut s = Settings::default();
        s.fog_curve = FogCurve::Log;
        s.fog_d_max = 40.5;
        s.fog_near = [10, 20, 30];
        s.fog_far = [200, 210, 220];
        s.fog_sigma_max = 3.25;
        s.load_radius = 5;
        s.gui_scale = GuiScale::S150;
        s.language = Language::En;
        s.zoom_px = 64;
        s.auto_step = false;
        s.plane_only = false;
        s.layer_outline = true;
        s.day_night_enabled = false;
        s.world_brightness = 1.7;
        assert!(s.bind(BindingId::Jump, "KeyJ"));
        let p = temp_path("roundtrip");
        s.save_to(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        for section in ["[fog]", "[ui]", "[gameplay]", "[load]", "[bindings]"] {
            assert!(text.contains(section), "missing section {section}");
        }
        assert!(text.contains("plane_only = false"), "missing plane_only key");
        assert!(text.contains("layer_outline = true"), "missing layer_outline key");
        assert!(text.contains("day_night_enabled = false"), "missing day_night_enabled key");
        assert!(text.contains("world_brightness = 1.7"), "missing world_brightness key");
        assert!(text.contains("zoom_px = 64"), "missing zoom_px key");
        assert!(text.contains('#'), "saved TOML should be human readable with comments");
        let loaded = Settings::from_file(&p);
        assert_eq!(loaded.fog_curve, s.fog_curve);
        assert_eq!(loaded.fog_d_max, s.fog_d_max);
        assert_eq!(loaded.fog_near, s.fog_near);
        assert_eq!(loaded.fog_far, s.fog_far);
        assert_eq!(loaded.fog_sigma_max, s.fog_sigma_max);
        assert_eq!(loaded.load_radius, s.load_radius);
        assert_eq!(loaded.gui_scale, s.gui_scale);
        assert_eq!(loaded.language, s.language);
        assert_eq!(loaded.zoom_px, s.zoom_px);
        assert_eq!(loaded.auto_step, s.auto_step);
        assert_eq!(loaded.plane_only, s.plane_only);
        assert_eq!(loaded.layer_outline, s.layer_outline);
        assert_eq!(loaded.day_night_enabled, s.day_night_enabled);
        assert_eq!(loaded.world_brightness, s.world_brightness);
        assert_eq!(loaded.bindings, s.bindings);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missing_file_and_malformed_toml_fall_back_to_default() {
        let p = temp_path("absent");
        let _ = std::fs::remove_file(&p);
        assert_eq!(Settings::from_file(&p).bindings, Settings::default().bindings);
        std::fs::write(&p, "this is = [not valid toml\n").unwrap();
        assert_eq!(Settings::from_file(&p).fog_d_max, 48.0);
        assert_eq!(Settings::from_file(&p).bindings, Settings::default().bindings);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missing_fields_and_invalid_values_fall_back_individually() {
        let p = temp_path("partial");
        let text = concat!(
            "# 注释与空行\n",
            "\n",
            "[fog]\n",
            "curve = \"Quad\"\n",
            "d_max = 999.0\n",
            "near = [1, 2, 999]\n",
            "far = [3, 4]\n",
            "sigma_max = -1.0\n",
            "[load]\n",
            "radius = 0\n",
            "[ui]\n",
            "gui_scale = \"S200\"\n",
            "language = \"fr\"\n",
            "[gameplay]\n",
            "auto_step = \"maybe\"\n",
        );
        std::fs::write(&p, text).unwrap();
        let s = Settings::from_file(&p);
        assert_eq!(s.fog_curve, FogCurve::Quad, "valid curve kept");
        assert_eq!(s.fog_d_max, 128.0, "d_max clamped");
        assert_eq!(s.fog_near, [170, 170, 170], "out-of-range channel falls back");
        assert_eq!(s.fog_far, [205, 205, 205], "wrong array length falls back");
        assert_eq!(s.fog_sigma_max, 0.0, "sigma clamped");
        assert_eq!(s.load_radius, 1, "radius clamped");
        assert_eq!(s.gui_scale, GuiScale::S200, "valid gui scale kept");
        assert_eq!(s.language, Language::Zh, "unknown language falls back");
        assert_eq!(s.zoom_px, 48, "missing zoom_px falls back to default 48");
        assert!(s.auto_step, "invalid auto_step falls back");
        assert!(s.plane_only, "旧配置缺 plane_only 回退默认");
        assert!(!s.layer_outline, "旧配置缺 layer_outline 回退默认关闭");
        assert!(s.day_night_enabled, "旧配置缺 day_night_enabled 回退默认");
        assert_eq!(s.world_brightness, 1.0, "旧配置缺 world_brightness 回退默认");
        assert_eq!(s.bindings, Bindings::default(), "missing bindings fall back");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn legacy_toml_without_new_keys_and_invalid_new_values() {
        let legacy = concat!(
            "[gameplay]\n",
            "auto_step = false\n",
            "[load]\n",
            "radius = 4\n",
        );
        let s = Settings::from_toml(legacy);
        assert!(!s.auto_step);
        assert_eq!(s.load_radius, 4);
        assert!(s.plane_only);
        assert!(s.day_night_enabled);
        assert_eq!(s.world_brightness, 1.0);

        let invalid = concat!(
            "[gameplay]\n",
            "plane_only = \"maybe\"\n",
            "layer_outline = \"maybe\"\n",
            "day_night_enabled = 2\n",
            "world_brightness = -3.0\n",
        );
        let s = Settings::from_toml(invalid);
        assert!(s.plane_only, "非法 plane_only 单项回退");
        assert!(!s.layer_outline, "非法 layer_outline 单项回退");
        assert!(s.day_night_enabled, "非法 day_night_enabled 单项回退");
        assert_eq!(s.world_brightness, 0.5, "非法 world_brightness 夹到下限");

        let high = Settings::from_toml("[gameplay]\nworld_brightness = 9.0\n");
        assert_eq!(high.world_brightness, 2.0, "超上限夹到 2.0");
        assert_eq!(Settings::clamp_world_brightness(f32::NAN), 1.0, "NaN 回退默认");
    }

    #[test]
    fn bind_rejects_conflicts_and_escape_without_mutating() {
        let mut s = Settings::default();
        let before = s.bindings.clone();
        assert!(!s.bind(BindingId::Jump, "KeyW"), "occupied by MoveUp");
        assert!(!s.bind(BindingId::Jump, "Escape"), "Escape fixed");
        assert_eq!(s.bindings, before, "rejected binds must not mutate anything");
        assert!(s.bind(BindingId::Jump, "KeyJ"));
        assert_eq!(s.key_of(BindingId::Jump), "KeyJ");
        assert!(!s.bind(BindingId::MoveUp, "KeyJ"), "now occupied by Jump");
        assert_eq!(s.key_of(BindingId::MoveUp), "KeyW");
        // 允许把键改回自身
        assert!(s.bind(BindingId::Jump, "KeyJ"));
    }

    #[test]
    fn fog_alpha_is_monotonic_with_exact_endpoints_for_all_curves() {
        for curve in [FogCurve::Linear, FogCurve::Log, FogCurve::Quad] {
            let d_max = 24.0;
            assert_eq!(Settings::fog_alpha(curve, -1.0, d_max), 0.0);
            assert_eq!(Settings::fog_alpha(curve, 0.0, d_max), 0.0);
            assert_eq!(Settings::fog_alpha(curve, d_max, d_max), 1.0);
            assert_eq!(Settings::fog_alpha(curve, d_max + 10.0, d_max), 1.0);
            let mut prev = 0.0;
            for i in 1..=100 {
                let a = Settings::fog_alpha(curve, i as f32 * d_max / 100.0, d_max);
                assert!(a > prev, "{curve:?} must be strictly increasing");
                assert!((0.0..=1.0).contains(&a));
                prev = a;
            }
            assert!((Settings::fog_alpha(curve, 12.0, 24.0) - expected_mid(curve)).abs() < 1e-5);
        }
    }

    fn expected_mid(curve: FogCurve) -> f32 {
        match curve {
            FogCurve::Linear => 0.5,
            FogCurve::Log => 13.0f32.ln() / 25.0f32.ln(),
            FogCurve::Quad => 0.25,
        }
    }

    #[test]
    fn effective_load_radius_covers_viewport_and_buffer_boundaries() {
        // 精确整除时不额外加一；多一格就向上取整
        assert_eq!(effective_load_radius(2, 0), 2);
        assert_eq!(effective_load_radius(2, 16), 2);
        assert_eq!(effective_load_radius(2, 17), 3);
        assert_eq!(effective_load_radius(2, 32), 3);
        assert_eq!(effective_load_radius(2, 33), 4);
        assert_eq!(effective_load_radius(5, 10), 5, "never below base");
        // 放大（半宽小）与缩小（半宽大）边界，含默认 buffer=1 与自定义 buffer
        assert_eq!(Settings::effective_load_radius(1, 4, 1), 2);
        assert_eq!(Settings::effective_load_radius(8, 500, 1), 33);
        assert_eq!(Settings::effective_load_radius(2, 16, 2), 3);
        assert_eq!(effective_load_radius(0, 0), 1, "minimum 1");
    }
}
