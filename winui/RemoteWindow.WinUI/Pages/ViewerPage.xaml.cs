using System;
using System.Runtime.InteropServices;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.UI.Xaml.Navigation;
using RemoteWindow.WinUI.Native;
using WinRT;

namespace RemoteWindow.WinUI.Pages;

[ComImport]
[Guid("905a0fef-bc53-11df-8c49-001e4fc686da")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
internal unsafe interface IBufferByteAccess
{
    uint Buffer(out byte* value);
}

public sealed partial class ViewerPage : Page
{
    private ConnectArgs? _args;
    private FullscreenMouseController? _mouseController;
    private readonly DispatcherTimer _statusTimer;
    private readonly DispatcherTimer _toastTimer;

    private WriteableBitmap? _bitmap;
    private ulong _lastSeq;
    private bool _recordedDevice;
    private bool _privacyActive;
    private bool _isFullscreen;
    private bool _relativeMouseMode = true;
    private bool _fullscreenBarPinned;
    private bool _hoverRevealed;
    private bool _suppressConfigEvents;
    private bool _disconnected;
    private long _lastAbsSentTicks;

    public ViewerPage()
    {
        InitializeComponent();

        _statusTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(250) };
        _statusTimer.Tick += (_, _) => PollStatus();

        _toastTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(2.5) };
        _toastTimer.Tick += (_, _) =>
        {
            _toastTimer.Stop();
            EphemeralToast.Visibility = Visibility.Collapsed;
        };

        Loaded += ViewerPage_Loaded;
        Unloaded += ViewerPage_Unloaded;
    }

    protected override void OnNavigatedTo(NavigationEventArgs e)
    {
        base.OnNavigatedTo(e);
        if (e.Parameter is ConnectArgs args)
        {
            _args = args;
            _suppressConfigEvents = true;
            QualitySlider.Value = args.Quality;
            SelectComboByTag(FpsCombo, args.Fps.ToString());
            SelectComboByTag(ScaleCombo, args.ScalePercent.ToString());
            AudioCheck.IsChecked = args.AudioEnabled;
            _suppressConfigEvents = false;
        }
    }

    private void ViewerPage_Loaded(object sender, RoutedEventArgs e)
    {
        var hwnd = MainWindow.Current?.Hwnd ?? IntPtr.Zero;
        _mouseController = new FullscreenMouseController(hwnd)
        {
            ControlActive = ControlCheck.IsChecked == true,
            ToggleFullscreenRequested = ToggleFullscreen,
            ToggleMenuRequested = ToggleFullscreenMenu,
            ToggleMouseModeRequested = ToggleRelativeMouseMode,
            FocusLostOccurred = () => UpdateToolbarAndCaptureState(),
        };

        CompositionTarget.Rendering += OnCompositionRendering;
        _statusTimer.Start();
        UpdateToolbarAndCaptureState();
        PollStatus();
    }

    private void ViewerPage_Unloaded(object sender, RoutedEventArgs e)
    {
        CompositionTarget.Rendering -= OnCompositionRendering;
        _statusTimer.Stop();
        _toastTimer.Stop();
        _mouseController?.Dispose();
        _mouseController = null;
    }

    private unsafe void OnCompositionRendering(object? sender, object e)
    {
        if (_disconnected) return;

        int capBytes = _bitmap == null ? 0 : _bitmap.PixelWidth * _bitmap.PixelHeight * 4;
        byte* ptr = null;
        if (_bitmap != null)
        {
            var access = _bitmap.PixelBuffer.As<IBufferByteAccess>();
            Marshal.ThrowExceptionForHR((int)access.Buffer(out ptr));
        }

        int rc = RustCore.rw_client_poll_frame_bgra(
            _lastSeq,
            ptr,
            (uint)capBytes,
            out ulong seq,
            out uint w,
            out uint h,
            out uint _,
            out uint _);

        if (rc == -2 && w > 0 && h > 0)
        {
            _bitmap = new WriteableBitmap((int)w, (int)h);
            RemoteImage.Source = _bitmap;
            var access = _bitmap.PixelBuffer.As<IBufferByteAccess>();
            Marshal.ThrowExceptionForHR((int)access.Buffer(out ptr));
            rc = RustCore.rw_client_poll_frame_bgra(
                _lastSeq,
                ptr,
                w * h * 4,
                out seq,
                out w,
                out h,
                out uint _,
                out uint _);
        }

        if (rc == 1 && _bitmap != null)
        {
            _lastSeq = seq;
            _bitmap.Invalidate();
            ConnectingOverlay.Visibility = Visibility.Collapsed;
        }
    }

    private void PollStatus()
    {
        if (_disconnected) return;
        var st = RustCore.GetClientStatus();
        if (st.Phase == "Disconnected")
        {
            FinishAndExit(st.Error);
            return;
        }

        if (st.Phase == "Connected")
        {
            ConnectingOverlay.Visibility = Visibility.Collapsed;
            if (!_recordedDevice && _args != null)
            {
                var res = st.CaptureWidth > 0 ? $"{st.CaptureWidth}x{st.CaptureHeight}" : "";
                RustCore.rw_device_record_connected(
                    st.HostName,
                    _args.Addr,
                    res,
                    _args.Password,
                    st.IssuedTrustToken ?? "");
                _recordedDevice = true;
            }
        }

        HostLabel.Text = string.IsNullOrWhiteSpace(st.HostName) ? "远程桌面" : st.HostName;
        ResLabel.Text = st.CaptureWidth > 0 ? $"{st.CaptureWidth}x{st.CaptureHeight}" : "";
        LinkLabel.Text = string.IsNullOrWhiteSpace(st.LinkMode) ? st.ProtocolLabel : st.LinkMode;
        var rttText = st.RttMs.HasValue ? $"{st.RttMs.Value}ms" : "--";
        var fecText = st.FecGroupSize == 0 ? "关" : $"1/{st.FecGroupSize}";
        MetricsLabel.Text = $"{st.Fps:F0} FPS · RTT {rttText} · ↓{st.Kbps:F0} KB/s · Q{st.EffectiveQuality} FEC:{fecText}" +
            (st.AudioActive ? $" · 音频 {st.AudioKbps:F0} KB/s" : "");

        LossLabel.Text = $"丢包 {st.LossRatePct:F1}%";
        LossLabel.Foreground = new SolidColorBrush(st.LossRatePct < 2.0f
            ? Windows.UI.Color.FromArgb(255, 52, 211, 153)
            : st.LossRatePct <= 10.0f
                ? Windows.UI.Color.FromArgb(255, 245, 158, 11)
                : Windows.UI.Color.FromArgb(255, 239, 68, 68));

        BytesLabel.Text = $"总计 ↓{RustCore.FormatBytes(st.TotalRxBytes)} / ↑{RustCore.FormatBytes(st.TotalTxBytes)}";

        _privacyActive = st.PrivacyScreenActive;
        PrivacyBtn.Content = _privacyActive ? "防窥黑屏: 开" : "防窥黑屏";
        PrivacyBtn.Background = _privacyActive
            ? new SolidColorBrush(Windows.UI.Color.FromArgb(255, 217, 119, 6))
            : null;
    }

    private void ToggleFullscreen()
    {
        _isFullscreen = !_isFullscreen;
        _fullscreenBarPinned = false;
        _hoverRevealed = false;
        MainWindow.Current?.SetFullscreen(_isFullscreen);
        FullscreenBtn.Content = _isFullscreen ? "退出全屏" : "全屏 (F11)";

        if (_isFullscreen)
        {
            ShowEphemeralHint(_relativeMouseMode
                ? "已进入全屏单鼠标游戏模式 · Ctrl+Alt+Shift+M 呼出管理栏 · Ctrl+Alt+Shift+Z 切换鼠标 · F11 退出"
                : "已进入全屏模式 · 移至顶部或按 Ctrl+Alt+Shift+M 呼出管理栏 · F11 退出");
        }
        else
        {
            EphemeralToast.Visibility = Visibility.Collapsed;
        }
        UpdateToolbarAndCaptureState();
    }

    private void ToggleFullscreenMenu()
    {
        if (!_isFullscreen) return;
        _fullscreenBarPinned = !_fullscreenBarPinned;
        _hoverRevealed = _fullscreenBarPinned;
        UpdateToolbarAndCaptureState();
    }

    private void ToggleRelativeMouseMode()
    {
        _relativeMouseMode = !_relativeMouseMode;
        _suppressConfigEvents = true;
        RelMouseCheck.IsChecked = _relativeMouseMode;
        _suppressConfigEvents = false;
        if (_isFullscreen)
        {
            ShowEphemeralHint(_relativeMouseMode
                ? "已切换为：全屏单鼠标游戏模式 (Raw Input 相对移动)"
                : "已切换为：桌面绝对鼠标模式");
        }
        UpdateToolbarAndCaptureState();
    }

    private void ShowEphemeralHint(string text)
    {
        EphemeralToastText.Text = text;
        EphemeralToast.Visibility = Visibility.Visible;
        _toastTimer.Stop();
        _toastTimer.Start();
    }

    private void UpdateToolbarAndCaptureState()
    {
        bool showBar = !_isFullscreen || _fullscreenBarPinned || _hoverRevealed;
        ToolbarPanel.Visibility = showBar ? Visibility.Visible : Visibility.Collapsed;
        HideBarBtn.Visibility = _isFullscreen && showBar ? Visibility.Visible : Visibility.Collapsed;
        CanvasScroll.Margin = _isFullscreen ? new Thickness(0) : new Thickness(0, 86, 0, 0);

        bool controlEnabled = ControlCheck.IsChecked == true;
        if (_mouseController != null)
        {
            _mouseController.ControlActive = controlEnabled;
            bool lockMouse = _isFullscreen && _relativeMouseMode && !showBar && controlEnabled;
            _mouseController.SetCaptureEnabled(lockMouse);
        }
    }

    private void RootGrid_PointerMoved(object sender, PointerRoutedEventArgs e)
    {
        var rootPt = e.GetCurrentPoint(RootGrid).Position;
        if (_isFullscreen && (!_relativeMouseMode || _hoverRevealed) && !_fullscreenBarPinned)
        {
            bool shouldReveal = _hoverRevealed ? rootPt.Y <= 92.0 : rootPt.Y <= 8.0;
            if (shouldReveal != _hoverRevealed)
            {
                _hoverRevealed = shouldReveal;
                UpdateToolbarAndCaptureState();
            }
        }

        if (_mouseController?.CaptureEnabled == true || ControlCheck.IsChecked != true)
        {
            return;
        }
        if (ToolbarPanel.Visibility == Visibility.Visible && rootPt.Y <= 86.0)
        {
            return;
        }

        long now = Environment.TickCount64;
        if (now - _lastAbsSentTicks < 8) return;
        if (TryNormalizeOnImage(e, out float nx, out float ny))
        {
            _lastAbsSentTicks = now;
            RustCore.rw_client_send_mouse_abs(nx, ny);
        }
    }

    private void RootGrid_PointerPressed(object sender, PointerRoutedEventArgs e)
    {
        var rootPt = e.GetCurrentPoint(RootGrid).Position;
        if (_isFullscreen && ToolbarPanel.Visibility == Visibility.Visible && rootPt.Y > 92.0)
        {
            _fullscreenBarPinned = false;
            _hoverRevealed = false;
            UpdateToolbarAndCaptureState();
        }
        if (_mouseController?.CaptureEnabled == true || ControlCheck.IsChecked != true) return;
        if (ToolbarPanel.Visibility == Visibility.Visible && rootPt.Y <= 86.0) return;

        if (TryNormalizeOnImage(e, out float nx, out float ny))
        {
            RustCore.rw_client_send_mouse_abs(nx, ny);
            var props = e.GetCurrentPoint(RemoteImage).Properties;
            if (props.IsLeftButtonPressed) RustCore.rw_client_send_mouse_btn(0, 1);
            if (props.IsRightButtonPressed) RustCore.rw_client_send_mouse_btn(1, 1);
            if (props.IsMiddleButtonPressed) RustCore.rw_client_send_mouse_btn(2, 1);
        }
    }

    private void RootGrid_PointerReleased(object sender, PointerRoutedEventArgs e)
    {
        if (_mouseController?.CaptureEnabled == true || ControlCheck.IsChecked != true) return;
        var props = e.GetCurrentPoint(RemoteImage).Properties;
        if (props.PointerUpdateKind == PointerUpdateKind.LeftButtonReleased) RustCore.rw_client_send_mouse_btn(0, 0);
        if (props.PointerUpdateKind == PointerUpdateKind.RightButtonReleased) RustCore.rw_client_send_mouse_btn(1, 0);
        if (props.PointerUpdateKind == PointerUpdateKind.MiddleButtonReleased) RustCore.rw_client_send_mouse_btn(2, 0);
    }

    private void RootGrid_PointerWheelChanged(object sender, PointerRoutedEventArgs e)
    {
        if (_mouseController?.CaptureEnabled == true || ControlCheck.IsChecked != true) return;
        var props = e.GetCurrentPoint(RemoteImage).Properties;
        float notches = props.MouseWheelDelta / 120f;
        if (props.IsHorizontalMouseWheel)
        {
            RustCore.rw_client_send_mouse_wheel(notches, 0f);
        }
        else
        {
            RustCore.rw_client_send_mouse_wheel(0f, notches);
        }
    }

    private bool TryNormalizeOnImage(PointerRoutedEventArgs e, out float nx, out float ny)
    {
        double w = RemoteImage.ActualWidth;
        double h = RemoteImage.ActualHeight;
        if (w <= 1 || h <= 1)
        {
            nx = 0;
            ny = 0;
            return false;
        }
        var pt = e.GetCurrentPoint(RemoteImage).Position;
        nx = (float)Math.Clamp(pt.X / w, 0.0, 1.0);
        ny = (float)Math.Clamp(pt.Y / h, 0.0, 1.0);
        return pt.X >= 0 && pt.Y >= 0 && pt.X <= w && pt.Y <= h;
    }

    private void PushStreamConfig()
    {
        if (!IsLoaded || _suppressConfigEvents || QualitySlider == null || FpsCombo == null || ScaleCombo == null || AudioCheck == null) return;
        byte q = (byte)Math.Clamp((int)QualitySlider.Value, 20, 95);
        byte fps = ParseTagByte(FpsCombo, 30);
        byte scale = ParseTagByte(ScaleCombo, 100);
        byte audio = AudioCheck.IsChecked == true ? (byte)1 : (byte)0;
        RustCore.rw_client_update_config(q, fps, scale, audio);
    }

    private void ConfigChanged(object sender, Microsoft.UI.Xaml.Controls.Primitives.RangeBaseValueChangedEventArgs e) => PushStreamConfig();
    private void ConfigComboChanged(object sender, SelectionChangedEventArgs e) => PushStreamConfig();
    private void AudioCheck_Changed(object sender, RoutedEventArgs e) => PushStreamConfig();

    private void FitCheck_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || FitCheck == null || CanvasScroll == null || RemoteImage == null) return;
        if (FitCheck.IsChecked == true)
        {
            CanvasScroll.HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled;
            CanvasScroll.VerticalScrollBarVisibility = ScrollBarVisibility.Disabled;
            RemoteImage.Stretch = Stretch.Uniform;
        }
        else
        {
            CanvasScroll.HorizontalScrollBarVisibility = ScrollBarVisibility.Auto;
            CanvasScroll.VerticalScrollBarVisibility = ScrollBarVisibility.Auto;
            RemoteImage.Stretch = Stretch.None;
        }
    }

    private void ControlCheck_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || ControlCheck == null) return;
        if (ControlCheck.IsChecked != true)
        {
            RustCore.rw_client_release_all_keys();
        }
        UpdateToolbarAndCaptureState();
    }

    private void RelMouseCheck_Changed(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || _suppressConfigEvents || RelMouseCheck == null) return;
        _relativeMouseMode = RelMouseCheck.IsChecked == true;
        UpdateToolbarAndCaptureState();
    }

    private void HideBar_Click(object sender, RoutedEventArgs e)
    {
        _fullscreenBarPinned = false;
        _hoverRevealed = false;
        UpdateToolbarAndCaptureState();
    }

    private void Minimize_Click(object sender, RoutedEventArgs e)
    {
        _mouseController?.SetCaptureEnabled(false);
        RustCore.rw_client_release_all_keys();
        if (_isFullscreen)
        {
            _isFullscreen = false;
            _fullscreenBarPinned = false;
            _hoverRevealed = false;
        }
        MainWindow.Current?.MinimizeWindow();
        UpdateToolbarAndCaptureState();
    }

    private void Fullscreen_Click(object sender, RoutedEventArgs e) => ToggleFullscreen();

    private void Privacy_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_client_set_privacy_screen(_privacyActive ? (byte)0 : (byte)1);
    }

    private void LockWorkstation_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_client_lock_workstation();
    }

    private void ReleaseKeys_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_client_release_all_keys();
    }

    private void SendWin_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_client_send_key(0x5B, 1);
        RustCore.rw_client_send_key(0x5B, 0);
    }

    private void Disconnect_Click(object sender, RoutedEventArgs e) => FinishAndExit(null);

    private void FinishAndExit(string? reason)
    {
        if (_disconnected) return;
        _disconnected = true;
        _mouseController?.SetCaptureEnabled(false);

        var settings = RustCore.GetSettings();
        if (_recordedDevice && _args != null)
        {
            RustCore.rw_client_save_session_log(_args.Addr, settings.SessionLoggingEnabled ? (byte)1 : (byte)0);
        }
        RustCore.rw_client_release_all_keys();
        RustCore.rw_client_disconnect();
        MainWindow.Current?.EndRemoteSession(reason);
    }

    private static byte ParseTagByte(ComboBox box, byte fallback)
    {
        if (box.SelectedItem is ComboBoxItem item && byte.TryParse(item.Tag?.ToString(), out byte v))
        {
            return v;
        }
        return fallback;
    }

    private static void SelectComboByTag(ComboBox box, string tag)
    {
        for (int i = 0; i < box.Items.Count; i++)
        {
            if (box.Items[i] is ComboBoxItem item && string.Equals(item.Tag?.ToString(), tag, StringComparison.Ordinal))
            {
                box.SelectedIndex = i;
                return;
            }
        }
    }
}
