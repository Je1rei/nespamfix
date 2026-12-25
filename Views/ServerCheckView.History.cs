using System.Diagnostics;
using System.Windows;
using System.Windows.Threading;
using NetFix.Services;

namespace NetFix.Views;

public partial class ServerCheckView
{
    internal event Action<DiagnosticEntry?>? Selected;
    private readonly Stopwatch _elapsed = new();
    private readonly DispatcherTimer _clock = new() { Interval = TimeSpan.FromMilliseconds(250) };
    private DiagnosticEntry[] _history = [];
    private bool _tuning;
    private double _estimate;
    private double _prior;
    private double _lastAdvance;
    internal TimeSpan Elapsed => _elapsed.Elapsed;

    internal void SetHistory(DiagnosticEntry[] entries)
    {
        _history = entries;
        HistoryRows.ItemsSource = entries;
        HistoryButton.IsEnabled = !busy && entries.Length > 0;
    }

    private void History_Click(object sender, RoutedEventArgs e) =>
        ShowHistory(HistoryPanel.Visibility != Visibility.Visible);

    internal void ShowHistory(bool show)
    {
        if (busy) return;
        ReportPanel.Visibility = show ? Visibility.Collapsed : Visibility.Visible;
        HistoryPanel.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        HistoryButton.Visibility = show ? Visibility.Collapsed : Visibility.Visible;
        PageTitle.Text = show ? "История диагностик" : "Связь с серверами";
        if (show) HistoryScroll.ScrollToTop();
    }

    private void HistoryRow_Click(object sender, RoutedEventArgs e)
    {
        if (busy || sender is not FrameworkElement { DataContext: DiagnosticEntry entry }) return;
        ShowHistory(false);
        Selected?.Invoke(entry);
    }

    private static string ClockTime(double seconds) =>
        TimeSpan.FromSeconds(Math.Max(0, seconds)).ToString(seconds < 3600 ? @"mm\:ss" : @"h\:mm\:ss");

    private void ToggleTrials(object sender, RoutedEventArgs e) => ShowTrials(TrialItems.Visibility != Visibility.Visible);

    private void ShowTrials(bool show)
    {
        TrialItems.Visibility = show ? Visibility.Visible : Visibility.Collapsed;
        TrialArrow.Data = (System.Windows.Media.Geometry)FindResource(show ? "LucideChevronDown" : "LucideChevronRight");
    }

    internal void ShowOutcome(DiagnosticEntry entry)
    {
        Timing.Text = $"Затрачено {ClockTime(entry.Seconds)}";
        Timing.Visibility = Visibility.Visible;
        if (!entry.Quick && entry.Rows.Length < ServerDiagnostics.Count && entry.Rows.All(r => r.Measured))
            Headline.Text = $"Сохранённая проверка · {entry.Score}";
        if (!entry.Tuning) return;
        if (entry.Trials is { Length: > 0 } trials)
        {
            TrialLog.Visibility = Visibility.Visible;
            TrialCaption.Text = $"Результаты подбора · {trials.Length}";
            TrialItems.ItemsSource = trials;
            ShowTrials(false);
        }
        if (entry.Applied)
        {
            Headline.Text = "Настройки применены";
            return;
        }
        Headline.Text = "Подбор завершён без изменений";
        OutcomeReason.Text = entry.UnchangedReason ?? "Оставили прежние настройки. В этой записи причина не сохранена.";
        OutcomeReason.Visibility = Visibility.Visible;
        Summary.Text = $"{entry.Score}   ·   {entry.Strategy}   ·   {entry.Time.LocalDateTime:dd.MM.yyyy HH:mm}";
    }

    private void StartClock(bool tuning)
    {
        _tuning = tuning;
        // Seed the first estimate from VM timings, then use the last five runs of the same kind.
        _prior = _history.Where(h => h.Tuning == tuning && (tuning || h.Quick == Quick) && h.Seconds > 0)
            .Take(5).Select(h => (double)h.Seconds).DefaultIfEmpty(tuning ? 40 : Quick ? 13 : 25).Average();
        _estimate = _prior;
        _lastAdvance = 0;
        _elapsed.Restart();
        Timing.Visibility = Visibility.Visible;
        UpdateClock();
        _clock.Start();
    }

    private void UpdateClock()
    {
        double seconds = _elapsed.Elapsed.TotalSeconds;
        // A slow group may still be waiting for network timeouts after fast probes have finished.
        double delay = Math.Clamp(seconds - _lastAdvance - 2, 0, 8);
        double left = _estimate + delay - seconds;
        string remaining = left <= 0 ? "уточняем…" : $"≈ {ClockTime(Math.Ceiling(left))}";
        Timing.Text = $"Прошло {ClockTime(seconds)}   ·   Осталось {remaining}";
    }

    internal void EstimateProgress(int done, int count)
    {
        if (!busy || done < 1 || count <= 0) return;
        var elapsed = _elapsed.Elapsed.TotalSeconds;
        _lastAdvance = elapsed;
        if (elapsed < 1 || done == count) return;
        // Parallel probes finish in batches. Blend with recent runs of this type.
        double share = Math.Min(1, (double)done / count);
        double trend = elapsed / share;
        double weight = Math.Min(.5, elapsed / _prior * .65);
        var target = Math.Clamp((1 - weight) * _prior + weight * trend, .75 * _prior, 3 * _prior);
        _estimate = _estimate > 0 ? .65 * _estimate + .35 * target : target;
        UpdateClock();
    }
}
