use super::{CaptureEngine, CaptureError, CaptureOutcome, CapturedFrame, ScreenCapturer};
use std::ffi::c_void;
use windows::Win32::Foundation::{E_ACCESSDENIED, HWND};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

pub struct GdiCapturer {
    width: u32,
    height: u32,
}

struct ScreenDcGuard(HDC);
impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(HWND::default(), self.0);
            }
        }
    }
}

struct MemDcGuard(HDC);
impl Drop for MemDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct BitmapGuard(HBITMAP);
impl Drop for BitmapGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct SelectGuard {
    dc: HDC,
    old: HGDIOBJ,
}
impl Drop for SelectGuard {
    fn drop(&mut self) {
        if !self.dc.is_invalid() && !self.old.is_invalid() {
            unsafe {
                let _ = SelectObject(self.dc, self.old);
            }
        }
    }
}

impl GdiCapturer {
    pub fn new() -> Result<Self, CaptureError> {
        let (width, height) = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN).max(0) as u32,
                GetSystemMetrics(SM_CYSCREEN).max(0) as u32,
            )
        };
        if width == 0 || height == 0 {
            return Err(CaptureError::Fatal("GetSystemMetrics returned 0x0 screen".into()));
        }
        Ok(Self { width, height })
    }
}

impl ScreenCapturer for GdiCapturer {
    fn capture(&mut self, _timeout_ms: u32) -> Result<CaptureOutcome, CaptureError> {
        unsafe {
            let w = GetSystemMetrics(SM_CXSCREEN);
            let h = GetSystemMetrics(SM_CYSCREEN);
            if w <= 0 || h <= 0 {
                return Err(CaptureError::Fatal("screen metrics unavailable".into()));
            }
            self.width = w as u32;
            self.height = h as u32;

            let screen_dc = GetDC(HWND::default());
            if screen_dc.is_invalid() {
                return Err(CaptureError::Fatal("GetDC(NULL) failed".into()));
            }
            let _screen_guard = ScreenDcGuard(screen_dc);

            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                return Err(CaptureError::Fatal("CreateCompatibleDC failed".into()));
            }
            let _mem_guard = MemDcGuard(mem_dc);

            let bitmap = CreateCompatibleBitmap(screen_dc, w, h);
            if bitmap.is_invalid() {
                return Err(CaptureError::Fatal("CreateCompatibleBitmap failed".into()));
            }
            let _bmp_guard = BitmapGuard(bitmap);

            let old_obj = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let _select_guard = SelectGuard {
                dc: mem_dc,
                old: old_obj,
            };

            BitBlt(mem_dc, 0, 0, w, h, screen_dc, 0, 0, SRCCOPY | CAPTUREBLT).map_err(|e| {
                if e.code() == E_ACCESSDENIED {
                    CaptureError::AccessDenied(
                        "桌面已锁定或当前会话无抓屏权限 (E_ACCESSDENIED)".into(),
                    )
                } else {
                    CaptureError::Fatal(format!("BitBlt failed: {e}"))
                }
            })?;

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // Negative height = top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };

            let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
            let scanlines = GetDIBits(
                mem_dc,
                bitmap,
                0,
                h as u32,
                Some(bgra.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if scanlines == 0 {
                return Err(CaptureError::Fatal("GetDIBits failed".into()));
            }

            Ok(CaptureOutcome::Frame(CapturedFrame {
                width: w as u32,
                height: h as u32,
                bgra,
            }))
        }
    }

    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn engine(&self) -> CaptureEngine {
        CaptureEngine::GdiFallback
    }
}
