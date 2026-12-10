use crate::settings::{AppSettings, DeviceEntry};
use crate::transport::classify_link_type;
use crate::transport::direct::discover_local_ipv4s;
use crate::ui::theme::{card_frame, status_pill, ACCENT_BLUE, ACCENT_EMERALD, TEXT_MUTED};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub enum ProbeStatus {
    Unknown,
    Probing,
    Online(u64),
    Offline,
}

pub struct DevicesUiState {
    pub new_name: String,
    pub new_addr: String,
    pub new_password: String,
    pub new_note: String,
    pub statuses: Arc<Mutex<HashMap<String, ProbeStatus>>>,
    pub banner: Option<String>,
}

impl Default for DevicesUiState {
    fn default() -> Self {
        Self {
            new_name: String::new(),
            new_addr: String::new(),
            new_password: String::new(),
            new_note: String::new(),
            statuses: Arc::new(Mutex::new(HashMap::new())),
            banner: None,
        }
    }
}

pub enum DevicesAction {
    None,
    Connect {
        addr: String,
        password: Option<String>,
        trust_token: Option<String>,
    },
}

pub fn render_devices(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    ui_state: &mut DevicesUiState,
    settings: &mut AppSettings,
    host_running: bool,
    rt: &tokio::runtime::Handle,
) -> DevicesAction {
    let mut action = DevicesAction::None;

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.heading("设备表");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("刷新在线状态").clicked() {
                probe_all_devices(ctx, &settings.devices, &ui_state.statuses, rt);
            }
        });
    });
    ui.label(
        egui::RichText::new("首次使用密码连接成功后将自动签发设备信任凭证，再次连接可直接免密直连")
            .color(TEXT_MUTED),
    );
    ui.add_space(6.0);

    let local_name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "本机".to_string());
    let local_ips = discover_local_ipv4s().join(" / ");
    card_frame().show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("本机节点:");
            ui.label(&local_name);
            ui.separator();
            ui.label(format!("可用 IP: {local_ips}"));
            ui.separator();
            ui.label(format!("端口: {}", settings.host_port));
            ui.separator();
            if host_running {
                status_pill(
                    ui,
                    "● 远端访问已开启",
                    egui::Color32::from_rgb(16, 65, 48),
                    ACCENT_EMERALD,
                );
            } else {
                status_pill(
                    ui,
                    "○ 未开启共享",
                    egui::Color32::from_rgb(30, 41, 59),
                    TEXT_MUTED,
                );
            }
        });
    });

    ui.add_space(10.0);

    card_frame().show(ui, |ui| {
        ui.strong("添加设备");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label("名称:");
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_name)
                    .desired_width(120.0)
                    .hint_text("如 办公室台式机"),
            );
            ui.label("地址:");
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_addr)
                    .desired_width(160.0)
                    .hint_text("192.168.31.2:33990"),
            );
            ui.label("密码(可选):");
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_password)
                    .password(true)
                    .desired_width(100.0),
            );
            ui.label("备注:");
            ui.add(egui::TextEdit::singleline(&mut ui_state.new_note).desired_width(120.0));

            if ui
                .add(
                    egui::Button::new(
                        egui::RichText::new("添加到设备表").color(egui::Color32::WHITE),
                    )
                    .fill(ACCENT_BLUE),
                )
                .clicked()
            {
                ui_state.banner = None;
                let raw_addr = ui_state.new_addr.trim();
                if raw_addr.is_empty() {
                    ui_state.banner = Some("请输入设备 IP:端口".into());
                } else {
                    let addr = if raw_addr.contains(':') {
                        raw_addr.to_string()
                    } else {
                        format!("{raw_addr}:{}", crate::protocol::DEFAULT_PORT)
                    };
                    let name = if ui_state.new_name.trim().is_empty() {
                        addr.clone()
                    } else {
                        ui_state.new_name.trim().to_string()
                    };
                    let pw = if ui_state.new_password.trim().is_empty() {
                        None
                    } else {
                        Some(ui_state.new_password.clone())
                    };
                    let note = ui_state.new_note.trim().to_string();
                    let id = format!(
                        "dev-{}",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_millis()
                    );
                    settings.devices.push(DeviceEntry {
                        id,
                        name,
                        addr,
                        transport_mode: "局域网直连".to_string(),
                        saved_password: pw,
                        trust_token: None,
                        note,
                        last_connected: None,
                        last_resolution: None,
                    });
                    if let Err(err) = settings.save() {
                        ui_state.banner = Some(format!("保存设备表失败: {err}"));
                    } else {
                        ui_state.new_name.clear();
                        ui_state.new_addr.clear();
                        ui_state.new_password.clear();
                        ui_state.new_note.clear();
                        probe_all_devices(ctx, &settings.devices, &ui_state.statuses, rt);
                    }
                }
            }
        });
        if let Some(msg) = &ui_state.banner {
            ui.colored_label(egui::Color32::from_rgb(235, 95, 95), msg);
        }
    });

    ui.add_space(10.0);

    if settings.devices.is_empty() {
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("设备表暂无记录。您可以上方手动添加设备，或在主页成功连接一次远程桌面后自动收录并开启免密直连。")
                        .color(TEXT_MUTED),
                );
            });
        });
        return action;
    }

    let mut delete_idx: Option<usize> = None;
    let statuses_snapshot = ui_state.statuses.lock().unwrap().clone();

    card_frame().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("devices_table")
                .striped(true)
                .spacing([14.0, 8.0])
                .min_col_width(56.0)
                .show(ui, |ui| {
                    ui.strong("状态");
                    ui.strong("设备名称");
                    ui.strong("网络地址");
                    ui.strong("链路类型");
                    ui.strong("鉴权方式");
                    ui.strong("分辨率");
                    ui.strong("备注");
                    ui.strong("操作");
                    ui.end_row();

                    for (idx, dev) in settings.devices.iter().enumerate() {
                        let st = statuses_snapshot
                            .get(&dev.addr)
                            .cloned()
                            .unwrap_or(ProbeStatus::Unknown);
                        match st {
                            ProbeStatus::Online(ms) => {
                                ui.colored_label(ACCENT_EMERALD, format!("● 在线 {ms}ms"));
                            }
                            ProbeStatus::Offline => {
                                ui.colored_label(egui::Color32::from_rgb(239, 68, 68), "○ 离线");
                            }
                            ProbeStatus::Probing => {
                                ui.colored_label(
                                    egui::Color32::from_rgb(245, 158, 11),
                                    "◌ 探测中",
                                );
                            }
                            ProbeStatus::Unknown => {
                                ui.label(egui::RichText::new("? 未探测").weak());
                            }
                        }

                        ui.label(&dev.name);
                        ui.monospace(&dev.addr);
                        ui.label(classify_link_type(&dev.addr, false));

                        let has_passwordless = dev.trust_token.as_ref().is_some_and(|t| !t.is_empty())
                            || dev.saved_password.as_ref().is_some_and(|p| !p.is_empty());
                        if has_passwordless {
                            status_pill(
                                ui,
                                "✓ 已免密",
                                egui::Color32::from_rgb(16, 65, 48),
                                ACCENT_EMERALD,
                            );
                        } else {
                            ui.label(egui::RichText::new("需密码").weak());
                        }

                        ui.label(dev.last_resolution.as_deref().unwrap_or("--"));
                        ui.label(if dev.note.is_empty() { "--" } else { &dev.note });

                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("连接").color(egui::Color32::WHITE),
                                    )
                                    .fill(ACCENT_BLUE),
                                )
                                .clicked()
                            {
                                action = DevicesAction::Connect {
                                    addr: dev.addr.clone(),
                                    password: dev.saved_password.clone(),
                                    trust_token: dev.trust_token.clone(),
                                };
                            }
                            if ui.button("删除").clicked() {
                                delete_idx = Some(idx);
                            }
                        });
                        ui.end_row();
                    }
                });
        });
    });

    if let Some(idx) = delete_idx {
        settings.devices.remove(idx);
        let _ = settings.save();
    }

    action
}

pub fn probe_all_devices(
    ctx: &egui::Context,
    devices: &[DeviceEntry],
    statuses: &Arc<Mutex<HashMap<String, ProbeStatus>>>,
    rt: &tokio::runtime::Handle,
) {
    for dev in devices {
        let addr = dev.addr.clone();
        statuses
            .lock()
            .unwrap()
            .insert(addr.clone(), ProbeStatus::Probing);
        let map = Arc::clone(statuses);
        let ctx_c = ctx.clone();
        rt.spawn(async move {
            let start = Instant::now();
            let res = tokio::time::timeout(
                Duration::from_millis(1500),
                tokio::net::TcpStream::connect(&addr),
            )
            .await;
            let status = match res {
                Ok(Ok(_stream)) => ProbeStatus::Online(start.elapsed().as_millis() as u64),
                _ => ProbeStatus::Offline,
            };
            map.lock().unwrap().insert(addr, status);
            ctx_c.request_repaint();
        });
    }
}
