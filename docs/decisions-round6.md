# 决策记录：第六轮（跳跃 1.5 格、语言切换、自动跳格开关、水平层次感、去命令行窗口）

> **历史决策（第十一轮已取代部分内容）**：本文件记录当时结论；与第十一轮（`docs/decisions-round11.md`）冲突之处以第十一轮为准——垂直剖开层向内变黑（`cutout_manhattan_distance` / `cutout_depth_shade`）已废弃、改由 MC 式天光 + 台阶侧壁带/接触 AO 承担；倒角合并只看邻格 `is_solid()`；旧 `draw_outline*`、`selection_color*`、程序化图集等 API 已删除。

状态：定稿（2026-12-31）。第五轮结论见 `docs/decisions-settings-zoom.md`，本文件覆盖其中被明确改动的条目。

## 已确定（结论 + 理由）

### D0 拷打强度与决策记录
- 结论：沿用「细问 + 要决策记录」；按本文件逐条记录「结论 + 理由」与待定问题。
- 理由：用户本轮明确 `/grill`，延续前两轮既定偏好。

### D0.1 适合本游戏的 skill / 插件排查结果
- 结论：当前 skill 目录与 DSH 官方插件目录中**没有**针对「Rust + wgpu 体素切片游戏开发」的专用 skill/插件；最适合本轮的是已有工程流程 skill（`brainstorming` / `grill` / `writing-plans` / `test-driven-development` / `verification-before-completion` / `dispatching-parallel-agents`），以及 DSH 自带的终端/插件市场类插件（仅辅助开发，不直接提供游戏能力）。本轮按「自研、零新依赖」路线继续。
- 理由：已核对可用 skill 列表、官方插件 catalog 及本地已安装插件目录；没有体素引擎/2D 层次渲染/i18n/去控制台的现成插件。

### D1 跳跃高度 → 1.5 格
- 结论：`JUMP_SPEED` 由 `5.2915`（v²/(2g)=1.0 格）调为 `6.4807`（v²/(2g)≈1.5 格）；垂直模式攀爬/重力不变。
- 理由：用户明确「跳不上去一个方块，把跳跃高度调整为 1.5 格」；连续重力下 1.0 格刚好等于方块高度，数值略低即失败，1.5 格留 0.5 格余量。
- 验证：`vertical_gravity_and_jump` 断言跳顶 `7.4 < peak < 7.7`；新增 `jump_of_1_5_blocks_clears_one_block_step_without_auto_step`（关闭自动跳格后起跳越过 1 格台阶）。

### D2 自动跳上一格：水平模式可开关
- 结论：新增设置项 `auto_step`（默认 `true`），持久化到 `settings.toml` 的 `[gameplay]` 段；`Game::tick_dt` 把 `horizontal && settings.auto_step` 传入 `move_horiz`。关闭后水平模式撞上 1 格高方块会被挡住，需要跳跃越过。
- 理由：用户明确「目前是一直默认开启状态」，要求设置面板可关闭；默认值保持现有手感，不破坏已有存档/习惯。
- 验证：`settings::tests::toml_roundtrip_preserves_all_fields`、`settings_ui::tests::adjust_changes_fog_and_load_and_gui_and_new_options`、`game::tests::jump_of_1_5_blocks_clears_one_block_step_without_auto_step`。

### D3 去命令行窗口（debug + release 均无控制台）
- 结论：Windows 下给 `crates/game/src/main.rs` 加 `#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]`，**debug 与 release 都不再弹出控制台**；非 Windows 不受影响。
- 理由：用户要求「目前游戏程序一直伴随着一个命令行，不要这个命令行窗口」；其实际运行的是 `target/debug/game.exe`，若只改 release 仍然看到黑窗。Rust 标准做法、零新依赖；`VOXEL_M0_DEMO` 截图冒烟不依赖 stdout，仍可照常产出 PPM。

### D4 水平 2D 视图层次感：方案 A（分层亮度阶梯 + 深度等高线）
- 结论：采用方案 A。俯视时以玩家头层 `y_plane = player[1] + 1` 为 `d=0`；对 `d>0` 的命中格叠加 `LAYER_STEP_SHADE=0.82` 的逐层亮度阶梯（`0.82^min(d,8)`，先压暗再与雾色混合），并沿相邻屏幕格 `depth` 差 ≥1 的边界在较浅层格底/右边画 `clw = max(1, tile_px/16)` 像素浅灰白等高线（`CONTOUR_COLOR=[200,205,208]`，按 `1 - 0.35·α(d)` 随深度淡出）。剖开层黑底提亮暴露边、线性雾与高斯模糊均保持不变；垂面不加阶梯与等高线。
- 理由：用户选择「方案 A」；在现有纯正交投影语义内补出「同层 / 玩家脚下层 / 更深层」的分界，保留线性雾与剖开黑底亮边，零新依赖、改动最小。
- 验证：`render_wgpu::tests::horizontal_layer_shades_and_contours_distinguish_depth_layers`（`d=1` 与 `d=3` 阶梯亮度与边界等高线像素断言），其余 19 个 render_wgpu 测试与全量 128 项测试通过。

### D5 语言切换：全局中英文（设置界面 + 窗口标题）
- 结论：`settings.toml` 增加 `language = "zh" | "en"`（默认 `zh`）；设置面板第 8 行「界面语言 / LANGUAGE」左右键切换、即时生效并持久化。面向玩家的文案集中到新建 `game::i18n` 模块（设置菜单全行标签/提示、窗口标题），一次切换全部生效。英文沿用 5×7 ASCII 点阵字；中文用 `tools/gen_cjk_font.py` 从 `simhei.ttf` 生成并嵌入源码的 12×12 点阵字库 `game::cjk_font`（185 个字形，覆盖全部设置页与标题中文字符，运行时零字体/系统依赖）。
- 理由：用户要求「设置界面添加语言选项，可以切换中英文」；只翻译设置页会让切换语言后游戏本体仍是中文，语义不完整。点阵字库限 ASCII 的现状对英文有利，故补内置中文点阵字形而不引入系统字体依赖。
- 验证：`settings_ui::tests::row_count_and_labels_cover_all_settings`（英文行标签）、`settings_ui::tests::chinese_labels_render_with_cjk_glyphs`（中文行文本与非零渲染像素）、`settings::tests::toml_roundtrip_preserves_all_fields`（语言持久化与非法值回退）。

## 实测参数汇总

| 参数 | 值 | 来源 |
|---|---|---|
| `JUMP_SPEED` | `6.4807` 格/秒 | D1 |
| `GRAVITY` | `14.0` 格/秒² | 既有 |
| `auto_step` | 默认 `true`，`[gameplay]` | D2 |
| `LAYER_STEP_SHADE` | `0.82`（`0.82^min(d,8)`） | D4 |
| `CONTOUR_COLOR` | `[200, 205, 208]` | D4 |
| `contour_line_width(tile_px)` | `max(1, tile_px / 16)` | D4 |
| `language` | 默认 `zh`，`[ui]` | D5 |
| `windows_subsystem` | `"windows"`（Windows debug + release） | D3 |
