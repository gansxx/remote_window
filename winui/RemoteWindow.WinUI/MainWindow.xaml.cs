using System;
using System.IO;
using System.Linq;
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
    public static new MainWindow? Current { get; private set; }

    private readonly DispatcherTimer _hostBadgeTimer;
    public IntPtr Hwnd { get; }
    private AppWindow? _appWindow;

    public MainWindow()
    {
        Current = this;
        InitializeComponent();

        Hwnd = WindowNative.GetWindowHandle(this);
        var winId = Win32Interop.GetWindowIdFromWindow(Hwnd);
        _appWindow = AppWindow.GetFromWindowId(winId);
        if (_appWindow != null)
        {
            _appWindow.Resize(new Windows.Graphics.SizeInt32(1180, 760));
            var icoPath = Path.Combine(AppContext.BaseDirectory, "Assets", "app_icon.ico");
            if (File.Exists(icoPath))
            {
                _appWindow.SetIcon(icoPath);
            }
        }

        var pngPath = Path.Combine(AppContext.BaseDirectory, "Assets", "app_icon.png");
        if (File.Exists(pngPath))
        {
            TitleBarIcon.Source = new BitmapImage(new Uri(pngPath));
        }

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

    public void UpdateHostBadge()
    {
        var st = RustCore.GetHostStatus();
        if (st.Running)
        {
            HostLiveBadge.Visibility = Visibility.Visible;
            HostLiveText.Text = string.IsNullOrWhiteSpace(st.ListeningAddr)
                ? "● UDP 共享中"
                : $"● UDP 共享中 ({st.ListeningAddr})";
        }
        else
        {
            HostLiveBadge.Visibility = Visibility.Collapsed;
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
