use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionLogEntry {
    pub started_at: String,
    pub ended_at: String,
    pub duration_secs: f32,
    pub host_name: String,
    pub peer_addr: String,
    pub link_mode: String,
    pub avg_fps: f32,
    pub avg_loss_pct: f32,
    pub avg_rx_kbps: f32,
    pub avg_tx_kbps: f32,
    pub total_rx_bytes: u64,
    pub total_tx_bytes: u64,
    pub avg_rtt_ms: Option<f32>,
    #[serde(default)]
    pub codec_mode: String,
    #[serde(default)]
    pub flicker_event_count: u64,
    #[serde(default)]
    pub black_frame_skipped_count: u64,
    #[serde(default)]
    pub dxgi_recreate_count: u64,
    #[serde(default)]
    pub gdi_fallback_count: u64,
    #[serde(default)]
    pub keyframe_request_count: u64,
    #[serde(default)]
    pub keyframe_storm_count: u64,
    #[serde(default)]
    pub fec_recovered_shards: u64,
    #[serde(default)]
    pub abandoned_frames: u64,
    #[serde(default)]
    pub decode_p95_ms: f32,
    #[serde(default)]
    pub render_max_gap_ms: u32,
    #[serde(default)]
    pub input_reorder_count: u64,
}

pub fn logs_file_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("remote_window")
                .join("logs")
                .join("sessions.jsonl");
        }
    }
    PathBuf::from("remote_window_logs").join("sessions.jsonl")
}

pub fn append_session_log(entry: &SessionLogEntry) -> anyhow::Result<()> {
    append_session_log_to(&logs_file_path(), entry)
}

pub fn append_session_log_to(path: &Path, entry: &SessionLogEntry) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let line = serde_json::to_string(entry)?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

pub fn load_recent_logs(max: usize) -> Vec<SessionLogEntry> {
    load_recent_logs_from(&logs_file_path(), max)
}

pub fn load_recent_logs_from(path: &Path, max: usize) -> Vec<SessionLogEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut entries: Vec<SessionLogEntry> = raw
        .lines()
        .filter_map(|line| {
            let t = line.trim();
            if t.is_empty() {
                None
            } else {
                serde_json::from_str::<SessionLogEntry>(t).ok()
            }
        })
        .collect();
    entries.reverse();
    if entries.len() > max {
        entries.truncate(max);
    }
    entries
}

pub fn clear_session_logs() -> anyhow::Result<()> {
    let path = logs_file_path();
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_log_append_load_and_format() {
        let tmp = std::env::temp_dir().join(format!(
            "remote_window_session_log_test_{}.jsonl",
            std::process::id()
        ));
        let _ = fs::remove_file(&tmp);

        let entry = SessionLogEntry {
            started_at: "unix:100".into(),
            ended_at: "unix:110".into(),
            duration_secs: 10.0,
            host_name: "HOST-A".into(),
            peer_addr: "192.168.31.2:33990".into(),
            link_mode: "局域网直连 (LAN Direct TCP)".into(),
            avg_fps: 28.5,
            avg_loss_pct: 0.2,
            avg_rx_kbps: 1500.0,
            avg_tx_kbps: 12.5,
            total_rx_bytes: 15_360_000,
            total_tx_bytes: 128_000,
            avg_rtt_ms: Some(3.0),
            codec_mode: "H264".into(),
            flicker_event_count: 1,
            black_frame_skipped_count: 2,
            dxgi_recreate_count: 0,
            gdi_fallback_count: 0,
            keyframe_request_count: 1,
            keyframe_storm_count: 0,
            fec_recovered_shards: 3,
            abandoned_frames: 1,
            decode_p95_ms: 4.5,
            render_max_gap_ms: 52,
            input_reorder_count: 1,
        };
        append_session_log_to(&tmp, &entry).unwrap();
        let list = load_recent_logs_from(&tmp, 10);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].host_name, "HOST-A");
        assert_eq!(list[0].total_rx_bytes, 15_360_000);
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(2 * 1024 * 1024), "2.00 MB");
        let _ = fs::remove_file(&tmp);
    }
}
