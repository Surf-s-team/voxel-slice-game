//! 切片投影：3D 世界坐标 <-> 2D 屏幕格坐标的唯一换算层。
//! 重力恒为 -Y，不随模式改变。
//!
//! 水平模式是从天空向下的「俯视投影」（不是固定高度剖面）：
//! 每个 (x,z) 列取可见的顶层方块；`cutaway_y` 是搜索起始高度（楼层上限），
//! `slice_offset` 调整该高度以实现上下楼层浏览。
//! 头顶被遮挡时进入洞穴模式：被遮挡的列跳过洞顶，从玩家附近向下投影洞底，
//! 未被洞顶覆盖的列维持普通俯视，呈现「掀顶」效果。

use core_world::{BlockId, VoxelWorld};

/// 俯视投影搜索的起始高度（含）：世界只生成到 y <= 31，天空从更高处向下看。
pub const TOP_DOWN_SEARCH_TOP: i32 = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// 水平面（星露谷视角）：从上向下投影的 XZ 俯视平面
    Horizontal,
    /// 垂面（泰拉瑞亚视角）：看 z = cutaway_z 的 XY 平面（或 x = cutaway_x 的 ZY 平面）
    Vertical,
}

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
    /// 水平模式：俯视搜索起始高度（楼层上限），从该 y 向下找第一个可见方块；
    /// 由 `player.y + 2 + slice_offset` 派生，不再限制视野只能看到这一层的剖面。
    pub cutaway_y: i32,
    /// 垂面切片深度
    pub cutaway_z: i32,
    pub cutaway_x: i32,
    /// 屏幕中心对应的平面格坐标（用于卷动/跟随）
    pub center: [i32; 2],
    /// 玩家头顶是否被实心/不透明方块覆盖（地下 / 山洞 / 建筑内）。
    /// 仅在水平模式结合世界数据更新；垂面模式恒为 false。
    pub cave_mode: bool,
}

impl SliceCamera {
    pub fn new(mode: SliceMode, player: [i32; 3]) -> Self {
        let mut cam = Self {
            mode,
            facing: Facing::South,
            player,
            cutaway_y: player[1],
            cutaway_z: player[2],
            cutaway_x: player[0],
            center: [player[0], player[2]],
            cave_mode: false,
        };
        cam.sync_to_player();
        cam
    }

    /// 切换模式时保持玩家所在切片，不产生跳变。
    pub fn set_mode(&mut self, mode: SliceMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.sync_to_player();
    }

    pub fn sync_to_player(&mut self) {
        match self.mode {
            SliceMode::Horizontal => {
                // 俯视搜索从玩家头顶 2 格起步；实际渲染会从天空/该上限向下取顶层可见块。
                self.cutaway_y = self.player[1] + 2;
                self.center = [self.player[0], self.player[2]];
            }
            SliceMode::Vertical => {
                match self.facing {
                    Facing::North | Facing::South => self.cutaway_z = self.player[2],
                    Facing::East | Facing::West => self.cutaway_x = self.player[0],
                }
                // 垂面屏幕坐标 v = -world_y，统一由 world_to_plane 求相机中心，
                // 保证玩家始终落在屏幕正中且朝向翻转后不镜像错位。
                self.center = self
                    .world_to_plane(self.player[0], self.player[1] + 2, self.player[2])
                    .unwrap_or([self.player[0], -(self.player[1] + 2)]);
            }
        }
        self.cave_mode = false;
    }

    /// 该方块是否算作「可见顶层」：不透明块或水。植物/梯子等可穿过块不遮挡俯视。
    #[inline]
    pub fn is_visible_from_above(id: BlockId) -> bool {
        id.is_opaque() || id == BlockId::Water
    }

    /// 该方块是否构成「头顶遮挡」：实心或遮挡视线的方块（不含水、梯子、植物）。
    #[inline]
    pub fn is_cave_roof(id: BlockId) -> bool {
        id.is_opaque()
    }

    /// 从玩家身高/眼睛上方到天空检查是否存在遮挡方块，更新 `cave_mode`。
    /// 应在 `sync_to_player` 与 `apply_slice_offset` 之后、每帧渲染之前调用。
    pub fn update_cave_mode(&mut self, world: &VoxelWorld) {
        if self.mode != SliceMode::Horizontal {
            self.cave_mode = false;
            return;
        }
        let [px, py, pz] = self.player;
        let top = self.cutaway_y.max(TOP_DOWN_SEARCH_TOP);
        let start = py + 2;
        self.cave_mode = (start..=top)
            .any(|y| Self::is_cave_roof(world.get_block(px, y, pz)));
    }

    /// 只读查询：玩家当前是否处于洞穴模式（头顶被遮挡）。
    #[inline]
    pub fn in_cave(&self) -> bool {
        self.cave_mode && self.mode == SliceMode::Horizontal
    }

    /// 玩家所在 (x,z) 列头顶的最低遮挡层 y（洞穴顶盖），没有遮挡返回 None。
    /// 洞穴模式下从该层以下开始投影，避免顶层土层盖住洞穴内部。
    pub fn roof_bottom_at_player(&self, world: &VoxelWorld) -> Option<i32> {
        if !self.in_cave() {
            return None;
        }
        let [px, py, pz] = self.player;
        let top = self.cutaway_y.max(TOP_DOWN_SEARCH_TOP);
        (py + 2..=top).find(|&y| Self::is_cave_roof(world.get_block(px, y, pz)))
    }

    /// 洞穴模式下的投影起始高度：头顶最低遮挡层再往下一格。
    pub fn cave_projection_top(&self, world: &VoxelWorld) -> i32 {
        self.roof_bottom_at_player(world)
            .map(|roof| roof - 1)
            .unwrap_or(self.cutaway_y)
    }

    /// 水平模式单列 (x,z) 的可见方块：返回 (y, BlockId, 是否洞穴掀顶露出)。
    /// 统一供 `sample` 与 `target_from_screen_cell` 使用，保证「所见即所挖」。
    pub fn visible_block_in_column(
        &self,
        world: &VoxelWorld,
        x: i32,
        z: i32,
    ) -> Option<(i32, BlockId, bool)> {
        if self.mode != SliceMode::Horizontal {
            return None;
        }
        let mut top = self.cutaway_y.min(TOP_DOWN_SEARCH_TOP);
        let mut cave_exposed = false;
        if self.in_cave() {
            // 洞穴模式：以俯视投影为基底做「掀顶」——
            // 对头顶有遮挡（洞顶/顶层土）的列，跳过遮挡层，从洞顶下方或玩家附近向下看洞底；
            // 未被洞顶覆盖的列保持普通俯视地表，边界自然过渡。
            let roof = (self.player[1] + 2..=self.cutaway_y.min(TOP_DOWN_SEARCH_TOP))
                .find(|&y| Self::is_cave_roof(world.get_block(x, y, z)));
            if let Some(roof_y) = roof {
                let near_player = self.player[1] + 1;
                top = (roof_y - 1).min(near_player);
                cave_exposed = true;
            }
        }
        for y in (0..=top).rev() {
            let id = world.get_block(x, y, z);
            if Self::is_visible_from_above(id) {
                return Some((y, id, cave_exposed));
            }
        }
        None
    }

    /// 平面格 (u,v) -> 世界坐标 (x,y,z)。
    /// HORIZONTAL: u=+X, v=+Z（第三维 y 由俯视投影决定，cutaway_y 仅作搜索起始高度）；
    /// VERTICAL(S/N): u=+X, v=-Y；VERTICAL(E/W): u=±Z, v=-Y。
    pub fn plane_to_world(&self, u: i32, v: i32) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [u, self.player[1], v],
            SliceMode::Vertical => match self.facing {
                Facing::South => [u, -v, self.cutaway_z],
                Facing::North => [-u, -v, self.cutaway_z],
                Facing::East => [self.cutaway_x, -v, u],
                Facing::West => [self.cutaway_x, -v, -u],
            },
        }
    }

    /// 世界坐标 -> 平面格 (u,v)；若该点不在当前切片层内返回 None。
    pub fn world_to_plane(&self, x: i32, y: i32, z: i32) -> Option<[i32; 2]> {
        match self.mode {
            SliceMode::Horizontal => {
                // 俯视投影：任何高度的世界点都投影到同一 (x,z) 屏幕格。
                Some([x, z])
            }
            SliceMode::Vertical => match self.facing {
                Facing::South => {
                    if z == self.cutaway_z {
                        Some([x, -y])
                    } else {
                        None
                    }
                }
                Facing::North => {
                    if z == self.cutaway_z {
                        Some([-x, -y])
                    } else {
                        None
                    }
                }
                Facing::East => {
                    if x == self.cutaway_x {
                        Some([z, -y])
                    } else {
                        None
                    }
                }
                Facing::West => {
                    if x == self.cutaway_x {
                        Some([-z, -y])
                    } else {
                        None
                    }
                }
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

    /// 垂面暗剪影模式下，取当前屏幕格向后扫描到的第一个可见实体格。
    pub fn sample_after(
        &self,
        world: &VoxelWorld,
        sx: i32,
        sy: i32,
        half_w: i32,
        half_h: i32,
    ) -> Option<Sample> {
        let [u, v] = self.screen_cell_to_plane(sx, sy, half_w, half_h);
        match self.sample(world, u, v) {
            Some(s) if s.block != BlockId::Air => Some(s),
            _ => None,
        }
    }

    /// 采样一个可见格：返回图集 tile 与压暗标志。
    /// 水平面：从天空向下取第一个可见块（俯视投影）；高度层次用轻微明暗表示，
    /// 洞穴模式下掀顶露出的洞底额外压暗以体现洞穴氛围。
    /// 垂面：取切片层；若为空，向后扫若干层画暗剪影，帮助理解纵深。
    pub fn sample(&self, world: &VoxelWorld, u: i32, v: i32) -> Option<Sample> {
        if self.mode == SliceMode::Horizontal {
            let (y, id, cave_exposed) = self.visible_block_in_column(world, u, v)?;
            // 俯视：地表最高块不压暗；洞穴掀顶露出的洞底压暗，形成洞穴氛围；
            // 高处亮、低处略暗，让坡地有立体层次。
            let surface = surface_height_at(world, u, v).unwrap_or(y);
            let depth = (surface - y).max(0);
            let dim = id != BlockId::Water && (cave_exposed || depth >= 2);
            Some(Sample {
                tile: id.atlas_tile(true),
                dim,
                depth,
                world_pos: [u, y, v],
                block: id,
            })
        } else {
            let base = self.plane_to_world(u, v);
            let id = world.get_block(base[0], base[1], base[2]);
            if id != BlockId::Air {
                return Some(Sample {
                    tile: id.atlas_tile(false),
                    dim: false,
                    depth: 0,
                    world_pos: base,
                    block: id,
                });
            }
            // 向后扫 3 层作为暗剪影（方向随朝向）
            let (dx, dz) = match self.facing {
                Facing::South => (0, -1),
                Facing::North => (0, 1),
                Facing::East => (-1, 0),
                Facing::West => (1, 0),
            };
            for d in 1..=3 {
                let bx = base[0] + dx * d;
                let bz = base[2] + dz * d;
                let behind = world.get_block(bx, base[1], bz);
                if behind.is_opaque() {
                    return Some(Sample {
                        tile: behind.atlas_tile(false),
                        dim: true,
                        depth: d,
                        world_pos: [bx, base[1], bz],
                        block: behind,
                    });
                }
            }
            None
        }
    }
}

/// 列 (x,z) 从世界顶部向下第一个可见方块高度，用于俯视高度明暗参考。
fn surface_height_at(world: &VoxelWorld, x: i32, z: i32) -> Option<i32> {
    for y in (0..=TOP_DOWN_SEARCH_TOP).rev() {
        if SliceCamera::is_visible_from_above(world.get_block(x, y, z)) {
            return Some(y);
        }
    }
    None
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub tile: u16,
    pub dim: bool,
    pub depth: i32,
    pub world_pos: [i32; 3],
    pub block: BlockId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_projection_roundtrip() {
        let cam = SliceCamera::new(SliceMode::Horizontal, [10, 5, -3]);
        let w = cam.plane_to_world(7, -2);
        assert_eq!(w, [7, cam.player[1], -2]);
        assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([7, -2]));
        // 俯视：任意高度都投影到同一 (x,z) 格
        assert_eq!(cam.world_to_plane(7, 6, -2), Some([7, -2]));
    }

    #[test]
    fn top_down_samples_highest_surface_block() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 4, 5, BlockId::OreIron); // 地下矿
        world.set_block(3, 5, 5, BlockId::Dirt);    // 地下土
        world.set_block(3, 6, 5, BlockId::Grass);   // 地表草
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]); // 玩家在地下
        let s = cam.sample(&world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Grass, "top-down must show highest surface, not player layer");
        assert_eq!(s.world_pos, [3, 6, 5]);
        assert_eq!(s.tile, BlockId::Grass.atlas_tile(true));
    }

    #[test]
    fn top_down_water_is_visible_and_not_dimmed() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 2, 5, BlockId::Sand);
        world.set_block(3, 3, 5, BlockId::Water);
        let cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]);
        let s = cam.sample(&world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Water);
        assert!(!s.dim);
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
        assert_eq!(cam.roof_bottom_at_player(&world), Some(8));
        assert_eq!(cam.cave_projection_top(&world), 7);

        world.set_block(4, 8, 5, BlockId::Air); // 移走遮挡
        cam.update_cave_mode(&world);
        assert!(!cam.in_cave(), "leaving cover must clear cave mode");
    }

    #[test]
    fn cave_mode_skips_roof_and_shows_cave_floor_with_cave_dim() {
        let mut world = VoxelWorld::new();
        world.set_block(4, 2, 5, BlockId::OreIron); // 洞底矿脉
        world.set_block(4, 3, 5, BlockId::Stone);   // 洞底地板
        world.set_block(4, 7, 5, BlockId::Dirt);    // 洞顶盖
        world.set_block(6, 5, 5, BlockId::Grass);   // 邻近未被洞顶覆盖的正常俯视地表
        world.set_block(6, 4, 5, BlockId::Dirt);    // 其下方泥土
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [4, 4, 5]);
        cam.cutaway_y = 10; // 地表层在 y=7..8，俯视搜索覆盖它
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
        let s = cam.sample(&world, 4, 5).unwrap();
        assert_eq!(s.block, BlockId::Stone, "roof must be skipped to reveal cave floor");
        assert_eq!(s.world_pos, [4, 3, 5]);
        assert!(s.dim, "cave floor should be dimmed for cave atmosphere");
        let out = cam.sample(&world, 6, 5).unwrap();
        assert_eq!(out.block, BlockId::Grass);
        assert!(!out.dim);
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
        assert!(!cam.in_cave());
        cam.set_mode(SliceMode::Horizontal);
        cam.update_cave_mode(&world);
        assert!(cam.in_cave());
    }

    #[test]
    fn vertical_projection_roundtrip_all_facings() {
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
            cam.facing = facing;
            for (u, v) in [(0, 0), (3, -5), (-2, 7)] {
                let w = cam.plane_to_world(u, v);
                assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([u, v]), "{facing:?}");
                assert_eq!(w[1], -v, "screen v increases downward => world y decreases");
            }
        }
    }

    #[test]
    fn mode_switch_keeps_player_slice() {
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [12, 4, 8]);
        cam.set_mode(SliceMode::Vertical);
        assert_eq!(cam.cutaway_z, 8);
        assert_eq!(cam.plane_to_world(12, -4), [12, 4, 8]);
        cam.set_mode(SliceMode::Horizontal);
        assert_eq!(cam.cutaway_y, 6);
        assert_eq!(cam.center, [12, 8]);
    }

    #[test]
    fn vertical_center_maps_headroom_to_screen_center() {
        for facing in [Facing::South, Facing::North, Facing::East, Facing::West] {
            let mut cam = SliceCamera::new(SliceMode::Vertical, [4, 9, -6]);
            cam.facing = facing;
            cam.sync_to_player();
            let [u, v] = cam.screen_cell_to_plane(25, 15, 25, 15);
            assert_eq!(cam.plane_to_world(u, v), [4, 11, -6], "{facing:?}");
            // 玩家足底在屏幕中心下方 2 格，仍有大片可见的天空/地面
            let [pu, pv] = cam
                .world_to_plane(4, 9, -6)
                .expect("player must be on the vertical slice");
            assert_eq!([pu, pv], [u, v + 2], "{facing:?}");
        }
    }

    #[test]
    fn slice_offset_limits_top_down_search_height() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 4, 5, BlockId::Plank);
        world.set_block(3, 6, 5, BlockId::Wood);
        let mut cam = SliceCamera::new(SliceMode::Horizontal, [3, 4, 5]);
        assert_eq!(cam.sample(&world, 3, 5).unwrap().block, BlockId::Wood);
        cam.cutaway_y = 5; // 相当于 slice_offset = -1 后限制搜索上限
        assert_eq!(cam.sample(&world, 3, 5).unwrap().block, BlockId::Plank);
    }

    #[test]
    fn vertical_silhouette_shows_behind_wall() {
        let mut world = VoxelWorld::new();
        world.set_block(2, 3, 4, BlockId::Stone); // 在 z=4，切片在 z=5
        let cam = SliceCamera::new(SliceMode::Vertical, [2, 3, 5]);
        let s = cam.sample(&world, 2, -3).unwrap();
        assert_eq!(s.block, BlockId::Stone);
        assert!(s.dim);
        assert_eq!(s.depth, 1);
        assert_eq!(s.tile, BlockId::Stone.atlas_tile(false));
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
