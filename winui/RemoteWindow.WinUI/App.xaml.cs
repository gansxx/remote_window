using Microsoft.UI.Xaml;
using RemoteWindow.WinUI.Native;

namespace RemoteWindow.WinUI;

public partial class App : Application
{
    private Window? _window;

    public App()
    {
        InitializeComponent();
        RustCore.rw_init();
    }

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        _window = new MainWindow();
        _window.Closed += (_, _) => RustCore.rw_shutdown();
        _window.Activate();
    }
}
