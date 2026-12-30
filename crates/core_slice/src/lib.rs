//! 切片投影：3D 世界坐标 <-> 2D 屏幕格坐标的唯一换算层。
//! 重力恒为 -Y，不随模式改变。

use core_world::{BlockId, VoxelWorld};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// 水平面（星露谷视角）：看 y = cutaway_y 的 XZ 平面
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
    /// 水平面剖切高度：从该 y 往下找第一个不透明方块绘制
    pub cutaway_y: i32,
    /// 垂面切片深度
    pub cutaway_z: i32,
    pub cutaway_x: i32,
    /// 屏幕中心对应的平面格坐标（用于卷动/跟随）
    pub center: [i32; 2],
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
                // 水平面从玩家头顶再往上剖 2 格，能看到地壳/建筑立面而不是只有脚下一层。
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
    }

    /// 平面格 (u,v) -> 世界坐标 (x,y,z)。
    /// HORIZONTAL: u=+X, v=+Z；VERTICAL(S/N): u=+X, v=-Y；VERTICAL(E/W): u=±Z, v=-Y。
    pub fn plane_to_world(&self, u: i32, v: i32) -> [i32; 3] {
        match self.mode {
            SliceMode::Horizontal => [u, self.cutaway_y, v],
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
                if y == self.cutaway_y {
                    Some([x, z])
                } else {
                    None
                }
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
    /// 水平面：从 cutaway_y 向下找第一个不透明块（剖开屋顶，露出室内地板）。
    /// 垂面：取切片层；若为空，向后扫若干层画暗剪影，帮助理解纵深。
    pub fn sample(&self, world: &VoxelWorld, u: i32, v: i32) -> Option<Sample> {
        let horizontal = self.mode == SliceMode::Horizontal;
        if horizontal {
            let base = self.plane_to_world(u, v);
            for y in (0..=self.cutaway_y).rev() {
                let id = world.get_block(base[0], y, base[2]);
                if id.is_opaque() {
                    return Some(Sample {
                        tile: id.atlas_tile(true),
                        dim: y < self.cutaway_y,
                        depth: self.cutaway_y - y,
                        world_pos: [base[0], y, base[2]],
                        block: id,
                    });
                }
                if id == BlockId::Water {
                    return Some(Sample {
                        tile: id.atlas_tile(true),
                        dim: true,
                        depth: 0,
                        world_pos: [base[0], y, base[2]],
                        block: id,
                    });
                }
            }
            None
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
        assert_eq!(w, [7, cam.cutaway_y, -2]);
        assert_eq!(cam.world_to_plane(w[0], w[1], w[2]), Some([7, -2]));
        assert_eq!(cam.world_to_plane(7, 6, -2), None);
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
    fn horizontal_cutaway_reveals_floor_under_roof() {
        let mut world = VoxelWorld::new();
        world.set_block(3, 4, 5, BlockId::Plank); // 地板
        world.set_block(3, 6, 5, BlockId::Wood); // 屋顶
        let cam = SliceCamera {
            cutaway_y: 5,
            ..SliceCamera::new(SliceMode::Horizontal, [3, 5, 5])
        };
        let s = cam.sample(&world, 3, 5).unwrap();
        assert_eq!(s.block, BlockId::Plank);
        assert!(s.dim);
        assert_eq!(s.depth, 1);
        assert_eq!(s.tile, BlockId::Plank.atlas_tile(true));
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
