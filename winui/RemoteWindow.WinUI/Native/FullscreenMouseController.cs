using System;
using System.Runtime.InteropServices;

namespace RemoteWindow.WinUI.Native;

/// <summary>
/// Controls Win32 Raw Input (WM_INPUT), ClipCursor, and WM_SETCURSOR hiding
/// for zero-edge, single-cursor fullscreen remote desktop &amp; 3D game control.
/// </summary>
public sealed class FullscreenMouseController : IDisposable
{
    private const int WM_INPUT = 0x00FF;
    private const int WM_SETCURSOR = 0x0020;
    private const int WM_ACTIVATE = 0x0006;
    private const int WM_KILLFOCUS = 0x0008;
    private const int WM_KEYDOWN = 0x0100;
    private const int WM_SYSKEYDOWN = 0x0104;
    private const int WM_KEYUP = 0x0101;
    private const int WM_SYSKEYUP = 0x0105;

    private const int WA_INACTIVE = 0;
    private const uint RID_INPUT = 0x10000003;
    private const uint RIM_TYPEMOUSE = 0;
    private const uint RIDEV_INPUTSINK = 0x00000100;
    private const uint RIDEV_REMOVE = 0x00000001;
    private const ushort MOUSE_MOVE_ABSOLUTE = 0x0001;

    private const ushort RI_MOUSE_LEFT_BUTTON_DOWN = 0x0001;
    private const ushort RI_MOUSE_LEFT_BUTTON_UP = 0x0002;
    private const ushort RI_MOUSE_RIGHT_BUTTON_DOWN = 0x0004;
    private const ushort RI_MOUSE_RIGHT_BUTTON_UP = 0x0008;
    private const ushort RI_MOUSE_MIDDLE_BUTTON_DOWN = 0x0010;
    private const ushort RI_MOUSE_MIDDLE_BUTTON_UP = 0x0020;
    private const ushort RI_MOUSE_WHEEL = 0x0400;
    private const ushort RI_MOUSE_HWHEEL = 0x0800;

    private const int VK_SHIFT = 0x10;
    private const int VK_CONTROL = 0x11;
    private const int VK_MENU = 0x12;
    private const int VK_F11 = 0x7A;
    private const int VK_M = 0x4D;
    private const int VK_Z = 0x5A;

    private delegate IntPtr SubclassProc(
        IntPtr hWnd,
        uint uMsg,
        IntPtr wParam,
        IntPtr lParam,
        UIntPtr uIdSubclass,
        UIntPtr dwRefData);

    [DllImport("comctl32.dll", SetLastError = true)]
    private static extern bool SetWindowSubclass(
        IntPtr hWnd,
        SubclassProc pfnSubclass,
        UIntPtr uIdSubclass,
        UIntPtr dwRefData);

    [DllImport("comctl32.dll", SetLastError = true)]
    private static extern bool RemoveWindowSubclass(
        IntPtr hWnd,
        SubclassProc pfnSubclass,
        UIntPtr uIdSubclass);

    [DllImport("comctl32.dll")]
    private static extern IntPtr DefSubclassProc(
        IntPtr hWnd,
        uint uMsg,
        IntPtr wParam,
        IntPtr lParam);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterRawInputDevices(
        [MarshalAs(UnmanagedType.LPArray)] RAWINPUTDEVICE[] pRawInputDevices,
        uint uiNumDevices,
        uint cbSize);

    [DllImport(
        "user32.dll",
        SetLastError = true)]
    private static extern uint GetRawInputData(
        IntPtr hRawInput,
        uint uiCommand,
        IntPtr pData,
        ref uint pcbSize,
        uint cbSizeHeader);

    [DllImport("user32.dll")]
    private static extern bool ClipCursor(ref RECT lpRect);

    [DllImport("user32.dll")]
    private static extern bool ClipCursor(IntPtr lpRect);

    [DllImport("user32.dll")]
    private static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    private static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);

    [DllImport("user32.dll")]
    private static extern bool SetCursorPos(int x, int y);

    [DllImport("user32.dll")]
    private static extern IntPtr SetCursor(IntPtr hCursor);

    [DllImport("user32.dll")]
    private static extern short GetKeyState(int nVirtKey);

    [DllImport("user32.dll")]
    private static extern IntPtr GetForegroundWindow();

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT
    {
        public int X;
        public int Y;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUTDEVICE
    {
        public ushort usUsagePage;
        public ushort usUsage;
        public uint dwFlags;
        public IntPtr hwndTarget;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUTHEADER
    {
        public uint dwType;
        public uint dwSize;
        public IntPtr hDevice;
        public IntPtr wParam;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWMOUSE
    {
        public ushort usFlags;
        public uint ulButtons;
        public uint ulRawButtons;
        public int lLastX;
        public int lLastY;
        public uint ulExtraInformation;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUT_MOUSE
    {
        public RAWINPUTHEADER header;
        public RAWMOUSE mouse;
    }

    private readonly IntPtr _hwnd;
    private readonly SubclassProc _proc;
    private readonly UIntPtr _subclassId = new(0x5257_4D43);
    private bool _attached;
    private bool _captureEnabled;
    private bool _rawInputRegistered;
    private bool _disposed;

    public bool CaptureEnabled => _captureEnabled;
    public bool ControlActive { get; set; } = true;
    public Action? ToggleFullscreenRequested { get; set; }
    public Action? ToggleMenuRequested { get; set; }
    public Action? ToggleMouseModeRequested { get; set; }
    public Action? FocusLostOccurred { get; set; }

    public FullscreenMouseController(IntPtr hwnd)
    {
        _hwnd = hwnd;
        _proc = OnWindowMessage;
        if (_hwnd != IntPtr.Zero)
        {
            _attached = SetWindowSubclass(_hwnd, _proc, _subclassId, UIntPtr.Zero);
        }
    }

    public void SetCaptureEnabled(bool enabled)
    {
        if (_disposed || _hwnd == IntPtr.Zero) return;
        if (_captureEnabled == enabled)
        {
            if (enabled) ApplyClipRect();
            return;
        }
        _captureEnabled = enabled;
        if (enabled)
        {
            RegisterMouseRawInput(true);
            ApplyClipRect();
            SetCursor(IntPtr.Zero);
        }
        else
        {
            ClipCursor(IntPtr.Zero);
            RegisterMouseRawInput(false);
        }
    }

    private void ApplyClipRect()
    {
        if (!_captureEnabled || GetForegroundWindow() != _hwnd) return;
        if (GetClientRect(_hwnd, out var rc))
        {
            var tl = new POINT { X = rc.Left, Y = rc.Top };
            var br = new POINT { X = rc.Right, Y = rc.Bottom };
            ClientToScreen(_hwnd, ref tl);
            ClientToScreen(_hwnd, ref br);
            var clip = new RECT { Left = tl.X, Top = tl.Y, Right = br.X, Bottom = br.Y };
            ClipCursor(ref clip);
            SetCursorPos((tl.X + br.X) / 2, (tl.Y + br.Y) / 2);
        }
    }

    private void RegisterMouseRawInput(bool enable)
    {
        if (enable == _rawInputRegistered) return;
        var rid = new[]
        {
            new RAWINPUTDEVICE
            {
                usUsagePage = 0x01,
                usUsage = 0x02,
                dwFlags = enable ? RIDEV_INPUTSINK : RIDEV_REMOVE,
                hwndTarget = enable ? _hwnd : IntPtr.Zero,
            }
        };
        if (RegisterRawInputDevices(rid, 1, (uint)Marshal.SizeOf<RAWINPUTDEVICE>()))
        {
            _rawInputRegistered = enable;
        }
    }

    private IntPtr OnWindowMessage(
        IntPtr hWnd,
        uint uMsg,
        IntPtr wParam,
        IntPtr lParam,
        UIntPtr uIdSubclass,
        UIntPtr dwRefData)
    {
        switch (uMsg)
        {
            case WM_SETCURSOR:
                if (_captureEnabled && (lParam.ToInt64() & 0xFFFF) == 1 /* HTCLIENT */)
                {
                    SetCursor(IntPtr.Zero);
                    return new IntPtr(1);
                }
                break;

            case WM_INPUT:
                if (_captureEnabled && ControlActive && GetForegroundWindow() == _hwnd)
                {
                    ProcessRawMouseInput(lParam);
                    return IntPtr.Zero;
                }
                break;

            case WM_ACTIVATE:
                if ((wParam.ToInt64() & 0xFFFF) == WA_INACTIVE)
                {
                    ReleaseFocusSafety();
                }
                else if (_captureEnabled)
                {
                    ApplyClipRect();
                }
                break;

            case WM_KILLFOCUS:
                ReleaseFocusSafety();
                break;

            case WM_KEYDOWN:
            case WM_SYSKEYDOWN:
            {
                int vk = wParam.ToInt32() & 0xFFFF;
                bool isRepeat = (lParam.ToInt64() & (1L << 30)) != 0;
                if (TryHandleLocalShortcut(vk, isRepeat))
                {
                    return IntPtr.Zero;
                }
                if (ControlActive && !isRepeat)
                {
                    RustCore.rw_client_send_key((ushort)vk, 1);
                }
                break;
            }

            case WM_KEYUP:
            case WM_SYSKEYUP:
            {
                int vk = wParam.ToInt32() & 0xFFFF;
                if (ControlActive && vk != VK_F11)
                {
                    RustCore.rw_client_send_key((ushort)vk, 0);
                }
                break;
            }
        }

        return DefSubclassProc(hWnd, uMsg, wParam, lParam);
    }

    private void ReleaseFocusSafety()
    {
        if (_captureEnabled)
        {
            SetCaptureEnabled(false);
        }
        if (ControlActive)
        {
            RustCore.rw_client_release_all_keys();
        }
        FocusLostOccurred?.Invoke();
    }

    private bool TryHandleLocalShortcut(int vk, bool isRepeat)
    {
        if (vk == VK_F11)
        {
            if (!isRepeat) ToggleFullscreenRequested?.Invoke();
            return true;
        }
        bool ctrl = (GetKeyState(VK_CONTROL) & 0x8000) != 0;
        bool alt = (GetKeyState(VK_MENU) & 0x8000) != 0;
        bool shift = (GetKeyState(VK_SHIFT) & 0x8000) != 0;
        if (ctrl && alt && shift)
        {
            if (vk == VK_M)
            {
                if (!isRepeat) ToggleMenuRequested?.Invoke();
                return true;
            }
            if (vk == VK_Z)
            {
                if (!isRepeat) ToggleMouseModeRequested?.Invoke();
                return true;
            }
        }
        return false;
    }

    private unsafe void ProcessRawMouseInput(IntPtr hRawInput)
    {
        uint size = 0;
        uint headerSize = (uint)Marshal.SizeOf<RAWINPUTHEADER>();
        GetRawInputData(hRawInput, RID_INPUT, IntPtr.Zero, ref size, headerSize);
        if (size == 0 || size > 1024) return;

        byte* buf = stackalloc byte[(int)size];
        if (GetRawInputData(hRawInput, RID_INPUT, (IntPtr)buf, ref size, headerSize) != size)
        {
            return;
        }

        var raw = Marshal.PtrToStructure<RAWINPUT_MOUSE>((IntPtr)buf);
        if (raw.header.dwType != RIM_TYPEMOUSE) return;

        ref readonly RAWMOUSE m = ref raw.mouse;
        if ((m.usFlags & MOUSE_MOVE_ABSOLUTE) == 0 && (m.lLastX != 0 || m.lLastY != 0))
        {
            RustCore.rw_client_send_mouse_rel(m.lLastX, m.lLastY);
        }

        ushort btnFlags = (ushort)(m.ulButtons & 0xFFFF);
        if ((btnFlags & RI_MOUSE_LEFT_BUTTON_DOWN) != 0) RustCore.rw_client_send_mouse_btn(0, 1);
        if ((btnFlags & RI_MOUSE_LEFT_BUTTON_UP) != 0) RustCore.rw_client_send_mouse_btn(0, 0);
        if ((btnFlags & RI_MOUSE_RIGHT_BUTTON_DOWN) != 0) RustCore.rw_client_send_mouse_btn(1, 1);
        if ((btnFlags & RI_MOUSE_RIGHT_BUTTON_UP) != 0) RustCore.rw_client_send_mouse_btn(1, 0);
        if ((btnFlags & RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0) RustCore.rw_client_send_mouse_btn(2, 1);
        if ((btnFlags & RI_MOUSE_MIDDLE_BUTTON_UP) != 0) RustCore.rw_client_send_mouse_btn(2, 0);

        if ((btnFlags & RI_MOUSE_WHEEL) != 0)
        {
            short wheel = (short)((m.ulButtons >> 16) & 0xFFFF);
            RustCore.rw_client_send_mouse_wheel(0f, wheel / 120f);
        }
        if ((btnFlags & RI_MOUSE_HWHEEL) != 0)
        {
            short hwheel = (short)((m.ulButtons >> 16) & 0xFFFF);
            RustCore.rw_client_send_mouse_wheel(hwheel / 120f, 0f);
        }
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        SetCaptureEnabled(false);
        if (_attached && _hwnd != IntPtr.Zero)
        {
            RemoveWindowSubclass(_hwnd, _proc, _subclassId);
            _attached = false;
        }
    }
}
