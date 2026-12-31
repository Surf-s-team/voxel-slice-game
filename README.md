# Voxel Slice

三维体素世界 × 二维正交投影的开放世界生存建造游戏（Rust 实现，面向 Windows / macOS / Linux 桌面，架构上保留移动端与 Web 的抽象边界）。

- **唯一数据源**：整个世界是一个三维体素网格 `world.get_block(x, y, z)`；二维画面只是它的一次正交投影，两个视图模式绝不各存一份地图。
- **两种观察模式**：`Tab` 切换「水平面（从天空向下俯视）」与「垂面（从屏幕外向世界内看）」；重力恒为 `-Y`，与模式无关。
- **当前阶段**：M0–M2（切片投影 / 玩家物理与双模式操作 / 确定性无限地形、流式加载、稀疏 diff 存档）+ 背包、固定三档缩放、掉落物、操作半径、选中框、中英双语、昼夜光照、方块硬度挖掘与仅限本平面操作等交互功能；Windows 下 debug/release 均无控制台窗口。

> 规划与机制说明见 [docs/00-实现路线.md](docs/00-实现路线.md)；引擎选型与跨平台性能架构见 [docs/01-全平台极致性能架构.md](docs/01-全平台极致性能架构.md)。

---

## 0. 项目说明与进度一览（给新协作者）

### 项目定位
「3D 体素世界 × 2D 正交投影」的开放世界生存建造原型：世界是唯一的三维体素网格，屏幕画面由当前观察模式实时投影而来，玩家在水平与垂面两个平面之间随时切换，重力恒为 `-Y`。当前已完成可玩的核心闭环（生成、移动、跳跃、攀爬、挖放、背包、掉落物、存档、设置），M3 及以后的生存/工厂大规划已按需求方要求取消，后续以逐轮指定需求推进。

### 进度总览（截至 2026-12-31，第九轮收尾）

| 阶段 | 状态 | 说明 |
|---|---|---|
| M0 最小可运行投影 | ✅ 完成 | 3D 世界数据 + 双模式正交投影 + 窗口/输入/挖放 |
| M1 玩家物理与双模式操作 | ✅ 完成 | 单列占格碰撞、即时下落、1.5 格跳跃、自动跳格开关、梯子、3 格操作半径、仅限本平面开关、双半选中图标（左锤子/右方块） |
| M2 无限地形与资源分布 | ✅ 完成 | 确定性噪声地形、区块流式加载、稀疏 diff 存档 `VXSL0003`、掉落物与背包持久化 |
| 交互与表现迭代（第一至十轮） | ✅ 完成 | 背包、固定三档缩放与滚轮切格、掉落物、玩家当前层投影起点（`y_plane = player[1]`）、Quad 缓起雾化/模糊/垂直剖开向内变黑、阻挡判定、设置系统（鼠标可操作）、透明方块、中英双语、去控制台、30 分钟昼夜、方块硬度挖掘进度、仅限本平面与 Shift 跨平面建造、双半选中图标（左小锤子/右小方块，绿=可操作/红=不可操作）、一格高玩家（碰撞体与侧视竖矩形均 1.0 格）、相邻 `is_solid()` 方块合并去倒角、Anima 材质包与倒角、剖开层贴空气一侧同样画倒角（第十轮取消 `dist == 0` 豁免） |
| M3–M8 原路线（生存/工厂/表现/发布） | ⛔ 已取消 | 仅作历史文档保留在 `docs/00-实现路线.md`；不按该路线执行 |
| 后续平台扩展 | ⏳ 架构预留 | 移动端触控与 Web/wasm 构建尚未做；`wgpu` 实例化管线尚未接入主循环 |

### 决策记录索引（结论 + 理由 + 实测参数）

| 文档 | 覆盖范围 |
|---|---|
| [docs/decisions-render-fog.md](docs/decisions-render-fog.md) | 第四轮：玩家平面投影起点、雾化/模糊、剖开面暴露边线、Bresenham 视线阻挡、不可操作反馈 |
| [docs/decisions-settings-zoom.md](docs/decisions-settings-zoom.md) | 第五轮：16×16 方块像素与缩放、视野/加载联动、默认线性雾与可调参数、侧投影两种朝向、透明方块、设置系统 |
| [docs/decisions-round6.md](docs/decisions-round6.md) | 第六轮：1.5 格跳跃、自动跳格开关、中英语言切换、水平分层亮度与等高线方案 A、去命令行窗口 |
| [docs/decisions-round7.md](docs/decisions-round7.md) | 第七轮：非本层统一变暗、仅限本平面与 Shift 跨平面建造、选中框三态、碰撞箱对齐、30 分钟昼夜、剖开渐暗、方块硬度与裂纹、加载半径文案 |
| [docs/decisions-round8.md](docs/decisions-round8.md) | 第八轮：固定三档缩放与滚轮切格、脚下支撑层投影、方块级曼哈顿向内变黑与第 5 格全黑、设置面板鼠标操作与排版、Quad 缓起雾化 |
| [docs/decisions-round8-fix.md](docs/decisions-round8-fix.md) | 第八轮修复：水平本层顶面不再误用向内变黑、水平右键放置与选中框统一落在脚下支撑层本层格 |
| [docs/decisions-round9.md](docs/decisions-round9.md) | 第九轮：双半选中图标、相邻实体方块合并去倒角、一格高玩家与 `y_plane = player[1]` 当前平面 |
| [docs/decisions-round10.md](docs/decisions-round10.md) | 第十轮：剖开层取消 `dist == 0` 倒角豁免（地表顶面/地形断口贴空气一侧也画倒角） |
| [docs/00-实现路线.md](docs/00-实现路线.md) | 第一原则、技术选型、坐标与投影公式、全部 40 项用户指导批次表、踩坑与后续方向 |
| [docs/01-全平台极致性能架构.md](docs/01-全平台极致性能架构.md) | 跨平台矩阵、性能硬规则与长期架构（wgpu 实例化、区块 dirty 缓存、固定 tick） |
| [UPDATE.md](UPDATE.md) | 更新记录：最近一次为「Anima AI 材质包接入 + 运行时倒角边缘与同种方块合并」（2026-12-31） |

### 当前验证基线

- `cargo test --workspace`：**152 passed / 0 failed**（`core_gen` 13、`core_slice` 23、`core_world` 7、`game` 72、`platform` 2、`render_wgpu` 33、`ui` 2）。
- `cargo build -p game` 成功；`VOXEL_M0_DEMO=1` 水平/垂直实机冒烟截图通过（含 `VOXEL_CAPTURE_CURSOR` 选中图标截图）。
- 最近提交：第十轮（剖开层取消 `dist == 0` 倒角豁免）；此前为第九轮（双半选中图标、相邻实体合并去倒角、一格高玩家与当前平面）与本地合并 `feat/anima-texture-bevel-merge`（`5831de2`，本地第七轮语义优先）；第七轮起各轮改动仅本地实现，按用户要求暂不推送。

## 1. 当前已实现功能

| 模块 | 内容 |
|---|---|
| 世界数据 | 16×16×16 区块、`VoxelWorld`、确定性整数噪声地形（高度图 / 生物群系 / 洞穴 / 矿脉 / 树木与浆果丛） |
| 流式加载 | `Streamer` 按玩家水平半径 2 加载/卸载区块；已修改区块保留待存档 |
| 投影视图 | `core_slice::SliceCamera`：水平面从玩家当前所在格层 `y_plane = player[1]` 向下（至 y=0）扫描首个可见块（站立时脚下地面为 `depth = 1`，压暗 `0.55`；本层 `depth = 0` 按材质原色）；垂面仅「从下往上」（`South`，视线 `-Z`）与「从左往右」（`West`，视线 `+X`），从玩家深度层向世界内最多 64 层扫描首个可见块；离玩家平面越远越雾化（默认 Quad 缓起）、越模糊；剖开平面层按方块格曼哈顿距离向内变黑（第 5 格起全黑，仅垂直侧视）；Anima 材质包默认启用，左上光源 1px 倒角露边，**相邻屏幕格第一命中为 `is_solid()` 方块即合并去倒角**（同种/异种、同深度/异深度均合并；非实心邻居仍露边） |
| 玩家物理 | 碰撞体宽 `0.6`、高 `1.0`（一格高），单列占格（只与足底所在列 `(floor(x), floor(z))` 交互，站立时只占 `y = player[1]` 一格）、60Hz 固定步长、重力 `-Y`、跳跃高度 1.5 格、跨 1 格台阶自动跳格可在设置面板开关（默认开）、梯子攀爬、移除脚下支撑当 tick 立即下落、落地吸附 |
| 挖放与交互 | 鼠标左键按住按 `BlockId::hardness()` 累计破坏（裂纹叠加、松手或换目标停止、进度保留 3 秒后归零），右键放置；`F` / `G` 对鼠标指向格操作；操作中心 `pos + [0, 0.5, 0]`，到方块 AABB 最近点距离 ≤ 3.0 格；放置须六向邻接实体、不重叠玩家；超距、无命中或平面内有实体阻挡时全部拒绝并记录 `ActionRejectReason`（`OutOfReach` / `Blocked` / `PlayerOverlap`） |
| 选中图标 | 鼠标指向的屏幕格画左右两半图标：左半格小锤子（绿 `[90,230,120]` = 可破坏，红 `[240,70,70]` = 不可破坏），右半格小方块（绿 = 可放置，红 = 不可放置）；`Game::screen_selection_state` 返回 `(mine_ok, place_ok)`，与 `mine_screen_cell` / `place_screen_cell` 同源判定；`FrameBuffer::draw_selection_glyphs` 用比例坐标适配 32/48/64 px；旧 `draw_outline*` 保留但不再调用 |
| 玩家体积显示 | 渲染层把碰撞体按正交投影画在玩家位置：俯视是列中心 `0.6×0.6` 格的小方块，侧视是宽 `0.6`、高 `1.0` 格的竖矩形（画满一格，不再减 eps）；恒为亮黄实心 `[255,220,80]`，不再画遮挡态 |
| 掉落物 | 挖掉的方块变成掉落物（受重力、碰撞、地面静止），玩家 2 格内自动拾取进背包，满则留地；随存档持久化 |
| 背包 | 快捷栏 9 格 + 背包 27 格，单格堆叠上限 999；`I` / `Esc` 打开面板，左键拾取/放置/交换，右键拆半或放 1 个 |
| 游戏设置（`Esc`） | 独立 `settings.toml`：雾化曲线（默认二次 Quad / 线性 / 对数）、`D_MAX`（默认 48）、近/远雾色、模糊强度 `σ_max`（默认 1.5）；固定三档缩放 `32 / 48 / 64` 像素每格（默认 48）；加载半径 1–8 区块（随视野联动，面板显示实际生效「N×16 个方块 / N×16 BLOCKS」）；GUI 独立缩放 `0.75x–2.0x`；界面语言中文/英文；自动跳格「自动跳格」、仅限本平面「仅限本平面」、世界亮度 50%–200%、30 分钟昼夜开关；18 项按键绑定（冲突时拒绝；`Esc` 固定不可改）；设置面板支持方向键/Enter 与全鼠标点击（点行选中、点 `< 值 >` 两侧箭头改值、绑定行点中间捕获）；材质图集可通过 `VOXEL_ATLAS_RGBA` 环境变量覆盖 |
| 缩放 | 固定三档 `32 / 48 / 64` 像素每格（默认 48，无快捷键缩放）；切换时以屏幕中心为锚点，视野、加载半径与对应像素（线宽/斜线/图标/雾 σ/HUD）同步缩放，窗口标题实时显示倍率；鼠标滚轮专职切换快捷栏 9 格 |
| 存档 | 二进制 `VXSL0003`（魔数 + 种子 + 玩家状态 + 背包 + 掉落物 + 改动区块 diff），兼容读取 `VXSL0001` / `VXSL0002` 旧档 |

---

## 2. 快速开始

### 环境要求

- Rust 工具链（`cargo` / `rustc`；本项目在 `rustc 1.101.0` 下开发，edition 2021）。
- 依赖均为纯 Rust crates（`wgpu`、`winit`、`softbuffer`、`bytemuck` 等），首次构建需要联网拉取 crates.io。
- **Windows GNU 工具链**：仓库根目录的 `.cargo/config.toml` 写死了本机 `llvm-mingw` 与 `mingw` 的绝对路径（`D:\Apps\...`）。在别的 Windows 机器上请改成自己的路径，或改用 MSVC 工具链并删除该文件的 `[target.x86_64-pc-windows-gnu]` 段；Linux / macOS 会忽略这个 Windows 专用段，无需改动。

### 构建与运行

```powershell
# 在仓库根目录
cargo build -p game        # 产出 target/debug/game.exe
cargo run -p game          # 启动窗口（默认尝试读取 world.sav，不存在则新建世界）
```

可选环境变量：

| 变量 | 作用 |
|---|---|
| `VOXEL_NO_LOAD=1` | 忽略 `world.sav`，直接以默认种子新建世界 |
| `VOXEL_CAPTURE_DIR=<目录>` | 自动截图（PPM）输出目录；不设置时写到 `D:/DSHWorkSpace/voxel-slice-game/`（仅调试用，请勿提交） |
| `VOXEL_CAPTURE_CURSOR="x,y"` | 首帧即把鼠标放在逻辑像素 `(x, y)`，截图里可看到双半选中图标（绿/红锤子与方块）；不设置时行为不变 |
| `VOXEL_M0_DEMO=1` | 第 40 帧自动按一次 `Tab` 并截图，用于冒烟验证（切到垂面后在下一帧截 `m1-vertical-41.ppm`） |

### 测试

```powershell
cargo test --workspace
```

纯 CPU 单测覆盖：`core_world`（区块索引/方块属性）、`core_slice`（投影/反投影往返、俯视扫描、朝向）、`core_gen`（生成确定性、存档编解码与旧档兼容、背包）、`render_wgpu`（图集/缩放/帧缓冲/绘制）、`platform`（输入边沿、固定步长）、`ui`（双布局）、`game`（物理、挖放、reach、掉落、背包、存档回归）。

---

## 3. 操作说明

| 按键 | 功能 |
|---|---|
| `W` `A` `S` `D` / 方向键 | 移动（水平模式在 XZ 平面；垂面模式沿屏幕水平轴 + 跳跃） |
| `Space` | 跳跃（高度 1.5 格，可越过 1 格台阶）/ 攀爬梯子时上升 |
| `Tab` | 切换水平面 / 垂面模式 |
| `R` | 侧视朝向在「从下往上」（视线 `-Z`）与「从左往右」（视线 `+X`）间切换；进入侧视默认前者 |
| 鼠标左键 / `F` | 挖掘鼠标指向的可见方块 |
| 鼠标右键 / `G` | 在鼠标指向命中块朝相机一侧的邻格放置当前选中的方块（新方块落在高亮格；命中块在平面层本身、目标被占用或与玩家重叠则拒绝） |
| `Q` / `E` / 鼠标滚轮 | 切换快捷栏选中格（滚轮每格切一档，循环 9 格） |
| `I` / `Esc` | `I` 开关背包；`Esc` 按 Minecraft 逻辑：先关当前 GUI（按键捕获 / 设置 / 背包），无 GUI 打开时打开设置菜单；菜单/背包打开时屏蔽挖放 |
| `F5` / `F9` | 存档 / 读档（`world.sav`） |
| `Esc` 设置菜单 | 方向键选行、左右键调数值 / 切语言 / 切自动跳格 / 切缩放档位、`Enter` 进入按键捕获（冲突拒绝）；也可以全鼠标操作：点行高亮、点 `< 值 >` 左/右箭头改值或切开关、点绑定行中间进入捕获；改动即时写入 `settings.toml` |

> 选中图标 = `Game::screen_selection_state` 返回 `(mine_ok, place_ok)`：左半小锤子绿 ⇔ 可破坏（命中、本平面约束、3 格半径、平面直线无实体阻挡、`is_breakable`），红 ⇔ 不可破坏；右半小方块绿 ⇔ 可放置（目标格与 `place_screen_cell` 同源 + `can_place_at`），红 ⇔ 不可放置。绿=可操作、红=不可操作，图标形状区分挖/放。

> 完整键位、设置项与持久化字段见 `docs/decisions-settings-zoom.md`、`docs/decisions-round6.md`、`docs/decisions-round8.md` 与 `crates/game/src/settings.rs`。

---

## 4. 仓库结构

```
voxel-slice-game/
├── Cargo.toml                     # workspace 与共享依赖
├── .cargo/config.toml             # 本机 GNU 链接器路径 + 别名（跨平台见上）
├── docs/
│   ├── 00-实现路线.md              # 机制、坐标与投影、里程碑、踩坑
│   ├── 01-全平台极致性能架构.md      # 跨平台矩阵、性能硬规则、长期架构
│   ├── decisions-render-fog.md      # 玩家平面投影、雾化、剖开面、阻挡决策记录
│   ├── decisions-settings-zoom.md   # 设置系统、缩放与加载联动、侧投影与透明方块决策记录
│   ├── decisions-round6.md          # 第六轮：1.5 格跳跃、自动跳格、中英语言、水平分层、去控制台
│   ├── decisions-round7.md          # 第七轮：仅本平面/跨平面、昼夜、硬度挖掘、剖开渐暗、选中框三态
│   ├── decisions-round8.md          # 第八轮：固定缩放、脚下层投影、方块级剖面变黑、设置面板鼠标操作、Quad 雾化
│   ├── decisions-round8-fix.md      # 第八轮修复：水平本层顶面取消渐暗、本层格放置与选中框统一
│   ├── decisions-round9.md          # 第九轮：双半选中图标、相邻实体合并去倒角、一格高玩家与当前平面
│   └── decisions-round10.md         # 第十轮：剖开层取消 dist==0 倒角豁免
├── tools/
│   ├── gen_cjk_font.py              # 内置 12×12 中文字库生成脚本
│   └── anima_texture/               # Anima(AI) 材质包生成/处理流水线与选材元数据
└── crates/
    ├── core_world/                # BlockId、Chunk、VoxelWorld（纯逻辑，零依赖）
    ├── core_slice/                # SliceCamera、投影/反投影、玩家平面扫描（纯逻辑）
    ├── core_gen/                  # 地形生成、Streamer、存档编解码、背包纯数据
    ├── render_wgpu/               # FrameBuffer、图集（assets/atlas_anima_128x128.rgba）、TileInstance、缩放换算、wgpu 管线
    ├── platform/                  # Action 输入动作、InputState、FrameClock（60Hz）
    ├── ui/                        # 桌面/移动 HUD 布局描述（纯数据）
    └── game/                      # 组装层：Game 状态机、物理、挖放、HUD、设置面板、窗口入口
```

**依赖方向**：`core_world` ← `core_slice` / `core_gen` ← `render_wgpu` / `game`；`platform`、`ui` 不依赖其它 crate。`core_*` 不碰图形或 OS API，可纯 CPU 单测，并计划一起编译到 `wasm32-unknown-unknown`。

### 各 crate 要点

- **core_world**：`BlockId`（Air/Dirt/Grass/Stone/Wood/Plank/Cobble/Sand/Water/矿/基岩/梯子/树苗/树叶/浆果丛）、`hardness` / `is_breakable`（破坏时间秒数）、`Chunk`（16³ 稠密数组，`local_index = y*256 + z*16 + x`，含 `modified` 标记）、`VoxelWorld`（`HashMap<ChunkPos, Chunk>`，未加载区块返回 Air）。
- **core_slice**：`SliceCamera { mode, facing, player, center, cave_mode }`、`horizontal_plane_y` / `operation_plane_y` / `is_in_operation_plane` / `plane_cell_from_plane_coord` / `vertical_plane_t` / `plane_to_world` / `world_to_plane` / `plane_to_screen_cell` / `sample` / `visible_block_in_column` / `ray_depth` / `toward_camera_step` / `is_projection_hit`。射线命中条件 `is_projection_hit = id != Air`（水、梯子、树苗、浆果丛可见可挖、带雾化；Bresenham 阻挡与剖开层仍只认 `is_solid()`）；水平从 `y_plane = player[1]`（玩家当前所在格层，`operation_plane_y` 两模式均为 `player[1]`）向下到 y=0，垂面从 `t_plane`（玩家深度层）向世界内扫 `VERTICAL_SCAN_DEPTH = 64` 层；`Facing` 仅 `South`/`West`。`Sample.depth` 为距玩家平面的层数，驱动雾化与变暗；`TOP_DOWN_SEARCH_TOP = 48` 与 `cave_mode` 仅作提示，不改变采样与着色。
- **core_gen**：`GenConfig { seed, sea_level, base_height }`、`generate_chunk`、`surface_height`、`biome_at`；`save.rs` 提供 `encode_save_with_drops` / `decode_save_with_drops` / `save_to_file_with_drops` / `load_from_file_with_drops`；`inventory.rs` 提供 `InventorySave` / `ItemStack` / 堆叠上限。
- **render_wgpu**：`FrameBuffer`（CPU 像素缓冲 + `softbuffer` 呈现）与 `TileInstance`（32 字节实例，面向后续 wgpu instanced 绘制）；默认加载内嵌 Anima AI 材质图集 `assets/atlas_anima_128x128.rgba`（8×8×16px，`VOXEL_ATLAS_RGBA` 可覆盖；旧程序化图集保留为 `build_atlas_rgba_procedural()`）；`clamp_tile_px`（三档 32/48/64，默认 48）/ `zoom_step` / `viewport_half_extents` / `screen_pixel_to_cell` / `center_for_zoom_anchor` 等缩放换算；`cutout_manhattan_distance` / `cutout_depth_shade`（剖开层实心方块按格曼哈顿距离 0..=3 系数 1.0/0.75/0.5/0.25、第 5 格起全黑，**仅垂直侧视启用**，水平俯视本层顶面按材质原色 + 倒角绘制）；`draw_slice_with_visual`（`draw_slice_with_fog` / `draw_slice_with_marker` 委托之并传 `None`）按 `FogParams`（默认 Quad / D_MAX=48 / near170 / far205 / σ1.5）、`WorldLight`（30 分钟余弦昼夜 `day_night_factor` × 世界亮度，只作用地形与雾色）与裂纹 `cracks` 画地形二次/线性/对数雾化 + 可分离高斯模糊 + 非本层统一 `OFF_PLANE_SHADE = 0.55` 变暗 + 左上光源 1px 倒角（`BEVEL_*`，**相邻屏幕格第一命中 `is_solid()` 即合并去倒角**）+ 剖开向内变黑（仅垂直）+ 挖掘裂纹 + 玩家碰撞体恒黄实心（`player: Option<[f32; 3]>` 为足底中心世界坐标；`PLAYER_HEIGHT = 1.0`，侧视矩形画满 `[py, py+1.0]`），`draw_selection_glyphs(sx, sy, mine_ok, place_ok)` 画左半小锤子/右半小方块选中图标（`GLYPH_GREEN=[90,230,120]` / `GLYPH_RED=[240,70,70]`），旧 `draw_outline_hatched` / `draw_outline_marked` 保留但不再调用，`draw_drop_icon_px` 画掉落物。参数与决策见 `docs/decisions-render-fog.md`、`docs/decisions-settings-zoom.md`、`docs/decisions-round6.md`、`docs/decisions-round7.md`、`docs/decisions-round8.md`、`docs/decisions-round8-fix.md`、`docs/decisions-round9.md` 与 `UPDATE.md`。
- **platform**：`Action` 枚举（移动/跳跃/挖放/切模式/旋转/缩放选格/背包/暂停）、`merge_input`（上升沿检测）、`FrameClock`（60Hz 累加，最多追 5 步）。
- **ui**：`compute_hud(w, h, touch)` 给出快捷栏、模式指示与触控区的布局矩形。
- **game**：`Game` 持有世界、相机、物理、背包、掉落物、流式管理器；`tick_dt` 为固定步进主循环；`drop.rs` 掉落物物理与拾取；`hud.rs` 快捷栏/背包像素绘制与命中检测（含 `*_with_scale` 独立 GUI 缩放）；`settings.rs` / `settings_ui.rs` 设置持久化与菜单；`i18n.rs` / `cjk_font.rs` 中英双语与内置 12×12 中文点阵字库；`inventory.rs` 槽位操作；`main.rs` 是 winit 事件循环、输入映射与 softbuffer 呈现（Windows 下 `windows_subsystem = "windows"` 无控制台）。

---

## 5. 关键机制备忘

- **投影语义**：水平面 = 从玩家当前所在格层 `y_plane = player[1]` 沿 `-Y` 正交俯视，每个 `(x, z)` 列取该层及以下首个可见块（与 `operation_plane_y` 两模式统一为 `player[1]`；本层 `depth=0`，站立时脚下地面 `depth=1` 压暗）；垂面仅两种：`South`（从下往上，相机在 `+Z` 看向 `-Z`，`u=+x`，`v=-y`）与 `West`（从左往右，相机在 `-X` 看向 `+X`，`u=+z`，`v=-y`），从玩家深度层向世界内最多 64 层取首个可见块。射线命中 `is_projection_hit = id != Air`（水/梯子/树苗/浆果丛可见可挖、带雾化；阻挡与剖开层仍只认 `is_solid()`）。剖开层（平面层）实心方块按 `cutout_manhattan_distance` 求格级曼哈顿距离，`cutout_depth_shade` 以 1.0/0.75/0.5/0.25/0.0 逐级变黑（第 5 格起全黑不可见，仅垂直）；剖开层实心块一律按邻接关系画 Anima 1px 倒角（第十轮起不再豁免 `dist == 0` 暴露边界格）；相邻屏幕格第一命中为 `is_solid()` 方块则接缝侧不画倒角（同种/异种、同深度/异深度均合并）；离平面越远按默认二次缓起 `α(d)=min(1, (d/48)^2)`（设置可选线性/对数并调 `D_MAX` 与雾色，near170/far205）向浅灰雾化并做 σ=1.5px·α(d) 高斯模糊（只对地形，不碰玩家标记/选中图标/背包），非本层统一乘 `OFF_PLANE_SHADE = 0.55`；30 分钟余弦昼夜（白天 1.0、深夜 0.15）与 `settings.world_brightness`（0.5–2.0）只乘世界地形与雾色。
- **挖放坐标**：鼠标屏幕格 → 平面格 → 世界坐标统一走 `SliceCamera`；左键按住按 `BlockId::hardness()` 秒数累计挖掘，渲染裂纹并叠加在命中的世界坐标上，松手/换目标停止、3 秒后归零、区块卸载清除；右键放置须六向邻接实体、不重叠玩家；跨平面模式（`plane_only=false`）按住 Shift 直接对屏幕格本平面格 `plane_cell_from_plane_coord(u,v)` 放置，同样须邻接校验。
- **操作半径与阻挡**：`reach_origin = pos + [0, 1.5, 0]`，到目标方块 AABB 最近点的 3D 距离 ≤ `REACH_RADIUS = 3.0`；此外在投影平面内从玩家格到目标格做 Bresenham 直线（不含两端），路径上任一平面层方块为实体即阻挡。`Game::can_operate` / `Game::screen_selection_state` 同时驱动左键、右键、F/G 与选中框三态（本平面绿、跨平面绿 `+`、不可操作红斜线，跨平面不可操作再叠 `+`）。
- **物理**：`tick_dt` 中先处理水平移动/攀爬/跳跃，再做竖直重力积分；`JUMP_SPEED = 6.4807`（`v²/(2g) ≈ 1.5` 格）；水平模式自动跨 1 格台阶受 `settings.auto_step` 控制。`collides` / `has_foot_support` / `apply_gravity` / `place_at` 统一使用单列占格：列 `(floor(x), floor(z))`，高度 `floor(y)..=floor(y + 1.0 - 0.25)`（第九轮 D3 起玩家一格高，站立时只占 `y = player[1]` 一格）。`refresh_ground_after_edit` 在挖放后只重算脚下支撑，不再把玩家自动顶到相邻块上，因此只挖脚下一格就会当 tick 失地并下落；`place_at` 会拒绝与玩家占格重叠的放置。
- **存档**：`VXSL0003`；旧档缺少背包/掉落物段时用默认值补齐。

---

## 6. 协作指南

### 分支与工作流

- `main` 保持可构建、测试全绿；功能开发在独立分支或 `git worktree`（`.worktrees/<name>`）中进行，完成后由维护者合并。
- 提交信息用 `feat(scope): …` / `fix(scope): …` / `docs: …` / `merge: …` 前缀，一个提交只做一件事。
- 合并前必须跑 `cargo test --workspace`，并在 `docs/00-实现路线.md` 的批次表格追加一行（需求 / 实现要点 / 验证）。

### 修改约定

- 改投影/坐标语义时，同步更新 `core_slice` 与 `game` 中相关测试（很多回归测试断言了具体坐标）。
- 改存档格式必须新增魔数版本并保留旧版本读取分支，同时补旧档兼容测试。
- 改 `core_gen` 生成逻辑会影响确定性，务必保证同一 `GenConfig` 在不同平台产出相同区块。
- 新增方块：`BlockId` 枚举 + `from_raw` + 属性（`is_solid` / `is_opaque` / `atlas_tile`）+ 图集绘制。

### 不要提交

`target/`、`.worktrees/`、`*.ppm`、`*.png`、`*.exe`、`*.pdb`、`*.log`、`.env*`、`*.key`、`*.pem`、`world.sav`（已在 `.gitignore`）。

### 远程仓库

- 私有备份：`origin` = `https://github.com/Surf-personal/voxel-slice-game`
- 团队协作：`https://github.com/Surf-s-team/voxel-slice-game`（只在功能分支上推送，不直接推 `main`）

---

## 7. 已知限制与后续方向

- 渲染当前用 CPU `FrameBuffer` + `softbuffer` 呈现，`render_wgpu` 里的 `wgpu` 实例化管线（`TileInstance`）已定义但尚未接入主循环；后续按 `docs/01-全平台极致性能架构.md` 接入。
- 移动端 / Web 只保留了 `platform::Action` 与 `ui::compute_hud` 抽象，尚未做触控映射与 wasm 构建。
- M3 及以后的生存/工厂规划已按用户要求取消，后续功能由用户逐项指定。
