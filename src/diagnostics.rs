//! Structured diagnostics logger for tracking flicker, packet loss bursts,
//! capture engine switches, codec issues, input reordering, and perf samples.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_MEMORY_EVENTS: usize = 300;
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024; // 5 MiB

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiagEvent {
    pub ts_ms: u64,
    pub category: String,
    pub severity: String,
    pub code: String,
    pub message: String,
    pub metrics: serde_json::Value,
}

struct DiagnosticsState {
    events: VecDeque<DiagEvent>,
    path: PathBuf,
}

impl DiagnosticsState {
    fn new(path: PathBuf) -> Self {
        let mut events = VecDeque::with_capacity(MAX_MEMORY_EVENTS);
        if let Ok(raw) = fs::read_to_string(&path) {
            for line in raw.lines() {
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                if let Ok(ev) = serde_json::from_str::<DiagEvent>(t) {
                    if events.len() >= MAX_MEMORY_EVENTS {
                        events.pop_front();
                    }
                    events.push_back(ev);
                }
            }
        }
        Self { events, path }
    }

    fn record(&mut self, ev: DiagEvent) {
        if self.events.len() >= MAX_MEMORY_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back(ev.clone());
        let _ = append_rotated(&self.path, &ev);
    }

    fn recent(&self, max: usize) -> Vec<DiagEvent> {
        self.events
            .iter()
            .rev()
            .take(max.min(MAX_MEMORY_EVENTS))
            .cloned()
            .collect()
    }

    fn clear(&mut self) -> anyhow::Result<()> {
        self.events.clear();
        if self.path.exists() {
            fs::remove_file(&self.path)?;
        }
        let rotated = rotated_path(&self.path);
        if rotated.exists() {
            fs::remove_file(&rotated)?;
        }
        Ok(())
    }
}

fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".1");
    path.with_file_name(name)
}

fn append_rotated(path: &Path, ev: &DiagEvent) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() >= MAX_FILE_BYTES {
            let bak = rotated_path(path);
            let _ = fs::remove_file(&bak);
            let _ = fs::rename(path, &bak);
        }
    }
    let line = serde_json::to_string(ev)?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")?;
    Ok(())
}

pub fn diagnostics_file_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("remote_window")
                .join("logs")
                .join("diagnostics.jsonl");
        }
    }
    PathBuf::from("remote_window_logs").join("diagnostics.jsonl")
}

static LOGGER: OnceLock<Mutex<DiagnosticsState>> = OnceLock::new();

fn logger() -> &'static Mutex<DiagnosticsState> {
    LOGGER.get_or_init(|| Mutex::new(DiagnosticsState::new(diagnostics_file_path())))
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn record_event(
    category: &str,
    severity: &str,
    code: &str,
    message: impl Into<String>,
    metrics: serde_json::Value,
) {
    let ev = DiagEvent {
        ts_ms: now_millis(),
        category: category.to_string(),
        severity: severity.to_string(),
        code: code.to_string(),
        message: message.into(),
        metrics,
    };
    if let Ok(mut guard) = logger().lock() {
        guard.record(ev);
    }
}

pub fn recent_events(max: usize) -> Vec<DiagEvent> {
    logger()
        .lock()
        .map(|guard| guard.recent(max))
        .unwrap_or_default()
}

pub fn clear_events() -> anyhow::Result<()> {
    match logger().lock() {
        Ok(mut guard) => guard.clear(),
        Err(_) => anyhow::bail!("diagnostics logger mutex poisoned"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_state_records_rotates_and_loads() {
        let dir = std::env::temp_dir().join(format!(
            "remote_window_diag_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("diagnostics.jsonl");

        {
            let mut state = DiagnosticsState::new(path.clone());
            state.record(DiagEvent {
                ts_ms: 1001,
                category: "flicker".into(),
                severity: "warn".into(),
                code: "black_frame_skipped".into(),
                message: "skipped initial black frame".into(),
                metrics: serde_json::json!({"attempt": 1}),
            });
            state.record(DiagEvent {
                ts_ms: 1002,
                category: "loss".into(),
                severity: "warn".into(),
                code: "packet_loss_burst".into(),
                message: "burst loss detected".into(),
                metrics: serde_json::json!({"loss_pct": 12.5}),
            });
            let recent = state.recent(10);
            assert_eq!(recent.len(), 2);
            assert_eq!(recent[0].code, "packet_loss_burst");
            assert_eq!(recent[1].code, "black_frame_skipped");
        }

        // Reload from disk
        let reloaded = DiagnosticsState::new(path.clone());
        assert_eq!(reloaded.recent(10).len(), 2);

        // Verify rotation
        let big_msg = "x".repeat(1024);
        fs::write(&path, vec![b'a'; (MAX_FILE_BYTES + 16) as usize]).unwrap();
        let ev = DiagEvent {
            ts_ms: 2000,
            category: "perf".into(),
            severity: "info".into(),
            code: "perf_sample".into(),
            message: big_msg,
            metrics: serde_json::json!({}),
        };
        append_rotated(&path, &ev).unwrap();
        assert!(rotated_path(&path).exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
