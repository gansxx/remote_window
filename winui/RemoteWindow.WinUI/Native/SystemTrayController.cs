using System;
using System.IO;
using System.Runtime.InteropServices;

namespace RemoteWindow.WinUI.Native;

/// <summary>
/// Manages a Win32 Shell_NotifyIconW system tray icon with left-click restore,
/// right-click native context menu, tooltip updates, and Explorer restart recovery.
/// Zero external NuGet dependencies.
/// </summary>
public sealed class SystemTrayController : IDisposable
{
    private const uint WM_NULL = 0x0000;
    private const uint WM_LBUTTONUP = 0x0202;
    private const uint WM_LBUTTONDBLCLK = 0x0203;
    private const uint WM_RBUTTONUP = 0x0205;
    private const uint WM_CONTEXTMENU = 0x007B;
    private const uint WM_TRAY_CALLBACK = 0x8065;

    private const uint NIM_ADD = 0x00000000;
    private const uint NIM_MODIFY = 0x00000001;
    private const uint NIM_DELETE = 0x00000002;

    private const uint NIF_MESSAGE = 0x00000001;
    private const uint NIF_ICON = 0x00000002;
    private const uint NIF_TIP = 0x00000004;

    private const uint IMAGE_ICON = 1;
    private const uint LR_LOADFROMFILE = 0x00000010;
    private const uint LR_DEFAULTSIZE = 0x00000040;

    private const uint MF_STRING = 0x00000000;
    private const uint MF_SEPARATOR = 0x00000800;
    private const uint TPM_RIGHTBUTTON = 0x0002;
    private const uint TPM_RETURNCMD = 0x0100;
    private const uint TPM_NONOTIFY = 0x0080;

    private const uint MENU_ID_RESTORE = 1001;
    private const uint MENU_ID_EXIT = 1002;
    private const uint TRAY_ICON_ID = 1;

    private delegate IntPtr SubclassProc(
        IntPtr hWnd,
        uint uMsg,
        IntPtr wParam,
        IntPtr lParam,
        UIntPtr uIdSubclass,
        UIntPtr dwRefData);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct NOTIFYICONDATAW
    {
        public uint cbSize;
        public IntPtr hWnd;
        public uint uID;
        public uint uFlags;
        public uint uCallbackMessage;
        public IntPtr hIcon;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
        public string szTip;
        public uint dwState;
        public uint dwStateMask;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)]
        public string szInfo;
        public uint uTimeoutOrVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)]
        public string szInfoTitle;
        public uint dwInfoFlags;
        public Guid guidItem;
        public IntPtr hBalloonIcon;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT
    {
        public int X;
        public int Y;
    }

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern bool Shell_NotifyIconW(uint dwMessage, ref NOTIFYICONDATAW lpData);

    [DllImport("shell32.dll", CharSet = CharSet.Unicode)]
    private static extern uint ExtractIconEx(
        string lpszFile,
        int nIconIndex,
        IntPtr[]? phiconLarge,
        IntPtr[]? phiconSmall,
        uint nIcons);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr LoadImageW(
        IntPtr hInst,
        string lpszName,
        uint uType,
        int cxDesired,
        int cyDesired,
        uint fuLoad);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyIcon(IntPtr hIcon);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern uint RegisterWindowMessageW(string lpString);

    [DllImport("user32.dll")]
    private static extern IntPtr CreatePopupMenu();

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern bool AppendMenuW(IntPtr hMenu, uint uFlags, UIntPtr uIDNewItem, string? lpNewItem);

    [DllImport("user32.dll")]
    private static extern bool DestroyMenu(IntPtr hMenu);

    [DllImport("user32.dll")]
    private static extern uint TrackPopupMenu(
        IntPtr hMenu,
        uint uFlags,
        int x,
        int y,
        int nReserved,
        IntPtr hWnd,
        IntPtr prcRect);

    [DllImport("user32.dll")]
    private static extern bool GetCursorPos(out POINT lpPoint);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll")]
    private static extern bool PostMessageW(IntPtr hWnd, uint msg, IntPtr wParam, IntPtr lParam);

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

    private readonly IntPtr _hwnd;
    private readonly SubclassProc _proc;
    // Distinct from FullscreenMouseController (0x5257_4D43).
    private readonly UIntPtr _subclassId = new(0x5257_5452);
    private readonly uint _taskbarCreatedMsg;

    private IntPtr _hIcon;
    private string _tooltip;
    private bool _iconAdded;
    private bool _subclassAttached;
    private bool _disposed;

    public Action? RestoreRequested { get; set; }
    public Action? ExitRequested { get; set; }

    public SystemTrayController(IntPtr hwnd, string? iconPath, string initialTooltip)
    {
        _hwnd = hwnd;
        _tooltip = TruncateTip(initialTooltip);
        _taskbarCreatedMsg = RegisterWindowMessageW("TaskbarCreated");
        _proc = WndProc;

        _hIcon = LoadTrayIcon(iconPath);
        if (_hwnd != IntPtr.Zero)
        {
            _subclassAttached = SetWindowSubclass(_hwnd, _proc, _subclassId, UIntPtr.Zero);
            AddIcon();
        }
    }

    public void UpdateTooltip(string tip)
    {
        if (_disposed) return;
        string truncated = TruncateTip(tip);
        if (string.Equals(_tooltip, truncated, StringComparison.Ordinal)) return;
        _tooltip = truncated;
        if (!_iconAdded) return;

        var data = CreateNotifyIconData(NIF_TIP);
        Shell_NotifyIconW(NIM_MODIFY, ref data);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;

        if (_iconAdded)
        {
            var data = CreateNotifyIconData(0);
            Shell_NotifyIconW(NIM_DELETE, ref data);
            _iconAdded = false;
        }

        if (_subclassAttached && _hwnd != IntPtr.Zero)
        {
            RemoveWindowSubclass(_hwnd, _proc, _subclassId);
            _subclassAttached = false;
        }

        if (_hIcon != IntPtr.Zero)
        {
            DestroyIcon(_hIcon);
            _hIcon = IntPtr.Zero;
        }
    }

    private void AddIcon()
    {
        if (_disposed || _hwnd == IntPtr.Zero) return;
        var data = CreateNotifyIconData(NIF_MESSAGE | NIF_ICON | NIF_TIP);
        _iconAdded = Shell_NotifyIconW(NIM_ADD, ref data);
    }

    private NOTIFYICONDATAW CreateNotifyIconData(uint flags)
    {
        return new NOTIFYICONDATAW
        {
            cbSize = (uint)Marshal.SizeOf<NOTIFYICONDATAW>(),
            hWnd = _hwnd,
            uID = TRAY_ICON_ID,
            uFlags = flags,
            uCallbackMessage = WM_TRAY_CALLBACK,
            hIcon = _hIcon,
            szTip = _tooltip,
            szInfo = string.Empty,
            szInfoTitle = string.Empty,
        };
    }

    private IntPtr WndProc(
        IntPtr hWnd,
        uint uMsg,
        IntPtr wParam,
        IntPtr lParam,
        UIntPtr uIdSubclass,
        UIntPtr dwRefData)
    {
        if (!_disposed)
        {
            if (uMsg == WM_TRAY_CALLBACK)
            {
                uint eventMsg = (uint)(lParam.ToInt64() & 0xFFFF);
                if (eventMsg == WM_LBUTTONUP || eventMsg == WM_LBUTTONDBLCLK)
                {
                    RestoreRequested?.Invoke();
                }
                else if (eventMsg == WM_RBUTTONUP || eventMsg == WM_CONTEXTMENU)
                {
                    ShowContextMenu();
                }
                return IntPtr.Zero;
            }

            if (_taskbarCreatedMsg != 0 && uMsg == _taskbarCreatedMsg)
            {
                AddIcon();
            }
        }

        return DefSubclassProc(hWnd, uMsg, wParam, lParam);
    }

    private void ShowContextMenu()
    {
        IntPtr menu = CreatePopupMenu();
        if (menu == IntPtr.Zero) return;

        try
        {
            AppendMenuW(menu, MF_STRING, new UIntPtr(MENU_ID_RESTORE), "打开主界面");
            AppendMenuW(menu, MF_SEPARATOR, UIntPtr.Zero, null);
            AppendMenuW(menu, MF_STRING, new UIntPtr(MENU_ID_EXIT), "退出 Remote Window");

            GetCursorPos(out var pt);
            SetForegroundWindow(_hwnd);
            uint cmd = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                pt.X,
                pt.Y,
                0,
                _hwnd,
                IntPtr.Zero);
            PostMessageW(_hwnd, WM_NULL, IntPtr.Zero, IntPtr.Zero);

            if (cmd == MENU_ID_RESTORE)
            {
                RestoreRequested?.Invoke();
            }
            else if (cmd == MENU_ID_EXIT)
            {
                ExitRequested?.Invoke();
            }
        }
        finally
        {
            DestroyMenu(menu);
        }
    }

    private static IntPtr LoadTrayIcon(string? iconPath)
    {
        if (!string.IsNullOrWhiteSpace(iconPath) && File.Exists(iconPath))
        {
            IntPtr hIcon = LoadImageW(IntPtr.Zero, iconPath, IMAGE_ICON, 0, 0, LR_LOADFROMFILE | LR_DEFAULTSIZE);
            if (hIcon != IntPtr.Zero) return hIcon;
        }

        string? procPath = Environment.ProcessPath;
        if (!string.IsNullOrWhiteSpace(procPath) && File.Exists(procPath))
        {
            var smallIcons = new IntPtr[1];
            uint extracted = ExtractIconEx(procPath, 0, null, smallIcons, 1);
            if (extracted > 0 && smallIcons[0] != IntPtr.Zero)
            {
                return smallIcons[0];
            }
        }

        return IntPtr.Zero;
    }

    private static string TruncateTip(string tip)
    {
        if (string.IsNullOrEmpty(tip)) return "Remote Window";
        return tip.Length <= 127 ? tip : tip[..127];
    }
}
