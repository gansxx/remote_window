use crate::protocol::{InputEvent, MouseBtn};
use std::collections::HashSet;

pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12; // Alt
pub const VK_LWIN: u16 = 0x5B;

pub struct InputInjector {
    pressed_vks: HashSet<u16>,
    pressed_mouse: HashSet<MouseBtn>,
}

impl Default for InputInjector {
    fn default() -> Self {
        Self::new()
    }
}

impl InputInjector {
    pub fn new() -> Self {
        Self {
            pressed_vks: HashSet::new(),
            pressed_mouse: HashSet::new(),
        }
    }

    pub fn apply(&mut self, event: &InputEvent) {
        match event {
            InputEvent::MouseMove { x, y } => self.send_mouse_move(*x, *y),
            InputEvent::MouseMoveRel { dx, dy } => self.send_mouse_move_rel(*dx, *dy),
            InputEvent::MouseButton { button, pressed } => {
                if *pressed {
                    self.pressed_mouse.insert(*button);
                } else {
                    self.pressed_mouse.remove(button);
                }
                self.send_mouse_button(*button, *pressed);
            }
            InputEvent::MouseWheel { delta_x, delta_y } => {
                self.send_mouse_wheel(*delta_x, *delta_y);
            }
            InputEvent::Key { vk, pressed } => {
                if *pressed {
                    self.pressed_vks.insert(*vk);
                } else {
                    self.pressed_vks.remove(vk);
                }
                self.send_key(*vk, *pressed);
            }
            InputEvent::ReleaseAllKeys => {
                self.release_all();
            }
        }
    }

    pub fn release_all(&mut self) {
        let vks: Vec<u16> = self.pressed_vks.drain().collect();
        for vk in vks {
            self.send_key(vk, false);
        }
        let buttons: Vec<MouseBtn> = self.pressed_mouse.drain().collect();
        for btn in buttons {
            self.send_mouse_button(btn, false);
        }
    }

    #[cfg(windows)]
    fn send_mouse_move(&self, x: f32, y: f32) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
            MOUSEINPUT,
        };
        let nx = (x.clamp(0.0, 1.0) * 65535.0).round() as i32;
        let ny = (y.clamp(0.0, 1.0) * 65535.0).round() as i32;
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: nx,
                    dy: ny,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    #[cfg(not(windows))]
    fn send_mouse_move(&self, _x: f32, _y: f32) {}

    #[cfg(windows)]
    fn send_mouse_move_rel(&self, dx: i32, dy: i32) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
        };
        if dx == 0 && dy == 0 {
            return;
        }
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    #[cfg(not(windows))]
    fn send_mouse_move_rel(&self, _dx: i32, _dy: i32) {}

    #[cfg(windows)]
    fn send_mouse_button(&self, button: MouseBtn, pressed: bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
            MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_RIGHTDOWN,
            MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
        };
        let flag = match (button, pressed) {
            (MouseBtn::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseBtn::Left, false) => MOUSEEVENTF_LEFTUP,
            (MouseBtn::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseBtn::Right, false) => MOUSEEVENTF_RIGHTUP,
            (MouseBtn::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (MouseBtn::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: flag,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    #[cfg(not(windows))]
    fn send_mouse_button(&self, _button: MouseBtn, _pressed: bool) {}

    #[cfg(windows)]
    fn send_mouse_wheel(&self, delta_x: f32, delta_y: f32) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_WHEEL,
            MOUSEINPUT,
        };
        let mut inputs = Vec::with_capacity(2);
        if delta_y.abs() > 0.001 {
            let amt = (delta_y * 120.0).round() as i32 as u32;
            inputs.push(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: amt,
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        if delta_x.abs() > 0.001 {
            let amt = (delta_x * 120.0).round() as i32 as u32;
            inputs.push(INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: amt,
                        dwFlags: MOUSEEVENTF_HWHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        if !inputs.is_empty() {
            unsafe {
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }

    #[cfg(not(windows))]
    fn send_mouse_wheel(&self, _delta_x: f32, _delta_y: f32) {}

    #[cfg(windows)]
    fn send_key(&self, vk: u16, pressed: bool) {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
            KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
            VIRTUAL_KEY,
        };
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16 };
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if is_extended_vk(vk) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !pressed {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        unsafe {
            SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        }
    }

    #[cfg(not(windows))]
    fn send_key(&self, _vk: u16, _pressed: bool) {}
}

impl Drop for InputInjector {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// Returns true for Windows virtual keys requiring `KEYEVENTF_EXTENDEDKEY`.
pub fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x21..=0x28 // PageUp, PageDown, End, Home, Left, Up, Right, Down
        | 0x2C // PrintScreen
        | 0x2D // Insert
        | 0x2E // Delete
        | 0x5B // LWin
        | 0x5C // RWin
        | 0x5D // Apps
        | 0x6F // Numpad Divide
        | 0x90 // NumLock
        | 0xA3 // RControl
        | 0xA5 // RMenu (RAlt)
    )
}

/// Maps an `egui::Key` to a Windows Virtual-Key (`VK_*`) code.
pub fn egui_key_to_vk(key: egui::Key) -> Option<u16> {
    use egui::Key;
    let vk = match key {
        Key::ArrowDown => 0x28,
        Key::ArrowLeft => 0x25,
        Key::ArrowRight => 0x27,
        Key::ArrowUp => 0x26,
        Key::Escape => 0x1B,
        Key::Tab => 0x09,
        Key::Backspace => 0x08,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::Copy => 0x03,
        Key::Minus => 0xBD,
        Key::Plus | Key::Equals => 0xBB,
        Key::OpenBracket => 0xDB,
        Key::CloseBracket => 0xDD,
        Key::Backslash => 0xDC,
        Key::Semicolon => 0xBA,
        Key::Quote => 0xDE,
        Key::Comma => 0xBC,
        Key::Period => 0xBE,
        Key::Slash => 0xBF,
        Key::Backtick => 0xC0,
        Key::Num0 => 0x30,
        Key::Num1 => 0x31,
        Key::Num2 => 0x32,
        Key::Num3 => 0x33,
        Key::Num4 => 0x34,
        Key::Num5 => 0x35,
        Key::Num6 => 0x36,
        Key::Num7 => 0x37,
        Key::Num8 => 0x38,
        Key::Num9 => 0x39,
        Key::A => 0x41,
        Key::B => 0x42,
        Key::C => 0x43,
        Key::D => 0x44,
        Key::E => 0x45,
        Key::F => 0x46,
        Key::G => 0x47,
        Key::H => 0x48,
        Key::I => 0x49,
        Key::J => 0x4A,
        Key::K => 0x4B,
        Key::L => 0x4C,
        Key::M => 0x4D,
        Key::N => 0x4E,
        Key::O => 0x4F,
        Key::P => 0x50,
        Key::Q => 0x51,
        Key::R => 0x52,
        Key::S => 0x53,
        Key::T => 0x54,
        Key::U => 0x55,
        Key::V => 0x56,
        Key::W => 0x57,
        Key::X => 0x58,
        Key::Y => 0x59,
        Key::Z => 0x5A,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        _ => return None,
    };
    Some(vk)
}

/// Confines and hides the local OS cursor during fullscreen relative mouse mode
/// for the fallback `egui` viewer, reading raw relative movement via Win32 center-warp.
#[derive(Default)]
pub struct FallbackCursorLock {
    active: bool,
}

impl FallbackCursorLock {
    pub fn set_locked(&mut self, lock: bool) {
        if self.active == lock {
            return;
        }
        self.active = lock;
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::{POINT, RECT};
            use windows::Win32::Graphics::Gdi::ClientToScreen;
            use windows::Win32::UI::WindowsAndMessaging::{
                ClipCursor, GetClientRect, GetForegroundWindow, SetCursorPos, ShowCursor,
            };
            if lock {
                let hwnd = GetForegroundWindow();
                let mut rc = RECT::default();
                if !hwnd.0.is_null() && GetClientRect(hwnd, &mut rc).is_ok() {
                    let mut tl = POINT { x: rc.left, y: rc.top };
                    let mut br = POINT { x: rc.right, y: rc.bottom };
                    let _ = ClientToScreen(hwnd, &mut tl);
                    let _ = ClientToScreen(hwnd, &mut br);
                    let clip = RECT {
                        left: tl.x,
                        top: tl.y,
                        right: br.x,
                        bottom: br.y,
                    };
                    let _ = ClipCursor(Some(&clip));
                    let _ = SetCursorPos((tl.x + br.x) / 2, (tl.y + br.y) / 2);
                }
                while ShowCursor(false) >= 0 {}
            } else {
                let _ = ClipCursor(None);
                while ShowCursor(true) < 0 {}
            }
        }
    }

    pub fn poll_relative_delta(&mut self) -> (i32, i32) {
        if !self.active {
            return (0, 0);
        }
        #[cfg(windows)]
        unsafe {
            use windows::Win32::Foundation::{POINT, RECT};
            use windows::Win32::Graphics::Gdi::ClientToScreen;
            use windows::Win32::UI::WindowsAndMessaging::{
                GetClientRect, GetCursorPos, GetForegroundWindow, SetCursorPos,
            };
            let hwnd = GetForegroundWindow();
            let mut rc = RECT::default();
            if hwnd.0.is_null() || GetClientRect(hwnd, &mut rc).is_err() {
                return (0, 0);
            }
            let mut tl = POINT { x: rc.left, y: rc.top };
            let mut br = POINT { x: rc.right, y: rc.bottom };
            let _ = ClientToScreen(hwnd, &mut tl);
            let _ = ClientToScreen(hwnd, &mut br);
            let cx = (tl.x + br.x) / 2;
            let cy = (tl.y + br.y) / 2;
            let mut cur = POINT::default();
            if GetCursorPos(&mut cur).is_ok() {
                let dx = cur.x - cx;
                let dy = cur.y - cy;
                if dx != 0 || dy != 0 {
                    let _ = SetCursorPos(cx, cy);
                }
                return (dx, dy);
            }
        }
        (0, 0)
    }
}

impl Drop for FallbackCursorLock {
    fn drop(&mut self) {
        self.set_locked(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_keys_and_extended_flags() {
        assert_eq!(egui_key_to_vk(egui::Key::A), Some(0x41));
        assert_eq!(egui_key_to_vk(egui::Key::Enter), Some(0x0D));
        assert_eq!(egui_key_to_vk(egui::Key::F5), Some(0x74));
        assert_eq!(egui_key_to_vk(egui::Key::ArrowUp), Some(0x26));
        assert!(is_extended_vk(0x26));
        assert!(is_extended_vk(VK_LWIN));
        assert!(!is_extended_vk(0x41));
    }
}
