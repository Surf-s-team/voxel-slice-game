# 更新记录

## 2027-01-02 · 第十一轮实机反馈收尾：剖开层外轮廓、玩家居中、连续相机落到渲染网格

用户复查三点反馈（轮廓、居中、相机连续）后的第二轮修复。测试 169 → **174 passed / 0 failed**（`core_slice` +1、`render_wgpu` +2；game 两处垂直交互测试同步到新锚点）。

### 一、改动概览

1. **外轮廓只描剖开层实心外缘**（`main.rs`）：`draw_layer_outline` 的谓词改为 `s.depth == 0 && s.block.is_solid()`——只有剖开层（depth==0）的实心格参与外缘描线，雾化深处（depth>0）与空气/水/梯子/树苗/浆果丛一律不描；鼠标所在格的 1px 空心方格框保留。相邻实心格之间不画缝，八连通对角缺口补笔。
2. **玩家恒在屏幕正中**（`core_slice`）：`sync_to_player_f(pos)` 直接以玩家连续坐标定锚——水平 `center_f = [pos.x, pos.z]`，垂直 `center_f = [axis, -pos.y + 0.5]`（身体中点），`center = floor(center_f)` 恒为 `center_f` 的 floor；`sync_to_player()` 不再加旧 `+2` 头部余量，整数格调用方（测试、`set_mode`、`new`）传 `[p0,p1,p2]` 即可。`game::tick` 每帧调 `sync_to_player_f(self.pos)`，玩家在格内移动时相机不再整格停住。
3. **渲染网格与连续相机对齐**（`render_wgpu`）：`draw_slice_with_visual` 采样改用整数 `screen_cell_to_plane`（与交互/轮廓/选中图标同源），按 `(cols+1)×(rows+1)` 格采样；`center_f` 的小数部分折算为整格网格的整体像素平移 `view_shift_px = round((center - center_f) * tile_px)`（`FrameBuffer` 新增 `pub view_shift_px: [i32; 2]`）。第 4 步先写临时 `grid_rgb`，第 5 步侧壁/AO 作用于 `grid_rgb`，再按 `view_shift_px` blit 到 `self.rgb`（越界裁剪）；玩家矩形仍用 `center_f` 连续投影、`[255,220,80]` 实心、恒在最前层。垂直模式 `center_f[1] = -py + 0.5` → 偏移 `-tile/2`，地形格带与玩家身体带严格重合。
4. **鼠标、选中图标与轮廓随网格平移**：`draw_selection_glyphs` / `draw_layer_outline` 的像素原点改为 `i32` 并叠加 `view_shift_px`，负坐标安全裁剪（不再出现负格/负原点直接 `return` 造成的图标丢失）；`main.rs::pointer_cell` 先扣掉 `view_shift_px` 再 `screen_pixel_to_cell`，上限用 `last_cols-1 / last_rows-1`（即 `gcols/grows`）；`sync_tile_px` 的 `center` 改为 `floor`（与 `core_slice` 一致）。
5. **测试与文档**：新增 `core_slice::tests::continuous_camera_anchor_tracks_float_position_and_floors_center`、`render_wgpu::tests::continuous_camera_fraction_shifts_grid_by_subtile_pixels`、`layer_outline_and_selection_glyphs_follow_view_shift`；垂直相关既有测试的期望格/像素位置按新锚点（`center=[u,-py]`、`center_f=[u,-py+0.5]`、偏移 `-tile/2`）更新；`game` 垂直交互两测试改用 `sy = HH-1`。`docs/decisions-round11.md` 新增第七节。

### 二、验证

- `cargo test --workspace --offline`：**174 passed / 0 failed**（`core_gen` 13、`core_slice` 24、`core_world` 15、`game` 80、`platform` 2、`render_wgpu` 38、`ui` 2）。
- 实机截图（`shots/round12`、`shots/round12-cursor`，临时目录验证后已删）：水平帧玩家黄块居中于屏幕正中、地形整格无错位；垂直帧黄矩形 28×48 px 居中于草带下方身体格带；带 `VOXEL_CAPTURE_CURSOR=500,300` 的帧显示鼠标白框 + 左红锤/右绿方块图标与地形格对齐，轮廓只描 `depth==0` 实心外缘（水平帧描水面外缘，垂直帧描草带与石头剖开带），雾化深处不再描线。
- 新增测试实测：`center_f=[0.25,0]` → `view_shift_px=[-8,0]` 且整幅与基准为纯像素平移；`center_f=[-0.25,0]`、`center=[-1,0]` → `[-24,0]` 且第 0 行采样世界列为 -9；负像素原点下鼠标框/选中图标仍绘制可见部分。

---

## 2027-01-02 · 第十一轮实机反馈修复：撞墙回弹、全遮蔽纯黑、相机连续化

用户实机试玩提出三点反馈，全部修复（测试 165 → **169 passed**，game 74→78）。

### 一、改动概览

1. **撞墙回弹抖动消除**（`1470191`）：根因是 `sweep_axis` 扫掠受阻后回退 1e-4 格 + `try_step_up` 跨 tick 二次位移叠加，「贴墙静止」变成「先顶进再弹出」。修复：删除 1e-4 回退（扫掠结果即最终位置）；`try_step_up` 抬升同 tick 一次完成，`step_rise`/`RISE_PER_TICK_MAX` 每 tick 释放机制整体移除，垂直段不再有残余抬升。
2. **全遮蔽区接近纯黑**（`680212f`）：`render_wgpu::SKY_LIGHT_BASE` 0.35 → **0.03**，`sky_light_shade(level) = 0.03 + 0.97 × level/15`。sky=0 的洞穴/剖开暗区实测像素 `(2,1,1)`≈纯黑；保留 3% 让洞穴轮廓勉强可辨、与「未加载=15」区分。露天与水面亮度无回归。
3. **相机/掉落物/缩放锚点连续化**（`16f7f53`）：`SliceCamera` 新增连续中心 `center_f:[f32;2]`，`sync_to_player` 直接写玩家连续坐标（原 `center:[i32;2]` 随玩家整格跳动）；渲染、鼠标拾取换算、掉落物投影（`plane_to_screen_cell` 取整格 → 连续浮点）、`center_for_zoom_anchor` 缩放锚点全部改连续；`zoom_anchor_keeps_pointed_cell_stable` 重写为连续断言（<1e-4）。
4. **文档**（`6389dce` + `c6fcabd`）：`docs/decisions-round11.md` 新增第六节反馈表（根因/修复/提交号/实测）；README 验证基线与投影视图/玩家物理条目同步。

### 二、验证

- `cargo test --workspace --offline`：**169 passed / 0 failed**（`core_gen` 13、`core_slice` 23、`core_world` 15、`game` 78、`platform` 2、`render_wgpu` 36、`ui` 2）；`cargo check --workspace --all-targets --offline` 0 warning。
- 实机截图（`shots/tmp-run11c`、`shots/tmp-run11d`，临时目录已删）：连续相机移动无跳变、图标/掉落物正常；垂直帧暗区近纯黑，露天与水面无回归。
- 提交链：`c6fcabd` → `6389dce` → `680212f` → `16f7f53` → `1470191`（第十一轮本体）。

---

## 2027-01-01 · 第十一轮：透水交互、连续浮点运动、MC 天光、台阶侧壁 + 接触 AO、死代码清理

- **测试基线**：`cargo test --workspace --offline` → **165 passed / 0 failed**（`core_gen` 13、`core_slice` 23、`core_world` 15、`game` 74、`platform` 2、`render_wgpu` 36、`ui` 2）；`cargo check --workspace --all-targets --offline` 0 warning；`cargo build -p game --offline` 成功
- **改动的 crate**：`core_world`、`core_slice`、`render_wgpu`、`game`（含 `settings.rs`/`main.rs`/`drop.rs`）、根 `Cargo.toml`/`Cargo.lock`
- **完整决策与实测**：`docs/decisions-round11.md`

### 一、改动概览

1. **透水交互**：渲染仍命中水面（`is_projection_hit` = `id != Air`），交互侧新增 `is_interaction_hit`（排除 `Air`/`Water`）与 `sample_interaction`——沿视线跳过水取下一块；`Water` 硬度保持 `0.0` 不可挖，但不再挡住其后的方块；选中图标（左锤右块）与左键/右键/`F`/`G` 全部改用交互采样，视线一致。
2. **连续浮点运动**：玩家物理从「整数格单列占格 + 落地吸附」改为连续浮点 AABB（宽 0.6、高 1.0）。新增 `step_rise: f32`：水平移动先按 `step_rise.min(0.1)` 抬升并用 `sweep_axis` 校验；受阻时 `try_step_up`（`RISE_STEP=0.025`、`RISE_PER_TICK_MAX=0.25`）产生平滑的非整格抬升；`tick_dt` 在 `step_rise > 0` 时每 tick 释放 0.1 屏蔽重力，否则 `apply_gravity(dt)` 扫掠并贴平顶面；起跳清 `step_rise`；`has_foot_support` 判定 0.02 格内任一实心。渲染层玩家矩形同步为连续 AABB 投影（水平中心 ±0.3；垂直宽 0.6、高 1.0），实机水平帧 28×28 px、垂直帧 28×48 px（tile 48）。
3. **MC 式天光**：`core_world::VoxelWorld::sky_light(x,y,z) -> u8` 以降序桶 BFS 计算（`SKY_LIGHT_MAX=15`、`SKY_LIGHT_TOP=48`、露天段恒 15、六邻每步 −1、穿 `Water` 额外 −2、实心不传播、未加载区块返回 15）；`set_block`/`ensure_chunk`/`insert_chunk`/`remove_chunk` 置脏，`refresh_sky_light()` 仅脏时整片重算。`core_slice::Sample` 新增 `sky_light: u8`，`sample`/`sample_interaction`/`visible_block_in_column` 改 `&mut VoxelWorld`。渲染层 `sky_light_shade(level) = 0.35 + 0.65*level/15` 调制地形；玩家标记与选中图标不受影响。垂直剖开面不再按曼哈顿距离向内涂黑。
4. **台阶侧壁带 + 接触 AO**：`draw_slice_with_visual` 第 5 步 `apply_step_sidewall_and_ao(&mut rgb, w, h, cols, rows, tile, sx, sy, &hits)`（写 `rgb` 之后、画玩家矩形之前）。只取 `hits` 第一命中 `is_solid()`：邻格更远（`d > cur_depth`）→ `step_sidewall_band(d − cur_depth, tile)` 在对应边画 3px 受光/背光带（顶/左亮、底/右暗）；邻格更近（`d < cur_depth`）→ `contact_ao_factor([ao_top, ao_right, ao_bottom, ao_left], max_nearer)` 压暗边内 3px（`gain == 1.0` 时）。倒角只负责轮廓：实心邻格一律合并，不再与侧壁带重复。实机水平陆地顶缘 3px 高亮 `(151,132,106)/(127,110,88)`、右缘阴影 `(93,82,66)`。
5. **死代码与依赖清理**：`render_wgpu` 删 `CUTOUT_LINE_GAIN`、`cutout_fade_px`、`plus_mark_spacing`、`HATCH_COLOR`、`fog_alpha(depth:i32)`、`fog_sigma(depth:i32)`、`cutout_line_width`、`hatch_spacing`、`hatch_width`、`build_atlas_rgba_procedural`、`draw_outline`/`draw_outline_hatched`/`draw_outline_marked` 及对应旧测试；`game` 删 `selection_color`、`selection_color_for_state`、`SELECTION_IN_REACH`/`SELECTION_OUT_OF_REACH`（测试改用 `screen_selection_state`/`can_operate`）；`FogCurve` 只留 `render_wgpu` 一份，`game::settings` 以 `pub use render_wgpu::FogCurve` 复用并委托 `fog_alpha_curve`；根 `Cargo.toml` 删 `wgpu`/`rayon`/`rkyv`/`license`，`game` 不再依赖 `ui` crate。**注意**：`UPDATE.md` 下方 2026-12-31 的 Anima 条目中「旧程序化图集 `build_atlas_rgba_procedural()` 保留」「同 `BlockId` 且同深度合并」为当时状态，已分别被本轮批 4（删除程序化图集）与第十轮/第十一轮（合并只看 `is_solid()`）取代。

### 二、验证

- 单测：`core_world` 15 项（原 7 + 新 8 天光 BFS 测试）、`render_wgpu` 36 项（新增侧壁带/AO helper 测试，`transparent_blocks_at_cutout_layer_draw_atlas_without_black_or_bright_edges` 校准为实测 `water_sky = 12`）、`game` 74 项（连续运动/台阶/跳跃/透水交互）、`core_slice` 23 项。
- 实机：`VOXEL_M0_DEMO=1 VOXEL_NO_LOAD=1 VOXEL_CAPTURE_DIR=shots\\tmp-run11 VOXEL_CAPTURE_CURSOR=600,360` 启动 `target\\debug\\game.exe` → `m1-horizontal-3.ppm`、`m1-horizontal-8.ppm`、`m1-vertical-41.ppm`，转 PNG 逐张查看：水平水面整片蓝、陆地整片棕灰（相邻实心合并无格线）、玩家 28×28 px 黄色小方块、红锤/绿方块图标正常；垂直剖开面不再向内变黑、草/土/树/水正常、玩家竖矩形 28×48 px。

---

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
