use crate::client::{ClientHandle, ClientState};
use crate::input::{egui_key_to_vk, FallbackCursorLock, VK_CONTROL, VK_LWIN, VK_MENU, VK_SHIFT};
use crate::protocol::{InputEvent, MouseBtn, StreamConfig};
use crate::session_log::format_bytes;
use crate::ui::theme::{ACCENT_AMBER, ACCENT_EMERALD, ACCENT_RED, BG_CARD};
use std::time::{Duration, Instant};

pub struct ViewerState {
    pub texture: Option<egui::TextureHandle>,
    pub last_frame_seq: u64,
    pub stream_config: StreamConfig,
    pub fit_to_window: bool,
    pub control_enabled: bool,
    pub is_fullscreen: bool,
    pub relative_mouse_mode: bool,
    pub fullscreen_bar_visible: bool,
    pub cursor_lock: FallbackCursorLock,
    pub prev_modifiers: egui::Modifiers,
    pub was_focused: bool,
    pub last_mouse_move_sent: Instant,
}

impl ViewerState {
    pub fn new(initial_config: StreamConfig) -> Self {
        Self {
            texture: None,
            last_frame_seq: 0,
            stream_config: initial_config.sanitized(),
            fit_to_window: true,
            control_enabled: true,
            is_fullscreen: false,
            relative_mouse_mode: true,
            fullscreen_bar_visible: false,
            cursor_lock: FallbackCursorLock::default(),
            prev_modifiers: egui::Modifiers::NONE,
            was_focused: true,
            last_mouse_move_sent: Instant::now() - Duration::from_secs(1),
        }
    }
}

pub enum ViewerAction {
    None,
    Disconnect(Option<String>),
}

pub fn render_viewer(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    client: &ClientHandle,
    viewer: &mut ViewerState,
) -> ViewerAction {
    let state = client.state();
    let stats = client.stats();

    if let ClientState::Disconnected(reason) = state {
        viewer.cursor_lock.set_locked(false);
        if viewer.is_fullscreen {
            viewer.is_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        return ViewerAction::Disconnect(reason);
    }

    // F11 toggles fullscreen; Ctrl+Alt+Shift+M toggles fullscreen toolbar; Ctrl+Alt+Shift+Z toggles relative mouse lock
    let (f11_pressed, hotkey_menu, hotkey_mouse) = ctx.input(|i| {
        let cas = i.modifiers.ctrl && i.modifiers.alt && i.modifiers.shift;
        (
            i.key_pressed(egui::Key::F11),
            cas && i.key_pressed(egui::Key::M),
            cas && i.key_pressed(egui::Key::Z),
        )
    });

    if f11_pressed {
        viewer.is_fullscreen = !viewer.is_fullscreen;
        viewer.fullscreen_bar_visible = false;
        if !viewer.is_fullscreen {
            viewer.cursor_lock.set_locked(false);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(viewer.is_fullscreen));
    }
    if viewer.is_fullscreen && hotkey_menu {
        viewer.fullscreen_bar_visible = !viewer.fullscreen_bar_visible;
    }
    if hotkey_mouse {
        viewer.relative_mouse_mode = !viewer.relative_mouse_mode;
        if !viewer.relative_mouse_mode {
            viewer.cursor_lock.set_locked(false);
        }
    }

    // Upload newest decoded frame into GPU texture when available.
    if let Some(frame) = client.latest_frame_if_newer(viewer.last_frame_seq) {
        viewer.last_frame_seq = frame.seq;
        let color_img = frame.to_egui_color_image();
        match &mut viewer.texture {
            Some(tex) => tex.set(color_img, egui::TextureOptions::LINEAR),
            None => {
                viewer.texture = Some(ctx.load_texture(
                    "remote_screen",
                    color_img,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
    }

    let mut disconnect_clicked = false;
    let mut config_changed = false;

    let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
    let hover_reveal = viewer.is_fullscreen
        && (!viewer.relative_mouse_mode || viewer.fullscreen_bar_visible)
        && pointer_pos.is_some_and(|p| p.y <= 8.0 || (viewer.fullscreen_bar_visible && p.y <= 86.0));
    let show_toolbar =
        !viewer.is_fullscreen || viewer.fullscreen_bar_visible || hover_reveal;

    if show_toolbar {
        viewer.cursor_lock.set_locked(false);
        egui::TopBottomPanel::top("viewer_toolbar")
            .frame(
                egui::Frame::none()
                    .fill(BG_CARD)
                    .inner_margin(egui::Margin::symmetric(10.0, 4.0)),
            )
            .exact_height(68.0)
            .show_inside(ui, |ui| {
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let host_label = if stats.host_name.is_empty() {
                            "远程桌面".to_string()
                        } else {
                            stats.host_name.clone()
                        };
                        ui.strong(host_label);

                        if stats.capture_width > 0 {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}x{}",
                                    stats.capture_width, stats.capture_height
                                ))
                                .weak(),
                            );
                        }

                        ui.separator();
                        let link_text = if stats.link_info.mode_label.is_empty() {
                            "UDP v4 探测中".to_string()
                        } else {
                            stats.link_info.mode_label.clone()
                        };
                        ui.colored_label(
                            egui::Color32::from_rgb(100, 185, 255),
                            format!("链路: {link_text}"),
                        );

                        ui.separator();
                        let rtt_str = stats
                            .rtt_ms
                            .map(|ms| format!("{ms}ms"))
                            .unwrap_or_else(|| "--".into());
                        ui.label(format!(
                            "{:.0} FPS · RTT {} · ↓{:.0} KB/s · Q{} FEC:{}",
                            stats.fps,
                            rtt_str,
                            stats.kbps,
                            stats.effective_quality,
                            if stats.fec_group_size == 0 {
                                "关".to_string()
                            } else {
                                format!("1/{}", stats.fec_group_size)
                            }
                        ));

                        let loss_color = if stats.loss_rate_pct < 2.0 {
                            ACCENT_EMERALD
                        } else if stats.loss_rate_pct <= 10.0 {
                            ACCENT_AMBER
                        } else {
                            ACCENT_RED
                        };
                        ui.colored_label(
                            loss_color,
                            format!("· 丢包 {:.1}%", stats.loss_rate_pct),
                        );

                        ui.label(
                            egui::RichText::new(format!(
                                "· 总计 ↓{} / ↑{}",
                                format_bytes(stats.total_rx_bytes),
                                format_bytes(stats.total_tx_bytes)
                            ))
                            .small()
                            .weak(),
                        );

                        if viewer.stream_config.audio_enabled && stats.audio_active {
                            ui.label(format!("· 音频 {:.0} KB/s", stats.audio_kbps));
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let disc_btn = egui::Button::new(
                                egui::RichText::new("断开").color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 48, 48));
                            if ui.add(disc_btn).clicked() {
                                disconnect_clicked = true;
                            }

                            let fs_label = if viewer.is_fullscreen {
                                "退出全屏"
                            } else {
                                "全屏 (F11)"
                            };
                            if ui.button(fs_label).clicked() {
                                viewer.is_fullscreen = !viewer.is_fullscreen;
                                viewer.fullscreen_bar_visible = false;
                                if !viewer.is_fullscreen {
                                    viewer.cursor_lock.set_locked(false);
                                }
                                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(
                                    viewer.is_fullscreen,
                                ));
                            }

                            if ui.button("最小化").clicked() {
                                viewer.cursor_lock.set_locked(false);
                                if viewer.is_fullscreen {
                                    viewer.is_fullscreen = false;
                                    viewer.fullscreen_bar_visible = false;
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                                }
                                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                            }

                            if viewer.is_fullscreen {
                                if ui.button("隐藏栏 (Ctrl+Alt+Shift+M)").clicked() {
                                    viewer.fullscreen_bar_visible = false;
                                }
                            }
                        });
                    });

                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.label("画质:");
                        if ui
                            .add(
                                egui::Slider::new(&mut viewer.stream_config.jpeg_quality, 20..=95)
                                    .show_value(true),
                            )
                            .changed()
                        {
                            config_changed = true;
                        }

                        ui.label("帧率:");
                        egui::ComboBox::from_id_salt("viewer_fps")
                            .width(54.0)
                            .selected_text(format!("{}", viewer.stream_config.target_fps))
                            .show_ui(ui, |ui| {
                                for fps in [10u8, 15, 24, 30, 60] {
                                    if ui
                                        .selectable_value(
                                            &mut viewer.stream_config.target_fps,
                                            fps,
                                            format!("{fps}"),
                                        )
                                        .changed()
                                    {
                                        config_changed = true;
                                    }
                                }
                            });

                        ui.label("缩放:");
                        egui::ComboBox::from_id_salt("viewer_scale")
                            .width(60.0)
                            .selected_text(format!("{}%", viewer.stream_config.scale_percent))
                            .show_ui(ui, |ui| {
                                for pct in [50u8, 75, 100] {
                                    if ui
                                        .selectable_value(
                                            &mut viewer.stream_config.scale_percent,
                                            pct,
                                            format!("{pct}%"),
                                        )
                                        .changed()
                                    {
                                        config_changed = true;
                                    }
                                }
                            });

                        ui.separator();
                        ui.checkbox(&mut viewer.fit_to_window, "自适应");
                        if ui
                            .checkbox(&mut viewer.control_enabled, "控屏")
                            .changed()
                            && !viewer.control_enabled
                        {
                            viewer.cursor_lock.set_locked(false);
                            client.send_input(InputEvent::ReleaseAllKeys);
                            viewer.prev_modifiers = egui::Modifiers::NONE;
                        }
                        if viewer.is_fullscreen {
                            ui.checkbox(&mut viewer.relative_mouse_mode, "游戏锁鼠");
                        }

                        if ui
                            .checkbox(&mut viewer.stream_config.audio_enabled, "声音")
                            .changed()
                        {
                            config_changed = true;
                        }

                        let privacy_btn = if stats.privacy_screen_active {
                            egui::Button::new(
                                egui::RichText::new("防窥黑屏: 开")
                                    .color(egui::Color32::BLACK)
                                    .strong(),
                            )
                            .fill(ACCENT_AMBER)
                        } else {
                            egui::Button::new("防窥黑屏")
                        };
                        if ui
                            .add(privacy_btn)
                            .clicked()
                        {
                            client.set_privacy_screen(!stats.privacy_screen_active);
                        }

                        if ui.button("锁定远端").clicked() {
                            client.lock_remote_workstation();
                        }
                        if ui.button("释放按键").clicked() {
                            client.send_input(InputEvent::ReleaseAllKeys);
                            viewer.prev_modifiers = egui::Modifiers::NONE;
                        }
                        if ui.button("Win").clicked() {
                            client.send_input(InputEvent::Key {
                                vk: VK_LWIN,
                                pressed: true,
                            });
                            client.send_input(InputEvent::Key {
                                vk: VK_LWIN,
                                pressed: false,
                            });
                        }
                    });
                });
            });
    }

    if config_changed {
        client.update_config(viewer.stream_config);
    }

    if disconnect_clicked {
        viewer.cursor_lock.set_locked(false);
        if viewer.is_fullscreen {
            viewer.is_fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        client.send_input(InputEvent::ReleaseAllKeys);
        client.disconnect();
        return ViewerAction::Disconnect(None);
    }

    egui::CentralPanel::default()
        .frame(egui::Frame::none().fill(egui::Color32::from_rgb(8, 12, 20)))
        .show_inside(ui, |ui| {
            if matches!(state, ClientState::Connecting) && viewer.texture.is_none() {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(8.0);
                        ui.label("正在通过 UDP v4 握手并验证连接凭证...");
                    });
                });
                return;
            }

            let Some(tex) = viewer.texture.as_ref() else {
                ui.centered_and_justified(|ui| {
                    ui.label("已连接，正在等待首帧画面...");
                });
                return;
            };

            let tex_size = tex.size_vec2();
            let remote_size = if stats.capture_width > 0 && stats.capture_height > 0 {
                egui::vec2(stats.capture_width as f32, stats.capture_height as f32)
            } else {
                tex_size
            };

            let image_rect = if viewer.fit_to_window {
                let avail = ui.available_rect_before_wrap();
                let scale = (avail.width() / remote_size.x)
                    .min(avail.height() / remote_size.y)
                    .max(0.01);
                let draw_size = remote_size * scale;
                let rect = egui::Rect::from_center_size(avail.center(), draw_size);
                ui.allocate_rect(avail, egui::Sense::click_and_drag());
                ui.painter().image(
                    tex.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
                rect
            } else {
                let mut drawn_rect = egui::Rect::NOTHING;
                egui::ScrollArea::both()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(remote_size, egui::Sense::click_and_drag());
                        ui.painter().image(
                            tex.id(),
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                        drawn_rect = rect;
                    });
                drawn_rect
            };

            handle_remote_input(ctx, client, viewer, image_rect, show_toolbar);
        });

    ViewerAction::None
}

fn handle_remote_input(
    ctx: &egui::Context,
    client: &ClientHandle,
    viewer: &mut ViewerState,
    image_rect: egui::Rect,
    toolbar_visible: bool,
) {
    let focused = ctx.input(|i| i.focused);
    if viewer.was_focused && !focused && viewer.control_enabled {
        viewer.cursor_lock.set_locked(false);
        client.send_input(InputEvent::ReleaseAllKeys);
        viewer.prev_modifiers = egui::Modifiers::NONE;
    }
    viewer.was_focused = focused;

    if !viewer.control_enabled || !focused || !image_rect.is_positive() {
        viewer.cursor_lock.set_locked(false);
        return;
    }

    if ctx.wants_keyboard_input() {
        viewer.cursor_lock.set_locked(false);
        return;
    }

    let use_rel_lock = viewer.is_fullscreen && viewer.relative_mouse_mode && !toolbar_visible;
    viewer.cursor_lock.set_locked(use_rel_lock);
    if use_rel_lock {
        let (dx, dy) = viewer.cursor_lock.poll_relative_delta();
        if dx != 0 || dy != 0 {
            client.send_input(InputEvent::MouseMoveRel { dx, dy });
        }
        ctx.request_repaint_after(Duration::from_millis(4));
    }

    let (pointer_pos, events, modifiers, scroll_delta) = ctx.input(|i| {
        (
            i.pointer.hover_pos(),
            i.events.clone(),
            i.modifiers,
            i.raw_scroll_delta,
        )
    });

    if !use_rel_lock {
        if let Some(pos) = pointer_pos {
            if image_rect.contains(pos)
                && viewer.last_mouse_move_sent.elapsed() >= Duration::from_millis(8)
            {
                let (nx, ny) = normalize_in_rect(pos, image_rect);
                client.send_input(InputEvent::MouseMove { x: nx, y: ny });
                viewer.last_mouse_move_sent = Instant::now();
            }
        }
    }

    if scroll_delta.x.abs() > 0.1 || scroll_delta.y.abs() > 0.1 {
        if use_rel_lock || pointer_pos.is_some_and(|p| image_rect.contains(p)) {
            client.send_input(InputEvent::MouseWheel {
                delta_x: scroll_delta.x / 40.0,
                delta_y: scroll_delta.y / 40.0,
            });
        }
    }

    sync_modifier(
        client,
        viewer.prev_modifiers.shift,
        modifiers.shift,
        VK_SHIFT,
    );
    sync_modifier(
        client,
        viewer.prev_modifiers.ctrl,
        modifiers.ctrl,
        VK_CONTROL,
    );
    sync_modifier(client, viewer.prev_modifiers.alt, modifiers.alt, VK_MENU);
    viewer.prev_modifiers = modifiers;

    for ev in events {
        match ev {
            egui::Event::PointerButton {
                pos,
                button,
                pressed,
                ..
            } => {
                if use_rel_lock || !pressed || image_rect.contains(pos) {
                    if !use_rel_lock {
                        let (nx, ny) = normalize_in_rect(pos, image_rect);
                        client.send_input(InputEvent::MouseMove { x: nx, y: ny });
                    }
                    let btn = match button {
                        egui::PointerButton::Primary => Some(MouseBtn::Left),
                        egui::PointerButton::Secondary => Some(MouseBtn::Right),
                        egui::PointerButton::Middle => Some(MouseBtn::Middle),
                        _ => None,
                    };
                    if let Some(btn) = btn {
                        client.send_input(InputEvent::MouseButton {
                            button: btn,
                            pressed,
                        });
                    }
                }
            }
            egui::Event::Key {
                key,
                pressed,
                repeat,
                modifiers: ev_mod,
                ..
            } => {
                let is_shortcut = key == egui::Key::F11
                    || ((ev_mod.ctrl && ev_mod.alt && ev_mod.shift)
                        && matches!(key, egui::Key::M | egui::Key::Z));
                if is_shortcut || (repeat && pressed) {
                    continue;
                }
                if let Some(vk) = egui_key_to_vk(key) {
                    client.send_input(InputEvent::Key { vk, pressed });
                }
            }
            _ => {}
        }
    }
}

fn sync_modifier(client: &ClientHandle, prev: bool, curr: bool, vk: u16) {
    if prev != curr {
        client.send_input(InputEvent::Key { vk, pressed: curr });
    }
}

fn normalize_in_rect(pos: egui::Pos2, rect: egui::Rect) -> (f32, f32) {
    let x = ((pos.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
    let y = ((pos.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
    (x, y)
}
