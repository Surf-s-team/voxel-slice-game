# 更新记录

## 2026-12-31 · Anima 材质包接入 + 运行时倒角边缘与同种方块合并

- **分支**：`feat/anima-texture-bevel-merge`（基于 `main` `5e3bbb3`）
- **测试基线**：`cargo test --workspace` → **132 passed / 0 failed**（`core_gen` 13、`core_slice` 20、`core_world` 5、`game` 66、`platform` 2、`render_wgpu` 24、`ui` 2）
- **改动的 crate**：`render_wgpu`、`game`（仅 HUD 图标）

### 一、改动概览

1. **接入 AI 生成的材质包**：用本地 Anima（ComfyUI）批量生成 18 种方块材质 → 裁切/校色/缩采样为 16×16 → 按原有 tile 编号拼成 `128×128` RGBA 图集，内嵌进 `render_wgpu` 作为默认图集；旧程序化图集保留可回退。
2. **边缘改为运行时绘制**：图集不再烘焙任何暗描边；改为按方块在世界中的邻接关系实时画「左上光源 1px 倒角」，且**同 `BlockId` 且同投影深度的相邻方块自动合并**——接缝两侧都不画倒角、用材质原色直接相接，多块连成一个整体大块。

---

### 二、Anima 材质包接入

| 项 | 内容 |
|---|---|
| 材质包文件 | `crates/render_wgpu/assets/atlas_anima_128x128.rgba`（64 KiB 原始 RGBA，`include_bytes!` 内嵌，无解码依赖） |
| 尺寸 | **128×128**（`ATLAS_COLS = 8`、`ATLAS_ROWS = 8`，每格 16×16）。此前源码注释里的 `// 128x64` 是过时注释，实际常量一直是 128×128，本次一并改正 |
| 编号 | 与程序化图集完全一致：顶面 tile 0–31、侧面 tile 32–63；未用槽位（12–14、20–31）保持纯黑不透明 |
| 新贴图要点 | 草方块侧面为真实的「上绿下土」断面；矿石顶面也带矿块纹理（铁/铜/煤可区分）；原木顶面年轮、侧面竖直树皮；木板/圆石/水/沙/浆果丛/树苗均有专属纹理 |
| 校色 | 逐材质饱和度/亮度系数压向原低饱和手绘风；同材质侧面统一 `×0.86` 压暗，保留旧的顶/侧明度差 |

**加载逻辑**（`render_wgpu::build_atlas_rgba()`）：

1. 若设置了环境变量 `VOXEL_ATLAS_RGBA=<文件路径>` 且文件字节数恰为 `ATLAS_RGBA_LEN`（65536），使用该文件——**不重新编译即可换材质包**；
2. 否则使用内嵌的 `ATLAS_ANIMA_RGBA`；路径不存在或长度不符时打印原因并回退到内嵌包；
3. 旧程序化图集（16 顶面 + 16 侧面，程序化生成）保留为 `build_atlas_rgba_procedural()`，可随时切回或做新旧对比。

**生成流水线**（已随仓库提交，见 `tools/anima_texture/`）：`gen_materials.py`（18 材质 × 4 候选，turbo LoRA 512×512，约 3 分钟）→ 人工选材 → `build_atlas_anima.py`（裁切、校色、BOX 缩到 16×16、按 `BLOCKS` 的编号组装图集、输出 512×512 高清版与预览图）→ 导出 raw RGBA。选中的候选编号、seed 与完整提示词见 `tools/anima_texture/selection.json`。

---

### 三、运行时边缘：左上光源倒角 + 同种方块合并

#### 规则

- **露边判定**：对当前格某一侧的屏幕邻居，若其可见层也是「**同 `BlockId` 且同 `depth`（投影深度）**」，则该侧为**合并**——不画倒角，两格纹理原色直接相接；否则（异种、异深度、越界、无命中）该侧**露边**。
  - 水平俯视与垂直侧视共用同一规则；平面层透明水下的后方地形也按自己的邻居判定（新增第 1.5 步预收集 `bg_hits`）。
- **倒角配色（左上光源，1 texel 宽）**：

| 位置 | 系数 | 说明 |
|---|---|---|
| 露出的上边 / 左边 | `BEVEL_HIGHLIGHT = 1.18` | 受光面提亮 |
| 露出的下边 / 右边 | `BEVEL_SHADOW = 0.72` | 背光面压暗 |
| 左上角点（上边与左边同时暴露） | `BEVEL_CORNER_HIGHLIGHT = 1.30` | 受光加强 |
| 右下角点（下边与右边同时暴露） | `BEVEL_CORNER_SHADOW = 0.58` | 背光加强 |
| 合并侧 / 非外圈像素 | `1.0` | 不改变材质 |

- **优先级**：水平边（上/下）优先于垂直边（左/右）——右上角跟随上边提亮，左下角跟随下边压暗。
- **异种相邻**：各自画自己的暴露边（左块右侧暗边 + 右块左侧亮边贴在一起），像两块各自倒角的实体贴合，交界形成一亮一暗两像素。
- **作用顺序**：倒角系数乘在贴图原色之后、分层亮度 `0.82^min(d,8)` 与雾化之前；倒角宽度为 1 texel，随缩放等比放大。
- **不变的部分**：平面层实心块的「剖开面」（黑底 + 提亮线框）保持原规则；深度等高线与其余渲染逻辑未动。

#### 代码位置

- `crates/render_wgpu/src/lib.rs`
  - 新增常量 `BEVEL_HIGHLIGHT` / `BEVEL_SHADOW` / `BEVEL_CORNER_HIGHLIGHT` / `BEVEL_CORNER_SHADOW`
  - 新增 `bevel_factor(ax, ay, top, left, bottom, right) -> f32`（纯函数，便于单测与复用）
  - `FrameBuffer::draw_slice_with_fog`：第 1.5 步预收集水下 `bg_hits`；绘制每格前用 `same_layer_at` 判四邻，得到 `top/bottom/left/right_open`，逐像素乘 `bevel_factor`
- `crates/game/src/hud.rs`
  - `draw_atlas_tile`：背包 / 快捷栏图标视为四周全暴露的方块，套用同一 `bevel_factor`（左上提亮、右下压暗、内部原色）
- `crates/render_wgpu/assets/atlas_anima_128x128.rgba`
  - 图集去掉此前烘焙的统一暗边（只存纯材质），重新导出 65536 字节

---

### 四、测试

- 新增 4 项（`render_wgpu` 20 → 24）：
  - `embedded_anima_atlas_is_full_size_and_pure_material`：内嵌包 65536 字节、全不透明、草方块顶/侧不同、与 `build_atlas_rgba()` 返回一致、未用槽位纯黑
  - `bevel_factor_follows_top_left_light_and_horizontal_priority`：受光/背光/角点/水平边优先/非边缘为 1.0/合并侧为 1.0
  - `same_block_same_depth_neighbors_merge_and_exposed_or_different_blocks_keep_bevel`：同种同深度接缝无倒角且原色相接、合并体外轮廓露边、异种各自露边
  - `same_block_at_different_depth_keeps_bevel_edge`：同种但深度不同（台阶）仍保留倒角
- 修正 2 项（语义适配，非放宽）：
  - `horizontal_layer_shades_and_contours_distinguish_depth_layers`：浅层样本由泥土改为沙地，期望改为取贴图 8×8 采样区均值——目的仍是验证分层系数 `0.82^d`，不再受新贴图自身明度/纹理起伏影响
  - `hud` 图标测试：期望值改为按 `bevel_factor` 计算左上受光 / 内部原色 / 右下背光（缩略图最近邻取样按实际映射取值）
- 结果：`cargo test --workspace` **132 passed / 0 failed**；`cargo build -p game` 成功。

### 五、实机验证

- `VOXEL_CAPTURE_DIR=<目录> VOXEL_M0_DEMO=1` 自动导出 960×576 帧（`m1-horizontal-8`、`m1-vertical-41` 等）：
  - 俯视：沙地、水面各自合并成整块，格内无分割线，只在合并体轮廓出现左上亮边 / 右下暗边；快捷栏图标已套倒角；白色细线为原有的深度等高线
  - 侧视：叶簇按同深度连成连贯形体，原木树皮、沙层断面、水面浪花可辨，前后错层处仍保留边缘并正常雾化
- 换包验证：用全洋红 RGBA 经 `VOXEL_ATLAS_RGBA` 覆盖 → 场景与图标整体变洋红（覆盖生效）；指向不存在的路径 → 自动回退内嵌包，画面正常。

---

### 六、使用与调参

- **调倒角强弱**：改 `crates/render_wgpu/src/lib.rs` 顶部四个 `BEVEL_*` 常量（更强烈可试 `1.28 / 0.62 / 1.38 / 0.52`；更克制可试 `1.12 / 0.80 / 1.18 / 0.74`）。
- **换材质包**：`set VOXEL_ATLAS_RGBA=path\to\atlas.rgba` 后直接运行；或按 `tools/anima_texture/README.md` 重新生成并覆盖 `crates/render_wgpu/assets/atlas_anima_128x128.rgba`（需 65536 字节）。
- **回退程序化图集**：把 `build_atlas_rgba()` 的返回改为 `build_atlas_rgba_procedural()`，或临时设置 `VOXEL_ATLAS_RGBA` 指向程序化结果即可对比。

### 七、未随本分支提交的本地改动

- `.cargo/config.toml` 的本地修改（移除原作者本机 `D:\Apps\...` 链接器路径、改用 rustup 自包含链接器）
- `build.bat` / `run.bat`（本机 `C:\rustup` / `C:\cargohome` / `C:\mingw-tools` 绝对路径的构建与启动脚本）

以上两项属于单机环境适配，不含在本分支提交中，以免影响其他协作者的环境。

### 八、已知限制与后续

- 材质源图的重复单元由 Anima 随机给出（同一张 512×512 内 2×2 或 4×4 周期），不做严格无缝；当前靠 16×16 缩采样 + 运行时倒角弱化接缝。
- 透明块（水/梯子/树苗/浆果丛）与普通块同规则判邻合并；水面以 0.65 透明度叠在后方地形上时，倒角同样乘在叠色之前。
- `game::settings` 的 `FogCurve` 与 `render_wgpu::FogCurve` 的 lead 接线、`TileInstance` 的 wgpu 实例化管线仍为既有待办，不在本次范围。
- 若后续把 `TILE_PX` 提到 64，`atlas_512x512.png`（64px/格）可作为高清图集来源，但倒角宽度需相应按比例调整。
