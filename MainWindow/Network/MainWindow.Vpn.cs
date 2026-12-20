using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Documents;
using System.Windows.Media;
using System.Windows.Shapes;
using System.Windows.Threading;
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
    private (bool Connected, bool TrafficBlocked) _loggedVpnState;
    private bool _changingVpnComponent;
    private string _detectedVpnAdapter = "";
    private DispatcherTimer? _homeVpnElapsedTimer;
    internal bool IsVpnComponentEnabled => _settings.EnableVpn;
    internal bool CanPrewarmNativeBypass => _settings.EnableVpn && !_changingVpnComponent;

    private void OpenVpn_Click(object sender, RoutedEventArgs e) => OpenVpnPage();
    private void HomeVpnServer_Click(object sender, RoutedEventArgs e) => ShowVpnWindow();

    private async void UseVpn_Click(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        if (VpnDetails.IsBusy || _changingVpnComponent)
        {
            UseVpnCB.IsChecked = _settings.EnableVpn;
            return;
        }
        bool enable = UseVpnCB.IsChecked == true;
        _changingVpnComponent = true;
        try
        {
            if (!enable && (VpnDetails.WantsConnection || VpnDetails.IsArmed))
            {
                if (!await VpnDetails.DisableComponentAsync())
                {
                    UseVpnCB.IsChecked = true;
                    return;
                }
                if (VpnDetails.WantsConnection || VpnDetails.IsArmed)
                {
                    UseVpnCB.IsChecked = true;
                    AppendLog("Не удалось выключить VPN", "warn");
                    ShowNotification("VPN", VpnDetails.Notice, isError: true);
                    return;
                }
            }
            if (!enable && !await VpnDetails.UpdateNativeBypassAsync(false))
            {
                UseVpnCB.IsChecked = true;
                ShowNotification("VPN", "Не удалось освободить прямой маршрут. Подробности в журнале VPN.", isError: true);
                return;
            }
            UseVpnCB.IsChecked = enable;
            AutoSaveSettings();
            if (enable) _ = VpnDetails.UpdateNativeBypassAsync(true);
            VpnDetails_StateChanged(VpnDetails, EventArgs.Empty);
        }
        finally { _changingVpnComponent = false; }
    }

    internal void ShowVpnWindow()
    {
        if (!SettingsService.IsOnboarded) return;
        bool direct = !_servicesOpen;
        if (!_vpnPageOpen) ResetServicesPanelViews();
        OpenVpnPage(direct);
        if (direct) AnimateServicesPanel(true);
    }

    private void OpenVpnPage(bool direct = false)
    {
        if (!_vpnPageOpen)
        {
            _vpnPageOpen = true;
            HeaderMainView.Visibility = Visibility.Collapsed;
            if (direct)
            {
                MainServicesView.Visibility = Visibility.Collapsed;
                MainViewTrans.X = -ServicesPanelWidth;
                VpnViewTrans.X = 0;
                VpnServicesView.Visibility = Visibility.Visible;
            }
            else SlideServiceView(VpnServicesView, VpnViewTrans, true);
        }

        _ = VpnDetails.RefreshProtectionAsync();
    }

    private async void VpnBack_Click(object sender, RoutedEventArgs e)
    {
        if (VpnDetails.IsBusy) return;
        if (VpnDetails.InSettings)
        {
            await VpnDetails.NavigateSettingsBackAsync();
            return;
        }

        if (!_vpnPageOpen) return;
        _vpnPageOpen = false;
        ServicesPanel.Width = ServicesPanelWidth;
        MainServicesView.Visibility = Visibility.Visible;
        HeaderMainView.Visibility = Visibility.Visible;
        SlideServiceView(VpnServicesView, VpnViewTrans, false);
    }

    private void HideServiceSubViews()
    {
        DnsServicesView.Visibility = Visibility.Collapsed;
        ExtraFeaturesServicesView.Visibility = Visibility.Collapsed;
        BackupServicesView.Visibility = Visibility.Collapsed;
    }

    internal async Task ShowVpnServersFromTrayAsync()
    {
        ShowFromTray();
        ShowVpnWindow();
        if (VpnDetails.InSettings && !VpnDetails.IsBusy)
            await VpnDetails.CloseSettingsAsync();
    }

    private async void VpnToggle_Click(object sender, RoutedEventArgs e) => await ToggleVpnAsync();
    private void VpnSettings_Click(object sender, RoutedEventArgs e)
    {
        if (VpnDetails.IsBusy || !_settings.EnableVpn) return;
        if (!_servicesOpen || VpnDetails.InSettings) return;
        // Both gears lead straight to settings. Do not start a server-list slide first.
        bool fromServices = !_vpnPageOpen;
        if (fromServices)
        {
            _vpnPageOpen = true;
            HideServiceSubViews();
            HeaderMainView.Visibility = Visibility.Collapsed;
            VpnServicesView.Visibility = Visibility.Visible;
        }
        VpnDetails.OpenSettings();
        if (fromServices) _ = VpnDetails.RefreshProtectionAsync(refreshServers: false);
    }

    internal async Task ResumeUpgradedServicesAsync(bool zapret, bool vpn)
    {
        if (!SettingsService.IsOnboarded) return;
        await RefreshZapretRegistrationAsync(zapret);

        if (!vpn || !_settings.EnableVpn || VpnDetails.IsConnected || VpnDetails.IsBusy || VpnDetails.NeedsServer)
            return;
        for (int attempt = 0; attempt < 20 && VpnRuntime.HasActiveTun; attempt++)
            await Task.Delay(200);
        if (!VpnDetails.IsConnected && !VpnDetails.IsBusy)
            await ToggleVpnAsync();
    }

    private async Task RefreshZapretRegistrationAsync(bool resumeAfterHandoff)
    {
        if (!_settings.EnableZapret || IsZapretSwitching || !AdminRights.IsElevated ||
            !App.TryReadPackagedVersion(Environment.ProcessPath, out var current)) return;
        if (AppVersion.ReleaseVersion.TryParse(_settings.ZapretRegistrationVersion ?? "", out var registered) &&
            registered.CompareTo(current) >= 0) return;

        bool serviceExists = ZapretServiceController.ServiceExists();
        if (serviceExists && !ZapretServiceController.IsOwnServiceRegistered()) return;
        bool running = ZapretServiceController.IsWinwsRunning();
        if (!serviceExists && !running && !resumeAfterHandoff && _settings.ZapretUpgradeResume is null) return;

        BeginZapretOperation(ServiceToggleState.Starting);
        try
        {
            bool resume = _settings.ZapretUpgradeResume ?? (resumeAfterHandoff || running);
            bool bootStart = _settings.ZapretUpgradeResume.HasValue
                ? _settings.ZapretUpgradeBootStart : ZapretServiceController.StartsOnBoot();
            if (!_settings.ZapretUpgradeResume.HasValue)
            {
                _settings.ZapretUpgradeResume = resume;
                _settings.ZapretUpgradeBootStart = bootStart;
                if (!SettingsService.Save(_settings))
                {
                    _settings.ZapretUpgradeResume = null;
                    AppendLog("Не удалось сохранить состояние Zapret перед обновлением службы.", "error");
                    return;
                }
            }

            string strategy = ZapretConfigService.LoadCache()?.CurrentConfig ?? "";
            if (!await ZapretConfigService.RecreateServiceForUpgradeAsync(_settings.ZapretPath, strategy, resume, bootStart))
            {
                AppendLog(ZapretConfigService.LastApplyError ?? "Не удалось обновить службу Zapret.", "error");
                return;
            }

            _settings.ZapretRegistrationVersion = AppVersion.Current;
            _settings.ZapretUpgradeResume = null;
            if (!SettingsService.Save(_settings))
                AppendLog("Служба Zapret обновлена, но результат не сохранён в настройках.", "warn");
            else
                AppendLog(resume ? "Служба Zapret пересоздана и запущена." : "Служба Zapret пересоздана.", "ok");
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось обновить службу Zapret: {ex.Message}", "error");
        }
        finally { EndZapretOperation(); }
    }

    internal async Task ToggleVpnAsync(bool fromTray = false)
    {
        if (!_settings.EnableVpn || !VpnDetails.CanToggleConnection || _changingVpnComponent || !SettingsService.IsOnboarded) return;
        if (!VpnDetails.WantsConnection && (_experimentalStrategyCancellation is not null ||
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

        var wasConnected = VpnDetails.WantsConnection;
        if (!await VpnDetails.ToggleConnectionAsync()) return;
        if (VpnDetails.WantsConnection == wasConnected && VpnDetails.Notice.Length > 0)
        {
            if (VpnDetails.ConnectionConflict is { } conflict)
            {
                ShowVpnConnectionConflict(conflict);
                return;
            }
            string title = wasConnected ? "Не удалось выключить VPN" : "Не удалось включить VPN";
            AppendLog(title, "warn", activityText: title);
            ShowNotification(title, VpnDetails.Notice, isError: true);
        }
    }

    private void ShowVpnConnectionConflict(VpnConflictException conflict)
    {
        bool windowsVpn = VpnRouteConflict.CanDisconnectWindowsVpn(conflict.AdapterName);
        Guid? adapterId = windowsVpn ? null : VpnRouteConflict.GetExternalAdapterForDisconnect(conflict.AdapterName);
        bool canDisconnect = windowsVpn || adapterId.HasValue;
        string instruction = canDisconnect ? "Отключите это подключение из окна Nespamfix и повторите запуск."
            : "Выключите VPN в его клиенте, затем нажмите «Подключиться снова».";
        AppendLog("Другой VPN уже подключён", "warn", activityText: "Другой VPN уже подключён");
        ShowDialogCard("Другой VPN уже подключён", $"{conflict.Message}\n\n{instruction}", "LucideTriangleAlert",
            DialogTone.Warning, canDisconnect ? "Отключить VPN" : "Подключиться снова",
            canDisconnect ? () => ConfirmVpnDisconnect(conflict, adapterId) : () => _ = ToggleVpnAsync(),
            secondaryText: "Закрыть",
            linkText: "Сетевые подключения", onLink: () => OpenUrl("ncpa.cpl"));
    }

    private void ConfirmVpnDisconnect(VpnConflictException conflict, Guid? adapterId)
    {
        string details = adapterId.HasValue
            ? "Windows отключит VPN-адаптер. Чтобы снова использовать этот VPN, включите адаптер в «Сетевых подключениях»."
            : "Текущее VPN-подключение Windows завершится.";
        ShowDialogCard($"Отключить «{conflict.AdapterName}»?", details,
            "LucideTriangleAlert", DialogTone.Error, "Отключить и подключить Nespamfix",
            () => _ = DisconnectVpnAndRetryAsync(conflict, adapterId), onSecondary: () => ShowVpnConnectionConflict(conflict));
    }

    private async Task DisconnectVpnAndRetryAsync(VpnConflictException conflict, Guid? adapterId)
    {
        try
        {
            if (adapterId is Guid id) await VpnRouteConflict.DisableExternalAdapterAsync(conflict.AdapterName, id);
            else await VpnRouteConflict.DisconnectWindowsVpnAsync(conflict.AdapterName);
        }
        catch (Exception ex)
        {
            ShowDialogCard("Не удалось отключить другой VPN", ex.Message, "LucideCircleAlert", DialogTone.Error,
                "Сетевые подключения", () => OpenUrl("ncpa.cpl"),
                secondaryText: "Закрыть");
            return;
        }
        await ToggleVpnAsync();
    }

    private void ResetVpnPanelExpansion()
    {
        VpnPanelExpansion.BeginAnimation(TranslateTransform.XProperty, null);
        VpnPanelExpansion.X = 0;
    }

    private void VpnDetails_StateChanged(object? sender, EventArgs e)
    {
        if (sender is not VpnServicePage page || VpnServiceToggle is null) return;
        UpdateVpnIndicator();
        double panelWidth = page.InSettings ? VpnSettingsPanelWidth : ServicesPanelWidth;
        if (_servicesOpen && _vpnPageOpen && ServicesPanel.Width != panelWidth)
        {
            ResetVpnPanelExpansion();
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
                    // Keep the panel edge at its old position while WPF lays out the wider view.
                    VpnPanelExpansion.X = panelWidth - ServicesPanelWidth;
                    VpnViewTrans.X = ServicesPanelWidth;
                    // Allow layout at the final width before starting the animation clock.
                    Dispatcher.InvokeAsync(() =>
                    {
                        if (!_servicesOpen || !_vpnPageOpen || !page.InSettings || VpnViewTrans.HasAnimatedProperties)
                            return;
                        var slide = CreateServicesViewSlide(0);
                        slide.Completed += (_, _) =>
                        {
                            VpnViewTrans.X = 0;
                            VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
                        };
                        StartSlideProbe("Настройки VPN: открытие", () => VpnViewTrans.X, slide.Duration.TimeSpan);
                        var expand = CreateServicesViewSlide(0);
                        expand.From = VpnPanelExpansion.X;
                        expand.FillBehavior = System.Windows.Media.Animation.FillBehavior.Stop;
                        VpnPanelExpansion.X = 0;
                        VpnPanelExpansion.BeginAnimation(TranslateTransform.XProperty, expand);
                        VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, slide);
                    }, DispatcherPriority.Loaded);
                }
            }
        }
        VpnServiceStatus.Text = page.ServiceStatus;
        VpnSelectedServer.Text = page.ServiceServer;
        VpnSelectedServer.ToolTip = page.ServiceServerHint;
        HomeVpnServerName.Text = page.ServiceServer;
        UpdateMapServerLabel(page.MapServerLabel);
        HomeVpnServerButton.ToolTip = page.ServiceServerHint;
        VpnServiceToggle.Tag = page.WantsConnection ? "On" : "Off";
        VpnServiceToggle.IsEnabled = _settings.EnableVpn && page.CanToggleConnection;
        var serviceToggleTip = !_settings.EnableVpn ? "Включите компонент VPN в настройках Nespamfix."
            : page.Notice.Length > 0 ? page.Notice : null;
        UpdateVpnToggleToolTip(VpnServiceToggle, serviceToggleTip);
        VpnHeaderToggle.Visibility = page.InSettings ? Visibility.Collapsed : Visibility.Visible;
        VpnHeaderSettingsButton.Visibility = VpnHeaderToggle.Visibility;
        VpnHeaderSettingsButton.IsEnabled = !page.IsBusy;
        VpnServiceSettingsButton.IsEnabled = _settings.EnableVpn && !page.IsBusy;
        VpnHeaderToggle.Tag = VpnServiceToggle.Tag;
        VpnHeaderToggle.IsEnabled = VpnServiceToggle.IsEnabled;
        var headerAction = page.WantsConnection ? "Выключить VPN" : "Включить VPN";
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
        VpnPageTitle.Text = page.InSettings ? page.SettingsTitle : "VPN";
        UpdateServicesCard();
        var state = (Connected: page.IsConnected, TrafficBlocked: !page.IsConnected && page.IsArmed);
        UpdateSpeedTestRoute(page);
        if (!page.IsBusy && _loggedVpnState != state)
        {
            _loggedVpnState = state;
            string message = state.Connected ? "VPN включён" :
                state.TrafficBlocked ? "VPN отключился. Киллсвитч активен" : "VPN выключен";
            string kind = state.Connected ? "ok" : state.TrafficBlocked ? "warn" : "info";
            AppendLog(message, kind, activityText: state.TrafficBlocked ? "Киллсвитч блокирует сеть" : message);
        }
    }

    private void UpdateVpnIndicator()
    {
        var page = VpnDetails;
        bool connected = page is { IsConnected: true };
        bool externalVpn = _detectedVpnAdapter.Length != 0 &&
            !VpnRuntime.IsOwnAdapter(_detectedVpnAdapter);
        var phase = page?.ConnectionPhase ?? "";
        string status = externalVpn ? $"Активен VPN-адаптер Windows «{_detectedVpnAdapter}»."
            : connected ? "VPN Nespamfix подключён."
            : phase.Length > 0 ? phase
            : page is { IsArmed: true } ? "Киллсвитч активен."
            : "VPN выключен.";
        HeaderVpnLabel.SetResourceReference(TextBlock.ForegroundProperty, externalVpn ? "BrushDanger" : "Nb_FF888888");
        if (externalVpn)
            VpnDot.SetResourceReference(Shape.FillProperty, "BrushDanger");
        else if (connected)
            VpnDot.Fill = StatusRunningBrush;
        else if (phase.Length > 0 || page is { IsArmed: true })
            VpnDot.SetResourceReference(Shape.FillProperty, "BrushWarning");
        else
            VpnDot.Fill = StatusStoppedBrush;
        VpnAdapterTipText.Text = status;
        VpnAdapterTipText.Visibility = Visibility.Visible;
        AutomationProperties.SetItemStatus(HeaderVpnLabel, status);
    }

    private void UpdateHomeVpnSwitch(VpnServicePage page, string? serviceToggleTip)
    {
        var action = page.WantsConnection ? "Выключить VPN" : "Включить VPN";
        var phase = page.ConnectionPhase;
        HomeVpnToggle.Tag = VpnServiceToggle.Tag;
        HomeVpnToggle.IsEnabled = VpnServiceToggle.IsEnabled;
        AutomationProperties.SetName(HomeVpnToggle, action);

        var latency = _settings.EnableVpn && phase.Length == 0 && page.IsConnected ? page.ConnectionLatencyMs : null;
        var status = !_settings.EnableVpn ? "VPN отключён"
            : phase.Length > 0 ? phase
            : page.IsConnected ? (latency is long milliseconds ? $"{milliseconds} ms" : "Нет замера")
            : page.IsArmed ? "Блокировка" : "VPN выключен";
        MapVpnTitle.Text = _settings.EnableVpn && phase.Length == 0 && page.IsConnected
            ? "VPN подключён" : status;
        HomeVpnStatus.Text = status;
        HomeVpnStatus.Visibility = latency.HasValue ? Visibility.Collapsed : Visibility.Visible;
        HomeVpnLatency.Text = latency.HasValue ? status : "";
        HomeVpnLatency.Visibility = latency.HasValue ? Visibility.Visible : Visibility.Collapsed;
        UpdateHomeVpnElapsed();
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

    private void UpdateHomeVpnElapsed()
    {
        bool connected = _settings.EnableVpn && VpnDetails.IsConnected;
        var elapsed = VpnRuntime.Instance.ConnectedTime;
        bool showElapsed = connected || (_settings.EnableVpn && VpnDetails.IsRecovering && elapsed > TimeSpan.Zero);
        HomeVpnElapsed.Visibility = showElapsed ? Visibility.Visible : Visibility.Collapsed;
        if (showElapsed)
            HomeVpnElapsed.Text = FormattableString.Invariant($"{(long)elapsed.TotalHours:00}:{elapsed.Minutes:00}:{elapsed.Seconds:00}");

        if (!connected)
        {
            _homeVpnElapsedTimer?.Stop();
            return;
        }

        if (_homeVpnElapsedTimer is null)
        {
            _homeVpnElapsedTimer = new DispatcherTimer(DispatcherPriority.Background) { Interval = TimeSpan.FromSeconds(1) };
            _homeVpnElapsedTimer.Tick += (_, _) => UpdateHomeVpnElapsed();
        }
        if (!_homeVpnElapsedTimer.IsEnabled) _homeVpnElapsedTimer.Start();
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
