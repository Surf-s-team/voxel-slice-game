#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::num::NonZeroU32;
use std::rc::Rc;
use std::time::{Duration, Instant};

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{Event, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::WindowBuilder;

use game::i18n;
use game::settings::{BindingId, Settings};
use game::settings_ui::SettingsUi;
use render_wgpu::{center_for_zoom_anchor, clamp_tile_px, screen_pixel_to_cell};

const VIEW_W: u32 = 960;
const VIEW_H: u32 = 576;

fn main() {
    let settings_path = std::path::PathBuf::from("D:/DSHWorkSpace/voxel-slice-game/settings.toml");
    let mut settings = Settings::from_file(&settings_path);
    let mut settings_ui = SettingsUi::default();
    // 实机截图钩子：设置面板视觉验证（VOXEL_CAPTURE_SETTINGS=1 时首帧即展开设置）
    let mut settings_open = std::env::var_os("VOXEL_CAPTURE_SETTINGS").is_some();
    let mut tile_px = clamp_tile_px(settings.zoom_px);

    let event_loop = EventLoop::new().expect("event loop");
    let mut shift_down = false;
    let mut mine_held = false;
    let window = Rc::new(
        WindowBuilder::new()
            .with_title(title(&settings, tile_px))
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
    g.auto_step = settings.auto_step;
    g.plane_only = settings.plane_only;
    g.streamer.radius = game::settings::effective_load_radius(
        settings.load_radius,
        VIEW_W as i32 / (2 * tile_px as i32),
    );
    let mut down: Vec<platform::Action> = Vec::new();
    let mut last = Instant::now();
    let mut acc_ns: u64 = 0;
    let mut buffer = render_wgpu::FrameBuffer::with_tile_px(VIEW_W, VIEW_H, tile_px);
    let atlas = render_wgpu::build_atlas_rgba();
    let mut frame = 0u32;
    let demo = std::env::var_os("VOXEL_M0_DEMO").is_some();
    // 实机截图钩子（第九轮 D1 选中图标视觉验证）：VOXEL_CAPTURE_CURSOR="x,y"（逻辑像素）
    // 时首帧即把鼠标放在该处，截图里就能看到左半小锤子 / 右半小方块。
    let mut mouse_pos: Option<(f64, f64)> = std::env::var("VOXEL_CAPTURE_CURSOR")
        .ok()
        .and_then(|s| {
            let (x, y) = s.split_once(',')?;
            Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
        });
    let mut mouse_px: Option<(u32, u32)> =
        mouse_pos.map(|(x, y)| (x.max(0.0) as u32, y.max(0.0) as u32));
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
                    if code == KeyCode::ShiftLeft || code == KeyCode::ShiftRight {
                        shift_down = event.state.is_pressed();
                        return;
                    }
                    if !event.state.is_pressed() {
                        // 松开：从持续按下集合中移除对应动作
                        let key = format!("{code:?}");
                        let released = action_for_key(&settings, &key);
                        if let Some(action) = released {
                            down.retain(|&a| a != action);
                            mine_held = false;
                        }
                        return;
                    }
                    let _ = &event.repeat;

                    // Esc 固定为设置菜单开关 / GUI 关闭，永不参与重绑定
                    if code == KeyCode::Escape {
                        if settings_ui.capturing {
                            settings_ui.capturing = false;
                            settings_ui.set_message(game::i18n::FootKey::Cancelled);
                        } else if settings_open {
                            settings_open = false;
                            down.clear();
                        } else if g.inventory_open() {
                            g.toggle_inventory();
                        } else {
                            settings_open = true;
                            down.clear();
                        }
                        return;
                    }

                    let key = format!("{code:?}");
                    if settings_open {
                        let ui_key = match code {
                            KeyCode::ArrowUp => "ArrowUp",
                            KeyCode::ArrowDown => "ArrowDown",
                            KeyCode::ArrowLeft => "ArrowLeft",
                            KeyCode::ArrowRight => "ArrowRight",
                            KeyCode::Enter | KeyCode::NumpadEnter => "Enter",
                            _ => key.as_str(),
                        };
                        let (_consumed, changed) = settings_ui.handle_key(&mut settings, ui_key);
                        if changed {
                            let _ = settings.save_to(&settings_path);
                            window.set_title(&title(&settings, tile_px));
                            g.auto_step = settings.auto_step;
                            g.plane_only = settings.plane_only;
                            sync_load_radius(&mut g, &settings, &buffer);
                            sync_tile_px(
                                &mut tile_px,
                                &settings,
                                &mut g,
                                &buffer,
                                &window,
                            );
                        }
                        return;
                    }

                    // 系统动作（F5/F9/F10/小键盘加减）：严格按 settings 的绑定名匹配
                    if key == settings.key_of(BindingId::Save) {
                        let _ = g.save_to(&save_path);
                        return;
                    }
                    if key == settings.key_of(BindingId::Load) {
                        if let Some(loaded) = game::Game::load_from(&save_path) {
                            g = loaded;
                            g.auto_step = settings.auto_step;
                            g.plane_only = settings.plane_only;
                        }
                        return;
                    }

                    if let Some(action) = action_for_key(&settings, &key) {
                        let was_down = down.contains(&action);
                        if !was_down {
                            down.push(action);
                        }
                        if action == platform::Action::ToggleSliceMode {
                            pending_snapshot = Some(frame + 1);
                        }
                        if action == platform::Action::Inventory && !was_down {
                            g.apply_input(&[]);
                            g.toggle_inventory();
                        }
                        if action == platform::Action::Mine {
                            mine_held = true;
                        }
                    }
                }
                WindowEvent::CursorMoved { position, .. } => {
                    let lp = logical_cursor(position, scale_factor);
                    mouse_pos = Some(lp);
                    mouse_px = Some((lp.0.max(0.0) as u32, lp.1.max(0.0) as u32));
                    g.mouse_cell = Some(pointer_cell(mouse_pos, tile_px, &buffer));
                }
                WindowEvent::MouseWheel { delta, .. } => {
                    if settings_open {
                        return;
                    }
                    let y = match delta {
                        MouseScrollDelta::LineDelta(_, y) => y as f64,
                        MouseScrollDelta::PixelDelta(p) => p.y / scale_factor,
                    };
                    let dir = if y > 0.0 { 1 } else if y < 0.0 { -1 } else { 0 };
                    if dir != 0 {
                        // D3：滚轮专用于循环切换快捷栏 9 格（向上上一格、向下下一格）
                        let step = if dir > 0 { 8 } else { 1 };
                        g.inventory.select((g.inventory.selected + step) % 9);
                    }
                }
                WindowEvent::MouseInput { state, button, .. } => {
                    if !state.is_pressed() {
                        if button == winit::event::MouseButton::Left {
                            mine_held = false;
                        }
                        return;
                    }
                    if settings_open {
                        if let Some((px, py)) = mouse_px {
                            let eff = g.streamer.radius;
                            let gui_scale = settings.gui_scale;
                            let (_consumed, changed) = settings_ui.handle_click(
                                &mut settings,
                                eff,
                                buffer.width,
                                buffer.height,
                                px,
                                py,
                                gui_scale,
                            );
                            if changed {
                                let _ = settings.save_to(&settings_path);
                                window.set_title(&title(&settings, tile_px));
                                g.auto_step = settings.auto_step;
                                g.plane_only = settings.plane_only;
                                sync_load_radius(&mut g, &settings, &buffer);
                                sync_tile_px(
                                    &mut tile_px,
                                    &settings,
                                    &mut g,
                                    &buffer,
                                    &window,
                                );
                            }
                        }
                        return;
                    }
                    let (vw, vh) = (buffer.width, buffer.height);
                    let scale = settings.gui_scale;
                    if let Some((px, py)) = mouse_px {
                        if let Some(hit) = game::hud::slot_at_with_scale(vw, vh, px, py, g.inventory_open(), scale) {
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
                        if g.inventory_open()
                            && game::hud::click_in_panel_with_scale(vw, vh, px, py, true, scale)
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
                                mine_held = true;
                            }
                            winit::event::MouseButton::Right => {
                                g.place_screen_cell(sx, sy, half_w, half_h, settings.plane_only, shift_down);
                            }
                            _ => {}
                        }
                    }
                }
                WindowEvent::Focused(false) => {
                    shift_down = false;
                    mine_held = false;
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
                    sync_load_radius(&mut g, &settings, &buffer);
                    let light = render_wgpu::WorldLight {
                        day_night: if settings.day_night_enabled {
                            render_wgpu::day_night_factor(g.elapsed)
                        } else {
                            1.0
                        },
                        brightness: settings.world_brightness,
                    }.clamped();
                    let cracks = g.mining_cracks();
                    buffer.draw_slice_with_visual(
                        &mut g.world,
                        &g.camera,
                        half_w,
                        half_h,
                        &atlas,
                        Some(g.pos),
                        Some((tile_px, half_w, half_h)),
                        Some(fog_params(&settings)),
                        Some(light),
                        Some(&cracks),
                    );
                    // 掉落物以缩小像素图标叠加在两种切片视图中
                    let horizontal = g.camera.mode == core_slice::SliceMode::Horizontal;
                    for d in &g.drops {
                        // 连续坐标投影：掉落物随物理位置平滑移动，不再按整格吸附。
                        // 水平：v 在垂直平面坐标上取 -world_y，掉落物略高于地面一格（v-1）；
                        // 垂直：加上下浮动 bob。所有投影均为线性映射，可对 f32 直接取值。
                        let (u, v) = match g.camera.mode {
                            core_slice::SliceMode::Horizontal => (d.pos[0], d.pos[2] - 1.0),
                            core_slice::SliceMode::Vertical => {
                                let bob = (d.age * 3.0).sin() * 0.18 + 0.18;
                                match g.camera.facing {
                                    core_slice::Facing::South => (d.pos[0], -(d.pos[1] + bob)),
                                    core_slice::Facing::West => (d.pos[2], -(d.pos[1] + bob)),
                                }
                            }
                        };
                        let [sf, vf] = g.camera.plane_to_screen_cell_f(u, v, half_w, half_h);
                        let (sx_f, sy_f) = (sf - 0.5, vf - 0.5); // 图标以格中心为锚
                        if sx_f < -1.0 || sy_f < -1.0 || sx_f >= half_w as f32 * 2.0 || sy_f >= half_h as f32 * 2.0 {
                            continue;
                        }
                        buffer.draw_drop_icon_at(
                            sx_f,
                            sy_f,
                            d.block.atlas_tile(horizontal),
                            &atlas,
                            horizontal,
                            tile_px as i32,
                        );
                    }
                    if mouse_pos.is_some() && !settings_open {
                        let (sx, sy) = pointer_cell(mouse_pos, tile_px, &buffer);
                        // 当前层轮廓（2027-01-02 用户反馈）：连续外边缘 + 鼠标方格框，
                        // 与 draw_slice_with_visual 第 1 步采样格网同源（buffer.last_hits）。
                        let hits = buffer.last_hits.clone();
                        // 剖开层轮廓（2027-01-02 反馈）：只描 depth==0（当前剖开平面）
                        // 的实心格外缘，背景/更深处的命中块一律不描。
                        buffer.draw_layer_outline(&hits, buffer.last_cols, buffer.last_rows, sx, sy, |s| {
                            s.depth == 0 && s.block.is_solid()
                        });
                        // 选中光标（第九轮 D1）：左半格小锤子（绿=可破坏/红=不可破坏），
                        // 右半格小方块（绿=可放置/红=不可放置）；与左键挖掘/右键放置完全同源。
                        let (mine_ok, place_ok) = g.screen_selection_state(sx, sy, half_w, half_h, shift_down);
                        buffer.draw_selection_glyphs(sx, sy, mine_ok, place_ok);
                    }
                    game::hud::draw_inventory_with_scale(
                        &mut buffer.rgb,
                        buffer.width,
                        buffer.height,
                        &atlas,
                        &g.inventory,
                        mouse_px,
                        settings.gui_scale,
                    );
                    if settings_open {
                        settings_ui.draw(&mut buffer.rgb, buffer.width, buffer.height, &settings, g.streamer.radius);
                    }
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
                    if !settings_open {
                        g.apply_input(&down);
                    } else {
                        g.apply_input(&[]);
                    }
                    g.mouse_cell = Some(pointer_cell(mouse_pos, tile_px, &buffer));
                    if !settings_open {
                        let (sx, sy) = pointer_cell(mouse_pos, tile_px, &buffer);
                        let holding_mine = mine_held
                            || g.input.is_down(platform::Action::Mine);
                        let (hw, hh) = view_half_extents(&buffer).unwrap_or((1, 1));
                        g.tick_mining_progress(
                            sx, sy, hw, hh,
                            platform::SIM_DT_NS as f32 / 1_000_000_000.0,
                            holding_mine,
                            settings.plane_only,
                            shift_down,
                        );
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

fn title(settings: &Settings, tile_px: u32) -> String {
    i18n::window_title(settings.language, tile_px, settings.gui_scale.factor())
}

fn fog_params(settings: &Settings) -> render_wgpu::FogParams {
    render_wgpu::FogParams {
        // 第十一轮批 4：FogCurve 唯一定义在 render_wgpu，settings 直接复用，不再手工映射。
        curve: settings.fog_curve,
        d_max: settings.fog_d_max,
        near: settings.fog_near,
        far: settings.fog_far,
        sigma_max: settings.fog_sigma_max,
    }
}

fn sync_load_radius(g: &mut game::Game, settings: &Settings, buffer: &render_wgpu::FrameBuffer) {
    let (half_w, _) = view_half_extents(buffer).unwrap_or((1, 1));
    g.streamer.radius = game::settings::effective_load_radius(settings.load_radius, half_w);
}

fn action_for_key(settings: &Settings, key: &str) -> Option<platform::Action> {
    for id in BindingId::ALL {
        if settings.key_of(id) != key {
            continue;
        }
        return match id {
            BindingId::MoveUp => Some(platform::Action::MoveUp),
            BindingId::MoveDown => Some(platform::Action::MoveDown),
            BindingId::MoveLeft => Some(platform::Action::MoveLeft),
            BindingId::MoveRight => Some(platform::Action::MoveRight),
            BindingId::Jump => Some(platform::Action::Jump),
            BindingId::Interact => Some(platform::Action::Interact),
            BindingId::Mine => Some(platform::Action::Mine),
            BindingId::Place => Some(platform::Action::Place),
            BindingId::ToggleSliceMode => Some(platform::Action::ToggleSliceMode),
            BindingId::RotateFacing => Some(platform::Action::RotateFacing),
            BindingId::SliceUp => Some(platform::Action::SliceUp),
            BindingId::SliceDown => Some(platform::Action::SliceDown),
            BindingId::SelectPrev => Some(platform::Action::SelectPrev),
            BindingId::SelectNext => Some(platform::Action::SelectNext),
            BindingId::Inventory => Some(platform::Action::Inventory),
            BindingId::Pause => Some(platform::Action::Pause),
            _ => None,
        };
    }
    None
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

/// 逻辑像素 -> 屏幕格坐标（与 FrameBuffer 的整格采样网格绘制规则互逆：先扣除相机连续偏移
/// `view_shift_px`），并钳制到最近一次绘制的采样格范围（gcols × grows）。
fn pointer_cell(
    mouse_pos: Option<(f64, f64)>,
    tile_px: u32,
    buffer: &render_wgpu::FrameBuffer,
) -> (i32, i32) {
    let (x, y) = mouse_pos.unwrap_or((0.0, 0.0));
    let (sx, sy) = screen_pixel_to_cell(
        x - buffer.view_shift_px[0] as f64,
        y - buffer.view_shift_px[1] as f64,
        tile_px,
    );
    let (hw, hh) = buffer.half_extents();
    let max_x = if buffer.last_cols > 0 { buffer.last_cols - 1 } else { (hw * 2 - 1).max(0) };
    let max_y = if buffer.last_rows > 0 { buffer.last_rows - 1 } else { (hh * 2 - 1).max(0) };
    (
        sx.clamp(0, max_x),
        sy.clamp(0, max_y),
    )
}

/// 设置中的缩放档位变化时，按屏幕中心锚点重算视野并同步加载半径与窗口标题。
fn sync_tile_px(
    tile_px: &mut u32,
    settings: &Settings,
    g: &mut game::Game,
    buffer: &render_wgpu::FrameBuffer,
    window: &winit::window::Window,
) {
    let next = settings.zoom_px;
    let next = clamp_tile_px(next);
    if next == *tile_px {
        return;
    }
    let (half_w, half_h) = view_half_extents(buffer).unwrap_or((1, 1));
    let cf = center_for_zoom_anchor(
        g.camera.center_f,
        half_w,
        half_h,
        (buffer.width as f64 / 2.0, buffer.height as f64 / 2.0),
        *tile_px,
        next,
    );
    g.camera.center_f = cf;
    // 与 core_slice::SliceCamera::sync_to_player_f 同一约定：center 恒为 center_f 的 floor。
    g.camera.center = [cf[0].floor() as i32, cf[1].floor() as i32];
    *tile_px = next;
    window.set_title(&title(settings, *tile_px));
    sync_load_radius(g, settings, buffer);
}
