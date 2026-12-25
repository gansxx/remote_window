use crate::diagnostics;
use std::time::{Duration, Instant};

pub mod dxgi;
pub mod gdi;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureEngine {
    Dxgi,
    GdiFallback,
    Synthetic,
}

impl std::fmt::Display for CaptureEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CaptureEngine::Dxgi => write!(f, "DXGI 桌面复制"),
            CaptureEngine::GdiFallback => write!(f, "GDI 兼容模式"),
            CaptureEngine::Synthetic => write!(f, "测试画面源"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum CaptureOutcome {
    Frame(CapturedFrame),
    NoChange,
}

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("capture needs recreate: {0}")]
    NeedRecreate(String),
    #[error("capture access denied: {0}")]
    AccessDenied(String),
    #[error("capture fatal error: {0}")]
    Fatal(String),
}

pub trait ScreenCapturer: Send {
    fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, CaptureError>;
    fn dimensions(&self) -> (u32, u32);
    fn engine(&self) -> CaptureEngine;
    fn capture_stats(&self) -> (u64, u64) {
        (0, 0)
    }
}

/// Initializes Per-Monitor DPI Awareness v2 on Windows so screen capture and
/// pointer coordinate mapping match physical pixels accurately.
pub fn init_dpi_awareness() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Automatically uses DXGI Desktop Duplication for high performance,
/// transparently falling back to GDI `BitBlt` when DXGI is unavailable
/// (e.g., RDP/VM/UAC/session switch) or needs an initial desktop frame.
pub struct AutoCapturer {
    inner: Box<dyn ScreenCapturer>,
    has_sent_first_frame: bool,
    consecutive_recreates: u32,
    last_dxgi_retry: Option<Instant>,
    pub dxgi_recreate_count: u64,
    pub gdi_fallback_count: u64,
}

impl AutoCapturer {
    pub fn new() -> Result<Self, CaptureError> {
        let mut gdi_fallback_count = 0u64;
        let mut last_dxgi_retry = None;
        let inner: Box<dyn ScreenCapturer> = match dxgi::DxgiCapturer::new() {
            Ok(dxgi) => {
                log::info!(
                    "Screen capture initialized with DXGI ({}x{})",
                    dxgi.dimensions().0,
                    dxgi.dimensions().1
                );
                Box::new(dxgi)
            }
            Err(err) => {
                log::warn!("DXGI capture unavailable ({err}), falling back to GDI");
                let gdi = gdi::GdiCapturer::new()?;
                gdi_fallback_count = 1;
                last_dxgi_retry = Some(Instant::now());
                diagnostics::record_event(
                    "capture",
                    "warn",
                    "capture_engine_switch",
                    format!("DXGI unavailable at startup, fell back to GDI: {err}"),
                    serde_json::json!({ "from": "none", "to": "gdi" }),
                );
                log::info!(
                    "Screen capture initialized with GDI fallback ({}x{})",
                    gdi.dimensions().0,
                    gdi.dimensions().1
                );
                Box::new(gdi)
            }
        };
        Ok(Self {
            inner,
            has_sent_first_frame: false,
            consecutive_recreates: 0,
            last_dxgi_retry,
            dxgi_recreate_count: 0,
            gdi_fallback_count,
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.inner.dimensions()
    }

    pub fn engine(&self) -> CaptureEngine {
        self.inner.engine()
    }

    pub fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, CaptureError> {
        // Periodically attempt to recover DXGI when running on GDI fallback.
        if self.inner.engine() == CaptureEngine::GdiFallback {
            let should_retry = self
                .last_dxgi_retry
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
            if should_retry {
                self.last_dxgi_retry = Some(Instant::now());
                if let Ok(dxgi) = dxgi::DxgiCapturer::new() {
                    self.dxgi_recreate_count += 1;
                    self.inner = Box::new(dxgi);
                    self.consecutive_recreates = 0;
                    diagnostics::record_event(
                        "capture",
                        "info",
                        "capture_engine_switch",
                        "Recovered from GDI fallback back to DXGI Desktop Duplication",
                        serde_json::json!({
                            "from": "gdi",
                            "to": "dxgi",
                            "dxgi_recreate_count": self.dxgi_recreate_count,
                        }),
                    );
                }
            }
        }

        match self.inner.capture(timeout_ms) {
            Ok(CaptureOutcome::Frame(frame)) => {
                self.has_sent_first_frame = true;
                self.consecutive_recreates = 0;
                Ok(CaptureOutcome::Frame(frame))
            }
            Ok(CaptureOutcome::NoChange) => {
                // If a client just connected and DXGI hasn't seen a desktop present yet,
                // grab one initial frame via GDI so the viewer does not wait on a black screen.
                if !self.has_sent_first_frame && self.inner.engine() == CaptureEngine::Dxgi {
                    if let Ok(mut gdi) = gdi::GdiCapturer::new() {
                        if let Ok(CaptureOutcome::Frame(frame)) = gdi.capture(timeout_ms) {
                            self.has_sent_first_frame = true;
                            return Ok(CaptureOutcome::Frame(frame));
                        }
                    }
                }
                Ok(CaptureOutcome::NoChange)
            }
            Err(CaptureError::NeedRecreate(reason)) => {
                self.consecutive_recreates += 1;
                log::warn!(
                    "Capture recreate requested (attempt {}): {reason}",
                    self.consecutive_recreates
                );
                if self.inner.engine() == CaptureEngine::Dxgi && self.consecutive_recreates <= 2 {
                    if let Ok(dxgi) = dxgi::DxgiCapturer::new() {
                        self.dxgi_recreate_count += 1;
                        diagnostics::record_event(
                            "capture",
                            "warn",
                            "capture_engine_switch",
                            format!("DXGI recreated (attempt {}): {reason}", self.consecutive_recreates),
                            serde_json::json!({
                                "from": "dxgi",
                                "to": "dxgi_recreate",
                                "attempt": self.consecutive_recreates,
                                "dxgi_recreate_count": self.dxgi_recreate_count,
                            }),
                        );
                        self.inner = Box::new(dxgi);
                        return self.inner.capture(timeout_ms);
                    }
                }
                let gdi = gdi::GdiCapturer::new()?;
                self.gdi_fallback_count += 1;
                self.last_dxgi_retry = Some(Instant::now());
                diagnostics::record_event(
                    "capture",
                    "warn",
                    "capture_engine_switch",
                    format!("Falling back to GDI after DXGI recreate failure: {reason}"),
                    serde_json::json!({
                        "from": "dxgi",
                        "to": "gdi",
                        "gdi_fallback_count": self.gdi_fallback_count,
                    }),
                );
                self.inner = Box::new(gdi);
                self.consecutive_recreates = 0;
                self.inner.capture(timeout_ms)
            }
            Err(CaptureError::AccessDenied(msg)) => {
                if self.inner.engine() == CaptureEngine::Dxgi {
                    log::warn!("DXGI access denied ({msg}), trying GDI fallback");
                    let gdi = gdi::GdiCapturer::new()?;
                    self.gdi_fallback_count += 1;
                    self.last_dxgi_retry = Some(Instant::now());
                    diagnostics::record_event(
                        "capture",
                        "warn",
                        "capture_engine_switch",
                        format!("DXGI access denied, falling back to GDI: {msg}"),
                        serde_json::json!({
                            "from": "dxgi",
                            "to": "gdi",
                            "gdi_fallback_count": self.gdi_fallback_count,
                        }),
                    );
                    self.inner = Box::new(gdi);
                    self.inner.capture(timeout_ms)
                } else {
                    Err(CaptureError::AccessDenied(msg))
                }
            }
            Err(CaptureError::Fatal(err)) => {
                if self.inner.engine() == CaptureEngine::Dxgi {
                    log::warn!("DXGI fatal error ({err}), switching to GDI fallback");
                    let gdi = gdi::GdiCapturer::new()?;
                    self.gdi_fallback_count += 1;
                    self.last_dxgi_retry = Some(Instant::now());
                    diagnostics::record_event(
                        "capture",
                        "error",
                        "capture_engine_switch",
                        format!("DXGI fatal error, falling back to GDI: {err}"),
                        serde_json::json!({
                            "from": "dxgi",
                            "to": "gdi",
                            "gdi_fallback_count": self.gdi_fallback_count,
                        }),
                    );
                    self.inner = Box::new(gdi);
                    self.inner.capture(timeout_ms)
                } else {
                    Err(CaptureError::Fatal(err))
                }
            }
        }
    }
}

impl ScreenCapturer for AutoCapturer {
    fn capture(&mut self, timeout_ms: u32) -> Result<CaptureOutcome, CaptureError> {
        AutoCapturer::capture(self, timeout_ms)
    }

    fn dimensions(&self) -> (u32, u32) {
        AutoCapturer::dimensions(self)
    }

    fn engine(&self) -> CaptureEngine {
        AutoCapturer::engine(self)
    }

    fn capture_stats(&self) -> (u64, u64) {
        (self.dxgi_recreate_count, self.gdi_fallback_count)
    }
}

/// Deterministic BGRA pattern generator used for E2E session testing in
/// headless or locked-screen environments where desktop capture is blocked.
pub struct SyntheticCapturer {
    width: u32,
    height: u32,
    frame_idx: u32,
}

impl SyntheticCapturer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            frame_idx: 0,
        }
    }
}

impl ScreenCapturer for SyntheticCapturer {
    fn capture(&mut self, _timeout_ms: u32) -> Result<CaptureOutcome, CaptureError> {
        let mut bgra = vec![0u8; (self.width as usize) * (self.height as usize) * 4];
        let shift = (self.frame_idx.wrapping_mul(7)) as u8;
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = ((y * self.width + x) * 4) as usize;
                let checker = ((x / 16 + y / 16) % 2) == 0;
                bgra[idx] = if checker { 40 } else { 180 }; // B
                bgra[idx + 1] = ((x as u8).wrapping_add(shift)) | 16; // G
                bgra[idx + 2] = ((y as u8).wrapping_add(shift)) | 16; // R
                bgra[idx + 3] = 255; // A
            }
        }
        self.frame_idx = self.frame_idx.wrapping_add(1);
        Ok(CaptureOutcome::Frame(CapturedFrame {
            width: self.width,
            height: self.height,
            bgra,
        }))
    }

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn engine(&self) -> CaptureEngine {
        CaptureEngine::Synthetic
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capturer_initializes_and_grabs_frame_on_windows() {
        init_dpi_awareness();
        let mut cap = AutoCapturer::new().expect("AutoCapturer::new should succeed on desktop");
        let (w, h) = cap.dimensions();
        assert!(w > 0 && h > 0);
        match cap.capture(100) {
            Ok(CaptureOutcome::Frame(f)) => {
                assert_eq!(f.width, w);
                assert_eq!(f.height, h);
                assert_eq!(f.bgra.len(), (w * h * 4) as usize);
            }
            Ok(CaptureOutcome::NoChange) => {
                assert!(w > 0 && h > 0);
            }
            Err(CaptureError::AccessDenied(_)) => {
                // Acceptable in locked / non-interactive Windows sessions.
            }
            Err(err) => panic!("unexpected capture error: {err}"),
        }
    }

    #[test]
    fn synthetic_capturer_produces_valid_bgra_frames() {
        let mut cap = SyntheticCapturer::new(160, 120);
        assert_eq!(cap.dimensions(), (160, 120));
        assert_eq!(cap.engine(), CaptureEngine::Synthetic);
        match cap.capture(10).unwrap() {
            CaptureOutcome::Frame(f) => {
                assert_eq!(f.width, 160);
                assert_eq!(f.height, 120);
                assert_eq!(f.bgra.len(), 160 * 120 * 4);
                assert!(f.bgra.iter().any(|&b| b != 0));
            }
            CaptureOutcome::NoChange => panic!("expected synthetic frame"),
        }
    }
}
