using System.Collections.ObjectModel;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using RemoteWindow.WinUI.Native;

namespace RemoteWindow.WinUI.Pages;

public sealed class LogRowVm
{
    public string HostName { get; set; } = "";
    public string LinkMode { get; set; } = "";
    public string DurationText { get; set; } = "";
    public string FpsText { get; set; } = "";
    public string LossText { get; set; } = "";
    public string RttText { get; set; } = "";
    public string RateText { get; set; } = "";
    public string BytesText { get; set; } = "";
}

public sealed partial class LogsPage : Page
{
    private readonly ObservableCollection<LogRowVm> _items = new();

    public LogsPage()
    {
        InitializeComponent();
        LogsList.ItemsSource = _items;
        Loaded += (_, _) => LoadLogs();
    }

    private void LoadLogs()
    {
        var s = RustCore.GetSettings();
        SubtitleText.Text = s.SessionLoggingEnabled
            ? "当前状态: 已启用（每次断开自动追加到 sessions.jsonl）"
            : "当前状态: 已关闭（可在“设置”中重新启用）";

        var list = RustCore.GetLogs(150);
        _items.Clear();
        EmptyText.Visibility = list.Count == 0 ? Visibility.Visible : Visibility.Collapsed;

        foreach (var e in list)
        {
            _items.Add(new LogRowVm
            {
                HostName = string.IsNullOrWhiteSpace(e.HostName) ? e.PeerAddr : e.HostName,
                LinkMode = string.IsNullOrWhiteSpace(e.LinkMode) ? "UDP v4" : e.LinkMode,
                DurationText = $"{e.DurationSecs:F1}s",
                FpsText = $"{e.AvgFps:F1} fps",
                LossText = $"丢 {e.AvgLossPct:F1}%",
                RttText = e.AvgRttMs.HasValue ? $"{e.AvgRttMs.Value:F0}ms" : "--",
                RateText = $"↓{e.AvgRxKbps:F0} / ↑{e.AvgTxKbps:F0} KB/s",
                BytesText = $"总 ↓{RustCore.FormatBytes(e.TotalRxBytes)} / ↑{RustCore.FormatBytes(e.TotalTxBytes)}",
            });
        }
    }

    private void Refresh_Click(object sender, RoutedEventArgs e) => LoadLogs();

    private void Clear_Click(object sender, RoutedEventArgs e)
    {
        RustCore.rw_logs_clear();
        LoadLogs();
    }
}
