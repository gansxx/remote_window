using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Linq;
using System.Threading.Tasks;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using RemoteWindow.WinUI.Native;

namespace RemoteWindow.WinUI.Pages;

public sealed class DeviceRowVm
{
    public string Name { get; set; } = "";
    public string Addr { get; set; } = "";
    public string ProbeText { get; set; } = "? 未探测";
    public Brush ProbeBrush { get; set; } = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 148, 163, 184));
    public string AuthLabel { get; set; } = "需密码";
    public Brush AuthBgBrush { get; set; } = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 30, 41, 59));
    public Brush AuthFgBrush { get; set; } = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 148, 163, 184));
    public string ResolutionText { get; set; } = "--";
    public string NoteText { get; set; } = "--";
}

public sealed partial class DevicesPage : Page
{
    private readonly ObservableCollection<DeviceRowVm> _rows = new();
    private readonly Dictionary<string, long> _probeCache = new(StringComparer.OrdinalIgnoreCase);

    public DevicesPage()
    {
        InitializeComponent();
        DevicesList.ItemsSource = _rows;
        Loaded += (_, _) => { LoadLocalInfo(); ReloadDevices(probe: true); };
    }

    private void LoadLocalInfo()
    {
        var s = RustCore.GetSettings();
        var hostSt = RustCore.GetHostStatus();
        var ips = string.Join(" / ", RustCore.GetLocalIps());
        var shareText = hostSt.Running ? "● UDP 远端访问已开启" : "○ 未开启共享";
        LocalNodeLabel.Text = $"本机节点: {Environment.MachineName}   |   可用 IP: {ips}   |   UDP 端口: {s.HostPort}   |   {shareText}";
    }

    private void ReloadDevices(bool probe)
    {
        var settings = RustCore.GetSettings();
        _rows.Clear();
        EmptyHint.Visibility = settings.Devices.Count == 0 ? Visibility.Visible : Visibility.Collapsed;

        foreach (var d in settings.Devices)
        {
            bool passwordless = !string.IsNullOrWhiteSpace(d.TrustToken) || !string.IsNullOrWhiteSpace(d.SavedPassword);
            string probeText = "◌ 探测中";
            var probeColor = Windows.UI.Color.FromArgb(255, 245, 158, 11);
            if (!probe && _probeCache.TryGetValue(d.Addr, out long rtt))
            {
                if (rtt >= 0)
                {
                    probeText = $"● 在线 {rtt}ms";
                    probeColor = Windows.UI.Color.FromArgb(255, 52, 211, 153);
                }
                else
                {
                    probeText = "○ 离线";
                    probeColor = Windows.UI.Color.FromArgb(255, 239, 68, 68);
                }
            }

            _rows.Add(new DeviceRowVm
            {
                Name = d.Name,
                Addr = d.Addr,
                ProbeText = probeText,
                ProbeBrush = new SolidColorBrush(probeColor),
                AuthLabel = passwordless ? "✓ 已免密" : "需密码",
                AuthBgBrush = new SolidColorBrush(passwordless
                    ? Windows.UI.Color.FromArgb(255, 16, 65, 48)
                    : Windows.UI.Color.FromArgb(255, 30, 41, 59)),
                AuthFgBrush = new SolidColorBrush(passwordless
                    ? Windows.UI.Color.FromArgb(255, 52, 211, 153)
                    : Windows.UI.Color.FromArgb(255, 148, 163, 184)),
                ResolutionText = string.IsNullOrWhiteSpace(d.LastResolution) ? "--" : d.LastResolution!,
                NoteText = string.IsNullOrWhiteSpace(d.Note) ? "--" : d.Note,
            });
        }

        if (probe && settings.Devices.Count > 0)
        {
            ProbeAllAsync(settings.Devices.Select(d => d.Addr).ToList());
        }
    }

    private async void ProbeAllAsync(List<string> addrs)
    {
        var tasks = addrs.Select(async addr =>
        {
            long rtt = await Task.Run(() => RustCore.rw_probe_udp(addr, 1200));
            return (addr, rtt);
        }).ToList();

        var results = await Task.WhenAll(tasks);
        foreach (var (addr, rtt) in results)
        {
            _probeCache[addr] = rtt;
        }
        ReloadDevices(probe: false);
    }

    private void RefreshProbe_Click(object sender, RoutedEventArgs e)
    {
        LoadLocalInfo();
        ReloadDevices(probe: true);
    }

    private void AddDevice_Click(object sender, RoutedEventArgs e)
    {
        BannerLabel.Visibility = Visibility.Collapsed;
        var rawAddr = NewAddrBox.Text.Trim();
        if (string.IsNullOrEmpty(rawAddr))
        {
            BannerLabel.Text = "请输入设备 IP:端口";
            BannerLabel.Visibility = Visibility.Visible;
            return;
        }
        var addr = rawAddr.Contains(':') ? rawAddr : $"{rawAddr}:33990";
        var name = string.IsNullOrWhiteSpace(NewNameBox.Text) ? addr : NewNameBox.Text.Trim();
        var pw = string.IsNullOrWhiteSpace(NewPwBox.Password) ? null : NewPwBox.Password;
        var note = NewNoteBox.Text.Trim();

        var s = RustCore.GetSettings();
        s.Devices.Add(new DeviceEntryDto
        {
            Id = $"dev-{DateTimeOffset.UtcNow.ToUnixTimeMilliseconds()}",
            Name = name,
            Addr = addr,
            TransportMode = "局域网直连 (UDP)",
            SavedPassword = pw,
            Note = note,
        });
        RustCore.SaveSettings(s);

        NewNameBox.Text = "";
        NewAddrBox.Text = "";
        NewPwBox.Password = "";
        NewNoteBox.Text = "";
        ReloadDevices(probe: true);
    }

    private void ConnectDevice_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string addr) return;
        var s = RustCore.GetSettings();
        var dev = s.Devices.FirstOrDefault(d => d.Addr.Equals(addr, StringComparison.OrdinalIgnoreCase));
        if (dev == null) return;

        bool hasTok = !string.IsNullOrWhiteSpace(dev.TrustToken);
        bool hasPw = !string.IsNullOrWhiteSpace(dev.SavedPassword);
        if (!hasTok && !hasPw)
        {
            BannerLabel.Text = $"设备 {addr} 尚未建立免密信任凭证，请先在主页输入密码连接一次。";
            BannerLabel.Visibility = Visibility.Visible;
            return;
        }

        MainWindow.Current?.StartRemoteSession(new ConnectArgs(
            dev.Addr,
            dev.SavedPassword ?? "",
            dev.TrustToken,
            70,
            30,
            100,
            s.AudioEnabled));
    }

    private void DeleteDevice_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string addr) return;
        var s = RustCore.GetSettings();
        s.Devices.RemoveAll(d => d.Addr.Equals(addr, StringComparison.OrdinalIgnoreCase));
        RustCore.SaveSettings(s);
        ReloadDevices(probe: false);
    }
}
