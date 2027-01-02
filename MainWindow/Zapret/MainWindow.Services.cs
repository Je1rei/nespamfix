using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using NetFix.Services;

namespace NetFix;

public partial class MainWindow
{
    public const double ServicesPanelWidth = 360;

    private static readonly KeySpline PanelOpenSpline = new(0.32, 0.72, 0, 1);
    private static readonly KeySpline PanelCloseSpline = new(0.4, 0, 0.2, 1);

    private static TimeSpan PanelSlideDuration(bool open, double remaining) =>
        TimeSpan.FromSeconds(open ? 0.5 * Math.Max(0.55, remaining) : 0.42 * Math.Max(0.6, remaining));

    private bool _servicesOpen;

    private readonly ServicePanelMotion _serviceMotion = new();

    private void ResetServicePanelMotion() => _serviceMotion.Reset(ServicesPanel, VpnPanelExpansion);

    private void ShowWideService(FrameworkElement page, TranslateTransform transform, double width, Action? ready = null)
    {
        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        MainViewTrans.X = -ServicesPanelWidth;
        MainServicesView.Visibility = Visibility.Collapsed;
        transform.BeginAnimation(TranslateTransform.XProperty, null);
        transform.X = 0;
        page.Visibility = Visibility.Visible;
        _serviceMotion.Move(ServicesPanel, VpnPanelExpansion, page, width, SystemParameters.ClientAreaAnimation, ready);
    }

    private static DoubleAnimation SlideTo(double target, TimeSpan duration) =>
        new(target, SystemParameters.ClientAreaAnimation ? duration : TimeSpan.Zero)
        {
            EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut }
        };

    private static DoubleAnimation CreateServicesViewSlide(double target) =>
        SlideTo(target, TimeSpan.FromMilliseconds(240));

    private void SlideServiceView(FrameworkElement view, TranslateTransform transform, bool open, Action? ready = null)
    {
        if (open)
        {
            HideServiceSubViews();
            view.Visibility = Visibility.Visible;
        }
        else MainServicesView.Visibility = Visibility.Visible;

        var slide = CreateServicesViewSlide(open ? 0 : ServicesPanelWidth);
        slide.Completed += (_, _) =>
        {
            if (open && MainViewTrans.X == -ServicesPanelWidth && view.Visibility == Visibility.Visible)
            {
                MainServicesView.Visibility = Visibility.Collapsed;
                if (_servicesOpen) ready?.Invoke();
            }
            if (!open && transform.X == ServicesPanelWidth) view.Visibility = Visibility.Collapsed;
        };
        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, CreateServicesViewSlide(open ? -ServicesPanelWidth : 0));
        transform.BeginAnimation(TranslateTransform.XProperty, slide);
    }

    private static AnimationTimeline CreatePanelDim(bool open) =>
        new DoubleAnimation(open ? 1 : 0, TimeSpan.FromSeconds(open ? 0.3 : 0.34))
        {
            EasingFunction = new SineEase { EasingMode = open ? EasingMode.EaseOut : EasingMode.EaseIn }
        };

    private bool HomeCovered => _logDrawerOpen || ServicesLayer?.Visibility == Visibility.Visible ||
        SettingsLayer?.Visibility == Visibility.Visible;

    private void UpdateHomeBackgroundPause()
    {
        UpdateMapActivity();
        bool covered = HomeCovered || IsWindowIdle || TrafficHome.Visibility == Visibility.Visible;
        HomeShape.Paused = covered;
        if (covered)
        {
            HomeGlobe.Paused = true;
            HomeGlobe.CacheMode ??= new BitmapCache { RenderAtScale = 1 };
        }
        else
        {
            HomeGlobe.CacheMode = null;
            HomeGlobe.Paused = false;
        }
        UpdateAuraRendering();
    }

    private void SlideSidePanel(FrameworkElement panel, TranslateTransform transform, UIElement backdrop,
        bool open, string name, Action completed)
    {
        double target = open ? 0 : panel.Width;
        double fraction = Math.Clamp(Math.Abs(target - transform.X) / panel.Width, 0, 1);
        var duration = TimeSpan.FromMilliseconds((open ? 300 : 230) * Math.Max(0.25, fraction));
        if (open)
        {
            PreparePanel(panel);
            UpdateHomeBackgroundPause();
        }
        panel.CacheMode ??= new BitmapCache { RenderAtScale = 1 };
        var slide = SlideTo(target, duration);
        slide.Completed += (_, _) =>
        {
            panel.CacheMode = null;
            completed();
        };
        StartSlideProbe(name + (open ? ": открытие" : ": закрытие"), () => transform.X, duration);
        transform.BeginAnimation(TranslateTransform.XProperty, slide);
        backdrop.BeginAnimation(OpacityProperty, SlideTo(open ? 1 : 0, duration));
    }

    private void AnimateServicesPanel(bool open, bool immediately = false, bool refresh = false)
    {
        if (open && SettingsLayer.Visibility == Visibility.Visible)
            AnimateSettings(false, immediately: true);
        if (_servicesOpen == open && (open ? ServicesLayer.Visibility == Visibility.Visible : ServicesLayer.Visibility != Visibility.Visible))
            return;
        _servicesOpen = open;
        QueueHeaderTabsUpdate();
        SoundService.Play(open ? UiSound.PanelOpen : UiSound.PanelClose);

        if (!open && immediately)
        {
            FinishServicesClose();
            return;
        }

        if (open) ServicesLayer.Visibility = Visibility.Visible;
        SlideSidePanel(ServicesPanel, ServicesTrans, ServicesBackdrop, open, "Сервисы", () =>
        {
            if (_servicesOpen != open) return;
            if (!open) FinishServicesClose();
            else if (refresh) _ = RefreshOpenServicesAsync();
        });
    }

    private void FinishServicesClose()
    {
        ServicesLayer.Visibility = Visibility.Collapsed;
        UpdateHomeBackgroundPause();
        ServicesPanel.CacheMode = null;
        ResetServicesPanelViews();
        ServicesTrans.BeginAnimation(TranslateTransform.XProperty, null);
        ServicesTrans.X = ServicesPanelWidth;
        ServicesBackdrop.BeginAnimation(OpacityProperty, null);
        ServicesBackdrop.Opacity = 0;
    }

    private bool _zapretGlowRunning, _tgWsGlowRunning, _zapretGlowUpdate, _tgWsGlowUpdate;

    private void RefreshServiceGlows()
    {
        ShowServiceGlow(ZapretServiceGlow, _zapretGlowRunning, _zapretGlowUpdate);
        ShowServiceGlow(TgWsServiceGlow, _tgWsGlowRunning, _tgWsGlowUpdate);
    }

    private static void ShowServiceGlow(NetFix.Controls.SideGlow glow, bool running, bool needsUpdate)
    {
        if (running || needsUpdate) glow.Tint = needsUpdate ? ServicesUpdateAccentBrush.Color : NetFix.Controls.SideGlow.Running;
        glow.SetActive(running || needsUpdate);
    }

    private bool _componentsChecked, _componentCheckFailed, _servicesChecking;

    private void ApplyServicesVersionInfo(bool checkFailed, string zapretCurrent, bool zapretNeedsUpdate,
        string tgWsProxyCurrent, bool tgWsProxyNeedsUpdate)
    {
        _componentsChecked = true;
        _componentCheckFailed = checkFailed;
        if (!checkFailed || zapretCurrent.Length > 0) ServicesZapretVersion.Text = FormatInstalledVersion(zapretCurrent);
        if (!checkFailed || tgWsProxyCurrent.Length > 0) ServicesTgWsVersion.Text = FormatInstalledVersion(tgWsProxyCurrent);
        _zapretGlowUpdate = zapretNeedsUpdate;
        _tgWsGlowUpdate = tgWsProxyNeedsUpdate;
        RefreshServiceGlows();

        ComponentsUpdateLabel.Text = zapretNeedsUpdate && tgWsProxyNeedsUpdate
            ? "Zapret и TgWsProxy" : zapretNeedsUpdate ? "Zapret" : "TgWsProxy";
        ComponentUpdateRow.Visibility = zapretNeedsUpdate || tgWsProxyNeedsUpdate ? Visibility.Visible : Visibility.Collapsed;
        RenderServicesUpdate();
    }

    private void RenderServicesUpdate()
    {
        bool appAvailable = _appRelease?.HasUpdate == true;
        bool appFailed = _appRelease is { Error.Length: > 0 };
        bool componentsAvailable = _zapretGlowUpdate || _tgWsGlowUpdate;
        const string all = "Nespamfix, Zapret и TgWsProxy";
        var (icon, title, note) = (_servicesChecking, appAvailable, appFailed || _componentCheckFailed, componentsAvailable) switch
        {
            (true, _, _, _) => ("LucideRefreshCw", "Проверяю обновления…", all),
            (_, true, _, _) => ("LucideCircleArrowDown", "Обновление Nespamfix", _componentCheckFailed ? "Компоненты не проверены" : "Проверить и открыть"),
            (_, _, true, _) => ("LucideCircleAlert", "Не удалось проверить", appFailed && _componentCheckFailed ? all : appFailed ? "Nespamfix" : "Компоненты"),
            (_, _, _, true) => ("LucideCircleArrowDown", "Есть обновления", "Проверить ещё раз"),
            _ when _appRelease == null || !_componentsChecked => ("LucideRefreshCw", "Проверить обновления", all),
            _ when _rustOffer is { HasUpdate: true } => ("LucideCircleCheck", "Classic обновлён", "Rust доступен в «Версии и откат»"),
            _ => ("LucideCircleCheck", "Всё обновлено", "Проверить ещё раз")
        };

        ServicesUpdateIcon.Data = (Geometry)FindResource(icon);
        ServicesUpdateIcon.Stroke = appAvailable || componentsAvailable ? ServicesUpdateAccentBrush : ServicesUpdateMutedBrush;
        ServicesUpdateText.Text = title;
        ServicesUpdateNote.Text = note;
    }

    private async void ServicesRecheckBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_servicesChecking || _appUpdateBusy || _exitInProgress || _editionTransfer != null) return;
        _servicesChecking = true;
        RenderServicesUpdate();
        var spin = new DoubleAnimation(0, 360, TimeSpan.FromSeconds(0.9)) { RepeatBehavior = RepeatBehavior.Forever };
        ServicesRecheckSpin.BeginAnimation(RotateTransform.AngleProperty, spin);
        try
        {
            await Task.WhenAll(UpdateVersionStatusAsync(), RunAppUpdateAsync(confirmShownVersion: false), RefreshRustEditionAsync());
        }
        finally
        {
            ServicesRecheckSpin.BeginAnimation(RotateTransform.AngleProperty, null);
            ServicesRecheckSpin.Angle = 0;
            _servicesChecking = false;
            ServicesRecheckBtn.IsEnabled = !_appUpdateBusy;
            RenderServicesUpdate();
        }
    }

    private static readonly SolidColorBrush ServicesUpdateAccentBrush = CreateFrozenBrush(0xfb, 0x92, 0x3c);
    private static readonly SolidColorBrush ServicesUpdateMutedBrush = CreateFrozenBrush(0xa1, 0xa1, 0xaa);

    private static string FormatInstalledVersion(string version) =>
        string.IsNullOrEmpty(version) ? "не установлен" : TrimVersionPrefix(version);

    private static string TrimVersionPrefix(string version) =>
        version.StartsWith('v') || version.StartsWith('V') ? version[1..] : version;

    private async void UpdateServicesDnsValue()
    {
        try
        {
            var (isDhcp, configured) = await Task.Run(DnsManagerService.GetPhysicalDnsSettings);
            if (isDhcp || configured.Count == 0)
            {
                ServicesDnsValue.Text = "Автоматически";
                return;
            }

            var known = DnsManagerService.GetAllServers(_settings)
                .FirstOrDefault(server => configured.Contains(server.Primary));
            ServicesDnsValue.Text = known?.Name ?? configured[0];
        }
        catch (Exception ex)
        {
            UiLog($"Сервисы: не удалось прочитать DNS: {ex.Message}");
            ServicesDnsValue.Text = "-";
        }
    }
}
