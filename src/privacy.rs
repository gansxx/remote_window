//! Windows anti-peep privacy curtain overlay and workstation locking.

#[cfg(windows)]
mod imp {
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DrawTextW, EndPaint, FillRect, GetStockObject, SetBkMode,
        SetTextColor, BLACK_BRUSH, DT_CENTER, DT_SINGLELINE, DT_VCENTER, HBRUSH, HDC, PAINTSTRUCT,
        TRANSPARENT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Shutdown::LockWorkStation;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, PostMessageW, PostQuitMessage, RegisterClassW,
        SetLayeredWindowAttributes, SetWindowDisplayAffinity, ShowWindow, TranslateMessage,
        CS_HREDRAW, CS_VREDRAW, LWA_ALPHA, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE,
        WM_DESTROY, WM_HOTKEY, WM_PAINT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const HOTKEY_UNLOCK_ID: i32 = 0x5257; // "RW"
    const WM_APP_TOGGLE: u32 = 0x8000 + 11;
    const WM_APP_QUIT: u32 = 0x8000 + 12;

    pub struct PrivacyCurtain {
        hwnd_raw: isize,
        thread: Option<JoinHandle<()>>,
        enabled: bool,
    }

    impl Default for PrivacyCurtain {
        fn default() -> Self {
            Self::new()
        }
    }

    impl PrivacyCurtain {
        pub fn new() -> Self {
            Self {
                hwnd_raw: 0,
                thread: None,
                enabled: false,
            }
        }

        pub fn is_enabled(&self) -> bool {
            self.enabled
        }

        pub fn set_enabled(&mut self, enable: bool) -> bool {
            if enable == self.enabled {
                return self.enabled;
            }
            if enable {
                if self.thread.is_none() {
                    let (tx, rx) = mpsc::channel::<isize>();
                    let handle = std::thread::Builder::new()
                        .name("privacy-curtain".into())
                        .spawn(move || run_curtain_thread(tx))
                        .ok();
                    self.thread = handle;
                    if let Ok(hwnd_val) = rx.recv_timeout(std::time::Duration::from_secs(2)) {
                        self.hwnd_raw = hwnd_val;
                    }
                }
                if self.hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(self.hwnd_raw as *mut _),
                            WM_APP_TOGGLE,
                            WPARAM(1),
                            LPARAM(0),
                        );
                    }
                    self.enabled = true;
                }
            } else {
                if self.hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(self.hwnd_raw as *mut _),
                            WM_APP_TOGGLE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                self.enabled = false;
            }
            self.enabled
        }
    }

    impl Drop for PrivacyCurtain {
        fn drop(&mut self) {
            if self.hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        HWND(self.hwnd_raw as *mut _),
                        WM_APP_QUIT,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
            self.hwnd_raw = 0;
            self.enabled = false;
        }
    }

    fn run_curtain_thread(ready_tx: mpsc::Sender<isize>) {
        unsafe {
            let hmodule = GetModuleHandleW(None).unwrap_or_default();
            let hinstance = HINSTANCE(hmodule.0);
            let class_name = w!("RemoteWindowPrivacyCurtainClass");

            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinstance,
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1080);

            let ex_style = WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE
                | WS_EX_LAYERED;

            let hwnd = CreateWindowExW(
                ex_style,
                class_name,
                w!("Remote Window Privacy Curtain"),
                WS_POPUP,
                vx,
                vy,
                vw,
                vh,
                None,
                None,
                hinstance,
                None,
            );

            let Ok(hwnd) = hwnd else {
                let _ = ready_tx.send(0);
                return;
            };

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            // Exclude curtain window from DXGI/GDI screen capture so remote viewer sees desktop normally.
            if let Err(err) = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) {
                log::warn!("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed: {err}");
            }
            let _ = RegisterHotKey(
                hwnd,
                HOTKEY_UNLOCK_ID,
                MOD_CONTROL | MOD_ALT | MOD_SHIFT,
                0x55, // 'U'
            );

            let _ = ready_tx.send(hwnd.0 as isize);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let _ = UnregisterHotKey(hwnd, HOTKEY_UNLOCK_ID);
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_APP_TOGGLE => {
                if wparam.0 != 0 {
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                } else {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                LRESULT(0)
            }
            WM_APP_QUIT => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_HOTKEY if wparam.0 as i32 == HOTKEY_UNLOCK_ID => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc: HDC = BeginPaint(hwnd, &mut ps);
                let mut rect = RECT::default();
                let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(800);
                let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(600);
                rect.right = vw;
                rect.bottom = vh;
                let brush = CreateSolidBrush(COLORREF(0x00100C08));
                FillRect(hdc, &rect, brush);
                let _ = SetBkMode(hdc, TRANSPARENT);
                let _ = SetTextColor(hdc, COLORREF(0x00CCCCCC));
                let text = w!("Remote Window 防窥黑屏模式已开启 — 本地按 Ctrl+Alt+Shift+U 或断开远端连接可解除");
                let mut text_buf: Vec<u16> = PCWSTR(text.as_ptr()).as_wide().to_vec();
                let _ = DrawTextW(
                    hdc,
                    &mut text_buf,
                    &mut rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn lock_workstation() -> bool {
        unsafe { LockWorkStation().is_ok() }
    }
}

#[cfg(not(windows))]
mod imp {
    #[derive(Default)]
    pub struct PrivacyCurtain {
        enabled: bool,
    }
    impl PrivacyCurtain {
        pub fn new() -> Self {
            Self { enabled: false }
        }
        pub fn is_enabled(&self) -> bool {
            self.enabled
        }
        pub fn set_enabled(&mut self, enable: bool) -> bool {
            self.enabled = enable;
            self.enabled
        }
    }
    pub fn lock_workstation() -> bool {
        false
    }
}

pub use imp::{lock_workstation, PrivacyCurtain};
