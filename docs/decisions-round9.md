# 第九轮：双半选中图标 · 相邻实体去边缘 · 一格高玩家与当前平面

> **历史决策（第十一轮已取代部分内容）**：本文件记录当时结论；与第十一轮（`docs/decisions-round11.md`）冲突之处以第十一轮为准——垂直剖开层向内变黑（`cutout_manhattan_distance` / `cutout_depth_shade`）已废弃、改由 MC 式天光 + 台阶侧壁带/接触 AO 承担；倒角合并只看邻格 `is_solid()`；旧 `draw_outline*`、`selection_color*`、程序化图集等 API 已删除。

状态：**已定稿并落地**（用户 m09081 提出，m09284 弹选项确认）

## 背景

用户 m09081 `/grill 改一下` 三项诉求：

1. 选中的光标轮廓分为左右两半：左半边类似小锤子图标，可破坏时红色、不可破坏时绿色；右半边是小方块图标，可放置时绿色、不可时为红色。
2. 方块连接处纹理问题：当一个方块和非可穿过的方块相邻时，连接处不要显示边缘的材质。
3. 玩家身高改为一格高，可操作平面和投影出发点改为玩家当前平面。

沿用 D0：常规强度 + 本决策记录 + 弹选项。

## 结论

### D1 选中光标 = 左右两半图标（用户选「统一绿=可操作、红=不可操作」）

- **完全取代**旧样式：不再画 1px 外框、45° 斜线填充、`+` 号。
- 左半格（`x ∈ [0, tile/2)`）：**小锤子**图标。绿色 ⇔ 可破坏；红色 ⇔ 不可破坏。
- 右半格（`x ∈ [tile/2, tile)`）：**小方块**图标。绿色 ⇔ 可放置；红色 ⇔ 不可放置。
- 颜色沿用 `SELECTION_IN_REACH=[90,230,120]`（绿，可操作）与 `SELECTION_OUT_OF_REACH=[240,70,70]`（红，不可操作）。
- **理由**：左右两半颜色方向若按原文（左红=可挖、右绿=可放）会红绿混搭，与既有「绿=可操作、红=不可」反馈相反；用户确认统一语义，图标分工区分挖/放。
- 判定与操作完全同源（Q3 自然结论）：
  - 左（可破坏）⇔ `mine_screen_cell` 会成功：`sample` 命中块存在；若 `plane_only` 则命中块必须在本平面；`in_reach(hit)`；`!line_blocked(hit)`；且 `id.is_breakable()`（hardness > 0，Air/Bedrock 不可破坏）。
  - 右（可放置）⇔ `place_screen_cell` 会成功：按水平/垂直与 `plane_only`/`shift` 求出目标格（水平或 `!plane_only && shift` → `plane_cell_from_plane_coord(u,v)`；否则 `hit + toward_camera_step()` 且需命中/本平面/reach/视线检查）；再 `can_place_at(target, selected_block())`（非 Air/Bedrock、reach、现有为 Air/Water、不与玩家身体重叠、六向邻接实体）。
- `screen_selection_state` 返回 `(mine_ok, place_ok)`（原 `(operable, cross)` 语义废弃）。
- 渲染：`FrameBuffer::draw_selection_glyphs(sx, sy, mine_ok, place_ok)`，用比例坐标绘制，适配 32/48/64 px 档；旧 `draw_outline*` 保留但不再被 main.rs 调用。

### D2 相邻非可穿过方块 → 连接处不画边缘材质（用户选「屏幕格四邻任意 is_solid 方块」）

- 倒角（bevel：`BEVEL_HIGHLIGHT=1.18` / `BEVEL_SHADOW=0.72` / `BEVEL_CORNER_HIGHLIGHT=1.30` / `BEVEL_CORNER_SHADOW=0.58`）就是「边缘材质」。
- 新规则：绘制某屏幕格时，某一侧邻居屏幕格当前显示的方块（`hits[ni]` 的第一命中 `sample.block`）`is_solid()` 为真 → 该侧不画倒角（视为连成一体）；否则（空气/无命中/水/梯/树苗/浆果丛/视口外）→ 该侧露边，画倒角。
- 不再要求「同 BlockId 且同 depth」；同种/异种、同深度/异深度均按 `is_solid()` 合并。
- 适用于所有绘制路径：垂直剖开层（`layer_cutout` 路径的 `same_cutout` 改为 `hits[ni]` 为 solid）、水平本层实心、`d>0` 雾化实心、以及透明块（邻居 solid 时同样合并）。~~仍保留 `cutout_dist==0` 暴露边界格不画倒角的既有规则~~ → **第十轮已取消该豁免**（见 `docs/decisions-round10.md`）：剖开层一律按邻接关系画倒角。
- 注意：`is_solid()` = 非 Air/Water/Ladder/Sapling/BerryBush；树苗/浆果丛/树叶中的非 solid 项按 `core_world::BlockId::is_solid` 定义。

### D3 玩家一格高 + 操作/投影起点 = 玩家当前平面（用户选「画满 1.0 格」「y=player[1]」「plane_only 严格」）

- `game::PLAYER_HEIGHT = 1.0`、`render_wgpu::PLAYER_HEIGHT = 1.0`（保持一致）。
- 身体占格：`body_cells` / `collides` 的 `y1 = floor(y + PLAYER_HEIGHT - 0.25)`；站立于整格地面时只占 `y = player[1]` 一格。
- `REACH_CENTER_HEIGHT = 0.5`（= PLAYER_HEIGHT / 2，操作中心取身体中心；旧 1.5 是为 1.7 身高设的）。
- 垂直侧视玩家竖矩形：画满 `[py, py + 1.0]`（用户选「画满 1.0 格」），宽 0.6 格不变；不再减 `PLAYER_HEIGHT_EPS`。水平俯视黄块 0.6×0.6 位置不变（平面 `[x,z]`，永远最前）。
- `core_slice`：`horizontal_plane_y() = player[1]`（玩家身体所在格层）；`operation_plane_y()` 水平 = `player[1]`、垂直 = `player[1]`（两者统一为 `player[1]`）。`visible_block_in_column` 从 `y_plane = player[1]` 向下扫描；`sample` 水平 `depth = y_plane - y`；`plane_to_world` 水平 `[u, y_plane, v]`。
  - 结果：站立时脚下地面在 `y = player[1] - 1`，`depth = 1` → 非本层，按 `OFF_PLANE_SHADE = 0.55` 压暗（并参与纵深雾化/模糊，depth=1 时雾几乎为 0）。水平本层（`depth == 0`）实心仍按材质原色 + 倒角绘制（第八轮修复 D1 不变）。
- 水平放置目标 = `[u, y_op, v] = [u, player[1], v]`（玩家同层格）；`can_place_at` 会拒绝与玩家重叠的列，相邻列需六向邻接实体（通常下方 y=player[1]-1 的地面）→ 可放在本层。
- `plane_only` 严格（用户选）：水平与垂直一致，只允许操作 `y == player[1]`（或垂直本深度层）的方块；水平俯视下地面（`depth ≥ 1`）在 `plane_only = true` 时不可挖、不可放置（`mine_screen_cell`/`tick_mining_progress`/左半图标均拒绝）；玩家可在本层放置方块后再操作本层。
- `screen_selection_state` 左判定含 `plane_only` 约束；右判定与 `place_screen_cell` 一致（水平恒走本层格，不受 `plane_only` 影响）。

## 待定问题

无（Q1–Q6 已由 m09284 确认）。

## 实测参数

| 项 | 实测值 |
|---|---|
| 统一验证 | `cargo test --workspace --offline` → **152 passed / 0 failed**（`core_gen` 13、`core_slice` 23、`core_world` 7、`game` 72、`platform` 2、`render_wgpu` 33、`ui` 2） |
| 构建 | `cargo build -p game --offline` 成功（debug，约 3 s 增量） |
| 玩家碰撞体 | `game::PLAYER_HEIGHT = 1.0`、`render_wgpu::PLAYER_HEIGHT = 1.0`；`REACH_CENTER_HEIGHT = 0.5`；站立时 `body_cells = [(0, 0, 6, 6)]` 仅占 `y = 6` 一格；正上方 `(0, 7, 0)` 不再触发 `PlayerOverlap`（无邻接时为 `Blocked`） |
| 投影平面 | 玩家 `pos = [0.5, 6.0, 0.5]` → `horizontal_plane_y() = 6`、`operation_plane_y() = 6`；地面顶 `y = 5` 命中 `depth = 1`（`OFF_PLANE_SHADE = 0.55` 压暗）；升到 `y = 9` 时 `y_plane = 9`；水平 `plane_to_world(u, v) = [u, 6, v]` |
| 操作距离 | `reach_origin = [0.5, 6.5, 0.5]`；到 `[0,5,0]` 最近点距离 `0.5`、到 `[1,6,0]` `0.5`、到 `[2,6,2]` `sqrt(1.5²+1.5²)`、到 `[3,6,0]` `2.5`（可达）、到 `[4,6,0]` `3.5`（`OutOfReach`） |
| `plane_only = true` 水平 | 中心屏幕格命中地面 `[0,5,0]`（`depth = 1`）→ 左半红（不可挖）、世界不变；紧邻列本层空气格 `[1,6,0]`（下方有地面）→ 右半绿；右键放下木板后左半转绿（可挖本层）；挖掉后左半红；`plane_only = false` 时左/右均绿 |
| 玩家自己所在列 | 水平本层格 `[0,6,0]` 与玩家重叠 → 右半红（`PlayerOverlap`）；邻列 `[1,6,0]` 右半绿（放置成功） |
| 双半图标（单测） | 32/48/64 px 三档 × `(mine_ok, place_ok)` 四种组合：左半非透明像素 = `[90,230,120]`（绿）/ `[240,70,70]`（红），右半同规则；左右掩码形状不同（锤子 vs 小方块）；四角透明、无外框；越界 `sx/sy` 裁剪不 panic |
| 双半图标（实机） | `VOXEL_M0_DEMO=1` + `VOXEL_NO_LOAD=1` + `VOXEL_CAPTURE_CURSOR=600,360`（tile 48 px）：水平帧红锤子 `x∈[578,593], y∈[342,377]`（225 px）+ 绿方块 `x∈[605,619], y∈[345,374]`（450 px），位于光标格左/右两半；光标落在玩家列（480,288）时两半全红且被黄色玩家块遮住一部分；垂直帧光标落在 `(528,288)` 命中空气/不可放 → 两半全红 `x∈[578,619], y∈[342,377]`（675 px） |
| 相邻合并 | `hits[ni]` 第一命中 `is_solid()` 即该侧不画倒角：`[Stone][Stone][Plank]` 同种/异种实心相邻合并；石头 `y=1 depth=2` 与木板 `y=2 depth=1` 跨深度仍合并；`[Stone][Ladder]` 非实心邻居不合并（梯子右侧空气仍 `BEVEL_SHADOW`）；垂直剖开层 `same_cutout` 同判据（~~`cutout_dist == 0` 暴露边界格仍不画倒角~~ → 第十轮已取消豁免，见 `docs/decisions-round10.md`） |
| 垂直玩家矩形 | `PLAYER_HEIGHT = 1.0` 不减 eps：玩家 `py = 6`、`tile_px = 32`、`center v = -8` 时矩形 `y∈[224, 255]`（顶 `-(6+1) → 7`，脚底 `-6 → 8`，`y=223` 非黄）；实机垂直帧黄色矩形 `x∈[490,517]`（28 px ≈ 0.6×48）、`y∈[336,383]`（48 px = 1.0×48） |
| 实机截图 | `shots/tmp-run9/`（水平帧 3/8、垂直帧 41，960×576）；设置面板 `shots/tmp-run9-settings/m1-horizontal-3.png` 排版正常；均被 `.gitignore` 忽略，未入库 |
| 新增测试 | `render_wgpu`：`selection_glyphs_paint_hammer_left_and_cube_right_in_four_state_combinations`、`selection_glyphs_are_different_shapes_and_clip_at_edges`（+2，共 33）；`game` 72 项全部通过（含 `screen_selection_state` 与 `mine_screen_cell`/`place_screen_cell` 同源校准） |
| 环境钩子 | `crates/game/src/main.rs` 新增 `VOXEL_CAPTURE_CURSOR="x,y"`（逻辑像素）：首帧即把鼠标放在该处，便于截图验证选中图标；不设置时行为不变 |
