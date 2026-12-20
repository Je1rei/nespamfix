using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using NetFix.Services;
using NetFix.Services.Vpn;
using NetFix.Views;

namespace NetFix;

public partial class MainWindow
{
    private bool _speedReady, _speedTestPostponed, _speedPaused;
    private VpnRuntime.SpeedSession? _speedRoute;
    private CancellationTokenSource? _speedTest;
    private long? _lastSpeedStart;

    private void RunStartupSpeedTest()
    {
        _speedReady = true;
        Activated += (_, _) =>
        {
            if (_settings.MaxPerformance || _speedTestPostponed || !IsVisible || VpnDetails.IsBusy) return;
            if (_lastSpeedStart is long last && Environment.TickCount64 - last < 300_000) return;
            _ = RunSpeedTestOnceAsync();
        };
        Closed += (_, _) => { _speedReady = false; _speedTest?.Cancel(); };
        _speedRoute = VpnRuntime.Instance.CurrentSpeedSession;
        if (_settings.MaxPerformance)
        {
            SpeedCard.ToolTip = "Автозамер выключен в режиме максимальной производительности. Нажмите стрелку для проверки.";
            return;
        }
        _speedTestPostponed = StartsHiddenInTray;
        if (!_speedTestPostponed) _ = RunSpeedTestOnceAsync();
    }

    private void RunPostponedSpeedTest()
    {
        if (!_speedTestPostponed) return;
        _speedTestPostponed = false;
        if (!_settings.MaxPerformance) _ = RunSpeedTestOnceAsync();
    }

    private void UpdateSpeedTestRoute(VpnServicePage page)
    {
        if (!_speedReady || _exitInProgress) return;
        var route = VpnRuntime.Instance.CurrentSpeedSession;
        if (page.IsRecovering || page.IsArmed && !page.IsConnected)
        {
            _speedTest?.Cancel();
            _speedPaused = true;
            ShowSpeed(null, false);
            SpeedCard.ToolTip = "Проверка приостановлена до восстановления подключения.";
            return;
        }
        if (page.IsBusy || !_speedPaused && ReferenceEquals(route, _speedRoute)) return;
        _speedPaused = false;
        _speedTest?.Cancel();
        _speedRoute = route;
        if (route is null)
        {
            ShowSpeed(null, false);
            if (!_settings.MaxPerformance && !_speedTestPostponed) _ = RunSpeedTestOnceAsync();
            return;
        }
        _speedTestPostponed = false;
        if (!_settings.MaxPerformance) _ = RunSpeedTestOnceAsync();
        else ShowSpeed(null, true);
    }

    private static string SpeedNumber(double? value) => value is not > 0 ? "—"
        : value < 0.1 ? "<0,1" : value >= 1000 ? $"{value:0}" : $"{value:0.0}";

    private void ShowSpeed(HomeSpeedTest.Result? result, bool vpn)
    {
        SpeedTitle.Text = vpn ? "VPN" : "СКОРОСТЬ";
        DownloadLbl.Text = SpeedNumber(result?.Download);
        UploadLbl.Text = SpeedNumber(result?.Upload);
        var route = vpn ? "через VPN Nespamfix" : "через системное подключение";
        SpeedCard.ToolTip = result is null ? $"Нажмите стрелку, чтобы измерить скорость {route}."
            : $"Последний замер {route}. Стрелка вниз — получение, вверх — отправка." +
              (result.Download == null || result.Upload == null ? "\nСервер не подтвердил часть замера. Нажмите стрелку, чтобы повторить." : "");
    }

    private async Task RunSpeedTestOnceAsync()
    {
        if (!_speedReady || _exitInProgress) return;
        var route = VpnRuntime.Instance.CurrentSpeedSession;
        if (VpnDetails.IsRecovering || route is null && (VpnDetails.IsConnected || VpnDetails.IsArmed))
        {
            SpeedCard.ToolTip = "Дождитесь подключения VPN или отключите блокировку сети.";
            return;
        }
        if (_speedTest is { IsCancellationRequested: false } && ReferenceEquals(route, _speedRoute)) return;
        _speedTest?.Cancel();
        _speedRoute = route;
        using var run = CancellationTokenSource.CreateLinkedTokenSource(route?.Lifetime ?? CancellationToken.None);
        _speedTest = run;
        _lastSpeedStart = Environment.TickCount64;
        bool Current() => _speedReady && !run.IsCancellationRequested && ReferenceEquals(run, _speedTest)
            && ReferenceEquals(route, VpnRuntime.Instance.CurrentSpeedSession);
        string label = route is null ? "система" : "VPN";
        void Log(string message) => ServiceDebugLog.Write("speed", $"{label} · {message}");
        Log("Начало замера скорости");
        RescanBtn.IsEnabled = false;
        var spin = new RotateTransform();
        SpeedRefreshIcon.RenderTransformOrigin = new System.Windows.Point(0.5, 0.5);
        SpeedRefreshIcon.RenderTransform = spin;
        MapSpeedRefreshIcon.RenderTransform = spin;
        spin.BeginAnimation(RotateTransform.AngleProperty, new DoubleAnimation(0, 360, TimeSpan.FromSeconds(1))
            { RepeatBehavior = RepeatBehavior.Forever });
        SpeedTitle.Text = route is null ? "СКОРОСТЬ" : "VPN";
        SpeedCard.ToolTip = route is null ? "Проверяю скорость системного подключения…" : "Проверяю скорость через VPN…";
        DownloadLbl.Text = UploadLbl.Text = "…";
        try
        {
            var result = await Task.Run(() => HomeSpeedTest.RunAsync(route?.Port, run.Token, down =>
                Dispatcher.InvokeAsync(() => { if (Current()) DownloadLbl.Text = SpeedNumber(down); }), Log), run.Token);
            if (!Current()) return;

            ShowSpeed(result, route is not null);
            if (result.Download == null || result.Upload == null)
                AppendLog("Не удалось измерить " + (result.Download == null && result.Upload == null ? "скорость" :
                    result.Download == null ? "скорость загрузки" : "скорость отправки") + ". Подробности в журнале.", "warn");
        }
        catch (OperationCanceledException) when (run.IsCancellationRequested) { }
        catch (Exception ex)
        {
            Log(ex.GetType().Name);
            if (Current()) ShowSpeed(new(null, null), route is not null);
        }
        finally
        {
            spin.BeginAnimation(RotateTransform.AngleProperty, null);
            if (ReferenceEquals(_speedTest, run))
            {
                _speedTest = null;
                SpeedRefreshIcon.RenderTransform = null;
                MapSpeedRefreshIcon.RenderTransform = null;
                RescanBtn.IsEnabled = true;
            }
        }
    }
}
