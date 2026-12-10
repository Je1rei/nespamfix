using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using TextBlock = System.Windows.Controls.TextBlock;
using NetFix.Services;
using NetFix.Services.Vpn;

namespace NetFix;

public partial class MainWindow
{
    private CancellationTokenSource? _experimentalStrategyCancellation;

    private void ExperimentalStrategyScan_Click(object sender, RoutedEventArgs e)
    {
        if (IsBypassBusy || IsZapretSwitching || _repairBusy) return;
        if (_configWindow is not null)
        {
            ShowNotification("Автоподбор", "Сначала закройте окно проверки стратегий.", isError: true);
            return;
        }
        if (VpnRuntime.Instance.IsConnected)
        {
            ShowNotification("Автоподбор", "Отключите VPN, чтобы проверить соединение провайдера напрямую.", isError: true);
            return;
        }
        if (!ZapretPaths.IsInstalled(ZapretPaths.GenerationV2))
        {
            ShowNotification("Автоподбор", "Для этой проверки нужен установленный Zapret 2.", isError: true);
            return;
        }
        ShowDialogCard("Автоподбор стратегии",
            "Nespamfix сформирует варианты разделения обычного TCP-потока и сравнит их с прямым подключением. " +
            "Он повторит HTTPS-запросы к одним и тем же сайтам и сохранит локальный отчёт. " +
            "Если служба Zapret работает, она будет приостановлена на время проверки.",
            "LucideFlaskConical", DialogTone.Normal, "Начать", () => _ = RunExperimentalStrategyAsync());
    }

    private async Task RunExperimentalStrategyAsync()
    {
        if (IsBypassBusy || IsZapretSwitching || _repairBusy || _configWindow is not null) return;
        using var cancellation = new CancellationTokenSource();
        _experimentalStrategyCancellation = cancellation;
        ExperimentalStrategyScanButton.IsEnabled = false;
        var status = FaqText("Подготовка проверки…", 12.5, primary: false);
        status.TextWrapping = TextWrapping.Wrap;
        var progressBar = new System.Windows.Controls.ProgressBar { Height = 4, IsIndeterminate = true, Margin = new Thickness(0, 0, 0, 8) };
        progressBar.SetResourceReference(System.Windows.Controls.Control.ForegroundProperty, "BrushSuccess");
        var progress = new Progress<string>(message => status.Text = message);
        var details = new StackPanel { Children = { progressBar, status } };
        void Cancel() => cancellation.Cancel();
        ShowDialogCard("Проверяю стратегии", "Проверка идёт через текущий сетевой маршрут. Интернет может ненадолго прерываться.",
            "LucideFlaskConical", DialogTone.Normal, "Остановить", Cancel, secondaryText: null, onDismiss: Cancel, wideContent: details);
        try
        {
            var report = await ExperimentalStrategyScan.RunAsync(ZapretPaths.ServiceBatFor(ZapretPaths.GenerationV2), progress, cancellation.Token);
            if (Dispatcher.HasShutdownStarted) return;
            ShowExperimentalStrategyResult(report);
        }
        catch (OperationCanceledException)
        {
            if (!Dispatcher.HasShutdownStarted) CloseActiveDialog();
        }
        catch (Exception ex)
        {
            if (!Dispatcher.HasShutdownStarted)
                ShowDialogCard("Автоподбор прерван", ex.Message, "LucideTriangleAlert", DialogTone.Error,
                    "Закрыть", null, secondaryText: null);
        }
        finally
        {
            _experimentalStrategyCancellation = null;
            ExperimentalStrategyScanButton.IsEnabled = true;
            UpdateActiveApps();
        }
    }

    private void ShowExperimentalStrategyResult(ExperimentalStrategyScan.Report report)
    {
        var title = report.Cancelled ? "Проверка остановлена"
            : report.Winner is not null ? "Рекомендация автоподбора"
            : report.Baseline?.FullyPassed == true ? "Прямое соединение подходит" : "Рекомендации нет";
        var tone = !report.Restored ? DialogTone.Error
            : report.Cancelled ? DialogTone.Normal
            : report.Winner is not null || report.Baseline?.FullyPassed == true ? DialogTone.Success : DialogTone.Warning;
        var reportAction = () => Process.Start(new ProcessStartInfo(report.ReportPath) { UseShellExecute = true })?.Dispose();
        var resultContent = BuildExperimentalStrategyResult(report);
        bool canDiagnose = report.Restored && !report.Cancelled && (report.Baseline is not null || report.Candidates.Count > 0);
        string? diagnosisLabel = canDiagnose
            ? report.Winner is not null || report.Baseline?.FullyPassed == true ? "Не работает" : "Диагностика"
            : null;
        Action? diagnose = canDiagnose ? () => ShowExperimentalDiagnosisQuestion(report, []) : null;
        const double resultWidth = 520;
        if (report.WinnerStrategyPath is { Length: > 0 } winnerPath && File.Exists(winnerPath))
        {
            ShowDialogCard(title, report.Summary, "LucideFileText", tone, "Показать файл",
                () => ShowExperimentalStrategyFile(winnerPath), secondaryText: "Открыть отчёт", onSecondary: reportAction,
                linkText: diagnosisLabel, onLink: diagnose, wideContent: resultContent, width: resultWidth);
        }
        else
        {
            ShowDialogCard(title, report.Summary, "LucideFileText", tone, "Открыть отчёт", reportAction,
                secondaryText: "Закрыть", linkText: diagnosisLabel, onLink: diagnose,
                wideContent: resultContent, width: resultWidth);
        }
    }

    private UIElement BuildExperimentalStrategyResult(ExperimentalStrategyScan.Report report)
    {
        var body = new StackPanel();
        if (report.Baseline is not null || report.Candidates.Count > 0 || report.Confirmation.Count > 0)
        {
            var explanation = FaqText(
                "Сначала идут варианты, прошедшие все проверки. Затем учитываются число успешных запросов и медианное время до HTTP-заголовков. Рекомендацию нужно подтвердить повторным замером.",
                12, primary: false);
            explanation.Margin = new Thickness(0, 0, 0, 10);
            body.Children.Add(explanation);
        }

        var rows = new StackPanel();
        int expectedChecks = report.Baseline?.Checks.Count ?? 0;
        if (report.Baseline is { } baseline)
            rows.Children.Add(CreateExperimentalStrategyResultRow(baseline, expectedChecks, recommended: false));
        if (report.Candidates.Count > 0)
        {
            rows.Children.Add(FaqGroupHeader("ВАРИАНТЫ", first: true));
            foreach (var candidate in report.Candidates)
                rows.Children.Add(CreateExperimentalStrategyResultRow(candidate, expectedChecks, recommended: false));
        }
        if (report.Confirmation.Count > 0)
        {
            rows.Children.Add(FaqGroupHeader("ПОВТОРНАЯ ПРОВЕРКА"));
            foreach (var candidate in report.Confirmation)
                rows.Children.Add(CreateExperimentalStrategyResultRow(candidate, expectedChecks,
                    string.Equals(candidate.Name, report.Winner, StringComparison.Ordinal)));
        }
        if (rows.Children.Count > 0)
        {
            body.Children.Add(new ScrollViewer
            {
                Style = (Style)FindResource("GutterScrollViewer"),
                MaxHeight = Math.Clamp(ActualHeight - 306, 128, 330),
                VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
                Content = rows,
            });
        }
        return body;
    }

    private Border CreateExperimentalStrategyResultRow(ExperimentalStrategyScan.Attempt attempt, int expectedChecks, bool recommended)
    {
        var title = FaqText(attempt.Name, 13, primary: true);
        if (recommended)
            title.SetResourceReference(TextBlock.ForegroundProperty, "BrushSuccess");

        int total = Math.Max(attempt.Checks.Count, expectedChecks);
        string count = total > 0 ? $"{attempt.Passed}/{total}" : "Без замеров";
        var stats = FaqText(attempt.MedianMilliseconds is { } median ? $"{count} · {median:0.#} мс" : count, 12, primary: false);
        stats.Margin = new Thickness(12, 0, 0, 0);
        stats.TextWrapping = TextWrapping.NoWrap;
        DockPanel.SetDock(stats, Dock.Right);
        var header = new DockPanel { Children = { stats, title } };
        var row = new StackPanel { Children = { header } };
        if (attempt.Failure is { Length: > 0 } failure)
        {
            var label = FaqText(failure, 12, primary: false, top: 3);
            label.SetResourceReference(TextBlock.ForegroundProperty, "BrushDanger");
            row.Children.Add(label);
        }
        if (attempt.Checks.Count > 0)
        {
            var targets = attempt.Checks.GroupBy(check => check.Service).Select(group =>
            {
                var faults = string.Join(", ", group.Where(check => !check.Success).Select(check => check.Detail).Distinct());
                string text = $"{group.Key} {group.Count(check => check.Success)}/{group.Count()}";
                return faults.Length > 0 ? $"{text} · {faults}" : text;
            });
            row.Children.Add(FaqText(string.Join("\n", targets), 11.5, primary: false, top: 3));
        }
        if (recommended)
        {
            var label = FaqText("Рекомендация", 11.5, primary: true, top: 4);
            label.SetResourceReference(TextBlock.ForegroundProperty, "BrushSuccess");
            row.Children.Add(label);
        }
        var container = new Border
        {
            CornerRadius = new CornerRadius(10),
            BorderThickness = new Thickness(1),
            Padding = new Thickness(10, 7, 10, 7),
            Margin = new Thickness(0, 0, 0, 6),
            Child = row,
        };
        container.SetResourceReference(Border.BorderBrushProperty, recommended ? "BrushSuccess" : "BrushBorder");
        container.SetResourceReference(Border.BackgroundProperty, "BrushSurface");
        return container;
    }

    private static void ShowExperimentalStrategyFile(string path)
    {
        if (!File.Exists(path)) throw new FileNotFoundException("Сохранённый файл стратегии больше не найден.");
        var explorer = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "explorer.exe");
        var start = new ProcessStartInfo(explorer) { UseShellExecute = true };
        start.ArgumentList.Add("/select," + path);
        Process.Start(start)?.Dispose();
    }
}
