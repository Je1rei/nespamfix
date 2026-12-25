using System.Windows;
using NetFix.Services;

namespace NetFix;

public partial class MainWindow
{
    private CancellationTokenSource? _serverCheckCancellation;
    private bool _serverChecksReady;
    private readonly DiagnosticHistory _diagnosticHistory = new(System.IO.Path.Combine(ForkIdentity.DataRoot, "diagnostics-v1.json"));
    private DiagnosticEntry[] _reports = [];
    private DiagnosticEntry? _selectedReport;
    private ServerReport? _liveReport;
    private string? _liveNotice;
    private Task<DiagnosticEntry[]>? _historyLoad;
    private bool _historyReady;

    private void ServerCheck_Click(object sender, RoutedEventArgs e)
    {
        if (!_serverChecksReady)
        {
            ServerChecks.Run += optimize => RunServerChecks(optimize);
            ServerChecks.Restore += () => RunServerChecks(true, true);
            ServerChecks.EnableTgRequested += EnableDiagnosticTg;
            ServerChecks.Cancel += () => _serverCheckCancellation?.Cancel();
            ServerChecks.Navigate += CloseServerChecks;
            ServerChecks.Selected += entry =>
            {
                ShowDiagnostic(entry);
                if (entry != null && ReferenceEquals(ServerChecks.Report, _liveReport)) ResumeDiagnostics();
            };
            _historyLoad = Task.Run(_diagnosticHistory.Load);
            ServerChecks.Display(null, "");
            _serverChecksReady = true;
        }
        ServerChecks.UpdateTg(_servicesTgWsRunning, IsTgWsSwitching);
        HeaderMainView.Visibility = Visibility.Collapsed;
        ServerChecks.ShowHistory(false);
        HideServiceSubViews();
        ShowWideService(ServerCheckPage, ServerCheckTrans, Math.Clamp(ActualWidth - 92, ServicesPanelWidth, 800), ResumeDiagnostics);
    }

    private async void EnableDiagnosticTg()
    {
        if (_serverCheckCancellation != null || IsTgWsSwitching) return;
        try
        {
            await ChangeTgWsAsync(startOnly:true);
            if (_serverCheckCancellation == null)
                ServerChecks.TgNotice(!_servicesTgWsRunning ? "Не удалось включить TGWS. Подробности в журнале."
                    : ServerChecks.Report == null ? "TGWS включён. Можно проверить соединение."
                    : "TGWS включён. Нажмите «Проверить заново», чтобы обновить результат Telegram.");
        }
        catch (Exception ex) { ServerChecks.TgNotice($"Ошибка запуска TGWS. {ex.Message}"); }
    }

    private async void ResumeDiagnostics()
    {
        if (!_historyReady)
        {
            var entries = await _historyLoad!;
            if (_historyReady) return;
            _historyReady = true;
            _reports = entries;
            ServerChecks.SetHistory(entries);
            // Only a first visit with no saved reports starts the initial quick check.
            if (entries.Length == 0)
            {
                if (_servicesOpen && ServerCheckPage.IsVisible) RunServerChecks(false);
                return;
            }
        }
        if (!_servicesOpen || !ServerCheckPage.IsVisible || _serverCheckCancellation != null) return;
        if (_selectedReport == null && _reports.Length > 0) ShowDiagnostic(_reports[0]);
        var live = _liveReport;
        if (live == null || !ReferenceEquals(live, ServerChecks.Report) || live.Context.Length == 0) return;
        bool valid;
        try { valid = await Task.Run(() => ExperimentalStrategyScan.CheckContext() == live.Context); }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("diagnostics", ex.GetType().Name);
            valid = false;
        }
        if (_serverCheckCancellation != null || !ReferenceEquals(live, ServerChecks.Report)) return;
        if (!valid || ExtraRestartNoticeBorder.Visibility == Visibility.Visible ||
            DateTimeOffset.Now - live.Time > TimeSpan.FromMinutes(10))
        {
            _liveReport = null;
            ShowDiagnostic(_selectedReport, "Результат сохранён. Перед подбором проверьте соединение снова.");
        }
    }

    private void ShowDiagnostic(DiagnosticEntry? entry, string? notice = null, bool readOnly = false)
    {
        _selectedReport = entry;
        bool current = !readOnly && entry != null && ReferenceEquals(entry, _reports.FirstOrDefault()) && _liveReport != null;
        if (current && DateTimeOffset.Now - _liveReport!.Time > TimeSpan.FromMinutes(10)) current = false;
        var report = current ? _liveReport : entry?.ForViewing();
        ServerChecks.Display(report, entry?.Strategy ?? "", notice ?? (current ? _liveNotice :
            entry != null ? "Сохранённая проверка. Для подбора запустите новую диагностику." : null),
            entry?.Gained ?? 0, entry?.PassedBefore);
        if (entry != null) ServerChecks.ShowOutcome(entry);
    }

    private async Task RecordDiagnosticAsync(ServerReport report, string strategy, bool tuning, string? message = null,
        int gained = 0, ServerReport? baseline = null, string? unchangedReason = null, string[]? trials = null)
    {
        var entry = DiagnosticEntry.Capture(report, strategy, ServerChecks.Elapsed, tuning, gained) with
        {
            PassedBefore = baseline?.Results.Where(r => r.Ok && !r.Optional).Select(r => r.Key).ToArray(),
            UnchangedReason = unchangedReason,
            Trials = trials
        };
        _reports = [entry, .. _reports.Take(DiagnosticHistory.Limit - 1)];
        _liveReport = report;
        _liveNotice = message;
        ServerChecks.SetHistory(_reports);
        if (!await Task.Run(() => _diagnosticHistory.Save(_reports)))
            _liveNotice = "Не удалось записать историю. Результат доступен до закрытия приложения.";
        ShowDiagnostic(entry);
    }

    private void CloseServerChecks(bool close)
    {
        if (_serverCheckCancellation != null)
        {
            _serverCheckCancellation.Cancel();
            return;
        }
        if (close) CloseServicesPanel();
        else
        {
            ServerCheckPage.Visibility = Visibility.Collapsed;
            HeaderMainView.Visibility = Visibility.Visible;
            MainViewTrans.BeginAnimation(System.Windows.Media.TranslateTransform.XProperty, null);
            MainViewTrans.X = 0;
            MainServicesView.Visibility = Visibility.Visible;
            _serviceMotion.Move(ServicesPanel, VpnPanelExpansion, MainServicesView, ServicesPanelWidth,
                SystemParameters.ClientAreaAnimation);
        }
    }

    private async void RunServerChecks(bool optimize, bool undo = false)
    {
        if (!_historyReady || _serverCheckCancellation != null) return;
        if (IsBypassBusy || IsZapretSwitching || IsTgWsSwitching || _configWindow != null || _repairBusy || VpnDetails.IsBusy)
        {
            ShowDiagnostic(_selectedReport, "Завершите другие проверки и повторите.");
            return;
        }
        var previous = ServerChecks.Report;
        if (optimize && (previous == null || !ReferenceEquals(previous, _liveReport) ||
            ExtraRestartNoticeBorder.Visibility == Visibility.Visible || previous.Context.Length == 0))
        {
            ShowDiagnostic(_selectedReport, "Перед подбором проверьте соединение снова.", readOnly:true);
            return;
        }
        bool quick = ServerChecks.Quick;
        using var cts = new CancellationTokenSource();
        _serverCheckCancellation = _experimentalStrategyCancellation = cts;
        ServerChecks.Begin(optimize);
        string strategy = "Текущее соединение";
        try
        {
            strategy = await Task.Run(() => ZapretServiceController.IsWinwsRunning() &&
                ZapretConfigService.LoadCache()?.CurrentConfig is { Length: > 0 } file
                    ? System.IO.Path.GetFileNameWithoutExtension(file) : "Текущее соединение");
            cts.Token.ThrowIfCancellationRequested();
            if (!optimize)
            {
                IProgress<ProbeUpdate> progress = new Progress<ProbeUpdate>(update =>
                {
                    if (_serverCheckCancellation == cts && !cts.IsCancellationRequested) ServerChecks.UpdateProbe(update, 0);
                });
                var report = await Task.Run(async () =>
                {
                    var context = ExperimentalStrategyScan.CheckContext();
                    var result = await ServerDiagnostics.CheckAsync(context, progress.Report, cts.Token, quick:quick);
                    if (context != ExperimentalStrategyScan.CheckContext()) return result with { Context = "" };
                    return result;
                });
                if (ExtraRestartNoticeBorder.Visibility == Visibility.Visible)
                    report = report with { Context = "" };
                cts.Token.ThrowIfCancellationRequested();
                await RecordDiagnosticAsync(report, strategy, false);
            }
            else if (previous != null)
            {
                var status = new Progress<string>(s => { if (_serverCheckCancellation == cts) ServerChecks.SetStatus(s); });
                var steps = new Progress<(int Done, int Total)>(p =>
                {
                    if (_serverCheckCancellation == cts) ServerChecks.EstimateProgress(p.Done, p.Total);
                });
                var full = new Progress<(int Phase, bool After, ProbeUpdate? Update)>(p =>
                {
                    if (_serverCheckCancellation != cts || cts.IsCancellationRequested) return;
                    if (p.Update is { } update) ServerChecks.UpdateProbe(update, p.Phase);
                    else ServerChecks.BeginFullCheck(p.After, p.Phase);
                });
                var outcome = await Task.Run(() => ExperimentalStrategyScan.OptimizeSteamAsync(previous, status, cts.Token, undo, steps, full));
                if (outcome.Applied)
                {
                    UpdateSteamUi(outcome.Mode);
                    ZapretTrafficMatcher.Invalidate();
                    if (undo) AppendLog("Возвращены настройки до оптимизации.", "ok");
                    else AppendLog($"Связь с серверами · {strategy} · Steam {SteamRules.Label(outcome.Mode)} · {outcome.Before} → {outcome.Report.Passed}", "ok");
                }
                var refreshed = await Task.Run(() => ExperimentalStrategyScan.CheckContext());
                if (undo)
                {
                    _liveReport = null;
                    ShowDiagnostic(_selectedReport,"Прежние настройки восстановлены. Запустите проверку, чтобы обновить результаты.");
                    return;
                }
                ServiceDebugLog.Write("steam", outcome.Applied
                    ? $"Подбор применён · {outcome.Before} → {outcome.Report.Passed} из {outcome.Report.Scored}"
                    : $"Подбор без изменений: {outcome.UnchangedReason}");
                await RecordDiagnosticAsync(outcome.Report with { Context = refreshed == outcome.Report.Context ? refreshed : "" }, strategy, true,
                    outcome.Applied ? $"Правила сохранены для этой сети и стратегии. Steam · {SteamRules.Label(outcome.Mode)}."
                        : outcome.Report.CanCompareCloud ? "Подробности проверки Cloud — в разделе «Результаты подбора». Настройки не изменены."
                        : "Чтобы обновить результаты, нажмите «Проверить заново».",
                    outcome.Applied ? outcome.Report.Passed - outcome.Before : 0, outcome.Baseline, outcome.UnchangedReason, outcome.Trials);
            }
        }
        catch (OperationCanceledException) when (cts.IsCancellationRequested)
        {
            ShowDiagnostic(_selectedReport, "Проверка отменена. Настройки не изменены.");
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("steam", ex.ToString());
            ShowDiagnostic(_selectedReport, ex.Message, readOnly:optimize);
        }
        finally
        {
            _serverCheckCancellation = _experimentalStrategyCancellation = null;
            if (optimize) UpdateActiveApps();
        }
    }
}
