using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using RemoteWindow.WinUI.Native;

namespace RemoteWindow.WinUI.Pages;

public sealed partial class SettingsPage : Page
{
    private AppSettingsDto _settings = new();

    public SettingsPage()
    {
        InitializeComponent();
        Loaded += (_, _) => LoadFromCore();
    }

    private void LoadFromCore()
    {
        _settings = RustCore.GetSettings();
        AutoStartCheck.IsChecked = _settings.AutoStartHost;
        PortBox.Text = _settings.HostPort.ToString();
        RememberPwCheck.IsChecked = _settings.RememberHostPassword;
        HostPwBox.Text = _settings.HostPassword;
        AudioCheck.IsChecked = _settings.AudioEnabled;
        LoggingCheck.IsChecked = _settings.SessionLoggingEnabled;
        MinimizeToTrayCheck.IsChecked = _settings.MinimizeToTrayOnClose;
        RefreshTrustList();
    }

    private void RefreshTrustList()
    {
        EmptyTrustText.Visibility = _settings.TrustedClients.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        TrustList.ItemsSource = null;
        TrustList.ItemsSource = _settings.TrustedClients;
    }

    private void ResetPort_Click(object sender, RoutedEventArgs e)
    {
        PortBox.Text = "33990";
    }

    private void GenPw_Click(object sender, RoutedEventArgs e)
    {
        HostPwBox.Text = RustCore.GeneratePassword(6);
    }

    private void Save_Click(object sender, RoutedEventArgs e)
    {
        if (!ushort.TryParse(PortBox.Text.Trim(), out ushort port) || port == 0)
        {
            StatusText.Text = "端口号无效";
            StatusText.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 248, 113, 113));
            return;
        }

        _settings.AutoStartHost = AutoStartCheck.IsChecked == true;
        _settings.HostPort = port;
        _settings.RememberHostPassword = RememberPwCheck.IsChecked == true;
        _settings.HostPassword = HostPwBox.Text;
        _settings.AudioEnabled = AudioCheck.IsChecked == true;
        _settings.SessionLoggingEnabled = LoggingCheck.IsChecked == true;
        _settings.MinimizeToTrayOnClose = MinimizeToTrayCheck.IsChecked == true;

        if (RustCore.SaveSettings(_settings))
        {
            StatusText.Text = "设置已保存";
            StatusText.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 52, 211, 153));
        }
        else
        {
            StatusText.Text = "保存失败";
            StatusText.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 248, 113, 113));
        }
    }

    private void RevokeTrust_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string cid) return;
        _settings.TrustedClients.RemoveAll(c => c.ClientId == cid);
        RustCore.SaveSettings(_settings);
        RefreshTrustList();
        StatusText.Text = "已撤销设备信任凭证";
        StatusText.Foreground = new SolidColorBrush(Windows.UI.Color.FromArgb(255, 52, 211, 153));
    }
}
