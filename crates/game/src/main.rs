use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{Event, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, PhysicalKey};
use winit::window::WindowBuilder;

use render_wgpu::{
    center_for_zoom_anchor, clamp_tile_px, screen_pixel_to_cell, zoom_factor, zoom_step,
    DEFAULT_TILE_PX,
};

const VIEW_W: u32 = 960;
const VIEW_H: u32 = 576;

fn main() {
    let event_loop = EventLoop::new().expect("event loop");
    let window = Rc::new(
        WindowBuilder::new()
            .with_title(title(DEFAULT_TILE_PX))
            .with_inner_size(LogicalSize::new(VIEW_W, VIEW_H))
            .build(&event_loop)
            .expect("window"),
    );
    let scale_factor = window.scale_factor();
    let ctx = softbuffer::Context::new(window.clone()).expect("softbuffer context");
    let mut surface = softbuffer::Surface::new(&ctx, window.clone()).expect("softbuffer surface");

    let save_path = std::path::PathBuf::from("D:/DSHWorkSpace/voxel-slice-game/world.sav");
    let mut g = match std::env::var_os("VOXEL_NO_LOAD") {
        Some(_) => game::Game::new(0x2026_1229),
        None => game::Game::load_from(&save_path).unwrap_or_else(|| game::Game::new(0x2026_1229)),
    };
    let mut down: Vec<platform::Action> = Vec::new();
    let mut last = Instant::now();
    let mut acc_ns: u64 = 0;
    let mut tile_px = DEFAULT_TILE_PX;
    let mut buffer = render_wgpu::FrameBuffer::with_tile_px(VIEW_W, VIEW_H, tile_px);
    let atlas = render_wgpu::build_atlas_rgba();
    let mut frame = 0u32;
    let demo = std::env::var_os("VOXEL_M0_DEMO").is_some();
    let mut mouse_pos: Option<(f64, f64)> = None;
    let mut mouse_px: Option<(u32, u32)> = None;
    let capture_dir = std::env::var_os("VOXEL_CAPTURE_DIR").map(std::path::PathBuf::from);
    let mut pending_snapshot: Option<u32> = None;
    let mut demo_done = false;

    event_loop.run(move |event, elwt| {
        elwt.set_control_flow(ControlFlow::Poll);
        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => elwt.exit(),
                WindowEvent::Resized(size) => {
                    let w = size.width.max(1);
                    let h = size.height.max(1);
                    if surface.resize(NonZeroU32::new(w).unwrap(), NonZeroU32::new(h).unwrap()).is_err() {
                        return;
                    }
                    if buffer.width != w || buffer.height != h {
                        buffer = render_wgpu::FrameBuffer::with_tile_px(w, h, tile_px);
                    }
                }
                WindowEvent::KeyboardInput { event, .. } => {
                    let PhysicalKey::Code(code) = event.physical_key else { return };
                    if event.state.is_pressed() {
                        match code {
                            KeyCode::F5 => {
                                let _ = g.save_to(&save_path);
                            }
                            KeyCode::F9 => {
                                if let Some(loaded) = game::Game::load_from(&save_path) {
                                    g = loaded;
                                }
                            }
                            // 小键盘加/减与 F10 重置
                            KeyCode::NumpadAdd => {
                                apply_zoom(&mut tile_px, 1, &mut g, &buffer, mouse_pos, &window);
                            }
                            KeyCode::NumpadSubtract => {
                                apply_zoom(&mut tile_px, -1, &mut g, &buffer, mouse_pos, &window);
                            }
                            KeyCode::F10 => {
                                if tile_px != DEFAULT_TILE_PX {
                                    apply_zoom_to(
                                        &mut tile_px,
                                        DEFAULT_TILE_PX,
                                        &mut g,
                                        &buffer,
                                        mouse_pos,
                                        &window,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    // + / = / - / _ 覆盖中英文键盘布局（字符由 logical_key 给出）
                    if event.state.is_pressed() {
                        if let Key::Character(ch) = event.logical_key.as_ref() {
                            match ch.as_ref() as &str {
                                "+" | "=" => apply_zoom(
                                    &mut tile_px,
                                    1,
                                    &mut g,
                                    &buffer,
                                    mouse_pos,
                                    &window,
                                ),
                                "-" | "_" => apply_zoom(
                                    &mut tile_px,
                                    -1,
                                    &mut g,
                                    &buffer,
                                    mouse_pos,
                                    &window,
                                ),
                                _ => {}
                            }
                        }
                    }
                    let action = match code {
                        KeyCode::KeyW | KeyCode::ArrowUp => Some(platform::Action::MoveUp),
                        KeyCode::KeyS | KeyCode::ArrowDown => Some(platform::Action::MoveDown),
                        KeyCode::KeyA | KeyCode::ArrowLeft => Some(platform::Action::MoveLeft),
                        KeyCode::KeyD | KeyCode::ArrowRight => Some(platform::Action::MoveRight),
                        KeyCode::Tab => Some(platform::Action::ToggleSliceMode),
                        KeyCode::KeyR => Some(platform::Action::RotateFacing),
                        KeyCode::Space => Some(platform::Action::Jump),
                        // `[`/`]`（SliceDown/SliceUp）已废弃：两种视图都是无剖切面的有向投影。
                        KeyCode::KeyQ => Some(platform::Action::SelectPrev),
                        KeyCode::KeyE => Some(platform::Action::SelectNext),
                        KeyCode::KeyF => Some(platform::Action::Mine),
                        KeyCode::KeyG => Some(platform::Action::Place),
                        KeyCode::KeyI | KeyCode::Escape => Some(platform::Action::Inventory),
                        KeyCode::KeyP => Some(platform::Action::Pause),
                        _ => None,
                    };
                    if let Some(a) = action {
                        if event.state.is_pressed() {
                            let was_down = down.contains(&a);
                            if !was_down {
                                down.push(a);
                            }
                            if a == platform::Action::ToggleSliceMode {
                                pending_snapshot = Some(frame + 1);
                            }
                            if a == platform::Action::Inventory && !was_down {
                                g.apply_input(&[]);
                                g.toggle_inventory();
                            }
                        } else {
                            down.retain(|&x| x != a);
                        }
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    // CursorMoved 是物理像素；渲染缓冲是逻辑像素，需按 DPI 缩放换算。
                    let lp = logical_cursor(position, scale_factor);
                    mouse_pos = Some(lp);
                    mouse_px = Some((lp.0.max(0.0) as u32, lp.1.max(0.0) as u32));
                    g.mouse_cell = Some(pointer_cell(mouse_pos, tile_px, &buffer));
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    let steps = match delta {
                        MouseScrollDelta::LineDelta(_, y) => {
                            if y > 0.0 {
                                1
                            } else if y < 0.0 {
                                -1
                            } else {
                                0
                            }
                        }
                        MouseScrollDelta::PixelDelta(p) => {
                            let y = p.y / scale_factor;
                            if y > 0.0 {
                                1
                            } else if y < 0.0 {
                                -1
                            } else {
                                0
                            }
                        }
                    };
                    if steps != 0 {
                        apply_zoom(&mut tile_px, steps, &mut g, &buffer, mouse_pos, &window);
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    if state.is_pressed() {
                        // 先做背包 UI 命中检测（逻辑像素坐标），命中面板则不穿透到世界。
                        let (vw, vh) = (buffer.width, buffer.height);
                        if let Some((px, py)) = mouse_px {
                            if let Some(hit) = game::hud::slot_at(vw, vh, px, py, g.inventory_open()) {
                                match button {
                                    winit::event::MouseButton::Left => {
                                        if hit.area() == game::inventory::SlotArea::Hotbar {
                                            g.inventory.select(hit.index());
                                        }
                                        if g.inventory_open() {
                                            g.inventory.click_slot(hit.area(), hit.index());
                                        }
                                    }
                                    winit::event::MouseButton::Right => {
                                        if g.inventory_open() {
                                            g.inventory.right_click_slot(hit.area(), hit.index());
                                        }
                                    }
                                    _ => {}
                                }
                                return;
                            }
                            // 背包面板打开时，点击面板空白区域也不穿透到世界
                            if g.inventory_open()
                                && game::hud::click_in_panel(vw, vh, px, py, true)
                            {
                                return;
                            }
                        }
                        if g.inventory_open() {
                            return;
                        }
                        if let Some((half_w, half_h)) = view_half_extents(&buffer) {
                            let (sx, sy) = pointer_cell(mouse_pos, tile_px, &buffer);
                            match button {
                                winit::event::MouseButton::Left => {
                                    g.mine_screen_cell(sx, sy, half_w, half_h);
                                }
                                winit::event::MouseButton::Right => {
                                    g.place_screen_cell(sx, sy, half_w, half_h);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                WindowEvent::RedrawRequested => {
                    if let (Some(w), Some(h)) = (
                        NonZeroU32::new(window.inner_size().width.max(1)),
                        NonZeroU32::new(window.inner_size().height.max(1)),
                    ) {
                        surface.resize(w, h).expect("resize");
                        buffer.resize(w.get(), h.get(), tile_px);
                    }
                    buffer.clear();
                    let (half_w, half_h) = view_half_extents(&buffer).unwrap_or((1, 1));
                    buffer.draw_slice_with_marker(
                        &g.world,
                        &g.camera,
                        half_w,
                        half_h,
                        &atlas,
                        Some(g.pos),
                        Some((tile_px, half_w, half_h)),
                    );
                    // 掉落物以缩小像素图标叠加在两种切片视图中
                    let horizontal = g.camera.mode == core_slice::SliceMode::Horizontal;
                    for d in &g.drops {
                        let [x, y, z] = [
                            d.pos[0].floor() as i32,
                            d.pos[1].floor() as i32,
                            d.pos[2].floor() as i32,
                        ];
                        let plane = match g.camera.mode {
                            core_slice::SliceMode::Horizontal => {
                                let cell = g.camera.world_to_plane(x, y, z);
                                cell.map(|[u, v]| [u, v - 1])
                            }
                            core_slice::SliceMode::Vertical => {
                                let bob = (d.age * 3.0).sin() * 0.18 + 0.18;
                                g.camera.world_to_plane(x, (d.pos[1] + bob).floor() as i32, z)
                                    .or_else(|| g.camera.world_to_plane(x, y, z))
                            }
                        };
                        let Some([u, v]) = plane else { continue };
                        let [sx, sy] = g.camera.plane_to_screen_cell(u, v, half_w, half_h);
                        if sx < 0 || sy < 0 || sx >= half_w * 2 || sy >= half_h * 2 {
                            continue;
                        }
                        buffer.draw_drop_icon_px(
                            sx,
                            sy,
                            d.block.atlas_tile(horizontal),
                            &atlas,
                            horizontal,
                            tile_px as i32,
                        );
                    }
                    if mouse_pos.is_some() {
                        let (sx, sy) = pointer_cell(mouse_pos, tile_px, &buffer);
                        // 选中框：可操作（半径内且平面直线无实体阻挡）为绿色；
                        // 超距 / 被阻挡 / 无命中为红色 + 45° 斜线填充。
                        let target = g.target_from_screen_cell(sx, sy, half_w, half_h);
                        let operable = g.operable(sx, sy, half_w, half_h);
                        buffer.draw_outline_hatched(
                            sx,
                            sy,
                            g.selection_color(target),
                            operable.is_none(),
                        );
                    }
                    game::hud::draw_inventory(
                        &mut buffer.rgb,
                        buffer.width,
                        buffer.height,
                        &atlas,
                        &g.inventory,
                        mouse_px,
                    );
                    let (bw, bh) = (buffer.width, buffer.height);
                    // softbuffer 像素为 0x00RRGGBB（Win32 BI_BITFIELDS）
                    if let Ok(mut sb) = surface.buffer_mut() {
                        let dst = &mut *sb;
                        let len = dst.len().min(bw as usize * bh as usize);
                        for i in 0..len {
                            let o = i * 3;
                            dst[i] = ((buffer.rgb[o] as u32) << 16)
                                | ((buffer.rgb[o + 1] as u32) << 8)
                                | buffer.rgb[o + 2] as u32;
                        }
                        let _ = sb.present();
                    }
                    frame += 1;
                    if demo && frame == 40 && !demo_done {
                        demo_done = true;
                        g.apply_input(&[platform::Action::ToggleSliceMode]);
                        g.tick();
                        // 下一帧重绘后再截图：本帧的缓冲仍是切换前的水平俯视画面。
                        pending_snapshot = Some(frame + 1);
                    }
                    let want_normal = frame == 3 || frame == 8 || pending_snapshot == Some(frame);
                    if want_normal {
                        let tag = if g.camera.in_cave() {
                            "cave"
                        } else if g.camera.mode == core_slice::SliceMode::Horizontal {
                            "horizontal"
                        } else {
                            "vertical"
                        };
                        let path = if let Some(dir) = &capture_dir {
                            let _ = std::fs::create_dir_all(dir);
                            dir.join(format!("m1-{tag}-{frame}.ppm"))
                        } else {
                            std::path::PathBuf::from(format!(
                                "D:/DSHWorkSpace/voxel-slice-game/m1-{tag}-{frame}.ppm"
                            ))
                        };
                        let _ = std::fs::write(path, buffer.to_ppm());
                        pending_snapshot = None;
                    }
                }
                _ => {}
            },
            Event::AboutToWait => {
                let now = Instant::now();
                let dt = now.duration_since(last).min(Duration::from_millis(100));
                last = now;
                acc_ns = acc_ns.saturating_add(dt.as_nanos() as u64);
                let mut steps = 0;
                while acc_ns >= platform::SIM_DT_NS && steps < 6 {
                    g.apply_input(&down);
                    g.mouse_cell = Some(pointer_cell(mouse_pos, tile_px, &buffer));
                    // F/G 键的挖/放由 tick_dt 内统一按 reach 半径处理，避免重复触发
                    g.tick();
                    acc_ns -= platform::SIM_DT_NS;
                    steps += 1;
                }
                if steps == 6 {
                    acc_ns = acc_ns.min(platform::SIM_DT_NS - 1);
                }
                window.request_redraw();
            }
            _ => {}
        }
    })
    .expect("run");
}

fn title(tile_px: u32) -> String {
    format!(
        "Voxel Slice — 俯视/侧视投影 | 缩放 {:.2}x ({}px/格) | Tab 切换视图, R 旋转, +/- 或滚轮缩放, F10 重置",
        zoom_factor(tile_px),
        tile_px,
    )
}

fn view_half_extents(buffer: &render_wgpu::FrameBuffer) -> Option<(i32, i32)> {
    if buffer.width == 0 || buffer.height == 0 {
        return None;
    }
    Some(buffer.half_extents())
}

fn logical_cursor(position: winit::dpi::PhysicalPosition<f64>, scale_factor: f64) -> (f64, f64) {
    let lp: LogicalPosition<f64> = position.to_logical(scale_factor);
    (lp.x.max(0.0), lp.y.max(0.0))
}

/// 逻辑像素 -> 屏幕格坐标（与 FrameBuffer 的 `sx * tile_px` 绘制规则互逆），并钳制到可见格范围。
fn pointer_cell(
    mouse_pos: Option<(f64, f64)>,
    tile_px: u32,
    buffer: &render_wgpu::FrameBuffer,
) -> (i32, i32) {
    let (x, y) = mouse_pos.unwrap_or((0.0, 0.0));
    let (sx, sy) = screen_pixel_to_cell(x, y, tile_px);
    let (hw, hh) = buffer.half_extents();
    (
        sx.clamp(0, (hw * 2 - 1).max(0)),
        sy.clamp(0, (hh * 2 - 1).max(0)),
    )
}

fn apply_zoom(
    tile_px: &mut u32,
    delta: i32,
    g: &mut game::Game,
    buffer: &render_wgpu::FrameBuffer,
    mouse_pos: Option<(f64, f64)>,
    window: &winit::window::Window,
) {
    let next = zoom_step(*tile_px, delta);
    apply_zoom_to(tile_px, next, g, buffer, mouse_pos, window);
}

fn apply_zoom_to(
    tile_px: &mut u32,
    next: u32,
    g: &mut game::Game,
    buffer: &render_wgpu::FrameBuffer,
    mouse_pos: Option<(f64, f64)>,
    window: &winit::window::Window,
) {
    let next = clamp_tile_px(next);
    if next == *tile_px {
        return;
    }
    let (half_w, half_h) = view_half_extents(buffer).unwrap_or((1, 1));
    // 鼠标不在窗口内时以画面中心为锚点；居中格 (half_w, half_h) 在缩放下恒定，
    // 因此无需改动 camera.center。
    let Some(anchor) = mouse_pos else {
        *tile_px = next;
        window.set_title(&title(*tile_px));
        return;
    };
    g.camera.center = center_for_zoom_anchor(
        g.camera.center,
        half_w,
        half_h,
        anchor,
        *tile_px,
        next,
    );
    *tile_px = next;
    window.set_title(&title(*tile_px));
}
