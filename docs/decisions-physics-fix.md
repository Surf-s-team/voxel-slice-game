# 决策记录：物理瞬移/卡方块修复（round11 反馈1 第二次进攻）

主题：撞墙回弹修复（commit 1470191）后实机仍瞬移+卡进方块无法动弹。

## 已查证事实（代码取证 2027-01-02）

- `crates/game/src/lib.rs` 物理核心：`sweep_axis`(:332) SUBSTEP=0.05 逐步试探 + 10 次二分；`move_horiz`(:371) 分轴移动；`try_step_up`(:400) STEP_HEIGHT=1.25、RISE_STEP=0.025 同 tick 抬到位+提交水平位移；`apply_gravity`(:554) GRAVITY=14、TERMINAL_VY=-24；`aabb_intersects_solid`(:310) EPS=1e-4。
- `try_step_up` 抬升提交时 `self.pos[1] = y`（最多 +1.25 格）且 `self.pos[axis] = probe[axis]`——单 tick 内玩家可瞬移 1.25 格高 + 一段水平距离，这是「瞬移」的合法来源之一（auto_step=false 时 `move_horiz(dx,dz,horizontal && self.auto_step)` 不触发，settings.toml auto_step=false，实机不生效；但 settings GUI 可改）。
- `sweep_axis` 的二分在「中间态 AABB 不相交、但整个位移终点相交」时可能把玩家留在**贴合阻挡面但下一步立即再撞**的位置；相邻两 tick 水平输入方向相反时表现成抖动/回弹。
- 卡死候选根因（待与用户复现路径对照）：
  1. **玩家卡进方块后无脱困机制**：`aabb_intersects_solid` 为真时 sweep_axis 全部方向二分 lo≈0，玩家完全无法移动；现有代码没有任何「出生点回传/自动脱困」逻辑。
  2. `try_step_up` 把玩家抬到 `y + rise`（rise 最高 1.25 > STEP_HEIGHT 名义 1 格台阶），若抬进头顶方块（2 格高通道），会瞬间处于嵌墙状态 → 下一 tick 所有轴扫掠被挡死 → 卡死。
  3. `stream_if_needed` 卸载未修改区块（radius=2）：玩家走到加载边界时，脚下区块可能被卸载 → `get_block` 返回 Air → 玩家下坠 → 新区块生成后玩家在实心内部 → 卡死（瞬移感=坠落多个格后突然被支撑面接住）。
  4. `unload_far` 卸载判定用 `self.loaded`（HashSet<ChunkPos>），跨区块 `load_around` 先 `insert_chunk` 生成——**区块生成不保证与玩家移动同步**，但 wanted 半径 2（5x5 区块=80 格）远大于视距，边界卸载风险低。
- 环境：settings.toml auto_step=false、plane_only=true、radius=2；无 world.sav（F5 才保存）。
- 长期记忆 grill 偏好：拷问选项必须 ask_user_question 弹可点击选项。

## 待定问题（grill 拷打中）

- ~~瞬移/卡死的具体复现路径~~ → **第一轮结论（用户 m15850）**：
  - 场景：撞墙/上台阶时；复现路径：「往左一直走撞方块就大概率发生」
  - 幅度：**跨多格传送**（不是 1 格内抖动）
  - 卡死状态：**嵌在方块内部**，无法动弹
  - ⚠️ 这与 settings.toml `auto_step=false` 矛盾：auto_step=false 时 `move_horiz(dx, dz, horizontal && self.auto_step)` 的 step_up=false，`try_step_up` 根本不该被调用。若实机仍瞬移跨格，说明：
    1. settings GUI 里 auto_step 被改回 true（需用户确认），或
    2. 存在非 try_step_up 路径造成跨格传送（如 `apply_gravity` 的 `pos[1] = top` 直接贴顶面；或卸载/加载区块边界导致 get_block 返回 Air→下坠→新区块生成后嵌墙），或
    3. main.rs 每帧重建/重置 Game（读档/重生成），把玩家拉回生成点或存档点。
  - 下一步取证：查 main.rs tick 循环与 InputState、查 auto_step 实际生效值、写复现测试。

## 根因确认与修复（2027-01-02，第二阶段）

- **根因：`sweep_axis` 尾部的 `.max(0.0)`（原 lib.rs:357）**。这是一处历史遗留的「y 不得低于 0」截断，却被用在**所有轴**上：负坐标区（x<0 或 z<0，世界生成完全合法支持负坐标）撞墙时，sweep 二分返回负坐标被直接截断到 0.0 → 玩家从 x=-5.x 瞬移到 x=0（Python 探针 physics_probe11.py 决定性复现：x=-5.5 左移撞 x=-7 墙，tick3 moved=5.65 直接传送到 x=0）。瞬移落点若有地形实心，下一 tick sweep 起点已碰撞 → lo=0 恒返回 0.0 → 永久卡死。完美匹配用户症状「往左一直走撞方块就大概率发生 + 跨多格传送 + 嵌在方块内部」。
- 为什么上次修复（1470191）无效：那次只删了二分后额外后退 1e-4 的漂移（贴墙微抖），没动 `.max(0.0)`，负坐标大瞬移路径原样保留。
- 修复：删除 `sweep_axis` 返回值上的 `.max(0.0)`（该约束对 y 轴「防掉出世界」本就无意义——y 允许为负，探针与既有测试均验证过）。
- 回归测试（game crate，2 项新增）：`negative_coordinate_wall_contact_never_teleports_to_origin`（负坐标区 x=-5.5 左移撞 x=-7 墙，断言停驻 x=-5.7±0.01 即墙 x=-7 右面 -6.0 减半宽 0.3，且每 tick 不瞬移）与 `negative_coordinate_rest_at_wall_is_stable_and_unstuck`（贴墙静置稳定、挖墙后可继续前进）。
- 验证：cargo test --workspace 171 passed / 0 failed（game 78→80）；cargo check --all-targets 0 warning；实机 demo 截图正常（水平/垂直渲染无回归）。

