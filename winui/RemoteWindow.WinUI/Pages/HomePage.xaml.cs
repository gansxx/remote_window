using System;
using System.Collections.Generic;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using RemoteWindow.WinUI.Native;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RemoteWindow.WinUI.Pages;

public sealed partial class HomePage : Page
{
    private readonly DispatcherTimer _timer;

    public HomePage()
    {
        InitializeComponent();
        var s = RustCore.GetSettings();
        HostPortBox.Text = s.HostPort.ToString();
        HostPasswordBox.Text = s.HostPassword;
        TargetAddrBox.Text = $"127.0.0.1:{s.HostPort}";
        ClientAudioCheck.IsChecked = s.AudioEnabled;
        RefreshIpButtons();

        _timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        _timer.Tick += (_, _) => PollHostStatus();
        Loaded += (_, _) => { PollHostStatus(); _timer.Start(); };
        Unloaded += (_, _) => _timer.Stop();
    }

    public void ShowClientError(string message)
    {
        ClientErrorLabel.Text = message;
        ClientErrorLabel.Visibility = Visibility.Visible;
    }

    private void RefreshIpButtons()
    {
        var port = HostPortBox.Text.Trim();
        if (string.IsNullOrEmpty(port)) port = "33990";
        var ips = RustCore.GetLocalIps();
        var items = new List<string>(ips.Count);
        foreach (var ip in ips)
        {
            items.Add($"{ip}:{port}");
        }
        LocalIpsPanel.ItemsSource = items;
    }

    private void PollHostStatus()
    {
        var st = RustCore.GetHostStatus();
        StartHostBtn.Visibility = st.Running ? Visibility.Collapsed : Visibility.Visible;
        StopHostBtn.Visibility = st.Running ? Visibility.Visible : Visibility.Collapsed;
        HostPortBox.IsEnabled = !st.Running;
        HostPasswordBox.IsEnabled = !st.Running;
        RegenPwBtn.IsEnabled = !st.Running;

        if (st.Running)
        {
            HostStateLabel.Text = "● 正在监听 UDP 等待连接";
            HostStateLabel.Foreground = new Microsoft.UI.Xaml.Media.SolidColorBrush(Windows.UI.Color.FromArgb(255, 52, 211, 153));
            HostSocketLabel.Text = $"监听套接字: {st.ListeningAddr}";
            HostSocketLabel.Visibility = Visibility.Visible;
        }
        else
        {
            HostStateLabel.Text = "○ 未开启共享";
            HostStateLabel.Foreground = new Microsoft.UI.Xaml.Media.SolidColorBrush(Windows.UI.Color.FromArgb(255, 148, 163, 184));
            HostSocketLabel.Visibility = Visibility.Collapsed;
        }

        if (!string.IsNullOrWhiteSpace(st.ActiveClient))
        {
            HostClientLabel.Text = $"当前控制端: {st.ActiveClient} · {st.LinkMode ?? "UDP v4"}" +
                (st.PrivacyScreenActive ? " · 防窥黑屏已激活" : "");
            HostClientLabel.Visibility = Visibility.Visible;

            var fecDesc = st.FecGroupSize == 0 ? "关闭" : $"1/{st.FecGroupSize}";
            HostStreamLabel.Text =
                $"引擎: {st.CaptureEngine ?? "--"} ({st.ScreenWidth}x{st.ScreenHeight}) · {st.Fps:F1} FPS · {st.Kbps:F1} KB/s · Q{st.EffectiveQuality} · FEC {fecDesc}" +
                (st.AudioActive ? $" · 音频 {st.AudioKbps:F1} KB/s" : "");
            HostStreamLabel.Visibility = Visibility.Visible;
        }
        else
        {
            HostClientLabel.Visibility = Visibility.Collapsed;
            HostStreamLabel.Visibility = Visibility.Collapsed;
        }

        if (!string.IsNullOrWhiteSpace(st.LastError))
        {
            HostErrorLabel.Text = $"提示: {st.LastError}";
            HostErrorLabel.Visibility = Visibility.Visible;
        }
        else
        {
            HostErrorLabel.Visibility = Visibility.Collapsed;
        }
    }

    private void RefreshIps_Click(object sender, RoutedEventArgs e) => RefreshIpButtons();

    private void CopyIp_Click(object sender, RoutedEventArgs e)
    {
        if (sender is Button btn && btn.Content is string s)
        {
            CopyText(s);
            TargetAddrBox.Text = s;
        }
    }

    private void CopyHostPw_Click(object sender, RoutedEventArgs e) => CopyText(HostPasswordBox.Text);

    private void RegenHostPw_Click(object sender, RoutedEventArgs e)
    {
        HostPasswordBox.Text = RustCore.GeneratePassword(6);
    }

    private void StartHost_Click(object sender, RoutedEventArgs e)
    {
        HostErrorLabel.Visibility = Visibility.Collapsed;
        if (!ushort.TryParse(HostPortBox.Text.Trim(), out ushort port) || port == 0)
        {
            HostErrorLabel.Text = "请输入有效 UDP 端口号 (1-65535)";
            HostErrorLabel.Visibility = Visibility.Visible;
            return;
        }
        var pw = HostPasswordBox.Text.Trim();
        if (string.IsNullOrEmpty(pw))
        {
            HostErrorLabel.Text = "请先设置访问密码";
            HostErrorLabel.Visibility = Visibility.Visible;
            return;
        }
        RustCore.rw_host_start(port, pw);
        PollHostStatus();
        MainWindow.Current?.UpdateHostBadge();
    }

    private void StopHost_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_host_stop();
        PollHostStatus();
        MainWindow.Current?.UpdateHostBadge();
    }

    private void ClientPasswordBox_KeyDown(object sender, KeyRoutedEventArgs e)
    {
        if (e.Key == VirtualKey.Enter)
        {
            TryConnect();
        }
    }

    private void ConnectClient_Click(object sender, RoutedEventArgs e) => TryConnect();

    private void TryConnect()
    {
        ClientErrorLabel.Visibility = Visibility.Collapsed;
        var raw = TargetAddrBox.Text.Trim();
        if (string.IsNullOrEmpty(raw))
        {
            ShowClientError("请输入目标 IP:端口");
            return;
        }
        var addr = raw.Contains(':') ? raw : $"{raw}:33990";
        var pw = ClientPasswordBox.Password;
        var settings = RustCore.GetSettings();
        bool hasTrust = !string.IsNullOrWhiteSpace(
            settings.Devices.Find(d => d.Addr.Equals(addr, StringComparison.OrdinalIgnoreCase))?.TrustToken);

        if (string.IsNullOrEmpty(pw) && !hasTrust)
        {
            ShowClientError("请输入访问密码（已信任设备留空将自动使用免密凭证）");
            return;
        }

        (byte q, byte fps, byte scale) = (PresetCombo.SelectedItem as ComboBoxItem)?.Tag?.ToString() switch
        {
            "smooth" => ((byte)55, (byte)24, (byte)50),
            "high" => ((byte)88, (byte)60, (byte)100),
            _ => ((byte)70, (byte)30, (byte)100),
        };

        MainWindow.Current?.StartRemoteSession(new ConnectArgs(
            addr,
            pw,
            null,
            q,
            fps,
            scale,
            ClientAudioCheck.IsChecked == true));
    }

    private static void CopyText(string text)
    {
        var dp = new DataPackage();
        dp.SetText(text);
        Clipboard.SetContent(dp);
    }
}
