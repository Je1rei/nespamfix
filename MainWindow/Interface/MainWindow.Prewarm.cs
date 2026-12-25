using System.Windows;
using System.Windows.Threading;

namespace NetFix;

public partial class MainWindow
{
    private static readonly TimeSpan PrewarmDelay = TimeSpan.FromMilliseconds(850);
    private bool _panelsPrewarmed;
    private readonly HashSet<FrameworkElement> _preparedPanels = [];

    private void PreparePanel(FrameworkElement panel)
    {
        if (_preparedPanels.Add(panel)) ApplyGlowToCards(panel, PanelGlowPeak);
    }

    private async Task PrewarmPanelsAsync()
    {
        if (_panelsPrewarmed) return;
        _panelsPrewarmed = true;

        await Task.Delay(PrewarmDelay);
        foreach (FrameworkElement layer in new FrameworkElement[] { ServicesLayer, SettingsLayer, LogDrawer })
        {
            if (layer == LogDrawer) await Task.Delay(TimeSpan.FromSeconds(2));
            if (Dispatcher.HasShutdownStarted) return;
            await Dispatcher.InvokeAsync(() => LayOutHidden(layer), DispatcherPriority.ApplicationIdle);
        }
    }

    private void LayOutHidden(FrameworkElement layer)
    {
        if (layer.Visibility != Visibility.Collapsed || HomeCovered) return;

        var clock = System.Diagnostics.Stopwatch.StartNew();
        if (layer == ServicesLayer)
        {
            PreparePanel(ServicesPanel);
            if (ServerCheckPage.Visibility == Visibility.Collapsed)
            {
                ServerCheckPage.Visibility = Visibility.Hidden;
                try { ServerCheckPage.Measure(new System.Windows.Size(Math.Clamp(ActualWidth - 92, ServicesPanelWidth, 800), ActualHeight)); }
                finally { ServerCheckPage.Visibility = Visibility.Collapsed; }
            }
            if (_settings.EnableVpn && !_vpnPageOpen)
                VpnDetails.PrewarmSettings(VpnSettingsPanelWidth, Math.Max(0, ActualHeight - 54));
        }
        if (layer == SettingsLayer) PreparePanel(SettingsPanel);
        layer.Visibility = Visibility.Hidden;
        layer.UpdateLayout();
        layer.Visibility = Visibility.Collapsed;
        UiLog($"Прогрев: {layer.Name} за {clock.ElapsedMilliseconds} мс");
    }
}
