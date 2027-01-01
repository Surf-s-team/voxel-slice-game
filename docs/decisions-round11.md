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
