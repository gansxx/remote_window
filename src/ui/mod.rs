pub mod devices;
pub mod fonts;
pub mod home;
pub mod logs_view;
pub mod settings_view;
pub mod theme;
pub mod viewer;

use crate::client::{ClientHandle, ClientState};
use crate::host::{HostConfig, HostHandle};
use crate::session_log::append_session_log;
use crate::settings::AppSettings;
use crate::transport::Endpoint;
use devices::{probe_all_devices, render_devices, DevicesAction, DevicesUiState};
use home::{render_home, HomeAction, HomeState};
use logs_view::{render_logs, LogsUiState};
use settings_view::{render_settings, SettingsUiState};
use theme::{status_pill, ACCENT_BLUE, ACCENT_EMERALD, BG_CARD, BORDER_SUBTLE};
use viewer::{render_viewer, ViewerAction, ViewerState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Home,
    Devices,
    Logs,
    Settings,
}

struct ActiveSession {
    client: ClientHandle,
    viewer: ViewerState,
    target_addr: String,
    password: String,
    recorded_device: bool,
}

pub struct RemoteDesktopApp {
    rt: tokio::runtime::Runtime,
    active_tab: ActiveTab,
    settings: AppSettings,
    settings_ui: SettingsUiState,
    home: HomeState,
    devices_ui: DevicesUiState,
    logs_ui: LogsUiState,
    host: Option<HostHandle>,
    active_session: Option<ActiveSession>,
}

impl RemoteDesktopApp {
    pub fn new(cc: &eframe::CreationContext<'_>, rt: tokio::runtime::Runtime) -> Self {
        fonts::configure_chinese_fonts(&cc.egui_ctx);
        theme::apply_modern_theme(&cc.egui_ctx);
        let settings = AppSettings::load();
        let settings_ui = SettingsUiState::from_settings(&settings);
        let home = HomeState::from_settings(&settings);

        let host = if settings.auto_start_host {
            log::info!(
                "Auto-starting host sharing on port {} (per settings)",
                settings.host_port
            );
            Some(HostHandle::start(
                HostConfig::lan(settings.host_port, settings.host_password.clone()),
                rt.handle(),
            ))
        } else {
            None
        };

        Self {
            rt,
            active_tab: ActiveTab::Home,
            settings,
            settings_ui,
            home,
            devices_ui: DevicesUiState::default(),
            logs_ui: LogsUiState::default(),
            host,
            active_session: None,
        }
    }

    fn start_client_session(
        &mut self,
        ctx: &egui::Context,
        endpoint: Endpoint,
        addr_label: String,
        password: String,
        trust_token: Option<String>,
        config: crate::protocol::StreamConfig,
    ) {
        let local_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-Client".into());
        let client = ClientHandle::connect_ex(
            endpoint,
            password.clone(),
            trust_token,
            self.settings.client_id.clone(),
            local_name,
            config,
            true,
            Some(ctx.clone()),
            self.rt.handle(),
        );
        let viewer = ViewerState::new(config);
        self.active_session = Some(ActiveSession {
            client,
            viewer,
            target_addr: addr_label,
            password,
            recorded_device: false,
        });
    }
}

impl eframe::App for RemoteDesktopApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(session) = &mut self.active_session {
            if !session.recorded_device && matches!(session.client.state(), ClientState::Connected)
            {
                let st = session.client.stats();
                let res = if st.capture_width > 0 {
                    Some(format!("{}x{}", st.capture_width, st.capture_height))
                } else {
                    None
                };
                if !session.target_addr.is_empty() {
                    let pw_opt = if session.password.is_empty() {
                        None
                    } else {
                        Some(session.password.clone())
                    };
                    self.settings.upsert_recent_device(
                        &st.host_name,
                        &session.target_addr,
                        res,
                        pw_opt,
                        st.issued_trust_token.clone(),
                    );
                    let _ = self.settings.save();
                }
                session.recorded_device = true;
            }

            let mut action = ViewerAction::None;
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show(ctx, |ui| {
                    action = render_viewer(ctx, ui, &session.client, &mut session.viewer);
                });

            if let ViewerAction::Disconnect(reason) = action {
                if self.settings.session_logging_enabled && session.recorded_device {
                    let entry = session.client.build_session_log_entry(&session.target_addr);
                    if let Err(err) = append_session_log(&entry) {
                        log::warn!("Failed to append session log: {err}");
                    } else {
                        self.logs_ui.loaded = false;
                    }
                }
                self.active_session = None;
                if let Some(err) = reason {
                    self.home.client_error = Some(err);
                }
            }
            return;
        }

        let host_running = self.host.as_ref().is_some_and(|h| h.status().running);
        if host_running {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }

        egui::TopBottomPanel::top("main_nav")
            .frame(
                egui::Frame::none()
                    .fill(BG_CARD)
                    .stroke(egui::Stroke::new(1.0, BORDER_SUBTLE))
                    .inner_margin(egui::Margin::symmetric(14.0, 6.0)),
            )
            .exact_height(44.0)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        egui::RichText::new("Remote Window")
                            .strong()
                            .size(16.0)
                            .color(ACCENT_BLUE),
                    );
                    ui.separator();

                    let nav_btn = |ui: &mut egui::Ui, label: &str, active: bool| -> bool {
                        let btn = if active {
                            egui::Button::new(
                                egui::RichText::new(label)
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(ACCENT_BLUE)
                        } else {
                            egui::Button::new(label)
                        };
                        ui.add(btn).clicked()
                    };

                    if nav_btn(ui, "主页", self.active_tab == ActiveTab::Home) {
                        self.active_tab = ActiveTab::Home;
                    }
                    if nav_btn(ui, "设备表", self.active_tab == ActiveTab::Devices) {
                        self.active_tab = ActiveTab::Devices;
                        probe_all_devices(
                            ctx,
                            &self.settings.devices,
                            &self.devices_ui.statuses,
                            self.rt.handle(),
                        );
                    }
                    if nav_btn(ui, "会话日志", self.active_tab == ActiveTab::Logs) {
                        self.active_tab = ActiveTab::Logs;
                        self.logs_ui.refresh();
                    }
                    if nav_btn(ui, "设置", self.active_tab == ActiveTab::Settings) {
                        self.active_tab = ActiveTab::Settings;
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("最小化").clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        if let Some(h) = &self.host {
                            let st = h.status();
                            if st.running {
                                status_pill(
                                    ui,
                                    &format!("● 共享中 ({})", st.listening_addr),
                                    egui::Color32::from_rgb(16, 65, 48),
                                    ACCENT_EMERALD,
                                );
                            }
                        }
                    });
                });
            });

        egui::CentralPanel::default().show(ctx, |ui| match self.active_tab {
            ActiveTab::Home => {
                let action = render_home(ui, &mut self.home, &mut self.host, self.rt.handle());
                if let HomeAction::Connect {
                    endpoint,
                    password,
                    config,
                } = action
                {
                    let addr_label = match &endpoint {
                        Endpoint::DirectUdp { addr } | Endpoint::DirectTcp { addr } => addr.clone(),
                        Endpoint::Relay {
                            server_addr,
                            room_id,
                            ..
                        } => format!("relay://{server_addr}#{room_id}"),
                    };
                    let existing_token = self
                        .settings
                        .devices
                        .iter()
                        .find(|d| d.addr.eq_ignore_ascii_case(&addr_label))
                        .and_then(|d| d.trust_token.clone());
                    self.start_client_session(
                        ctx,
                        endpoint,
                        addr_label,
                        password,
                        existing_token,
                        config,
                    );
                }
            }
            ActiveTab::Devices => {
                let action = render_devices(
                    ctx,
                    ui,
                    &mut self.devices_ui,
                    &mut self.settings,
                    host_running,
                    self.rt.handle(),
                );
                if let DevicesAction::Connect {
                    addr,
                    password,
                    trust_token,
                } = action
                {
                    let has_tok = trust_token.as_ref().is_some_and(|t| !t.is_empty());
                    let has_pw = password.as_ref().is_some_and(|p| !p.is_empty());
                    if has_tok || has_pw {
                        let cfg = self
                            .home
                            .quality_preset
                            .to_stream_config(self.settings.audio_enabled);
                        self.start_client_session(
                            ctx,
                            Endpoint::DirectUdp { addr: addr.clone() },
                            addr,
                            password.unwrap_or_default(),
                            trust_token,
                            cfg,
                        );
                    } else {
                        self.home.target_addr = addr;
                        self.home.client_error =
                            Some("该设备尚未建立免密信任凭证，请首次输入访问密码后连接".into());
                        self.active_tab = ActiveTab::Home;
                    }
                }
            }
            ActiveTab::Logs => {
                render_logs(
                    ui,
                    &mut self.logs_ui,
                    self.settings.session_logging_enabled,
                );
            }
            ActiveTab::Settings => {
                render_settings(ui, &mut self.settings, &mut self.settings_ui);
                if !host_running {
                    self.home.host_port = self.settings.host_port.to_string();
                    self.home.host_password = self.settings.host_password.clone();
                }
                self.home.client_audio_enabled = self.settings.audio_enabled;
            }
        });
    }
}
