use crate::auth::generate_access_password;
use crate::host::{HostConfig, HostHandle};
use crate::protocol::StreamConfig;
use crate::settings::AppSettings;
use crate::transport::direct::discover_local_ipv4s;
use crate::transport::Endpoint;
use crate::ui::theme::{
    card_frame, status_pill, ACCENT_AMBER, ACCENT_BLUE, ACCENT_RED, TEXT_MUTED,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportMode {
    DirectLan,
    RelayReserved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    Smooth,
    Balanced,
    High,
}

impl QualityPreset {
    pub fn label(self) -> &'static str {
        match self {
            QualityPreset::Smooth => "流畅 (50% / 24fps / Q55)",
            QualityPreset::Balanced => "均衡 (100% / 30fps / Q70)",
            QualityPreset::High => "高清 (100% / 60fps / Q88)",
        }
    }

    pub fn to_stream_config(self, audio_enabled: bool) -> StreamConfig {
        match self {
            QualityPreset::Smooth => StreamConfig {
                jpeg_quality: 55,
                target_fps: 24,
                scale_percent: 50,
                audio_enabled,
            },
            QualityPreset::Balanced => StreamConfig {
                jpeg_quality: 70,
                target_fps: 30,
                scale_percent: 100,
                audio_enabled,
            },
            QualityPreset::High => StreamConfig {
                jpeg_quality: 88,
                target_fps: 60,
                scale_percent: 100,
                audio_enabled,
            },
        }
    }
}

pub struct HomeState {
    // Host settings
    pub host_mode: TransportMode,
    pub host_port: String,
    pub host_password: String,
    pub show_host_password: bool,
    pub host_relay_server: String,
    pub host_relay_room: String,
    pub local_ips: Vec<String>,
    pub host_banner: Option<String>,

    // Client settings
    pub client_mode: TransportMode,
    pub target_addr: String,
    pub client_password: String,
    pub show_client_password: bool,
    pub client_relay_server: String,
    pub client_relay_room: String,
    pub quality_preset: QualityPreset,
    pub client_audio_enabled: bool,
    pub client_error: Option<String>,
}

impl Default for HomeState {
    fn default() -> Self {
        Self::from_settings(&AppSettings::default())
    }
}

impl HomeState {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            host_mode: TransportMode::DirectLan,
            host_port: settings.host_port.to_string(),
            host_password: settings.host_password.clone(),
            show_host_password: true,
            host_relay_server: "relay.example.com:33991".to_string(),
            host_relay_room: generate_access_password(8),
            local_ips: discover_local_ipv4s(),
            host_banner: None,

            client_mode: TransportMode::DirectLan,
            target_addr: format!("127.0.0.1:{}", settings.host_port),
            client_password: String::new(),
            show_client_password: false,
            client_relay_server: "relay.example.com:33991".to_string(),
            client_relay_room: String::new(),
            quality_preset: QualityPreset::Balanced,
            client_audio_enabled: settings.audio_enabled,
            client_error: None,
        }
    }
}

pub enum HomeAction {
    None,
    Connect {
        endpoint: Endpoint,
        password: String,
        config: StreamConfig,
    },
}

pub fn render_home(
    ui: &mut egui::Ui,
    state: &mut HomeState,
    host_handle: &mut Option<HostHandle>,
    rt: &tokio::runtime::Handle,
) -> HomeAction {
    let mut action = HomeAction::None;

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.heading("Remote Window — Windows 远程桌面控制");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("刷新本机 IP").clicked() {
                state.local_ips = discover_local_ipv4s();
            }
        });
    });
    ui.label(
        egui::RichText::new("纯 Rust 原生远程桌面 · DXGI 桌面复制 / GDI 回退 · WASAPI 实时声音 · 防窥黑屏 · 免密设备表")
            .color(TEXT_MUTED),
    );
    ui.add_space(8.0);

    ui.columns(2, |cols| {
        render_host_card(&mut cols[0], state, host_handle, rt);
        action = render_client_card(&mut cols[1], state);
    });

    action
}

fn render_host_card(
    ui: &mut egui::Ui,
    state: &mut HomeState,
    host_handle: &mut Option<HostHandle>,
    rt: &tokio::runtime::Handle,
) {
    let is_running = host_handle
        .as_ref()
        .map(|h| h.status().running)
        .unwrap_or(false);

    card_frame().show(ui, |ui| {
        ui.set_min_height(430.0);
            ui.heading("本机共享（被控端）");
            ui.label(egui::RichText::new("允许远程控制端查看并操控本机 Windows 桌面").weak());
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.label("网络模式:");
                ui.add_enabled_ui(!is_running, |ui| {
                    ui.selectable_value(
                        &mut state.host_mode,
                        TransportMode::DirectLan,
                        "局域网直连",
                    );
                    ui.selectable_value(
                        &mut state.host_mode,
                        TransportMode::RelayReserved,
                        "中继模式（预留）",
                    );
                });
            });
            ui.add_space(6.0);

            match state.host_mode {
                TransportMode::DirectLan => {
                    ui.label("本机局域网地址（点击复制）:");
                    let port_display = state.host_port.trim();
                    ui.horizontal_wrapped(|ui| {
                        for ip in &state.local_ips {
                            let full = format!("{ip}:{port_display}");
                            if ui.button(&full).on_hover_text("点击复制地址").clicked() {
                                ui.ctx().copy_text(full);
                            }
                        }
                    });
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label("监听端口:");
                        ui.add_enabled(
                            !is_running,
                            egui::TextEdit::singleline(&mut state.host_port).desired_width(100.0),
                        );
                    });
                }
                TransportMode::RelayReserved => {
                    ui.horizontal(|ui| {
                        ui.label("中继服务器:");
                        ui.add_enabled(
                            !is_running,
                            egui::TextEdit::singleline(&mut state.host_relay_server)
                                .desired_width(180.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("房间连接码:");
                        ui.add_enabled(
                            !is_running,
                            egui::TextEdit::singleline(&mut state.host_relay_room)
                                .desired_width(140.0),
                        );
                    });
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 170, 60),
                        "公网中继传输通道已预留（src/transport/relay.rs），当前版本请使用局域网直连。",
                    );
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("访问密码:");
                ui.add_enabled_ui(!is_running, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.host_password)
                            .password(!state.show_host_password)
                            .desired_width(130.0),
                    );
                });
                if ui
                    .button(if state.show_host_password { "隐藏" } else { "显示" })
                    .clicked()
                {
                    state.show_host_password = !state.show_host_password;
                }
                if ui.button("复制").clicked() {
                    ui.ctx().copy_text(state.host_password.clone());
                }
                if ui.add_enabled(!is_running, egui::Button::new("换一个")).clicked() {
                    state.host_password = generate_access_password(6);
                }
            });

            ui.add_space(12.0);
            if !is_running {
                let start_btn = egui::Button::new(
                    egui::RichText::new("开启本机共享")
                        .strong()
                        .size(15.0)
                        .color(egui::Color32::WHITE),
                )
                .fill(ACCENT_BLUE)
                .min_size(egui::vec2(160.0, 36.0));

                if ui.add(start_btn).clicked() {
                    state.host_banner = None;
                    if state.host_mode == TransportMode::RelayReserved {
                        state.host_banner = Some(
                            "公网中继模式已预留架构，当前版本请切换为“局域网直连”。".into(),
                        );
                    } else if state.host_password.trim().is_empty() {
                        state.host_banner = Some("请先设置访问密码".into());
                    } else if let Ok(port) = state.host_port.trim().parse::<u16>() {
                        if port == 0 {
                            state.host_banner = Some("端口号不能为 0".into());
                        } else {
                            let cfg = HostConfig::lan(port, state.host_password.clone());
                            *host_handle = Some(HostHandle::start(cfg, rt));
                        }
                    } else {
                        state.host_banner = Some("请输入有效的端口号 (1-65535)".into());
                    }
                }
            } else {
                let stop_btn = egui::Button::new(
                    egui::RichText::new("停止共享")
                        .strong()
                        .size(15.0)
                        .color(egui::Color32::WHITE),
                )
                .fill(ACCENT_RED)
                .min_size(egui::vec2(160.0, 36.0));

                if ui.add(stop_btn).clicked() {
                    if let Some(mut h) = host_handle.take() {
                        h.stop();
                    }
                }
            }

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(6.0);

            if let Some(h) = host_handle {
                let st = h.status();
                let status_text = if st.running {
                    "● 正在监听等待连接"
                } else {
                    "○ 已停止"
                };
                let color = if st.running {
                    egui::Color32::from_rgb(90, 200, 110)
                } else {
                    egui::Color32::GRAY
                };
                ui.colored_label(color, status_text);
                if !st.listening_addr.is_empty() {
                    ui.label(format!("监听套接字: {}", st.listening_addr));
                }
                if let Some(client) = st.active_client {
                    ui.colored_label(
                        egui::Color32::from_rgb(100, 185, 255),
                        format!("当前控制端: {client}"),
                    );
                    if st.privacy_screen_active {
                        status_pill(
                            ui,
                            "● 防窥黑屏已激活",
                            egui::Color32::from_rgb(66, 48, 20),
                            ACCENT_AMBER,
                        );
                    }
                    if let Some(link) = &st.link_info {
                        ui.label(format!("当前链路: {}", link.mode_label));
                    }
                    if let Some(eng) = st.capture_engine {
                        ui.label(format!(
                            "抓屏引擎: {eng} ({}x{})",
                            st.screen_size.0, st.screen_size.1
                        ));
                    }
                    let audio_desc = if st.audio_active {
                        format!("音频 {:.1} KB/s", st.audio_kbps)
                    } else {
                        "音频未激活".to_string()
                    };
                    ui.label(format!(
                        "推流速率: {:.1} FPS · {:.1} KB/s · {audio_desc}",
                        st.fps, st.kbps
                    ));
                }
                if let Some(err) = st.last_error {
                    ui.colored_label(egui::Color32::from_rgb(235, 95, 95), format!("提示: {err}"));
                }
            } else {
                ui.label(egui::RichText::new("状态: 未开启共享").weak());
            }

            if let Some(msg) = &state.host_banner {
                ui.add_space(4.0);
                ui.colored_label(egui::Color32::from_rgb(235, 95, 95), msg);
            }
        });
}

fn render_client_card(ui: &mut egui::Ui, state: &mut HomeState) -> HomeAction {
    let mut action = HomeAction::None;

    card_frame().show(ui, |ui| {
        ui.set_min_height(430.0);
            ui.heading("远程连接（控制端）");
            ui.label(egui::RichText::new("输入被控端地址与密码，发起实时桌面控制").weak());
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.label("连接方式:");
                ui.selectable_value(
                    &mut state.client_mode,
                    TransportMode::DirectLan,
                    "局域网直连",
                );
                ui.selectable_value(
                    &mut state.client_mode,
                    TransportMode::RelayReserved,
                    "中继模式（预留）",
                );
            });
            ui.add_space(8.0);

            match state.client_mode {
                TransportMode::DirectLan => {
                    ui.horizontal(|ui| {
                        ui.label("目标地址 (IP:端口):");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.target_addr)
                                .desired_width(190.0)
                                .hint_text("例如 192.168.1.100:33990"),
                        );
                    });
                }
                TransportMode::RelayReserved => {
                    ui.horizontal(|ui| {
                        ui.label("中继服务器:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.client_relay_server)
                                .desired_width(190.0),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("房间连接码:");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.client_relay_room)
                                .desired_width(150.0),
                        );
                    });
                    ui.colored_label(
                        egui::Color32::from_rgb(220, 170, 60),
                        "公网中继模式已预留架构，点击连接将演示预留通道状态。",
                    );
                }
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("访问密码:");
                ui.add(
                    egui::TextEdit::singleline(&mut state.client_password)
                        .password(!state.show_client_password)
                        .desired_width(150.0)
                        .hint_text("输入被控端密码"),
                );
                if ui
                    .button(if state.show_client_password {
                        "隐藏"
                    } else {
                        "显示"
                    })
                    .clicked()
                {
                    state.show_client_password = !state.show_client_password;
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("初始画质:");
                egui::ComboBox::from_id_salt("quality_preset")
                    .selected_text(state.quality_preset.label())
                    .show_ui(ui, |ui| {
                        for preset in [
                            QualityPreset::Smooth,
                            QualityPreset::Balanced,
                            QualityPreset::High,
                        ] {
                            ui.selectable_value(&mut state.quality_preset, preset, preset.label());
                        }
                    });
            });
            ui.checkbox(&mut state.client_audio_enabled, "开启远程声音传输");

            ui.add_space(12.0);
            let connect_btn = egui::Button::new(
                egui::RichText::new("连接远程桌面")
                    .strong()
                    .size(15.0)
                    .color(egui::Color32::WHITE),
            )
            .fill(ACCENT_BLUE)
            .min_size(egui::vec2(160.0, 36.0));

            let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter))
                && !state.client_password.is_empty();

            if ui.add(connect_btn).clicked() || enter_pressed {
                state.client_error = None;
                let endpoint = match state.client_mode {
                    TransportMode::DirectLan => {
                        let addr = normalize_addr(&state.target_addr);
                        if addr.is_empty() {
                            state.client_error = Some("请输入目标 IP:端口".into());
                            return;
                        }
                        Endpoint::DirectUdp { addr }
                    }
                    TransportMode::RelayReserved => Endpoint::Relay {
                        server_addr: state.client_relay_server.trim().to_string(),
                        room_id: state.client_relay_room.trim().to_string(),
                        token: None,
                    },
                };

                if state.client_password.is_empty() {
                    state.client_error = Some("请输入访问密码".into());
                } else {
                    action = HomeAction::Connect {
                        endpoint,
                        password: state.client_password.clone(),
                        config: state.quality_preset.to_stream_config(state.client_audio_enabled),
                    };
                }
            }

            if let Some(err) = &state.client_error {
                ui.add_space(10.0);
                ui.colored_label(egui::Color32::from_rgb(235, 95, 95), err);
            }

            ui.add_space(16.0);
            ui.separator();
            ui.label(
                egui::RichText::new(
                    "使用提示：\n• 同机环回测试：先在左侧“开启本机共享”，复制密码到右侧并连接 127.0.0.1:33990，建议在工具栏关闭“控屏”开关以免鼠标环回冲突。\n• 跨机局域网：确认 Windows 防火墙允许本程序入站 UDP 端口（默认 33990）。",
                )
                .small()
                .weak(),
            );
        });

    action
}

fn normalize_addr(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(':') {
        trimmed.to_string()
    } else {
        format!("{trimmed}:{}", crate::protocol::DEFAULT_PORT)
    }
}
