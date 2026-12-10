using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Shapes;
using NetFix.Services;
using NetFix.Services.Vpn;
using NetFix.Views;
using Button = System.Windows.Controls.Button;
using ToolTip = System.Windows.Controls.ToolTip;

namespace NetFix;

public partial class MainWindow
{
    private const double VpnSettingsPanelWidth = 480;
    private bool _vpnPageOpen;
    private bool _loggedVpnConnected;
    internal bool IsVpnComponentEnabled => _settings.EnableVpn;

    private void OpenVpn_Click(object sender, RoutedEventArgs e) => OpenVpnPage();
    private void HomeVpnServer_Click(object sender, RoutedEventArgs e) => ShowVpnWindow();

    private async void UseVpn_Click(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        if (VpnDetails.IsBusy)
        {
            UseVpnCB.IsChecked = _settings.EnableVpn;
            return;
        }
        bool enable = UseVpnCB.IsChecked == true;
        if (!enable && (VpnDetails.IsConnected || VpnDetails.IsArmed))
        {
            await VpnDetails.DisableComponentAsync();
            if (VpnDetails.IsConnected || VpnDetails.IsArmed)
            {
                UseVpnCB.IsChecked = true;
                AppendLog("Не удалось выключить VPN", "warn");
                ShowNotification("VPN", VpnDetails.Notice, isError: true);
                return;
            }
        }
        AutoSaveSettings();
        VpnDetails_StateChanged(VpnDetails, EventArgs.Empty);
    }

    internal void ShowVpnWindow()
    {
        if (!SettingsService.IsOnboarded) return;
        if (!_servicesOpen) AnimateServicesPanel(true);
        if (!_vpnPageOpen) ResetServicesPanelViews();
        OpenVpnPage();
    }

    private void OpenVpnPage()
    {
        if (!_vpnPageOpen)
        {
            _vpnPageOpen = true;
            SetVpnSiblingViewsVisibility(Visibility.Collapsed);
            VpnServicesView.Visibility = Visibility.Visible;
            HeaderMainView.Visibility = Visibility.Collapsed;
            var hideMain = CreateServicesViewSlide(0, -ServicesPanelWidth);
            hideMain.Completed += (_, _) =>
            {
                if (_vpnPageOpen) MainServicesView.Visibility = Visibility.Collapsed;
            };
            MainViewTrans.BeginAnimation(TranslateTransform.XProperty, hideMain);
            VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, CreateServicesViewSlide(ServicesPanelWidth, 0));
        }

        _ = VpnDetails.RefreshProtectionAsync();
    }

    private async void VpnBack_Click(object sender, RoutedEventArgs e)
    {
        if (VpnDetails.IsBusy) return;
        if (VpnDetails.InSettings)
        {
            await VpnDetails.CloseSettingsAsync();
            return;
        }

        if (!_vpnPageOpen) return;
        _vpnPageOpen = false;
        ServicesPanel.Width = ServicesPanelWidth;
        MainServicesView.Visibility = Visibility.Visible;
        HeaderMainView.Visibility = Visibility.Visible;
        var slideOut = CreateServicesViewSlide(0, ServicesPanelWidth);
        slideOut.Completed += (_, _) =>
        {
            if (!_vpnPageOpen)
            {
                VpnServicesView.Visibility = Visibility.Collapsed;
                SetVpnSiblingViewsVisibility(Visibility.Visible);
            }
        };
        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, CreateServicesViewSlide(-ServicesPanelWidth, 0));
        VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, slideOut);
    }

    private void SetVpnSiblingViewsVisibility(Visibility visibility)
    {
        DnsServicesView.Visibility = visibility;
        ExtraFeaturesServicesView.Visibility = visibility;
        BackupServicesView.Visibility = visibility;
    }

    internal async Task ShowVpnServersFromTrayAsync()
    {
        ShowFromTray();
        ShowVpnWindow();
        if (VpnDetails.InSettings && !VpnDetails.IsBusy)
            await VpnDetails.CloseSettingsAsync();
    }

    private async void VpnToggle_Click(object sender, RoutedEventArgs e) => await ToggleVpnAsync();

    internal async Task ResumeUpgradedServicesAsync(bool zapret, bool vpn)
    {
        if (!SettingsService.IsOnboarded) return;
        if (zapret && _settings.EnableZapret && !IsZapretSwitching && ZapretServiceController.IsOwnServiceRegistered())
        {
            BeginZapretOperation(ServiceToggleState.Starting);
            try
            {
                bool started = await ZapretServiceController.StopAsync(keepAutostart: true) &&
                               await ZapretServiceController.StartAsync();
                AppendLog(started ? "Zapret перезапущен после обновления Nespamfix." :
                    ZapretServiceController.LastError ?? "Не удалось перезапустить Zapret после обновления.",
                    started ? "ok" : "error");
            }
            finally { EndZapretOperation(); }
        }

        if (!vpn || !_settings.EnableVpn || VpnDetails.IsConnected || VpnDetails.IsBusy || VpnDetails.NeedsServer)
            return;
        for (int attempt = 0; attempt < 20 && VpnRuntime.HasActiveTun; attempt++)
            await Task.Delay(200);
        if (!VpnDetails.IsConnected && !VpnDetails.IsBusy)
            await ToggleVpnAsync();
    }

    internal async Task ToggleVpnAsync(bool fromTray = false)
    {
        if (!_settings.EnableVpn || VpnDetails.IsBusy || !SettingsService.IsOnboarded) return;
        if (!VpnDetails.IsConnected && (_experimentalStrategyCancellation is not null ||
            System.Windows.Application.Current.Windows.OfType<ZapretConfigWindow>().Any(window => window.IsTestRunning)))
        {
            ShowNotification("VPN", "Дождитесь завершения проверки Zapret или остановите её перед включением VPN.", isError: true);
            return;
        }
        if (VpnDetails.NeedsServer)
        {
            if (fromTray) await ShowVpnServersFromTrayAsync();
            else ShowVpnWindow();
            if (!VpnDetails.InSettings) VpnDetails.ShowImport();
            return;
        }

        var wasConnected = VpnDetails.IsConnected;
        await VpnDetails.ToggleConnectionAsync();
        if (VpnDetails.IsConnected == wasConnected && VpnDetails.Notice.Length > 0)
        {
            AppendLog(wasConnected ? "Не удалось выключить VPN" : "Не удалось включить VPN", "warn");
            ShowNotification("VPN", VpnDetails.Notice, isError: true);
        }
    }

    private void VpnDetails_StateChanged(object? sender, EventArgs e)
    {
        if (sender is not VpnServicePage page || VpnServiceToggle is null) return;
        double panelWidth = page.InSettings ? VpnSettingsPanelWidth : ServicesPanelWidth;
        if (_servicesOpen && _vpnPageOpen && ServicesPanel.Width != panelWidth)
        {
            ServicesPanel.Width = panelWidth;
            VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
            VpnViewTrans.X = 0;
            if (page.InSettings)
            {
                MainServicesView.Visibility = Visibility.Collapsed;
                MainViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
                MainViewTrans.X = -ServicesPanelWidth;
                if (SystemParameters.ClientAreaAnimation)
                {
                    VpnViewTrans.X = panelWidth;
                    var slideIn = CreateServicesViewSlide(panelWidth, 0);
                    slideIn.Completed += (_, _) =>
                    {
                        VpnViewTrans.X = 0;
                        VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
                    };
                    VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, slideIn);
                }
            }
        }
        VpnServiceStatus.Text = page.ServiceStatus;
        VpnSelectedServer.Text = page.ServiceServer;
        VpnSelectedServer.ToolTip = page.ServiceServerHint;
        HomeVpnServerName.Text = page.ServiceServer;
        HomeVpnServerButton.ToolTip = page.ServiceServerHint;
        VpnServiceToggle.Tag = page.IsConnected ? "On" : "Off";
        VpnServiceToggle.IsEnabled = _settings.EnableVpn && !page.IsBusy;
        var serviceToggleTip = !_settings.EnableVpn ? "Включите компонент VPN в настройках Nespamfix."
            : page.Notice.Length > 0 ? page.Notice : null;
        UpdateVpnToggleToolTip(VpnServiceToggle, serviceToggleTip);
        VpnHeaderToggle.Visibility = page.InSettings ? Visibility.Collapsed : Visibility.Visible;
        VpnHeaderToggle.Tag = VpnServiceToggle.Tag;
        VpnHeaderToggle.IsEnabled = VpnServiceToggle.IsEnabled;
        var headerAction = page.IsConnected ? "Выключить VPN" : "Включить VPN";
        AutomationProperties.SetName(VpnHeaderToggle, headerAction);
        AutomationProperties.SetItemStatus(VpnHeaderToggle, page.ServiceStatus);
        UpdateVpnToggleToolTip(VpnHeaderToggle, !_settings.EnableVpn ? serviceToggleTip
            : page.IsBusy ? page.ServiceStatus : page.NeedsServer ? "Добавьте подписку, чтобы выбрать сервер VPN." : headerAction);
        UpdateHomeVpnSwitch(page, serviceToggleTip);
        UseVpnCB.IsEnabled = !page.IsBusy;
        if (!_settings.EnableVpn) VpnServiceStatus.Text = "Отключён в настройках";
        bool split = _settings.EnableVpn && page.SplitTunnelingEnabled;
        bool killSwitch = page.IsArmed || _settings.EnableVpn && !page.IsConnected && page.KillSwitchConfigured;
        VpnTunFeature.SetResourceReference(TextElement.ForegroundProperty, split ? "BrushSuccess" : "BrushTextSecondary");
        VpnKillSwitchFeature.SetResourceReference(TextElement.ForegroundProperty, killSwitch ? "BrushSuccess" : "BrushTextSecondary");
        string splitState = split ? "раздельное туннелирование включено" : "раздельное туннелирование выключено";
        string killSwitchState = page.IsArmed ? (page.IsConnected ? "защита активна" : "трафик заблокирован")
            : killSwitch ? "сработает при следующем подключении" : "выключен";
        VpnFeatureLabels.ToolTip = $"TUN: {splitState}.\nKill Switch: {killSwitchState}.";
        VpnServiceDot.SetResourceReference(Shape.FillProperty, page.IsConnected ? "BrushSuccess"
            : page.IsArmed ? "BrushWarning" : "Nb_FFA1A1AA");
        ShowServiceGlow(VpnServiceGlow, page.IsConnected, needsUpdate: false);
        VpnServiceStatus.SetResourceReference(TextBlock.ForegroundProperty, page.IsConnected ? "BrushSuccess" : "BrushTextSecondary");
        VpnPageTitle.Text = page.InSettings ? "Настройки VPN" : "VPN";
        UpdateServicesCard();
        if (!page.IsRecovering && _loggedVpnConnected != page.IsConnected)
        {
            _loggedVpnConnected = page.IsConnected;
            if (page.IsConnected) AppendLog("VPN включён", "ok");
            else if (page.IsArmed) AppendLog("VPN отключился. Киллсвитч активен", "warn");
            else AppendLog("VPN выключен");
        }
    }

    private void UpdateHomeVpnSwitch(VpnServicePage page, string? serviceToggleTip)
    {
        var action = page.IsConnected ? "Выключить VPN" : "Включить VPN";
        var phase = page.ConnectionPhase;
        HomeVpnToggle.Tag = VpnServiceToggle.Tag;
        HomeVpnToggle.IsEnabled = VpnServiceToggle.IsEnabled;
        AutomationProperties.SetName(HomeVpnToggle, action);

        var status = !_settings.EnableVpn ? "VPN отключён"
            : phase.Length > 0 ? phase
            : page.IsConnected ? (page.ConnectionLatencyMs is long latency ? $"Пинг {latency} мс" : "Пинг недоступен")
            : page.IsArmed ? "Блокировка" : "VPN выключен";
        HomeVpnStatus.Text = status;
        AutomationProperties.SetItemStatus(HomeVpnToggle, status);
        HomeVpnStatusDot.SetResourceReference(Shape.FillProperty, phase.Length > 0 || page.IsArmed && !page.IsConnected
            ? "BrushWarning" : page.IsConnected ? "BrushSuccess" : "BrushTextSecondary");
        var homeToggleTip = !_settings.EnableVpn ? serviceToggleTip
            : phase.Length > 0 ? phase
            : page.IsConnected ? (page.ConnectionLatencyMs is long ms ? $"{action}. Проверка соединения заняла {ms} мс."
                : $"{action}. Контрольные сайты временно не отвечают.")
            : page.NeedsServer ? "Выберите сервер, чтобы включить VPN." : action;
        UpdateVpnToggleToolTip(HomeVpnToggle, homeToggleTip);
    }

    internal static void UpdateVpnToggleToolTip(Button button, string? text)
    {
        ToolTipService.SetIsEnabled(button, text is not null);
        if (text is null) return;

        if (button.ToolTip is not ToolTip { Content: TextBlock body })
        {
            body = new TextBlock();
            body.SetResourceReference(StyleProperty, "NfToolTipBody");
            var toolTip = new ToolTip { Content = body, Placement = PlacementMode.Top, VerticalOffset = -6 };
            button.ToolTip = toolTip;
        }

        body.Text = text;
    }
}
