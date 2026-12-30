fn main() {
    use std::time::{Duration, Instant};
    use winit::dpi::{LogicalPosition, LogicalSize};
    use winit::event::{Event, WindowEvent};
    use winit::event_loop::{ControlFlow, EventLoop};
    use winit::keyboard::{KeyCode, PhysicalKey};
    use winit::window::WindowBuilder;
    use std::num::NonZeroU32;

    const VIEW_W: u32 = 960;
    const VIEW_H: u32 = 576;
    const TILE_PX: u32 = render_wgpu::TILE_PX;

    let event_loop = EventLoop::new().expect("event loop");
    let window = WindowBuilder::new()
        .with_title("Voxel Slice — M2 无限地形与资源分布")
        .with_inner_size(LogicalSize::new(VIEW_W, VIEW_H))
        .build(&event_loop)
        .expect("window");
    let scale_factor = window.scale_factor();
    let window = std::rc::Rc::new(window);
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
    let mut buffer = render_wgpu::FrameBuffer::new(VIEW_W, VIEW_H);
    let atlas = render_wgpu::build_atlas_rgba();
    let mut frame = 0u32;
    let demo = std::env::var_os("VOXEL_M0_DEMO").is_some();
    let mut mouse_cell: Option<(i32, i32)> = None;
    let mut pending_snapshot = None;

    event_loop.run(move |event, elwt| {
        elwt.set_control_flow(ControlFlow::Poll);
        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => elwt.exit(),
                WindowEvent::KeyboardInput { event, .. } => {
                    let PhysicalKey::Code(code) = event.physical_key else { return };
                    let action = match code {
                        KeyCode::KeyW | KeyCode::ArrowUp => Some(platform::Action::MoveUp),
                        KeyCode::KeyS | KeyCode::ArrowDown => Some(platform::Action::MoveDown),
                        KeyCode::KeyA | KeyCode::ArrowLeft => Some(platform::Action::MoveLeft),
                        KeyCode::KeyD | KeyCode::ArrowRight => Some(platform::Action::MoveRight),
                        KeyCode::Tab => Some(platform::Action::ToggleSliceMode),
                        KeyCode::KeyR => Some(platform::Action::RotateFacing),
                        KeyCode::Space => Some(platform::Action::Jump),
                        KeyCode::BracketLeft | KeyCode::PageDown => Some(platform::Action::SliceDown),
                        KeyCode::BracketRight | KeyCode::PageUp => Some(platform::Action::SliceUp),
                        KeyCode::KeyQ => Some(platform::Action::SelectPrev),
                        KeyCode::KeyE => Some(platform::Action::SelectNext),
                        KeyCode::KeyF => Some(platform::Action::Mine),
                        KeyCode::KeyG => Some(platform::Action::Place),
                        KeyCode::KeyI | KeyCode::Escape => Some(platform::Action::Inventory),
                        KeyCode::KeyP => Some(platform::Action::Pause),
                        _ => None,
                    };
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
                            _ => {}
                        }
                    }
                    if let Some(a) = action {
                        if event.state.is_pressed() {
                            if !down.contains(&a) {
                                down.push(a);
                            }
                            if a == platform::Action::ToggleSliceMode {
                                pending_snapshot = Some(frame + 1);
                            }
                        } else {
                            down.retain(|&x| x != a);
                        }
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    // CursorMoved 是物理像素；渲染缓冲是逻辑像素，需按 DPI 缩放换算。
                    let logical = position.to_logical::<f64>(scale_factor);
                    let inner = window.inner_size();
                    let bw = inner.width.max(1);
                    let bh = inner.height.max(1);
                    let [sx, sy] = g.camera.pixel_to_screen_cell(
                        logical.x,
                        logical.y,
                        bw,
                        bh,
                        TILE_PX,
                        (bw / TILE_PX / 2) as i32,
                        (bh / TILE_PX / 2) as i32,
                    );
                    mouse_cell = Some((sx, sy));
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    if state.is_pressed() {
                        if let Some((sx, sy)) = mouse_cell {
                            let inner = window.inner_size();
                            let hw = (inner.width.max(1) / TILE_PX / 2) as i32;
                            let hh = (inner.height.max(1) / TILE_PX / 2) as i32;
                            match button {
                                winit::event::MouseButton::Left => {
                                    g.mine_screen_cell(sx, sy, hw, hh);
                                }
                                winit::event::MouseButton::Right => {
                                    g.place_screen_cell(sx, sy, hw, hh);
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
                        let dw = w.get();
                        let dh = h.get();
                        surface.resize(w, h).expect("resize");
                        if buffer.width != dw || buffer.height != dh {
                            buffer = render_wgpu::FrameBuffer::new(dw, dh);
                        }
                    }
                    buffer.clear();
                    buffer.draw_slice_with_marker(
                        &g.world,
                        &g.camera,
                        (buffer.width / TILE_PX / 2) as i32,
                        (buffer.height / TILE_PX / 2) as i32,
                        &atlas,
                        Some(g.camera.player),
                    );
                    let bw = buffer.width.max(1);
                    let bh = buffer.height.max(1);
                    let hw = (bw / TILE_PX / 2) as i32;
                    let hh = (bh / TILE_PX / 2) as i32;
                    let off_x = ((bw - (hw * 2) as u32 * TILE_PX) / 2) as usize;
                    let off_y = ((bh - (hh * 2) as u32 * TILE_PX) / 2) as usize;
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
                        if let Some((sx, sy)) = mouse_cell {
                            let x0 = off_x + sx as usize * TILE_PX as usize;
                            let y0 = off_y + sy as usize * TILE_PX as usize;
                            for k in 0..TILE_PX as usize {
                                for &(ox, oy) in &[(k, 0), (k, TILE_PX as usize - 1), (0, k), (TILE_PX as usize - 1, k)] {
                                    let (x, y) = (x0 + ox, y0 + oy);
                                    if x < bw as usize && y < bh as usize {
                                        let i = y * bw as usize + x;
                                        dst[i] = 0x00FF_FFFF;
                                    }
                                }
                            }
                        }
                        let _ = sb.present();
                    }
                    frame += 1;
                    if demo && frame == 40 {
                        g.apply_input(&[platform::Action::ToggleSliceMode]);
                        g.tick();
                        pending_snapshot = Some(frame + 1);
                    }
                    if frame == 3 || (demo && frame == 45) || pending_snapshot.is_some() {
                        let tag = if g.camera.mode == core_slice::SliceMode::Horizontal {
                            "horizontal"
                        } else {
                            "vertical"
                        };
                        let _ = std::fs::write(
                            format!("D:/DSHWorkSpace/voxel-slice-game/m1-{tag}-{frame}.ppm"),
                            buffer.to_ppm(),
                        );
                    }
                    pending_snapshot = None;
                }
                _ => {}
            },
                Event::AboutToWait => {
                    let inner = window.inner_size();
                    let hw = (inner.width.max(1) / TILE_PX / 2) as i32;
                    let hh = (inner.height.max(1) / TILE_PX / 2) as i32;
                    let now = Instant::now();
                let dt = now.duration_since(last).min(Duration::from_millis(100));
                last = now;
                acc_ns = acc_ns.saturating_add(dt.as_nanos() as u64);
                let mut steps = 0;
                while acc_ns >= platform::SIM_DT_NS && steps < 6 {
                    g.apply_input(&down);
                    if down.contains(&platform::Action::Mine) {
                        let (sx, sy) = mouse_cell.unwrap_or((hw.max(0), hh.max(0)));
                        g.mine_screen_cell(sx, sy, hw, hh);
                    }
                    if down.contains(&platform::Action::Place) {
                        let (sx, sy) = mouse_cell.unwrap_or((hw.max(0), hh.max(0)));
                        g.place_screen_cell(sx, sy, hw, hh);
                    }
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
