# 第十轮决策：剖开层贴空气一侧也画倒角（取消 `dist == 0` 豁免）

> **历史决策（第十一轮已取代部分内容）**：本文件记录当时结论；与第十一轮（`docs/decisions-round11.md`）冲突之处以第十一轮为准——垂直剖开层向内变黑（`cutout_manhattan_distance` / `cutout_depth_shade`）已废弃、改由 MC 式天光 + 台阶侧壁带/接触 AO 承担；倒角合并只看邻格 `is_solid()`；旧 `draw_outline*`、`selection_color*`、程序化图集等 API 已删除。

> 触发：用户反馈「地面方块连接方块为空气时也没有显示倒角」——即垂直剖开视图中，地表顶面 / 地形断口贴着空气的那一侧看不到 Anima 倒角（左上受光 1px 高光、右下 1px 压暗），地面看起来像一块平面色块，缺少方块体积感。
>
> 工作方式：用户已选「细问 + 记录到 `docs/decisions-round10.md`」，并确认本轮**先只改这一项**（其余候选改进留待后续轮次）。

## 一、问题定位

- 第九轮 D2 已把倒角合并规则统一为「屏幕格四邻第一命中 `hits[ni]` 为 `is_solid()` 即合并、否则露边画倒角」，覆盖通用分支（水平本层实心、`d>0` 雾化实心、透明块）与垂直剖开层分支 `same_cutout`。
- 但剖开层分支里仍留着第八轮之前的一条旧豁免：

  ```rust
  let (top_open, bottom_open, left_open, right_open) = if cutout_dist[idx] == 0 {
      (false, false, false, false)
  } else {
      ... same_cutout(0, -1) ...
  };
  ```

  `cutout_dist[idx] == 0` 正是「贴着空气/非实心邻居」的暴露边界格——它把四边倒角全部关掉了。于是垂直侧视里，地表最上面一层（顶面贴空气）和地形断口（侧面贴空气）反而完全没有倒角；而水平俯视本层走通用分支，不受影响。
- 结论：旧豁免与第九轮「非实心邻居 → 露边画倒角」的语义直接冲突，是遗漏而非有意设计。

## 二、修改

- `crates/render_wgpu/src/lib.rs`（剖开实心块绘制分支，约 :964-995）：
  - 删除 `if cutout_dist[idx] == 0 { (false,false,false,false) }` 分支；
  - 无条件按邻接关系计算四边开口：

    ```rust
    let same_cutout = |dx: i32, dy: i32| -> bool {
        let nx = sx as i32 + dx;
        let ny = sy as i32 + dy;
        if nx < 0 || nx >= cols as i32 || ny < 0 || ny >= rows as i32 { return false; }
        hits[ny as usize * cols + nx as usize]
            .as_ref()
            .is_some_and(|h| h.block.is_solid())
    };
    let (top_open, bottom_open, left_open, right_open) =
        (!same_cutout(0, -1), !same_cutout(0, 1), !same_cutout(-1, 0), !same_cutout(1, 0));
    ```

  - 即：剖开层实心块与通用分支完全同判据——邻格第一命中 `is_solid()` → 该侧合并；空气/无命中/非实心/视口外 → 该侧露边画倒角。`cutout_depth_shade` 的向内变黑系数不受影响（`dist == 0` 仍为 1.0 原材质色）。
- 测试校准（`crates/render_wgpu/src/lib.rs` tests）：
  - `transparent_blocks_at_cutout_layer_draw_atlas_without_black_or_bright_edges`：相邻木板朝水的一侧现在露边，断言改为 `tinted(plank_edge, BEVEL_SHADOW)`。
  - `cutout_depth_shade_is_manhattan_and_black_by_fifth_block`：去掉 `if i == 0 { [false;4] }` 的测试内豁免；新增断言——`dist == 0` 边界格最右列（右邻空气）为 `expected_cutout_px(..., MIN_TILE_PX, 0, false, true, false, false)` 的右倒角，最左列（邻格实心）为纯材质色。
- 文档：`crates/render_wgpu/src/lib.rs` 模块文档 / `cutout_depth_shade` 文档 / `draw_slice_with_marker` 文档；`docs/decisions-round9.md`（两处旧规则标注已由第十轮取代）；`README.md`、`docs/00-实现路线.md` 对应描述改为「剖开层同样一律按邻接关系画倒角」。

## 三、实测参数

| 项目 | 结果 |
| --- | --- |
| 单测 | `cargo test --workspace --offline`：152 passed / 0 failed（`core_gen` 13、`core_slice` 23、`core_world` 7、`game` 72、`platform` 2、`render_wgpu` 33、`ui` 2）；`cargo build -p game --offline` 成功 |
| 实机截图 | `VOXEL_M0_DEMO=1 VOXEL_CAPTURE_DIR=shots\tmp-run10`，960×576，tile 48 px；水平帧 8、垂直帧 41（PPM 已转 PNG，PPM 已清理） |
| 垂直帧：地表顶缘 | x=600 列：y=336..338 由旧 `(145,202,181)` → 新 `(171,238,214)`（= 原色 × `BEVEL_HIGHLIGHT` 1.18），y=339 起回到材质原色 `(78,167,103)` |
| 垂直帧：地形断口 | x=0..2 左边列由旧 `(114,79,54)` → 新 `(135,93,64)`（×1.18）；底缘 y=430/431 为压暗 `(105,92,76)` / `(78,68,56)` |
| 垂直帧：相邻实心 | 地表顶缘下方各格之间仍无分割线（相邻 `is_solid()` 合并）；与旧图差异仅集中在暴露边界 1px 带及选中图标区（共 2692 px） |
| 水平帧 | 新旧图除选中图标外无差异（水平本层本就按通用分支绘制，无回归） |
| 选中图标（带 `VOXEL_CAPTURE_CURSOR=600,360`） | 水平：红锤子 225 px `x∈[578,593] y∈[342,377]`、绿方块 450 px `x∈[605,619] y∈[345,374]`；垂直：光标落在空气/不可放格 → 两半全红 675 px `x∈[578,619] y∈[342,377]` |
| 新增测试 | 无新增测试函数；修改 2 个既有测试的断言以匹配新语义（`render_wgpu` 仍 33 项） |

## 四、经验

- 旧规则（第八轮「暴露边界格不画倒角，怕切面边缘太亮」）与第九轮「非实心邻居露边」语义冲突，改合并判据时必须连同豁免一起清掉，否则会出现「该亮的地方反而最平」的反直觉效果。
- 实机对比旧/新截图是定位这类像素级问题最快的方式：diff 只落在 1px 边界带 + 选中图标区，即可确认改动范围精确。
