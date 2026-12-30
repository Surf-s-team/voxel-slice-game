//! 切片投影：3D 世界坐标 <-> 2D 屏幕格坐标的唯一换算层。
//! 重力恒为 -Y，不随模式改变。
//!
//! 两种视图都是从世界外侧向内看的「有向正交投影」，不再有穿过玩家的剖切面：
//!
//! * 水平模式（俯视）：相机在天空顶 `y = TOP_DOWN_SEARCH_TOP` 垂直向下看（视线沿 -Y）。
//!   屏幕平面格 (u, v) 对应世界列 (x, z) = (u, v)；对该列从 y = TOP_DOWN_SEARCH_TOP 到 y = 0
//!   逐层向下找第一个「可见命中」块（不透明块或水，见 [`SliceCamera::is_visible_from_above`]）。
//!   空气 / 梯子 / 树苗不遮挡，水会挡住其下的海底。结果只取决于世界本身，与玩家高度、
//!   洞穴状态、任何偏移都无关：山洞在俯视下看到的仍是它上方的岩层/地表。
//!
//! * 垂直模式（侧视）：相机悬在命名方位那一侧的世界之外，朝世界内部水平看。
//!
//!   | 朝向  | 相机所在侧  | 视线方向 | 屏幕 u（向右为 +u） | 屏幕 v |
//!   |-------|-------------|----------|---------------------|--------|
//!   | South | +Z 侧（南） | -Z       | u = +x              | v = -y |
//!   | North | -Z 侧（北） | +Z       | u = -x              | v = -y |
//!   | East  | +X 侧（东） | -X       | u = -z              | v = -y |
//!   | West  | -X 侧（西） | +X       | u = +z              | v = -y |
//!
//!   每个屏幕格 (u, v) 对应一条与视深轴平行的射线（世界 y = -v）。射线从相机侧边界
//!   出发，沿视深轴覆盖玩家所在深度两侧各 `VERTICAL_SCAN_DEPTH` 格（64 格，足以完整
//!   包住半径 2 区块的全部已加载地形），逐格向内推进，取第一个可见命中块。近处的墙
//!   挡住后面的墙，也挡住恰好位于玩家所在列的更远方块。命中块的 `Sample.depth` 是它
//!   距相机侧边界的步数（0 = 最靠近相机的一列），只作纵深信息，不参与着色
//!   （`dim = false`，整幅画面是干净的真实投影，不再有「暗剪影」压暗）。
//!
//! 相机 `center` 始终跟随玩家：水平为 [px, pz]；垂直为玩家头部 `(px, py+2, pz)` 的平面
//! 投影 `[u, -(py+2)]`，因此玩家足底恒在屏幕中心下方 2 格。玩家深度不参与采样列的
//! 选择，只决定扫描窗口的中心（窗口足够大，完整包住已加载世界）。
//!
//! 两种模式都没有 `cutaway_*` 剖切面：`cave_mode` 仅作「玩家头顶是否有遮挡」的提示信息
//! （HUD/截图命名），不改变任何采样结果。

use core_world::{BlockId, VoxelWorld};

/// 俯视投影扫描上界（含）：世界地形只生成到 y <= 31，天空从更高处向下看。
/// 扫描范围为 y ∈ [0, TOP_DOWN_SEARCH_TOP]；世界无界，这里是有限扫描边界。
pub const TOP_DOWN_SEARCH_TOP: i32 = 48;

/// 垂直（侧视）投影沿视深方向的扫描半程：相机侧边界在玩家所在深度 + 本值，
/// 远侧边界在玩家所在深度 - 本值。已加载区块半径 2：水平方向最远覆盖玩家 ±47 格，
/// 64 可完整覆盖并留有余量。
pub const VERTICAL_SCAN_DEPTH: i32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// 水平面：从天空向 -Y 俯视整个世界的 XZ 正交投影（取每列最高可见块）
    Horizontal,
    /// 垂面：从屏幕外侧向世界内部水平看的第一命中正交投影（XY 或 ZY 平面）
    Vertical,
}

/// 侧向投影的相机方位：相机位于所命名的那一侧，朝世界内部看。
/// South = 相机在南侧(+Z)向北看（视线 -Z）；North = 北侧(-Z)向南看（+Z）；
/// East = 东侧(+X)向西看（-X）；West = 西侧(-X)向东看（+X）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Facing {
    North,
    South,
    East,
    West,
}

#[derive(Clone, Copy, Debug)]
pub struct SliceCamera {
    pub mode: SliceMode,
    pub facing: Facing,
    /// 玩家世界位置（格坐标，足底）
    pub player: [i32; 3],
    /// 屏幕中心对应的平面格坐标：水平 = [px, pz]；垂直 = [u_p, -(py+2)]（玩家头部的投影）
    pub center: [i32; 2],
    /// 玩家头顶是否被不透明方块覆盖（地下 / 山洞 / 建筑内），仅作提示信息。
    /// 仅在水平模式结合世界数据更新；垂面模式恒为 false。不改变任何采样结果。
    pub cave_mode: bool,
}

impl SliceCamera {
    pub fn new(mode: SliceMode, player: [i32; 3]) -> Self {
        let mut cam = Self {
            mode,
            facing: Facing::South,
            player,
            center: [player[0], player[2]],
            cave_mode: false,
        };
        cam.sync_to_player();
        cam
    }

    /// 切换模式时保持玩家居中（水平 [px,pz]；垂直玩家头部投影），不产生跳变。
    pub fn set_mode(&mut self, mode: SliceMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.sync_to_player();
    }

    /// 相机中心跟随玩家；`facing` 改变后也应调用以刷新垂直投影的 u 轴。
    pub fn sync_to_player(&mut self) {
        match self.mode {
            SliceMode::Horizontal => {
                self.center = [self.player[0], self.player[2]];
            }
            SliceMode::Vertical => {
                // 垂面屏幕坐标 v = -world_y，统一由 world_to_plane 求相机中心，
                // 保证玩家头部始终落在屏幕正中且朝向翻转后不镜像错位。
                self.center = self
                    .world_to_plane(self.player[0], self.player[1] + 2, self.player[2])
                    .unwrap_or([self.player[0], -(self.player[1] + 2)]);
            }
        }
        self.cave_mode = false;
    }

    /// 射线「可见命中」判定（俯视与侧视共用）：不透明块或水。
    /// 空气 / 梯子 / 树苗可穿过不遮挡；树叶、浆果丛、作物等不透明植物会挡住后面的方块。
    #[inline]
    pub fn is_visible_from_above(id: BlockId) -> bool {
        id.is_opaque() || id == BlockId::Water
    }

    /// 该方块是否构成「头顶遮挡」：不透明方块（不含水、梯子、树苗）。
    #[inline]
    pub fn is_cave_roof(id: BlockId) -> bool {
        id.is_opaque()
    }

    /// 从玩家头顶上方到天空检查是否存在遮挡方块，更新 `cave_mode`（纯提示，不影响采样）。
    pub fn update_cave_mode(&mut self, world: &VoxelWorld) {
        if self.mode != SliceMode::Horizontal {
            self.cave_mode = false;
            return;
        }
        let [px, py, pz] = self.player;
        self.cave_mode = (py + 2..=TOP_DOWN_SEARCH_TOP)
            .any(|y| Self::is_cave_roof(world.get_block(px, y, pz)));
    }

    /// 只读查询：玩家当前是否处于「头顶有遮挡」状态（仅水平模式可能为 true）。
    #[inline]
    pub fn in_cave(&self) -> bool {
        self.cave_mode && self.mode == SliceMode::Horizontal
    }

    /// 水平模式单列 (x,z) 的可见方块：从 y = TOP_DOWN_SEARCH_TOP 向下扫描到 y = 0，
    /// 返回第一个可见命中块的 (y, BlockId)。与玩家高度、cave_mode、任何偏移无关。
    /// 统一供 `sample` 与 `target_from_screen_cell` 使用，保证「所见即所挖」。
    pub fn visible_block_in_column(
        &self,
        world: &VoxelWorld,
        x: i32,
        z: i32,
    ) -> Option<(i32, BlockId)> {
        if self.mode != SliceMode::Horizontal {
            return None;
        }
        (0..=TOP_DOWN_SEARCH_TOP).rev().find_map(|y| {
            let id = world.get_block(x, y, z);
            Self::is_visible_from_above(id).then_some((y, id))
        })
    }

    /// 垂直投影的视深扫描参数：(相机侧边界坐标, 步进 ±1, 扫描列数)。
    /// 沿视深轴从相机侧边界走 `VERTICAL_SCAN_DEPTH*2` 步到远侧边界，
    /// 覆盖 [player_depth - VERTICAL_SCAN_DEPTH, player_depth + VERTICAL_SCAN_DEPTH]。
    fn vertical_scan(&self) -> (i32, i32, i32) {
        let d = VERTICAL_SCAN_DEPTH;
        let (center, toward_camera) = match self.facing {
            Facing::South => (self.player[2], 1), // 相机在 +Z，视线朝 -Z
            Facing::North => (self.player[2], -1), // 相机在 -Z，视线朝 +Z
            Facing::East => (self.player[0], 1),  // 相机在 +X，视线朝 -X
            Facing::West => (self.player[0], -1), // 相机在 -X，视线朝 +X
        };
        (center + toward_camera * d, -toward_camera, 2 * d + 1)
    }

    /// 垂直投影第 i 步（i = 0 为最靠近相机的一列）对应的 3D 世界格。
    /// 屏幕列由 u 决定，高度 y = -v 已由调用方换算。
    fn vertical_cell(&self, u: i32, y: i32, i: i32) -> [i32; 3] {
        let (start, step, _) = self.vertical_scan();
        let t = start + step * i;
        match self.facing {
            Facing::South => [u, y, t],
            Facing::North => [-u, y, t],
            Facing::East => [t, y, -u],
            Facing::West => [t, y, u],
        }
    }

    /// 平面格 (u,v) 对应射线在相机侧边界的参考格（不一定是实体块）：
    /// * HORIZONTAL：u=+X, v=+Z，参考格为天空顶 `[u, TOP_DOWN_SEARCH_TOP, v]`；
    /// * VERTICAL：参考格为最靠近相机的那一列扫描格——
    ///   South `[u, -v, pz+D]`、North `[-u, -v, pz-D]`、East `[px+D, -v, -u]`、West `[px-D, -v, u]`，
    ///   其中 D = `VERTICAL_SCAN_DEPTH`，px/pz 为 `player` 的坐标。
    /// 实际可见的命中块请用 `sample(world, u, v)`。
    pub fn plane_to_world(&self, u: i32, v: i32) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [u, TOP_DOWN_SEARCH_TOP, v],
            SliceMode::Vertical => self.vertical_cell(u, -v, 0),
        }
    }

    /// 世界坐标 -> 平面格 (u,v)。两种投影都是沿视轴的正交投影，恒返回 Some：
    /// * HORIZONTAL：`[x, z]`（任意高度都落到同一列）；
    /// * VERTICAL：South `[x, -y]`、North `[-x, -y]`、East `[-z, -y]`、West `[z, -y]`。
    /// 不要求点位于某个切片层；保留 `Option` 仅为兼容既有调用方。
    pub fn world_to_plane(&self, x: i32, y: i32, z: i32) -> Option<[i32; 2]> {
        Some(match self.mode {
            SliceMode::Horizontal => [x, z],
            SliceMode::Vertical => match self.facing {
                Facing::South => [x, -y],
                Facing::North => [-x, -y],
                Facing::East => [-z, -y],
                Facing::West => [z, -y],
            },
        })
    }

    /// 该世界格在视轴上距相机侧扫描起点的步数：
    /// 水平 = `TOP_DOWN_SEARCH_TOP - y`；垂直 = 沿视深轴到相机侧边界的格数（0 = 最靠近相机）。
    /// 用于判断「命中块在玩家之前还是之后」（如垂直投影的玩家标记是否被遮挡）。
    pub fn ray_depth(&self, pos: [i32; 3]) -> i32 {
        match self.mode {
            SliceMode::Horizontal => TOP_DOWN_SEARCH_TOP - pos[1],
            SliceMode::Vertical => {
                let (start, step, _) = self.vertical_scan();
                let t = match self.facing {
                    Facing::South | Facing::North => pos[2],
                    Facing::East | Facing::West => pos[0],
                };
                (t - start) * step
            }
        }
    }

    /// 沿视线朝相机方向走一步的单位格向量（`ray_depth` 恰好减 1）。
    /// 右键放置新方块时用它把方块放在「命中块与相机之间的紧邻格」：新块投影后仍落在
    /// 同一个屏幕格（高亮格）里，而不是固定往世界 +Y 上方偏移。
    /// * 水平俯视：相机在天空，朝相机 = +Y，即命中块正上方一格（新块成为该列新的顶层可见块）；
    /// * 垂直侧视：朝相机 = 相机所在方位那一侧（South +Z / North -Z / East +X / West -X）。
    pub fn toward_camera_step(&self) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [0, 1, 0],
            SliceMode::Vertical => match self.facing {
                Facing::South => [0, 0, 1],
                Facing::North => [0, 0, -1],
                Facing::East => [1, 0, 0],
                Facing::West => [-1, 0, 0],
            },
        }
    }

    /// 屏幕格坐标（相机中心在左上是偏移的）-> 平面格坐标。
    pub fn screen_cell_to_plane(&self, sx: i32, sy: i32, half_w: i32, half_h: i32) -> [i32; 2] {
        [self.center[0] + sx - half_w, self.center[1] + sy - half_h]
    }

    pub fn plane_to_screen_cell(&self, u: i32, v: i32, half_w: i32, half_h: i32) -> [i32; 2] {
        [u - self.center[0] + half_w, v - self.center[1] + half_h]
    }

    /// 物理像素（相对视口左上角）-> 屏幕格坐标。
    /// 与 render_wgpu::FrameBuffer 的 `sx * TILE_PX` 绘制规则互逆，并做边界钳制。
    /// 视口不是整格倍数时，先按 `half_w*2 * TILE_PX` 居中留出左右/上下边距，
    /// 使鼠标格与 draw_slice_with_marker 的格坐标完全对齐。
    pub fn pixel_to_screen_cell(
        &self,
        px: f64,
        py: f64,
        view_w: u32,
        view_h: u32,
        tile_px: u32,
        half_w: i32,
        half_h: i32,
    ) -> [i32; 2] {
        let tile = tile_px.max(1) as f64;
        let max_x = (half_w * 2 - 1).max(0);
        let max_y = (half_h * 2 - 1).max(0);
        let off_x = ((view_w as f64 - (max_x + 1) as f64 * tile).max(0.0) / 2.0).floor();
        let off_y = ((view_h as f64 - (max_y + 1) as f64 * tile).max(0.0) / 2.0).floor();
        let sx = ((px - off_x) / tile).floor() as i32;
        let sy = ((py - off_y) / tile).floor() as i32;
        let cap_x = (view_w as f64 / tile).floor() as i32 - 1;
        let cap_y = (view_h as f64 / tile).floor() as i32 - 1;
        [sx.clamp(0, cap_x), sy.clamp(0, cap_y)]
    }

    /// 采样一个屏幕格对应的可见块（真正的投影命中）：
    /// * 水平：从天空向下第一命中，顶面图集 `atlas_tile(true)`，`dim=false, depth=0`；
    /// * 垂直：从相机侧向世界内部第一命中，侧面图集 `atlas_tile(false)`，`dim=false`，
    ///   `depth` = 命中块距相机侧边界的步数（0 = 最靠近相机）。
    /// 整条射线都没有命中时返回 None。
    pub fn sample(&self, world: &VoxelWorld, u: i32, v: i32) -> Option<Sample> {
        match self.mode {
            SliceMode::Horizontal => {
                let (y, id) = self.visible_block_in_column(world, u, v)?;
                Some(Sample {
                    tile: id.atlas_tile(true),
                    dim: false,
                    depth: 0,
                    world_pos: [u, y, v],
                    block: id,
                })
            }
            SliceMode::Vertical => {
                let y = -v;
                let (_, _, len) = self.vertical_scan();
                for i in 0..len {
                    let pos = self.vertical_cell(u, y, i);
                    let id = world.get_block(pos[0], pos[1], pos[2]);
                    if Self::is_visible_from_above(id) {
                        return Some(Sample {
                            tile: id.atlas_tile(false),
                            dim: false,
                            depth: i,
                            world_pos: pos,
                            block: id,
                        });
                    }
                }
                None
            }
        }
    }
}

/// 一个屏幕格的投影命中结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// 图集 tile：水平取顶面（`atlas_tile(true)`），垂直取侧面（`atlas_tile(false)`）
    pub tile: u16,
    /// 是否压暗。两种投影现在都是干净的真实投影，恒为 false（保留字段供渲染/未来深度雾使用）。
    pub dim: bool,
    /// 纵深：水平恒为 0（命中即该列最高可见块）；垂直为命中块距相机侧边界的步数（0 = 最近）。
    pub depth: i32,
    /// 命中方块的真实世界坐标
    pub world_pos: [i32; 3],
    pub block: BlockId,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用独立暴力扫描：俯视，从 TOP 向下第一命中。
    fn brute_horizontal(world: &VoxelWorld, x: i32, z: i32) -> Option<(i32, BlockId)> {
        (0..=TOP_DOWN_SEARCH_TOP).rev().find_map(|y| {
            let id = world.get_block(x, y, z);
            (id.is_opaque() || id == BlockId::Water).then_some((y, id))
        })
    }

    fn brute_hit(world: &VoxelWorld, p: [i32; 3]) -> bool {
        let id = world.get_block(p[0], p[1], p[2]);
        id.is_opaque() || id == BlockId::Water
    }

    /// 测试用独立暴力扫描：垂直，按朝向从相机侧向远侧逐格找第一命中。
    fn brute_vertical(world: &VoxelWorld, cam: &SliceCamera, u: i32, v: i32) -> Option<[i32; 3]> {
        let y = -v;
        let d = VERTICAL_SCAN_DEPTH;
        let [px, _, pz] = cam.player;
        match cam.facing {
            Facing::South => (pz - d..=pz + d)
                .rev()
                .map(|z| [u, y, z])
                .find(|p| brute_hit(world, *p)),
            Facing::North => (pz - d..=pz + d)
                .map(|z| [-u, y, z])
                .find(|p| brute_hit(world, *p)),
            Facing::East => (px - d..=px + d)
                .rev()
                .map(|x| [x, y, -u])
                .find(|p| brute_hit(world, *p)),
            Facing::West => (px - d..=px + d)
                .map(|x| [x, y, u])
                .find(|p| brute_hit(world, *p)),
        }
    }

    /// 简单确定性伪随机，用于构造合成的 3D 世界。
    fn hash3(x: i32, y: i32, z: i32) -> u32 {
        let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
            ^ (y as u32).wrapping_mul(0x85EB_CA6B)
            ^ (z as u32).wrapping_mul(0xC2B2_AE35);
        h ^= h >> 15;
        h = h.wrapping_mul(0x2C1B_3C6D);
        h ^= h >> 12;
        h
    }

    #[test]
    fn horizontal_projection_roundtrip() {
        let cam = SliceCamera::new(SliceMode::Horizontal, [10, 5, -3]);
        // 水平投影的相机侧参考格在天空顶，与玩家高度无关
        let w = cam.plane_to_world(7, -2);
        assert_eq!(w, [7, TOP_DOWN_SEARCH_TOP, -2]);
        assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([7, -2]));
        // 俯视：任意高度的世界点都投影到同一 (x,z) 格
        for y in [-40, 0, 5, 6, 31, TOP_DOWN_SEARCH_TOP, 200] {
            assert_eq!(cam.world_to_plane(7, y, -2), Some([7, -2]), "y={y}");
        }
        // 水平投影与朝向无关
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut c = cam;
            c.facing = facing;
            c.sync_to_player();
            assert_eq!(c.center, [10, -3], "{facing:?}");
            assert_eq!(c.world_to_plane(7, 9, -2), Some([7, -2]), "{facing:?}");
        }
    }

    #[test]
    fn top_down_samples_highest_surface_block() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 4, 5, BlockId::OreIron); // 地下矿
        world.set_block(3, 5, 5, BlockId::Dirt); // 地下土
        world.set_block(3, 6, 5, BlockId::Grass); // 地表草
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]); // 玩家在地下
        let s = cam.sample(&world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Grass, "top-down must show highest surface, not player layer");
        assert_eq!(s.world_pos, [3, 6, 5]);
        assert_eq!(s.tile, BlockId::Grass.atlas_tile(true));
        assert!(!s.dim);
        assert_eq!(s.depth, 0);
        assert_eq!(cam.visible_block_in_column(&world, 3, 5), Some((6, BlockId::Grass)));
    }

    #[test]
    fn top_down_ignores_player_height_and_never_lifts_roof() {
        let mut world = VoxelWorld::new();
        world.set_block(4, 2, 5, BlockId::OreIron); // 洞底矿脉
        world.set_block(4, 3, 5, BlockId::Stone); // 洞底地板
        world.set_block(4, 8, 5, BlockId::Dirt); // 洞顶盖
        world.set_block(6, 5, 5, BlockId::Grass); // 邻近正常地表
        world.set_block(6, 4, 5, BlockId::Dirt);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [4, 4, 5]);
        let reference = cam.sample(&world, 4, 5).unwrap();
        assert_eq!(reference.block, BlockId::Dirt, "cave under a roof shows the roof from above");
        assert_eq!(reference.world_pos, [4, 8, 5]);
        assert!(!reference.dim, "projection must not use cave dimming");
        // 玩家处于任意高度（地下 / 洞内 / 洞顶之上 / 高空）：采样结果完全相同
        for py in [-10, 1, 2, 3, 4, 5, 7, 8, 9, 12, 31, 40, 60] {
            cam.player = [4, py, 5];
            cam.sync_to_player();
            cam.update_cave_mode(&world);
            let s = cam.sample(&world, 4, 5).unwrap();
            assert_eq!(
                (s.block, s.world_pos, s.dim, s.depth, s.tile),
                (reference.block, reference.world_pos, reference.dim, reference.depth, reference.tile),
                "player y={py}"
            );
            let other = cam.sample(&world, 6, 5).unwrap();
            assert_eq!((other.block, other.world_pos), (BlockId::Grass, [6, 5, 5]), "player y={py}");
        }
        // 地下时 cave_mode 仍可提示「头顶有遮挡」，但它不影响上面的采样结果
        cam.player = [4, 4, 5];
        cam.sync_to_player();
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
        assert_eq!(cam.sample(&world, 4, 5).unwrap().block, BlockId::Dirt);
    }

    #[test]
    fn top_down_water_is_visible_and_not_dimmed() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 2, 5, BlockId::Sand);
        world.set_block(3, 3, 5, BlockId::Water);
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]);
        let s = cam.sample(&world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Water);
        assert_eq!(s.world_pos, [3, 3, 5]);
        assert!(!s.dim);
        assert_eq!(s.tile, BlockId::Water.atlas_tile(true));
    }

    #[test]
    fn top_down_tall_pillar_hides_ground_beneath_it() {
        let mut world = VoxelWorld::new();
        world.set_block(10, 5, 10, BlockId::Grass); // 远处地面
        world.set_block(11, 5, 10, BlockId::Grass); // 相邻列
        for y in 6..=30 {
            world.set_block(10, y, 10, BlockId::Wood); // 远处高柱
        }
        world.set_block(10, 31, 10, BlockId::Leaves); // 柱顶树冠
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        let pillar = cam.sample(&world, 10, 10).unwrap();
        assert_eq!(pillar.block, BlockId::Leaves, "topmost block of the distant pillar wins");
        assert_eq!(pillar.world_pos, [10, 31, 10]);
        // 移走柱顶树叶 → 露出树干顶；整根柱子移走 → 才露出地面
        world.set_block(10, 31, 10, BlockId::Air);
        assert_eq!(cam.sample(&world, 10, 10).unwrap().world_pos, [10, 30, 10]);
        for y in 6..=30 {
            world.set_block(10, y, 10, BlockId::Air);
        }
        let ground = cam.sample(&world, 10, 10).unwrap();
        assert_eq!((ground.block, ground.world_pos), (BlockId::Grass, [10, 5, 10]));
        // 相邻列不受影响
        assert_eq!(cam.sample(&world, 11, 10).unwrap().world_pos, [11, 5, 10]);
    }

    #[test]
    fn top_down_non_opaque_blocks_do_not_hide_but_leaves_and_water_do() {
        let mut world = VoxelWorld::new();
        world.set_block(2, 5, 2, BlockId::Stone);
        world.set_block(2, 6, 2, BlockId::Ladder);
        world.set_block(2, 7, 2, BlockId::Sapling);
        world.set_block(2, 8, 2, BlockId::Air);
        let cam = SliceCamera::new(SliceMode::Horizontal, [2, 6, 2]);
        let s = cam.sample(&world, 2, 2).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Stone, [2, 5, 2]), "ladder/sapling must not hide stone");
        // 树叶不透明：挡住下面的石头
        world.set_block(2, 9, 2, BlockId::Leaves);
        let s = cam.sample(&world, 2, 2).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Leaves, [2, 9, 2]));
        // 水也是命中：挡住石头
        let mut w2 = VoxelWorld::new();
        w2.set_block(2, 5, 2, BlockId::Stone);
        w2.set_block(2, 6, 2, BlockId::Water);
        w2.set_block(2, 7, 2, BlockId::Ladder);
        let s = cam.sample(&w2, 2, 2).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Water, [2, 6, 2]));
    }

    #[test]
    fn top_down_scan_covers_documented_bounds() {
        let mut world = VoxelWorld::new();
        let cam = SliceCamera::new(SliceMode::Horizontal, [0, 6, 0]);
        assert_eq!(cam.sample(&world, 0, 0), None, "empty column has no hit");
        // 扫描上界本身被包含
        world.set_block(0, TOP_DOWN_SEARCH_TOP, 0, BlockId::Stone);
        assert_eq!(cam.sample(&world, 0, 0).unwrap().world_pos, [0, TOP_DOWN_SEARCH_TOP, 0]);
        // 上界之上的方块不在有限扫描窗口内
        world.set_block(0, TOP_DOWN_SEARCH_TOP + 1, 0, BlockId::Plank);
        assert_eq!(cam.sample(&world, 0, 0).unwrap().block, BlockId::Stone);
        // 最底层 y=0 被包含
        world.set_block(1, 0, 1, BlockId::Bedrock);
        assert_eq!(cam.sample(&world, 1, 1).unwrap().world_pos, [1, 0, 1]);
        // 负坐标列同样工作
        world.set_block(-7, 3, -9, BlockId::Sand);
        assert_eq!(cam.sample(&world, -7, -9).unwrap().world_pos, [-7, 3, -9]);
    }

    #[test]
    fn top_down_matches_bruteforce_on_synthetic_terrain() {
        let mut world = VoxelWorld::new();
        let palette = [
            BlockId::Stone,
            BlockId::Dirt,
            BlockId::Grass,
            BlockId::Wood,
            BlockId::Leaves,
            BlockId::Water,
            BlockId::Ladder,
            BlockId::Sapling,
            BlockId::BerryBush,
            BlockId::Sand,
            BlockId::OreIron,
        ];
        for x in -10..=10 {
            for z in -10..=10 {
                let surface = 2 + (hash3(x, 0, z) % 24) as i32;
                for y in 0..=surface {
                    if hash3(x, y, z) % 9 == 0 {
                        continue; // 空洞
                    }
                    let id = if y == surface {
                        BlockId::Grass
                    } else {
                        palette[(hash3(x, y, z) as usize) % palette.len()]
                    };
                    world.set_block(x, y, z, id);
                }
                // 地表上方零散的非遮挡/遮挡物
                let extra = (hash3(z, 99, x) % 6) as i32;
                if extra > 0 {
                    world.set_block(x, surface + 1 + extra, z, palette[(extra as usize) % 4]);
                }
            }
        }
        for py in [1, 9, 25, 47] {
            let cam = SliceCamera::new(SliceMode::Horizontal, [3, py, -4]);
            for x in -12..=12 {
                for z in -12..=12 {
                    let got = cam.sample(&world, x, z).map(|s| (s.world_pos, s.block));
                    let want = brute_horizontal(&world, x, z).map(|(y, id)| ([x, y, z], id));
                    assert_eq!(got, want, "column ({x},{z}) player y={py}");
                    if let Some(s) = cam.sample(&world, x, z) {
                        assert!(!s.dim);
                        assert_eq!(s.depth, 0);
                        assert_eq!(s.tile, s.block.atlas_tile(true));
                        assert_eq!(s.world_pos[0], x);
                        assert_eq!(s.world_pos[2], z);
                    }
                }
            }
        }
    }

    #[test]
    fn cave_mode_detects_overhead_cover_and_recovers() {
        let mut world = VoxelWorld::new();
        world.set_block(4, 3, 5, BlockId::Stone); // 脚下地板
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [4, 4, 5]);
        cam.update_cave_mode(&world);
        assert!(!cam.in_cave(), "open sky must not enter cave mode");

        world.set_block(4, 8, 5, BlockId::Dirt); // 头顶盖一层土
        cam.update_cave_mode(&world);
        assert!(cam.in_cave(), "overhead opaque block must enter cave mode");

        world.set_block(4, 8, 5, BlockId::Air); // 移走遮挡
        cam.update_cave_mode(&world);
        assert!(!cam.in_cave(), "leaving cover must clear cave mode");
    }

    #[test]
    fn mode_switch_clears_cave_state() {
        let mut world = VoxelWorld::new();
        world.set_block(4, 7, 5, BlockId::Dirt);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [4, 4, 5]);
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
        cam.set_mode(SliceMode::Vertical);
        assert!(!cam.in_cave());
        cam.update_cave_mode(&world);
        assert!(!cam.in_cave(), "vertical projection has no cave flag");
        cam.set_mode(SliceMode::Horizontal);
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
    }

    #[test]
    fn vertical_projection_roundtrip_all_facings() {
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
            cam.facing = facing;
            cam.sync_to_player();
            for (u, v) in [(0, 0), (3, -5), (-2, 7)] {
                let w = cam.plane_to_world(u, v);
                assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([u, v]), "{facing:?}");
                assert_eq!(w[1], -v, "screen v increases downward => world y decreases");
                assert_eq!(cam.ray_depth(w), 0, "plane_to_world must be the camera-side boundary cell");
            }
            // 任意深度的世界点都投影到同一屏幕格（不再要求位于某个切片层）
            for depth in [-60, -1, 0, 1, 33, 60] {
                let p = match facing {
                    Facing::South | Facing::North => [4, 9, -6 + depth],
                    Facing::East | Facing::West => [4 + depth, 9, -6],
                };
                let [u, v] = cam.world_to_plane(p[0], p[1], p[2]).expect("vertical projection always defined");
                assert_eq!(cam.plane_to_world(u, v)[1], p[1], "{facing:?}");
                let toward = if matches!(facing, Facing::South | Facing::East) { 1 } else { -1 };
                assert_eq!(cam.ray_depth(p), VERTICAL_SCAN_DEPTH - toward * depth, "{facing:?}: player depth is the scan window centre");
                assert_eq!(v, -9, "{facing:?}");
            }
        }
    }

    #[test]
    fn vertical_boundary_reference_point_is_on_camera_side() {
        let d = VERTICAL_SCAN_DEPTH;
        let base = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]); // [px, py, pz]
        let expect = |facing: Facing, u: i32, v: i32| -> [i32; 3] {
            match facing {
                Facing::South => [u, -v, -6 + d],
                Facing::North => [-u, -v, -6 - d],
                Facing::East => [4 + d, -v, -u],
                Facing::West => [4 - d, -v, u],
            }
        };
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = base;
            cam.facing = facing;
            for (u, v) in [(1, -9), (-3, 4), (0, 0)] {
                assert_eq!(cam.plane_to_world(u, v), expect(facing, u, v), "{facing:?} ({u},{v})");
            }
        }
    }

    #[test]
    fn mode_switch_keeps_player_centered() {
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [12, 4, 8]);
        assert_eq!(cam.center, [12, 8]);
        cam.set_mode(SliceMode::Vertical);
        // 垂直：中心 = 玩家头部 (12, 6, 8) 的平面投影 [u, -(py+2)]
        assert_eq!(cam.center, [12, -6]);
        // 玩家足底投影在中心下方 2 格
        assert_eq!(cam.world_to_plane(12, 4, 8), Some([12, -4]));
        cam.set_mode(SliceMode::Horizontal);
        assert_eq!(cam.center, [12, 8]);
        assert_eq!(cam.sample(&VoxelWorld::new(), 12, 8), None);
    }

    #[test]
    fn vertical_center_maps_headroom_to_screen_center() {
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
            cam.facing = facing;
            cam.sync_to_player();
            let [u, v] = cam.screen_cell_to_plane(25, 15, 25, 15);
            // 屏幕中心格映射到玩家头部的投影格；参考点在世界 y=11 的相机侧边界
            assert_eq!(cam.plane_to_world(u, v)[1], 11, "{facing:?}");
            assert_eq!(cam.world_to_plane(4, 11, -6), Some([u, v]), "{facing:?}");
            // 玩家足底在屏幕中心下方 2 格，仍有大片可见的天空/地面
            let [pu, pv] = cam.world_to_plane(4, 9, -6).expect("player always projects in vertical mode");
            assert_eq!([pu, pv], [u, v + 2], "{facing:?}");
        }
    }

    #[test]
    fn vertical_first_hit_returns_nearest_block_toward_camera() {
        let mut world = VoxelWorld::new();
        // 玩家 (2,3,5)，朝南：相机在 +Z 侧向 -Z 看。同一视线 (x=2, y=3) 上放三块：
        world.set_block(2, 3, 4, BlockId::Stone); // 玩家身后（远侧）
        world.set_block(2, 3, 8, BlockId::Plank); // 玩家前方（相机侧）
        world.set_block(2, 3, 12, BlockId::Dirt); // 更靠近相机
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 3, 5]);
        let start = 5 + VERTICAL_SCAN_DEPTH;
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Dirt, [2, 3, 12]));
        assert_eq!(s.depth, start - 12);
        assert!(!s.dim);
        assert_eq!(s.tile, BlockId::Dirt.atlas_tile(false));
        // 依次移走近处的块 → 第一命中逐步后退
        world.set_block(2, 3, 12, BlockId::Air);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos, s.depth), (BlockId::Plank, [2, 3, 8], start - 8));
        world.set_block(2, 3, 8, BlockId::Air);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos, s.depth), (BlockId::Stone, [2, 3, 4], start - 4));
        world.set_block(2, 3, 4, BlockId::Air);
        assert_eq!(cam.sample(&world, 2, -3), None);
        // 其它列/其它高度不受影响
        assert_eq!(cam.sample(&world, 3, -3), None);
        assert_eq!(cam.sample(&world, 2, -4), None);
    }

    #[test]
    fn vertical_wall_between_camera_and_player_hides_player_depth() {
        let mut world = VoxelWorld::new();
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 3, 5]); // 朝南，相机在 +Z
        // 玩家所在列 (x=2, y=3)：玩家深度 z=5 处有块，相机与玩家之间 z=6 有墙
        world.set_block(2, 3, 5, BlockId::Stone);
        world.set_block(2, 3, 6, BlockId::Plank);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Plank, [2, 3, 6]), "nearer wall hides the block at the player's depth");
        let player_pos = [2, 3, 5];
        assert!(s.depth < cam.ray_depth(player_pos), "hit is in front of the player => player is hidden");
        // 移走挡在相机与玩家之间的墙 → 玩家所在深度的块成为第一命中
        world.set_block(2, 3, 6, BlockId::Air);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Stone, [2, 3, 5]));
        assert_eq!(s.depth, cam.ray_depth(player_pos), "hit at the player's depth => player not occluded");
        // 玩家身后的块（z=4）在移走玩家深度块后才可见
        world.set_block(2, 3, 4, BlockId::Dirt);
        world.set_block(2, 3, 5, BlockId::Air);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Dirt, [2, 3, 4]));
        assert!(s.depth > cam.ray_depth(player_pos));
    }

    #[test]
    fn vertical_skips_air_ladder_sapling_but_water_blocks() {
        let mut world = VoxelWorld::new();
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 3, 5]);
        world.set_block(2, 3, 4, BlockId::Water); // 远侧的水：可见并挡住更远的块
        world.set_block(2, 3, 2, BlockId::Stone); // 水后面的石头被水挡住
        world.set_block(2, 3, 10, BlockId::Stone); // 最远的石头：只在前面全部不遮挡时命中
        world.set_block(2, 3, 7, BlockId::Ladder); // 相机侧：梯子不遮挡
        world.set_block(2, 3, 8, BlockId::Sapling); // 树苗不遮挡
        world.set_block(2, 3, 10, BlockId::Air);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Water, [2, 3, 4]));
        assert_eq!(s.tile, BlockId::Water.atlas_tile(false));
        // 不透明植物（树叶/浆果丛）会命中
        world.set_block(2, 3, 9, BlockId::Leaves);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::Leaves, [2, 3, 9]));
        world.set_block(2, 3, 9, BlockId::BerryBush);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!((s.block, s.world_pos), (BlockId::BerryBush, [2, 3, 9]));
        // 水/树叶/浆果都移走，只剩梯子/树苗/空气 → 整条射线无命中
        world.set_block(2, 3, 4, BlockId::Air);
        world.set_block(2, 3, 9, BlockId::Air);
        world.set_block(2, 3, 2, BlockId::Air);
        assert_eq!(cam.sample(&world, 2, -3), None);
    }

    #[test]
    fn vertical_facings_look_from_their_named_side() {
        // 玩家 (4,9,-6)。对每个朝向：Near 放在相机所在一侧 3 格，Far 放在反侧 3 格。
        let cases = [
            (Facing::South, [4, 9, -3], [4, 9, -9]),
            (Facing::North, [4, 9, -9], [4, 9, -3]),
            (Facing::East, [7, 9, -6], [1, 9, -6]),
            (Facing::West, [1, 9, -6], [7, 9, -6]),
        ];
        for (facing, near, far) in cases {
            let mut world = VoxelWorld::new();
            world.set_block(near[0], near[1], near[2], BlockId::Plank);
            world.set_block(far[0], far[1], far[2], BlockId::Stone);
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
            cam.facing = facing;
            cam.sync_to_player();
            let [u, v] = cam.world_to_plane(near[0], near[1], near[2]).unwrap();
            let s = cam.sample(&world, u, v).unwrap();
            assert_eq!((s.block, s.world_pos), (BlockId::Plank, near), "{facing:?}: camera-side block must be hit first");
            assert!(s.depth < cam.ray_depth([4, 9, -6]), "{facing:?}: near block is closer to the camera than the player");
            // 移走近块后，反侧的块可见
            world.set_block(near[0], near[1], near[2], BlockId::Air);
            let s = cam.sample(&world, u, v).unwrap();
            assert_eq!((s.block, s.world_pos), (BlockId::Stone, far), "{facing:?}");
            // 朝向翻转（相对方向）看到的第一块应换成原来反侧的那块
            cam.facing = match facing {
                Facing::South => Facing::North,
                Facing::North => Facing::South,
                Facing::East => Facing::West,
                Facing::West => Facing::East,
            };
            cam.sync_to_player();
            let [u2, v2] = cam.world_to_plane(far[0], far[1], far[2]).unwrap();
            let s = cam.sample(&world, u2, v2).unwrap();
            assert_eq!((s.block, s.world_pos), (BlockId::Stone, far), "opposite facing: {facing:?}");
        }
    }

    #[test]
    fn vertical_scan_window_bounds_are_documented_depth() {
        let d = VERTICAL_SCAN_DEPTH;
        let cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
        // 朝南：扫描 z ∈ [pz-D, pz+D] = [-70, 58]
        let mut world = VoxelWorld::new();
        world.set_block(4, 9, -6 + d + 1, BlockId::Stone); // 超出相机侧边界 → 不在窗口内
        assert_eq!(cam.sample(&world, 4, -9), None);
        world.set_block(4, 9, -6 + d, BlockId::Plank); // 恰在相机侧边界（第 0 步）
        let s = cam.sample(&world, 4, -9).unwrap();
        assert_eq!((s.block, s.world_pos, s.depth), (BlockId::Plank, [4, 9, -6 + d], 0));
        world.set_block(4, 9, -6 - d, BlockId::Water); // 恰在远侧边界（最后一步）
        world.set_block(4, 9, -6 - d - 1, BlockId::Stone); // 远侧之外 → 不可见
        world.set_block(4, 9, -6 + d, BlockId::Air);
        let s = cam.sample(&world, 4, -9).unwrap();
        assert_eq!((s.block, s.world_pos, s.depth), (BlockId::Water, [4, 9, -6 - d], 2 * d));
    }

    #[test]
    fn vertical_matches_bruteforce_on_synthetic_terrain_all_facings() {
        let mut world = VoxelWorld::new();
        let palette = [
            BlockId::Stone,
            BlockId::Dirt,
            BlockId::Grass,
            BlockId::Wood,
            BlockId::Leaves,
            BlockId::Water,
            BlockId::Ladder,
            BlockId::Sapling,
            BlockId::BerryBush,
            BlockId::Sand,
            BlockId::Air,
        ];
        for x in -14..=14 {
            for z in -14..=14 {
                let h = 2 + (hash3(x, 0, z) % 10) as i32;
                for y in 0..=h {
                    world.set_block(x, y, z, if y == h { BlockId::Grass } else { palette[(hash3(x, y, z) as usize) % 4] });
                }
                let extra = (hash3(z, 77, x) % 8) as i32;
                if extra > 0 {
                    let id = palette[(hash3(x, 55, z) as usize) % palette.len()];
                    world.set_block(x, h + extra, z, id);
                }
            }
        }
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [3, 8, -4]);
            cam.facing = facing;
            cam.sync_to_player();
            for sx in 0..=(2 * 14) {
                for sy in 0..=(2 * 12) {
                    let [u, v] = cam.screen_cell_to_plane(sx, sy, 14, 12);
                    let got = cam.sample(&world, u, v);
                    let want = brute_vertical(&world, &cam, u, v);
                    assert_eq!(got.map(|s| s.world_pos), want, "{facing:?} plane ({u},{v})");
                    if let Some(s) = got {
                        assert_eq!(s.world_pos[1], -v);
                        assert!(!s.dim);
                        assert_eq!(s.tile, s.block.atlas_tile(false));
                        assert_eq!(s.depth, cam.ray_depth(s.world_pos));
                        let [pu, pv] = cam.world_to_plane(s.world_pos[0], s.world_pos[1], s.world_pos[2]).unwrap();
                        assert_eq!([pu, pv], [u, v]);
                    }
                }
            }
        }
    }

    #[test]
    fn pixel_to_screen_cell_centers_and_clamps() {
        for mode in [SliceMode::Horizontal, SliceMode::Vertical] {
            let mut cam = SliceCamera::new(mode, [4, 9, -6]);
            for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
                cam.facing = facing;
                cam.sync_to_player();
                let (hw, hh, tile_px, view_w, view_h) = (30, 18, 16u32, 960u32, 576u32);
                for (sx, sy) in [(0, 0), (hw, hh), (hw * 2 - 1, hh * 2 - 1), (7, 12)] {
                    let px = (sx * tile_px as i32) as f64 + 8.0;
                    let py = (sy * tile_px as i32) as f64 + 8.0;
                    assert_eq!(
                        cam.pixel_to_screen_cell(px, py, view_w, view_h, tile_px, hw, hh),
                        [sx, sy],
                        "{mode:?} {facing:?} cell ({sx},{sy})"
                    );
                    let off_px = ((sx * tile_px as i32) as f64 + 8.0) + 3.0;
                    let off_py = ((sy * tile_px as i32) as f64 + 8.0) + 5.0;
                    assert_eq!(
                        cam.pixel_to_screen_cell(off_px, off_py, view_w + 6, view_h + 10, tile_px, hw, hh),
                        [sx, sy],
                        "non-tile-multiple viewport {mode:?} {facing:?} cell ({sx},{sy})"
                    );
                    // 屏幕格 <-> 平面格互逆
                    let plane = cam.screen_cell_to_plane(sx, sy, hw, hh);
                    assert_eq!(cam.plane_to_screen_cell(plane[0], plane[1], hw, hh), [sx, sy]);
                }
                assert_eq!(cam.pixel_to_screen_cell(-100.0, -100.0, view_w, view_h, tile_px, hw, hh), [0, 0]);
                assert_eq!(
                    cam.pixel_to_screen_cell(9999.0, 9999.0, view_w, view_h, tile_px, hw, hh),
                    [hw * 2 - 1, hh * 2 - 1]
                );
            }
        }
    }
}
