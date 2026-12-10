use crate::auth::generate_access_password;
use crate::protocol::DEFAULT_PORT;
use crate::settings::{settings_file_path, AppSettings};
use crate::ui::theme::{card_frame, ACCENT_EMERALD, ACCENT_RED, TEXT_MUTED};

pub struct SettingsUiState {
    pub port_text: String,
    pub status_msg: Option<(bool, String)>,
}

impl SettingsUiState {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            port_text: settings.host_port.to_string(),
            status_msg: None,
        }
    }
}

pub fn render_settings(
    ui: &mut egui::Ui,
    settings: &mut AppSettings,
    ui_state: &mut SettingsUiState,
) {
    ui.add_space(6.0);
    ui.heading("系统设置");
    ui.label(
        egui::RichText::new("配置启动自动远端访问、会话统计日志、音频传输及信任免密设备")
            .color(TEXT_MUTED),
    );
    ui.add_space(10.0);

    let mut changed = false;

    egui::ScrollArea::vertical().show(ui, |ui| {
        card_frame().show(ui, |ui| {
            ui.strong("被控端与日志设置");
            ui.add_space(8.0);

            if ui
                .checkbox(
                    &mut settings.auto_start_host,
                    "启动时默认打开远端访问（自动开启本机共享监听）",
                )
                .changed()
            {
                changed = true;
            }
            ui.label(
                egui::RichText::new("勾选后，每次启动 Remote Window 图形界面将自动按下方端口和密码开启共享，无需手动点击。")
                    .small()
                    .color(TEXT_MUTED),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label("默认监听端口:");
                if ui
                    .add(egui::TextEdit::singleline(&mut ui_state.port_text).desired_width(100.0))
                    .changed()
                {
                    if let Ok(port) = ui_state.port_text.trim().parse::<u16>() {
                        if port > 0 {
                            settings.host_port = port;
                            changed = true;
                        }
                    }
                }
                if ui.button("恢复默认 (33990)").clicked() {
                    settings.host_port = DEFAULT_PORT;
                    ui_state.port_text = DEFAULT_PORT.to_string();
                    changed = true;
                }
            });

            ui.add_space(8.0);
            if ui
                .checkbox(
                    &mut settings.remember_host_password,
                    "记住固定访问密码（取消勾选则每次启动随机生成）",
                )
                .changed()
            {
                changed = true;
            }

            ui.horizontal(|ui| {
                ui.label("默认访问密码:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut settings.host_password)
                            .desired_width(140.0),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui.button("随机生成").clicked() {
                    settings.host_password = generate_access_password(6);
                    changed = true;
                }
            });

            ui.add_space(12.0);
            ui.separator();
            ui.add_space(8.0);
            ui.strong("控制端媒体与日志选项");
            ui.add_space(6.0);

            if ui
                .checkbox(&mut settings.audio_enabled, "连接远程桌面时默认开启声音传输")
                .changed()
            {
                changed = true;
            }

            if ui
                .checkbox(
                    &mut settings.session_logging_enabled,
                    "启用会话统计日志（记录平均帧率、丢包率、速率及发送/接收总字节数）",
                )
                .changed()
            {
                changed = true;
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button("保存设置").clicked() {
                    changed = true;
                }
                ui.label(
                    egui::RichText::new(format!("配置文件: {}", settings_file_path().display()))
                        .small()
                        .color(TEXT_MUTED),
                );
            });
        });

        ui.add_space(12.0);
        card_frame().show(ui, |ui| {
            ui.strong("已授权免密接入本机的控制端（Trusted Clients）");
            ui.label(
                egui::RichText::new(
                    "任意控制端首次通过密码验证本机后，将获发免密信任令牌；可在此撤销特定设备的免密权限。",
                )
                .small()
                .color(TEXT_MUTED),
            );
            ui.add_space(8.0);

            if settings.trusted_clients.is_empty() {
                ui.label(egui::RichText::new("暂无已授权的免密控制端").color(TEXT_MUTED));
            } else {
                let mut revoke_cid: Option<String> = None;
                egui::Grid::new("trusted_clients_grid")
                    .striped(true)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("设备名称");
                        ui.strong("Client ID");
                        ui.strong("授权时间");
                        ui.strong("操作");
                        ui.end_row();
                        for tc in &settings.trusted_clients {
                            ui.label(&tc.client_name);
                            ui.monospace(&tc.client_id);
                            ui.label(&tc.granted_at);
                            if ui.button("撤销信任").clicked() {
                                revoke_cid = Some(tc.client_id.clone());
                            }
                            ui.end_row();
                        }
                    });
                if let Some(cid) = revoke_cid {
                    settings.revoke_trusted_client(&cid);
                    changed = true;
                }
            }
        });

        if changed {
            match settings.save() {
                Ok(()) => {
                    ui_state.status_msg = Some((true, "设置已保存".into()));
                }
                Err(err) => {
                    ui_state.status_msg = Some((false, format!("保存失败: {err}")));
                }
            }
        }

        if let Some((ok, msg)) = &ui_state.status_msg {
            ui.add_space(8.0);
            let color = if *ok { ACCENT_EMERALD } else { ACCENT_RED };
            ui.colored_label(color, msg);
        }
    });
}
