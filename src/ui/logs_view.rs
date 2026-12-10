use crate::session_log::{
    clear_session_logs, format_bytes, load_recent_logs, logs_file_path, SessionLogEntry,
};
use crate::ui::theme::{card_frame, status_pill, ACCENT_AMBER, ACCENT_EMERALD, TEXT_MUTED};

pub struct LogsUiState {
    pub entries: Vec<SessionLogEntry>,
    pub loaded: bool,
    pub banner: Option<String>,
}

impl Default for LogsUiState {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            loaded: false,
            banner: None,
        }
    }
}

impl LogsUiState {
    pub fn refresh(&mut self) {
        self.entries = load_recent_logs(100);
        self.loaded = true;
    }
}

pub fn render_logs(
    ui: &mut egui::Ui,
    state: &mut LogsUiState,
    logging_enabled: bool,
) {
    if !state.loaded {
        state.refresh();
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.heading("会话统计日志");
        ui.add_space(8.0);
        if logging_enabled {
            status_pill(
                ui,
                "● 统计记录已开启",
                egui::Color32::from_rgb(16, 65, 48),
                ACCENT_EMERALD,
            );
        } else {
            status_pill(
                ui,
                "○ 已在设置中关闭",
                egui::Color32::from_rgb(66, 48, 20),
                ACCENT_AMBER,
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("清空日志").clicked() {
                match clear_session_logs() {
                    Ok(()) => {
                        state.entries.clear();
                        state.banner = Some("已清空全部会话日志".into());
                    }
                    Err(err) => {
                        state.banner = Some(format!("清空失败: {err}"));
                    }
                }
            }
            if ui.button("刷新").clicked() {
                state.refresh();
                state.banner = None;
            }
        });
    });

    ui.label(
        egui::RichText::new(format!(
            "记录每次远程控制结束后的平均帧率、丢包率、平均下行/上传速率及累计流量（日志路径: {}）",
            logs_file_path().display()
        ))
        .color(TEXT_MUTED),
    );

    if let Some(msg) = &state.banner {
        ui.add_space(4.0);
        ui.colored_label(ACCENT_EMERALD, msg);
    }

    ui.add_space(10.0);

    if state.entries.is_empty() {
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.centered_and_justified(|ui| {
                ui.label(
                    egui::RichText::new("暂无会话日志。完成一次远程连接并断开后，系统将自动生成汇总记录（可在设置中关闭）。")
                        .color(TEXT_MUTED),
                );
            });
        });
        return;
    }

    card_frame().show(ui, |ui| {
        egui::ScrollArea::both().show(ui, |ui| {
            egui::Grid::new("session_logs_grid")
                .striped(true)
                .spacing([14.0, 8.0])
                .show(ui, |ui| {
                    ui.strong("远程主机");
                    ui.strong("对端地址");
                    ui.strong("网络链路");
                    ui.strong("时长");
                    ui.strong("平均 FPS");
                    ui.strong("平均 Loss");
                    ui.strong("平均下行速率");
                    ui.strong("平均上传速率");
                    ui.strong("接收总字节");
                    ui.strong("上传总字节");
                    ui.strong("平均 RTT");
                    ui.end_row();

                    for item in &state.entries {
                        ui.label(if item.host_name.is_empty() {
                            "--"
                        } else {
                            &item.host_name
                        });
                        ui.monospace(&item.peer_addr);
                        ui.label(&item.link_mode);
                        ui.label(format!("{:.1}s", item.duration_secs));
                        ui.label(format!("{:.1}", item.avg_fps));
                        ui.label(format!("{:.2}%", item.avg_loss_pct));
                        ui.label(format!("{:.1} KB/s", item.avg_rx_kbps));
                        ui.label(format!("{:.1} KB/s", item.avg_tx_kbps));
                        ui.label(format_bytes(item.total_rx_bytes));
                        ui.label(format_bytes(item.total_tx_bytes));
                        ui.label(
                            item.avg_rtt_ms
                                .map(|r| format!("{r:.1}ms"))
                                .unwrap_or_else(|| "--".into()),
                        );
                        ui.end_row();
                    }
                });
        });
    });
}
