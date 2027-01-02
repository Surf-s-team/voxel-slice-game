# 第十一轮决策：黄色色块对齐、水平倒角、透水交互、连续浮点运动、MC 天光与 3D 感

> 状态：**已定稿并落地**（2027-01-01；四批全部实施，`cargo test --workspace --offline` **165 passed / 0 failed**，`cargo check --workspace --all-targets --offline` 0 warning，`VOXEL_M0_DEMO=1` 实机水平/垂直截图通过；仅本地实现与提交，不推远端）。实施结果与实测数据见文末「五、实施结果」。
>
> 工作方式：用户选「细问 + 记录到 `docs/decisions-round11.md`」，拷问选项以可点击弹窗给出。用户第 0 条要求：根据实际情况尽量分配子智能体并行执行提升效率，同时注意协调与先后顺序。
>
> 本轮共 7 项任务，按依赖拆为「先修确定 bug → 大改运动 → 大改光照/3D 感 → 全量冲突审计」四批，前一批作为后一批的前提。

## 一、分轮问答结论

| 题 | 结论 | 理由 |
|---|---|---|
| Q1 水方块交互 | **A**：左半（挖掘）穿透水到投影射线上的下一个非水方块；右半（放置）不穿透，直接覆盖水格；水不再阻挡视线；左半按「水后方目标可挖」着色，右半按「水格可覆盖」着色 | 与「放置可覆盖水」一致，无需额外按键；渲染仍保留水面 0.65 半透明，交互与渲染解耦 |
| Q2 连续运动 | **A（强化）**：完整连续 AABB（半宽 0.3、高 1.0，轴分离 + 扫掠防穿透），自动跳格改为平滑连续抬升、不再 `round()` 吸附整数 y；用户特别强调「玩家移动也是连续的，而不是一格一格『跳』」 | 彻底消除格级跳变，也解决黄色矩形与碰撞箱错位的物理根源 |
| Q3 光照 | **B**：MC 式 sky light BFS（天空 15 级、向六邻每步衰减 1 级、实心遮挡、水轻微衰减；每格取六面最大亮度）；**`OFF_PLANE_SHADE = 0.55` 非本层统一压暗保留**；废弃剖面渐暗（`cutout_depth_shade` / `cutout_manhattan_distance`）；保留纵深雾化/模糊、30 分钟昼夜与世界亮度调节 | 最接近 MC 观感，同时保留既有纵深/昼夜层次 |
| Q4 3D 感 | **1 + 2**：台阶侧壁（相邻格投影深度不同时在落差边画 1–3px 侧壁高光/阴影带）+ 接触 AO（凹角/接缝柔和遮蔽）；伪挤出与等距斜投影留后续 | 与 +Y 天光和「最亮面」语义天然吻合，不破坏双模式操作语义 |
| Q5 倒角 | **保留倒角作轮廓提示**：`BEVEL_*` 保留作 1px 轮廓/3D 感（与 Q4 协同），不再作为光照来源；仍合并 solid 邻格 | 避免去掉后剖面丢失方块轮廓 |
| Q6 3D 感范围 | **水平 + 垂直两模式都启用**台阶侧壁与接触 AO | 两视图统一立体观感 |

## 二、四项只读勘察的根因结论

### 1. 黄色色块 +Y 偏移一格（probe-yellow-align）
- 不是相机居中问题，而是 `crates/render_wgpu/src/lib.rs:1256` 缺失 +1 的格区间换算：垂直侧视把连续高度取负当屏幕 v，用 `v_top = -(py + PLAYER_HEIGHT)`、`v_bot = -py`，但 `core_slice` 的离散格约定是屏幕格 v 采样世界体素 `y = -v`，所以体素 `y = k` 占屏幕格 `sy = -k - center[1] + half_h`，像素区间 `[v_to_px(-k), v_to_px(-k + 1))`。
- 当前矩形对 `pos=[0.5,6.0,0.5]` 画出 `[224,256)` = 世界 `y=7`，而物理 `body_cells()` 是 `y=6`（应为 `[256,288)`），恰好高 +Y 一格。
- `crates/core_slice/src/lib.rs:113-127 sync_to_player` 的 `center = world_to_plane(player[0], player[1]+2, player[2])` 是旧 2 格高玩家的居中余量，是视觉偏移放大因素，但与连续运动一起重定时再评估。
- 既有测试漏检原因：`crates/render_wgpu/src/lib.rs:2571-2597` 手工设 `cam.center[1] = -6` 且用与实现相同的公式自证；`:2010-2057` 硬编码了错位的 y=224..255。

### 2. 水平视图倒角缺失（probe-water-bevel）
- `crates/render_wgpu/src/lib.rs:1039-1047 solid_neighbor_at` 只判断 `hits[ni].block.is_solid()`，`hits[ni]` 是邻列屏幕格**任意深度第一命中**，`depth` 不参与；水平模式 `depth` 代表世界高度差，故本层地面邻接空气时被深层地面误判为「合并」、无倒角。第十轮只改了垂直分支，水平走通用分支，所以水平零变化。
- 主改点：`crates/render_wgpu/src/lib.rs:1039-1047`，水平模式加入深度/同层条件，对当前绘制层 `s.depth` 求值；垂直模式保留第十轮判据。

### 3. 水方块交互（probe-water-bevel，方案 A）
- `crates/core_world/src/lib.rs:111` Water hardness 0.2 → 并入 `Air|Bedrock => 0.0`，`is_breakable` 自动 false；对应测试 `:421`、`:448`。
- `crates/core_slice/src/lib.rs` 保留 `is_projection_hit` / `sample` 的**渲染语义**（水面仍可见且 0.65 叠加），新增 `sample_ignoring_water(world,u,v)` 供交互复用 `deeper_hit` 的扫描逻辑。
- `crates/game/src/lib.rs` 交互取目标全部改调用透水采样：`:524`、`:658`、`:723`、`:781`、`:866`、`selection_color`；`mine_at:794` 拒 Water。
- 水平放置（`can_place_at:605`、`place_at:822`）本就允许 `existing == Water` 覆盖，需六向 solid 邻居；垂直放置 `place_target_from_screen_cell:895-903`、`place_screen_cell:921-962`、`screen_selection_state:672-689` 需同步改为「命中水 → 目标 = 水格」。
- `plane_only` 边界：严格本平面模式下，水平本层水透水后若下一块在更深层，按「左半穿透仅在同一操作平面内查找下一个非水方块，右半覆盖水格」处理；全层是水则不可挖。

### 4. 连续浮点运动与 MC 天光改造面（probe-motion-light）
- 运动：`crates/game/src/lib.rs` 现存整格逻辑在 `:296-301 body_cells`、`:304-314 collides`、`:322-361 move_horiz`（两处 `.round()`）、`:470-474 has_foot_support`、`:477-526 apply_gravity`（落地吸附 `(y+1)`）、`:257-283 refresh_ground_after_edit`、`:427-429 camera.player=cell`、`:600-620 can_place_at`；`crates/render_wgpu/src/lib.rs:1224-1288` 玩家矩形需与连续 AABB 同源。
- 光照：`crates/core_slice/src/lib.rs:393-403 Sample` 需携带天光亮度/面信息；`crates/core_world/src/lib.rs:143-171 atlas_tile` 与 Anima 图集可扩展六面；`crates/render_wgpu/src/lib.rs` 废弃 `cutout_depth_shade`、`cutout_manhattan_distance` 与剖面渐暗分支，**保留** `OFF_PLANE_SHADE`、倒角、雾/模糊、昼夜/亮度；`crates/game/src/settings.rs` / `settings_ui.rs` / `i18n.rs` / `main.rs` 同步。

## 三、实施顺序（并行分工与先后依赖）

1. **批 1（可并行，互不依赖文件）**：
   - A：修 `render_wgpu` 黄色矩形 +Y 偏移与相关测试；
   - B：修 `render_wgpu` 水平倒角深度敏感与相关测试；
   - C：修 `core_world` + `core_slice` + `game` 水不可挖/透水交互/覆盖水与相关测试。
   - 三者完成后统一跑 `cargo test --workspace --offline` 通过基线 152 passed。
2. **批 2（连续浮点运动）**：改 `game::lib` 物理与 AABB、`render_wgpu` 玩家矩形同源、`core_slice` 相机锚点、相关单测；跑全量测试 + 实机截图确认黄色矩形与碰撞箱严格对齐、移动连续无跳格。
3. **批 3（MC sky light BFS + 废弃剖面渐暗 + 台阶侧壁 + 接触 AO）**：`core_world` 六面光照数据、`core_slice` Sample 亮度、`render_wgpu` 绘制流程与 `game` 设置/主循环；跑全量测试 + 实机截图。
4. **批 4（全量冲突审计）**：按 `probe-cleanup-audit` 的基线清单清除冗余/冲突代码与文档，修编译警告与测试数，最终 `cargo check --workspace --offline` 0 warning + `cargo test --workspace --offline` 全绿 + 实机截图；仅本地提交，不推远端。

## 四、待定问题（实施后结论）

- `sync_to_player` 的 `+2` 头部余量（旧 2 格高玩家遗留）：**保留未改**。实机截图 `shots/tmp-run11b/m1-vertical-41.png` 中黄色竖矩形 28×48 px（tile 48）位于屏幕中心略偏下、头顶落在屏幕中心线上方，观感可接受；改为 `+1` 或 `+0.5` 会牵动 `core_slice` 垂直居中相关测试（`mode_switch_keeps_player_centered`、`vertical_center_maps_headroom_to_screen_center`）且无明确收益，留待后续需要时再评估。
- MC sky light 的区块光照缓存粒度/重算性能：**按世界级 dirty 重算**（`refresh_sky_light` 仅在世界被编辑置脏后整片重算一次，渲染每帧调用幂等；当前世界规模下单帧开销可忽略，实机 60fps 流畅）；Anima 六面图集**未重出**，天光只需每格一个亮度级，现有单面图集够用。

## 五、实施结果（2027-01-01）

四批全部完成，最终工作树 `11 files changed, 1637 insertions(+), 1501 deletions(-)`（另新增本文件）。测试基线由 152 升至 **165 passed / 0 failed**：`core_gen` 13、`core_slice` 23、`core_world` 15（+8 天光）、`game` 74、`platform` 2、`render_wgpu` 36（-2 旧 outline 测试、+3 新 3D 感测试）、`ui` 2。

| 批 | 内容 | 关键实现 | 验证 |
|---|---|---|---|
| 1 | 黄色色块 +Y 对齐 | 渲染层玩家矩形改连续浮点 AABB：俯视 `(p[0],p[2])` 中心 ±0.3；侧视按朝向取 `axis`，`v_top = -(py + PLAYER_HEIGHT)`、`v_bot = -py`，`PLAYER_HEIGHT = 1.0` | `render_wgpu::tests::vertical_player_box_aligns_with_physics_top_and_bottom`；实机垂直帧玩家黄矩形 bbox x490..517 y336..383 |
| 1 | 水规则（Q1 A） | `BlockId::Water` hardness → 0.0、`is_breakable = false`；`core_slice` 保留渲染命中（水面 0.65 叠加），新增 `sample_interaction` 跳过水；`game` 交互目标（`target_from_screen_cell`/`operable`/`screen_selection_state`/`mine_at`/`place_at`）改走透水采样；`mine_at` 拒 Water；垂直放置命中水 → 目标 = 水格（直接覆盖） | `core_world::tests::is_breakable_matches_hardness_for_every_block_id`、`core_slice::tests::top_down_non_solid_blocks_are_projection_hits`、`game::tests::water_is_unbreakable_and_interaction_passes_through_water` |
| 2 | 连续浮点运动（Q2 A 强化） | `Game.step_rise: f32`；`body_cells` 列 `floor(x),floor(z)`、层 `floor(y)..=floor(y+PLAYER_HEIGHT-EPS)`；`aabb_intersects_solid`（半开体素）、`sweep_axis`（子步 0.05 + 二分 + 回退 1e-4）、`move_horiz` 连续水平移动 + 探测抬升；`try_step_up`（`RISE_STEP=0.025`、`RISE_PER_TICK_MAX=0.25`、`step_rise` 剩余抬升每 tick 释放 0.1 并屏蔽重力）；`apply_gravity` 连续积分贴平顶面；`tick_dt` 起跳清 `step_rise`；`camera.player = player_cell()` 后同步 | `game::tests::continuous_aabb_blocks_diagonal_corner_and_stops_at_exact_wall_face`、`continuous_multi_block_fall_and_landing_restores_on_ground`、`jump_of_1_5_blocks_clears_one_block_step_without_auto_step`、`ladder_climb_does_not_force_ground_when_ladder_removed`；实机移动无整格跳变 |
| 3 | MC sky light BFS（Q3 B） | `core_world`：`SKY_LIGHT_MAX=15`、`SKY_LIGHT_TOP=48`、`WATER_LIGHT_PENALTY=2`；`sky_light(&mut self,x,y,z)->u8`（未加载格 15、非实心查缓存、实心取六邻非实心最大）；`refresh_sky_light` dirty 才重算；`recompute_sky_light`：已加载列预填 0、外扩 16 格种子列、`y>surface` 露天段恒 15、降序桶 BFS 六邻 -1、进入 Water 再 -2、实心不传播；set_block/ensure_chunk/insert_chunk/remove_chunk 置脏。`core_slice::Sample` 新增 `sky_light: u8`。`render_wgpu`：`sky_light_shade(level)=0.35+0.65*level/15` 调制图集色×倒角；**移除** `cutout_manhattan_distance` / `cutout_depth_shade` 与垂直剖开向内变黑分支；保留 `OFF_PLANE_SHADE=0.55`、雾化/模糊、昼夜/亮度 | `core_world` 15 项（`open_sky_returns_max_level`、`solid_roof_decays_sky_light_by_distance`、`enclosed_cave_is_dark`、`takes_max_across_six_faces_side_opening_brighter_than_deep_hole`、`water_adds_extra_decay`（水面下方 `sky_light(-3,7,1)==12`、`(-2,7,1)==9`）、`digging_roof_raises_sky_light_and_placing_solid_lowers_it`、`refresh_sky_light_is_idempotent`、`sky_light_works_across_negative_chunk_borders`）；`render_wgpu::tests::vertical_cutout_uses_sky_light_not_manhattan_distance`、`smoke_render_sky_light_matches_core_world`、`transparent_blocks_at_cutout_layer_draw_atlas_without_black_or_bright_edges`（水面实测 `water_sky=12`）；实机垂直帧剖开面不再向内变黑 |
| 3 | 台阶侧壁 + 接触 AO（Q4 1+2，双模式） | `render_wgpu`：`STEP_SIDEWALL_MAX_PX=3`、`SIDEWALL_LIT_GAIN=BEVEL_HIGHLIGHT(1.18)`、`SIDEWALL_SHADOW_GAIN=BEVEL_SHADOW(0.72)`、`CONTACT_AO_MIN_FACTOR=0.82`、`CONTACT_AO_MAX_FACTOR=0.95`；`step_sidewall_band(delta,tile)` 生成上/左高亮、下/右阴影带；`contact_ao_factor([top,right,bottom,left], max_nearer)`；`apply_step_sidewall_and_ao(rgb,width_px,height_px,cols,rows,tile,sx,sy,hits)`：邻格实心且更深（`d > cur_depth`）→ 侧壁带；邻格更近 → 接触 AO 只压边缘 3px 且仅 `gain==1.0` 时叠加（不覆盖玩家/图标标记）；在 `draw_slice_with_visual` 第 4 步之后、第 6 步玩家矩形之前按格调用 | `render_wgpu::tests::step_sidewall_band_scales_with_depth_delta_and_ignores_flat_steps`、`contact_ao_factor_darkens_concave_seams_within_082_to_095`、`step_sidewall_helper_paints_lit_top_left_and_shadow_bottom_right_only_on_drops`、`contact_ao_helper_darkens_only_pixel_edge_and_preserves_player_and_glyph_marks`；实机水平帧陆地边缘 3px 侧壁带：顶缘高亮 `(151,132,106)/(127,110,88)` 后转原色、右缘阴影 `(93,82,66)`；水平与垂直大面积同材质连成一体（相邻实心合并语义保留） |
| 4 | 冲突审计与死代码清理 | `render_wgpu` 删除：`CUTOUT_LINE_GAIN`、`cutout_fade_px`、`plus_mark_spacing`、`HATCH_COLOR`、`hatch_spacing`、`hatch_width`、`cutout_line_width`、`fog_alpha(i32)`/`fog_sigma(i32)` 旧包装、`build_atlas_rgba_procedural`（旧程序化图集）、`draw_outline`/`draw_outline_hatched`/`draw_outline_marked` 及 2 个旧 outline 测试；`FogCurve` 去重：唯一定义在 `render_wgpu::FogCurve`，`game::settings` 改 `pub use render_wgpu::FogCurve`，`Settings::fog_alpha` 委托 `render_wgpu::fog_alpha_curve`，`main.rs::fog_params` 直接赋值不再手工映射；`game` 删除 `selection_color` / `selection_color_for_state` / `SELECTION_IN_REACH` / `SELECTION_OUT_OF_REACH`（颜色只留 `render_wgpu::GLYPH_GREEN/GLYPH_RED`，选中态统一由 `screen_selection_state` 返回 `(mine_ok, place_ok)`）；清理未用依赖：根 `Cargo.toml` 删 `license`/`rayon`/`rkyv`，`wgpu` 从 `render_wgpu`/根依赖移除（当前呈现为 CPU `FrameBuffer` + `softbuffer`，`TileInstance` 32 字节布局与着色器源码保留作后续 GPU 接入预留）；`game/Cargo.toml` 删 `ui`；修 `unused mut` 2 处 | `cargo check --workspace --all-targets --offline` 0 warning；`cargo test --workspace --offline` 165 passed；`cargo build -p game --offline` 成功 |

实机验证命令（本机）：`VOXEL_M0_DEMO=1 VOXEL_NO_LOAD=1 VOXEL_CAPTURE_DIR=shots\tmp-run11b VOXEL_CAPTURE_CURSOR=600,360` 启动 `target\debug\game.exe`，约 9 秒后结束进程，产出 `m1-horizontal-3.ppm`、`m1-horizontal-8.ppm`、`m1-vertical-41.ppm`（960×576，tile 48）。水平帧：水面整片蓝、陆地整片棕灰（相邻实心合并无格线）、陆地边缘 3px 侧壁带；垂直帧：剖开面不再向内变黑，树/草/土/水材质正常，玩家黄色竖矩形 28×48 px，选中图标红锤/绿方块正常。

## 六、用户三点实机反馈（2027-01-02 落地）

用户试玩后提出三点反馈，全部修复并本地提交（不推远端）：

| # | 反馈 | 根因 | 修复 | 提交 |
|---|---|---|---|---|
| ① | 撞墙后往回弹一下 | `sweep_axis` 扫掠受阻后回退 1e-4 格 + `try_step_up` 跨 tick 二次位移叠加，把「贴墙静止」变成「先顶进再弹出」的抖动 | 删除 1e-4 回退（扫掠结果即最终位置）；`try_step_up` 的抬升在同一 tick 内一次性完成（`RISE_PER_TICK_MAX`/`step_rise` 每 tick 释放机制整体移除），垂直段不再有残余抬升 | `1470191` fix(game): eliminate wall-bounce jitter and corner step deadlock in swept AABB movement |
| ② | 全遮蔽处仍偏亮、「黑暗不可知」 | `SKY_LIGHT_BASE = 0.35`：sky=0 的洞穴/剖开暗处仍保留 35% 亮度 | 降到 `SKY_LIGHT_BASE = 0.03`（保留 3% 让洞穴轮廓勉强可辨，与「未加载=15」区分）；文档与端点测试同步 | `680212f` feat(render): sky-light shade floor 0.35 -> 0.03, fully occluded caves render near-black |
| ③ | 相机/掉落物/缩放锚点随玩家整格跳动 | 相机 `center:[i32;2]` 离散锚定玩家格；掉落物 `plane_to_screen_cell` 取整格；`center_for_zoom_anchor` 在整数格域换算 | 相机加连续 `center_f:[f32;2]`（`sync_to_player` 直接写玩家连续坐标，渲染/鼠标换算全部改读 center_f）；掉落物投影改连续浮点；zoom 锚点连续化并重写 `zoom_anchor_keeps_pointed_cell_stable` 为连续断言（<1e-4） | `16f7f53` feat(render,game): continuous camera center_f, float drop projection and float zoom anchor |

验证：三点修复后 `cargo test --workspace --offline` **169 passed / 0 failed**（game 78、其余不变），`cargo check --workspace --all-targets --offline` 0 warning；实机 `shots/tmp-run11c`（反馈③：连续相机无跳变、图标/掉落物正常）、`shots/tmp-run11d`（反馈②：垂直帧原剖开暗区像素实测 `(2,1,1)`≈纯黑，露天与水面亮度无回归）截图确认。

## 七、用户复查反馈收尾（2027-01-02）：剖开层外轮廓、玩家严格居中、连续相机落到渲染网格

第一轮修复（`4634c3c` 起）后用户复查仍有三点不满：外轮廓应只描剖开层（`depth==0`）实心外缘；玩家必须恒在屏幕正中；相机随玩家连续同步、画面不能整格跳。逐项定位与最终落地如下。

### 7.1 根因

| # | 现象 | 根因 |
|---|---|---|
| ① | 轮廓描到雾化深处/非实心块 | `main.rs` 旧谓词只看 `s.block.is_solid()`，未限定 `depth == 0`；`4634c3c` 已改为 `s.depth == 0 && s.block.is_solid()`，本次保留并补负坐标裁剪与偏移对齐测试 |
| ② | 玩家不居中 | `sync_to_player_f` 垂直锚取 `-pos[1]+0.5`（身体中点）本是对的，但 `sync_to_player()`（`set_mode`/`new`/测试路径）仍走旧 `+0.5` 格中心近似与 `world_to_plane(player+2)` 头部余量；`center` 用 `round(center_f)` 而非 floor，半格锚点（`pos.x=0.5`、垂直 `-5.5`）时整体偏一格，拾取/交互与画面错位；`main.rs::sync_tile_px` 也用 `round`，与 `core_slice` 的 `floor` 不一致 |
| ③ | 相机连续化后画面仍整格跳 | 16f7f53 只把 `center_f` 写进相机，渲染第 1 步仍按 `screen_cell_to_plane_f + round` 逐格采样——玩家在格内移动时采到的仍是同一批整数世界格，画面整格不动、跨格瞬间跳一格；且 `round` 采样的格与整数 `screen_cell_to_plane`（交互/轮廓/图标）在亚格位置不同源 |

### 7.2 最终设计（结论）

- **单一真源**：屏幕格 → 世界格的采样、交互、轮廓、选中图标全部走整数 `SliceCamera::screen_cell_to_plane`（`= center + 屏幕偏移`，`center = floor(center_f)`）；`screen_cell_to_plane_f` 只服务需要连续量的地方（玩家矩形、掉落物投影、缩放锚点）。
- **连续感来自网格整体平移**：`draw_slice_with_visual` 按 `(cols+1) × (rows+1)` 格采样（多采 1 列 1 行覆盖平移后新露出的右/下边缘），把 `center_f` 的小数部分折算成整像素偏移 `view_shift_px = round((center - center_f) × tile_px)`（∈ `(-tile, 0]`）；第 4 步地形色写入临时 `grid_rgb(cw×ch)`，第 5 步 `apply_step_sidewall_and_ao` 作用于 `grid_rgb`，再按 `view_shift_px` blit 到 `self.rgb`（越界裁剪）。水平整数中心偏移 0；垂直 `center_f[1] = -py + 0.5`、`center[1] = -py` → 偏移 `-tile/2`（tile 32/48/64 均为偶数，无舍入误差）。
- **玩家矩形仍用 `center_f` 连续投影**（水平中心 `(p[0],p[2])`、垂直 `v ∈ [-py, -py+1]`，`[255,220,80]` 实心、恒在最前层），因此恒居中且随亚格移动平滑；垂直模式下地形格 `y=py` 的像素带 `[v_to_px(-py), +tile)` 与身体带严格重合。
- **叠加层随网格一起平移**：`draw_selection_glyphs`、`draw_layer_outline` 像素原点改为 `i32` 并加 `view_shift_px`，越界用 `continue`/范围检查裁剪（负格、负像素原点不再直接 `return`）；`FrameBuffer` 新增 `pub view_shift_px: [i32; 2]`（构造时 `[0,0]`，每帧 `draw_slice_with_visual` 写入）。`main.rs::pointer_cell` 先扣 `view_shift_px` 再 `screen_pixel_to_cell`，上限取 `last_cols-1 / last_rows-1`（`last_cols = gcols`、`last_rows = grows`，`last_hits` 长度 `gcols*grows`）。
- **锚点语义**：`sync_to_player_f(pos)` 水平 `center_f = [pos.x, pos.z]`、垂直 `center_f = [axis, -pos.y + 0.5]`（`axis = pos.x` South / `pos.z` West）；`center = [floor(center_f[0]), floor(center_f[1])]`。`sync_to_player()` 直接 `sync_to_player_f([p0,p1,p2] as f32)`（整数格近似，不再 `+0.5`/`+2`）；`game::tick` 每帧调 `sync_to_player_f(self.pos)`。`main.rs::sync_tile_px` 的 `center` 改 `floor`；`center_for_zoom_anchor` 注释更新为 floor 中心。

### 7.3 测试与校准

- 新增 `core_slice::tests::continuous_camera_anchor_tracks_float_position_and_floors_center`：水平多组浮点位置验证 `center_f`、`center = floor`、屏幕格↔平面格互逆（含负格）；垂直 West `[0.5,6.0,-3.5]` → `center_f=[-3.5,-5.5]`、`center=[-4,-6]`；`y=5.75 → -5.25` 时 `center[1]` 仍 -6、`y=5.5 → -5.0` 时变 -5；`plane_to_screen_cell_f` 随 `center_f` 连续变化。
- 新增 `render_wgpu::tests::continuous_camera_fraction_shifts_grid_by_subtile_pixels`：Horizontal `[0,6,0]`、地面 y=3,4 Stone 铺满 -20..=20；整数中心 `view_shift_px=[0,0]`、`last_cols/last_rows=(17,13)`；`center_f=[0.25,0]` → `[-8,0]`，与基准逐像素对比为纯平移（覆盖 `w-sh` 列），新露最右列非黑（来自多采的第 17 列），`last_hits[0].world_pos == screen_cell_to_plane(0,0)` 采样到的世界格；负中心 `center_f=[-0.25,0]`、`center=[-1,0]` → `[-24,0]` 且第 0 行采到世界列 -9。
- 新增 `render_wgpu::tests::layer_outline_and_selection_glyphs_follow_view_shift`：手工 `view_shift_px=[-16,-16]`、3×2 全实心 hits；鼠标格 `(2,1)` 像素 `(48,16)=OUTLINE_COLOR`、`(47,16)` 黑；实心区右缘 `(79,30)` 描线、内部 `(30,30)` 不描缝；选中图标右半格 `(72,32)=GLYPH_GREEN`、旧原点 `(84,32)` 黑；负像素原点格 `(0,0)` 不 panic，鼠标框下边 `(0,15)`/右边 `(15,0)` 仍绘制，图标可见部分仍有像素。
- 既有测试校准：`mode_switch_keeps_player_centered`、`vertical_center_maps_headroom_to_screen_center` 等 `core_slice` 断言按新锚点（`center=[u,-py]`、足底格与身体中心格同格带、头顶格在上方 1 格）重写；`game` 垂直交互两测试（`screen_cell_mine_and_place_are_identical_in_both_modes_and_facings`、`reach_applies_in_both_slice_modes_for_screen_cells_and_keys`）改用 `sy = HH-1`（对应世界 y=7 的整数格）；`render_wgpu` 五个垂直测试期望格上移 2 行（`[8,8]→[8,6]` 等）、读取像素加 `view_shift_px`、marker 身体带改 `176..208`（`v_to_px(-6)=(-6+5.5+6)*32`）。

### 7.4 验证结果

- `cargo test --workspace --offline`：**174 passed / 0 failed**（`core_gen` 13、`core_slice` 24、`core_world` 15、`game` 80、`platform` 2、`render_wgpu` 38、`ui` 2）。
- 实机无头截图（`VOXEL_M0_DEMO=1 VOXEL_NO_LOAD=1 VOXEL_CAPTURE_DIR=shots\round12`，带光标另设 `VOXEL_CAPTURE_CURSOR=500,300` → `shots\round12-cursor`；960×576、tile 48；验证后临时目录已删）：水平帧玩家黄块居中、地形整格正常；垂直帧黄矩形 28×48 px 居中于草带下方身体格带（y≈176..208）；带光标帧鼠标白框 + 左红锤/右绿方块图标与地形格对齐，轮廓只描 `depth==0` 实心外缘（水平帧描水面外缘，垂直帧描草带与石头剖开带），雾化深处不描线、无错位。

### 7.5 经验

- 「连续相机」不能只改相机数据结构：渲染采样若仍用 `round(center_f + 偏移)` 取整格，画面仍按整格跳；必须把小数部分显式变成整像素平移（`view_shift_px`），并多采 1 列 1 行覆盖新露出的边缘。
- `center` 必须恒为 `center_f` 的 floor：半格锚点（`0.5`、`-5.5`）下 `round` 会整体偏一格，`main.rs` 与 `core_slice` 两处取整方式不一致会让交互/图标错位。
- 给整格网格加像素偏移后，所有按格定位的叠加层（鼠标框、外轮廓、选中图标、拾取换算）必须用同一个 `view_shift_px`，并改 i32 坐标做负裁剪——原先 `sx < 0 return` 的写法会在负原点时吞掉本应可见的部分。
