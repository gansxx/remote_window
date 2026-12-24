using System;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using Microsoft.UI;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using RemoteWindow.WinUI.Native;
using RemoteWindow.WinUI.Pages;
using WinRT.Interop;

namespace RemoteWindow.WinUI;

public sealed record ConnectArgs(
    string Addr,
    string Password,
    string? TrustToken,
    byte Quality,
    byte Fps,
    byte ScalePercent,
    bool AudioEnabled,
    string? BannerHint = null);

public sealed partial class MainWindow : Window
{
    private const int SW_HIDE = 0;
    private const int SW_MINIMIZE = 6;
    private const int SW_RESTORE = 9;

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    public static new MainWindow? Current { get; private set; }

    private readonly DispatcherTimer _hostBadgeTimer;
    private readonly SystemTrayController? _trayController;
    private bool _forceExit;
    public IntPtr Hwnd { get; }
    private AppWindow? _appWindow;

    public MainWindow()
    {
        Current = this;
        InitializeComponent();

        Hwnd = WindowNative.GetWindowHandle(this);
        var winId = Win32Interop.GetWindowIdFromWindow(Hwnd);
        _appWindow = AppWindow.GetFromWindowId(winId);
        var icoPath = Path.Combine(AppContext.BaseDirectory, "Assets", "app_icon.ico");
        if (_appWindow != null)
        {
            _appWindow.Resize(new Windows.Graphics.SizeInt32(1180, 760));
            if (File.Exists(icoPath))
            {
                _appWindow.SetIcon(icoPath);
            }
            _appWindow.Closing += AppWindow_Closing;
        }

        var pngPath = Path.Combine(AppContext.BaseDirectory, "Assets", "app_icon.png");
        if (File.Exists(pngPath))
        {
            TitleBarIcon.Source = new BitmapImage(new Uri(pngPath));
        }

        _trayController = new SystemTrayController(Hwnd, File.Exists(icoPath) ? icoPath : null, "Remote Window — 远程桌面控制")
        {
            RestoreRequested = () => DispatcherQueue.TryEnqueue(RestoreFromTray),
            ExitRequested = () => DispatcherQueue.TryEnqueue(ExitApplication),
        };

        Closed += (_, _) =>
        {
            _hostBadgeTimer.Stop();
            _trayController?.Dispose();
        };

        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);

        var settings = RustCore.GetSettings();
        if (settings.AutoStartHost && settings.HostPort > 0 && !string.IsNullOrWhiteSpace(settings.HostPassword))
        {
            RustCore.rw_host_start(settings.HostPort, settings.HostPassword);
        }

        _hostBadgeTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(700) };
        _hostBadgeTimer.Tick += (_, _) => UpdateHostBadge();
        _hostBadgeTimer.Start();
        UpdateHostBadge();

        NavView.SelectedItem = NavView.MenuItems[0];
    }

    private void AppWindow_Closing(AppWindow sender, AppWindowClosingEventArgs args)
    {
        if (_forceExit) return;
        if (RustCore.GetSettings().MinimizeToTrayOnClose)
        {
            args.Cancel = true;
            HideToTray();
        }
    }

    public void MinimizeWindow()
    {
        if (_appWindow?.Presenter.Kind == AppWindowPresenterKind.FullScreen)
        {
            SetFullscreen(false);
        }

        if (_appWindow?.Presenter is OverlappedPresenter op)
        {
            op.Minimize();
        }
        else
        {
            ShowWindow(Hwnd, SW_MINIMIZE);
        }
    }

    public void HideToTray()
    {
        if (_appWindow?.Presenter.Kind == AppWindowPresenterKind.FullScreen)
        {
            SetFullscreen(false);
        }

        if (_appWindow != null)
        {
            _appWindow.Hide();
        }
        else
        {
            ShowWindow(Hwnd, SW_HIDE);
        }
    }

    public void RestoreFromTray()
    {
        _appWindow?.Show();
        ShowWindow(Hwnd, SW_RESTORE);
        Activate();
        SetForegroundWindow(Hwnd);
    }

    public void ExitApplication()
    {
        _forceExit = true;
        _hostBadgeTimer.Stop();
        _trayController?.Dispose();
        Close();
    }

    private void Minimize_Click(object sender, RoutedEventArgs e) => MinimizeWindow();

    private void MinimizeToTray_Click(object sender, RoutedEventArgs e) => HideToTray();

    public void UpdateHostBadge()
    {
        var st = RustCore.GetHostStatus();
        if (st.Running)
        {
            HostLiveBadge.Visibility = Visibility.Visible;
            HostLiveText.Text = string.IsNullOrWhiteSpace(st.ListeningAddr)
                ? "● UDP 共享中"
                : $"● UDP 共享中 ({st.ListeningAddr})";
            _trayController?.UpdateTooltip(string.IsNullOrWhiteSpace(st.ListeningAddr)
                ? "Remote Window — UDP 共享中"
                : $"Remote Window — UDP 共享中 ({st.ListeningAddr})");
        }
        else
        {
            HostLiveBadge.Visibility = Visibility.Collapsed;
            _trayController?.UpdateTooltip("Remote Window — 远程桌面控制");
        }
    }

    public void SetFullscreen(bool fullscreen)
    {
        if (_appWindow == null) return;
        _appWindow.SetPresenter(fullscreen
            ? AppWindowPresenterKind.FullScreen
            : AppWindowPresenterKind.Overlapped);
    }

    public void NavigateToTab(string tag)
    {
        foreach (var item in NavView.MenuItems.OfType<NavigationViewItem>())
        {
            if (Equals(item.Tag, tag))
            {
                NavView.SelectedItem = item;
                break;
            }
        }
    }

    public void StartRemoteSession(ConnectArgs args)
    {
        var settings = RustCore.GetSettings();
        var token = args.TrustToken;
        if (string.IsNullOrWhiteSpace(token))
        {
            token = settings.Devices
                .FirstOrDefault(d => d.Addr.Equals(args.Addr, StringComparison.OrdinalIgnoreCase))
                ?.TrustToken;
        }

        int rc = RustCore.rw_client_connect(
            args.Addr,
            args.Password,
            token ?? "",
            settings.ClientId,
            args.Quality,
            args.Fps,
            args.ScalePercent,
            args.AudioEnabled ? (byte)1 : (byte)0);

        if (rc != 0)
        {
            NavigateToTab("home");
            if (ContentFrame.Content is HomePage hp)
            {
                hp.ShowClientError("无法发起连接，请检查目标地址与端口格式。");
            }
            return;
        }

        ShellRoot.Visibility = Visibility.Collapsed;
        ViewerHostGrid.Visibility = Visibility.Visible;
        ExtendsContentIntoTitleBar = false;
        ViewerFrame.Navigate(typeof(ViewerPage), args);
    }

    public void EndRemoteSession(string? disconnectReason = null)
    {
        SetFullscreen(false);
        ExtendsContentIntoTitleBar = true;
        SetTitleBar(AppTitleBar);
        ViewerHostGrid.Visibility = Visibility.Collapsed;
        ViewerFrame.Content = null;
        ShellRoot.Visibility = Visibility.Visible;
        NavigateToTab("home");
        if (!string.IsNullOrWhiteSpace(disconnectReason) && ContentFrame.Content is HomePage hp)
        {
            hp.ShowClientError(disconnectReason);
        }
    }

    private void NavView_SelectionChanged(NavigationView sender, NavigationViewSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is not NavigationViewItem item) return;
        switch (item.Tag?.ToString())
        {
            case "home":
                ContentFrame.Navigate(typeof(HomePage));
                break;
            case "devices":
                ContentFrame.Navigate(typeof(DevicesPage));
                break;
            case "logs":
                ContentFrame.Navigate(typeof(LogsPage));
                break;
            case "settings":
                ContentFrame.Navigate(typeof(SettingsPage));
                break;
        }
    }
}
