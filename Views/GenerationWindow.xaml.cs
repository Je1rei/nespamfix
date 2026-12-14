using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Media.Animation;
using System.Windows.Threading;
using NetFix.Models;
using NetFix.Services;
using Button = System.Windows.Controls.Button;
using TextBlock = System.Windows.Controls.TextBlock;
using Scan = NetFix.Services.ExperimentalStrategyScan;
using Path = System.IO.Path;

namespace NetFix.Views;

public partial class GenerationWindow : Window
{
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromMilliseconds(250) };
    private GenerationSession? _session;
    private CancellationTokenSource? _stop;
    private int _minutes = 5;
    private Scan.Report? _report;
    private bool _closeAfterRestore;
    internal string? ApplyFile { get; private set; }
    internal Scan.Report? Diagnosis { get; private set; }
    internal string? ShowList { get; private set; }

    internal GenerationWindow()
    {
        InitializeComponent();
        _timer.Tick += (_, _) => Tick();
        Choose(5);
        ShowSetup();
    }

    private static Visibility VisibleIf(bool show) => show ? Visibility.Visible : Visibility.Collapsed;

    private void ShowSetup()
    {
        Heading.Text = "Автогенерация 2.0";
        Setup.Visibility = Visibility.Visible;
        RunPanel.Visibility = PauseBtn.Visibility = ExportBtn.Visibility = ReportBtn.Visibility = ListBtn.Visibility = DiagnosisBtn.Visibility = Visibility.Collapsed;
        var mode = SteamRules.GetMode(ZapretPaths.RootV2);
        var count = Scan.VisibleCount(mode);
        Info.Text = $"Zapret 2   ·   Steam {SteamRules.Label(mode)}   ·   {count} {(count == 21 ? "проверка" : "проверок")} за замер";
        Hint.Text = "На время проверки Zapret приостановится. При паузе или завершении поиска вернём исходную стратегию.";
        StartBtn.Content = "Начать";
        _session = null;
        _report = null;
    }

    private void Header_Drag(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        if (e.ButtonState == System.Windows.Input.MouseButtonState.Pressed) DragMove();
    }

    private void Mode_Click(object sender, RoutedEventArgs e) => Choose(int.Parse((string)((Button)sender).Tag));
    private void Choose(int minutes)
    {
        _minutes = minutes;
        foreach (var b in Modes.Children.OfType<Button>())
        {
            bool selected = (string)b.Tag == minutes.ToString();
            b.SetResourceReference(ForegroundProperty, selected ? "BrushOnPrimary" : "BrushTextSecondary");
            if (!selected) continue;
            int column = Grid.GetColumn(b);
            double offset = (Grid.GetColumn(Thumb) - column) * Thumb.ActualWidth + Shift.X;
            Grid.SetColumn(Thumb, column);
            if (IsLoaded)
                Shift.BeginAnimation(System.Windows.Media.TranslateTransform.XProperty,
                    new DoubleAnimation(offset, 0, TimeSpan.FromMilliseconds(190)) { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut } });
        }
        ModeNote.Text = minutes switch
        {
            1 => "Быстрый поиск. Остановимся, когда один вариант пройдёт все проверки дважды.",
            5 => "Стандартный поиск. Найдём до трёх стратегий и проверим каждую повторно.",
            15 => "Глубокий поиск. Сравним все доступные варианты в пределах 15 минут и выберем три лучших.",
            _ => "Без ограничения по времени. Поиск завершится, когда вы его остановите или закончатся уникальные варианты."
        };
    }

    private void Tick()
    {
        if (_session is not { } s) return;
        ClockLabel.Text = s.Active.Elapsed.ToString(@"mm\:ss") + (s.Minutes == 0 ? "  /  ∞" : $"  /  {s.Minutes:00}:00");
        Progress.IsIndeterminate = s.Minutes == 0 && _stop != null;
        Progress.Value = s.Finished ? 100 : s.Minutes == 0 ? 0 : Math.Min(100, 100 * s.Active.Elapsed.TotalMinutes / s.Minutes);
    }

    private void Start_Click(object sender, RoutedEventArgs e)
    {
        if (_stop != null) { RequestStop(false); return; }
        if (_session != null) { ShowSetup(); return; }
        _session = new(_minutes, MemoryToggle.IsChecked == true);
        _ = SearchAsync(_session);
    }

    private void Pause_Click(object sender, RoutedEventArgs e)
    {
        if (_stop != null) RequestStop(true);
        else if (_session is { Paused: true } s) _ = SearchAsync(s);
    }

    private void RequestStop(bool pause)
    {
        if (_session == null || _stop == null) return;
        _session.PauseRequested = pause;
        Status.Text = "Завершаем замер и возвращаем исходную службу…";
        StartBtn.IsEnabled = PauseBtn.IsEnabled = false;
        _stop.Cancel();
    }

    private async Task SearchAsync(GenerationSession session)
    {
        using var cts = new CancellationTokenSource();
        _stop = cts;
        session.PauseRequested = false;
        Setup.Visibility = ExportBtn.Visibility = ReportBtn.Visibility = ListBtn.Visibility = DiagnosisBtn.Visibility = Visibility.Collapsed;
        RunPanel.Visibility = PauseBtn.Visibility = Visibility.Visible;
        HistoryBtn.IsEnabled = false;
        Heading.Text = "Идёт поиск";
        StartBtn.Content = "Остановить";
        PauseBtn.Content = "Пауза";
        CountLabel.Text = $"Проверено · {session.Results.Count}";
        Status.Text = "Проверяем подключение…";
        Hint.Text = "При остановке сохраним варианты, прошедшие две полные проверки.";
        RankRows.Children.Clear();
        RankTitle.Text = "ПОДТВЕРЖДЁННЫЕ СТРАТЕГИИ";
        RankTitle.Visibility = Visibility.Collapsed;
        session.Progress = new Progress<GenerationSession.Snapshot>(p =>
        {
            if (_stop != cts || cts.IsCancellationRequested) return;
            Status.Text = p.Status;
            CountLabel.Text = $"Проверено · {p.Count} из {p.Total}";
            RankRows.Children.Clear();
            RankTitle.Visibility = VisibleIf(p.Leaders.Length > 0);
            foreach (var leader in p.Leaders) Card(RankRows, leader.Name, leader.Score, null, null, true);
        });
        var progress = new Progress<string>(text => { if (_stop == cts && !cts.IsCancellationRequested) Status.Text = text; });
        Tick();
        _timer.Start();
        try
        {
            _report = await Scan.RunSessionAsync(session, ZapretPaths.ActiveServiceBat, progress, cts.Token);
            Present(session, _report);
        }
        catch (Exception ex)
        {
            Heading.Text = "Поиск прерван";
            Hint.Text = ex is OperationCanceledException ? "Проверка остановлена." : ex.Message;
            Status.Text = "Новые результаты не получены.";
            StartBtn.Content = "К настройкам";
            PauseBtn.Visibility = Visibility.Collapsed;
        }
        finally
        {
            _timer.Stop();
            session.Progress = null;
            _stop = null;
            Tick();
            HistoryBtn.IsEnabled = StartBtn.IsEnabled = PauseBtn.IsEnabled = true;
            if (_closeAfterRestore && _report?.Restored == true) Close();
            _closeAfterRestore = false;
        }
    }

    private void Present(GenerationSession s, Scan.Report report)
    {
        Heading.Text = !report.Restored ? "Проверьте Zapret" : s.Paused ? "Поиск на паузе" :
            report.Cancelled ? "Поиск остановлен" : "Результаты поиска";
        CountLabel.Text = $"Проверено · {s.Results.Count}   /   Подтверждено · {s.Confirmed.Count}";
        Status.Text = report.Summary;
        if (report.Restored && !report.Cancelled && report.Summary.StartsWith("Подтверждено стратегий: ", StringComparison.Ordinal))
            Status.Text = $"Проверка завершена. Steam {SteamRules.Label(s.Mode)}." +
                (s.Skipped > 0 ? $" Пропущено по истории: {s.Skipped}." : "");
        PauseBtn.Visibility = VisibleIf(s.Paused);
        PauseBtn.Content = "Продолжить";
        StartBtn.Content = "Новый поиск";
        ReportBtn.Visibility = Visibility.Visible;
        DiagnosisBtn.Visibility = VisibleIf(report.Restored && !s.Paused && s.Best.Length == 0);
        RankRows.Children.Clear();
        var top = s.Best;
        RankTitle.Visibility = VisibleIf(top.Length > 0 || s.Results.Count > 0);
        RankTitle.Text = top.Length > 0 ? "ПОДТВЕРЖДЁННЫЕ СТРАТЕГИИ" : "ЛУЧШИЕ ЗАМЕРЫ";
        foreach (var m in top)
        {
            string? file = report.Restored ? m.Installed : null;
            Card(RankRows, GenerationSession.ShortTitle(m.Candidate.Name), m.Error ?? $"{m.Repeat.DisplayPassed}/{m.Repeat.DisplayExpected}   ·   2 из 2 замеров   ·   {m.Latency:F0} мс",
                file == null ? null : "Применить", () => { ApplyFile = file; Close(); }, success: file != null);
        }
        if (top.Length == 0)
            foreach (var a in report.Candidates.Take(3))
                Card(RankRows, a.Name, a.Failure ?? $"{a.DisplayPassed}/{a.DisplayExpected}   ·   результат не подтверждён", null, null);
        ListBtn.Visibility = ExportBtn.Visibility = VisibleIf(report.Restored && top.Any(m => m.Installed != null));
        Hint.Text = !report.Restored ? "Проверьте журнал работы перед следующим запуском."
            : s.Paused ? "Можно продолжить в этом окне. Время на паузе не входит в лимит."
            : top.Any(m => m.Error != null) ? "Сохранить удалось только стратегии с кнопкой «Применить»."
            : top.Length > 0 ? "Стратегии добавлены в список. Для сравнения взяли большую из двух медианных задержек."
            : "Для повторной проверки всех вариантов выключите учёт истории.";
    }

    private void Card(StackPanel host, string title, string body, string? action, Action? clicked, bool success = false)
    {
        var row = new DockPanel();
        if (action != null)
        {
            var button = new Button { Style = (Style)FindResource("OutlinePillButton"), Content = action, Margin = new Thickness(10,0,0,0) };
            button.Click += (_, _) => clicked?.Invoke();
            DockPanel.SetDock(button, Dock.Right);
            row.Children.Add(button);
        }
        var label = new StackPanel();
        label.Children.Add(new TextBlock { Text = title, FontSize = 14, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
        var detail = new TextBlock { Text = body, Style = (Style)FindResource("Note"), Margin = new Thickness(0,3,0,0) };
        if (success) detail.SetResourceReference(TextBlock.ForegroundProperty, "BrushSuccess");
        label.Children.Add(detail);
        row.Children.Add(label);
        host.Children.Add(new Border { Style = (Style)FindResource("Card"), Child = row });
    }

    private void History_Click(object sender, RoutedEventArgs e)
    {
        bool open = HistoryPanel.Visibility != Visibility.Visible;
        HistoryBtn.Content = open ? "Назад" : "История";
        Heading.Text = open ? "История поиска" : _session == null ? "Автогенерация 2.0" :
            _session.Paused ? "Поиск на паузе" : "Результаты поиска";
        HistoryPanel.Visibility = VisibleIf(open);
        Setup.Visibility = VisibleIf(!open && _session == null);
        RunPanel.Visibility = VisibleIf(!open && _session != null);
        Hint.Visibility = Footer.Visibility = VisibleIf(!open);
        if (!open) return;
        HistoryRows.Children.Clear();
        foreach (var h in GenerationSession.LoadHistory())
        {
            var winner = h.Results.Where(x => x.Confirmed).OrderBy(x => x.Ping).FirstOrDefault();
            var description = $"{h.State} · Проверено {h.Results.Length} · Steam {SteamRules.Label(h.Mode)}";
            if (winner != null) description += $"\n{GenerationSession.ShortTitle(winner.Name)} · {winner.Passed}/{winner.Total}";
            Card(HistoryRows, $"{h.Started.ToLocalTime():dd.MM.yyyy   HH:mm}    ·    {(h.Minutes == 0 ? "Без лимита" : h.Minutes + " мин")}",
                description, "Отчёт", () => OpenReport(Path.Combine(GenerationSession.Folder, h.Report)));
        }
        if (HistoryRows.Children.Count == 0)
            Card(HistoryRows, "Проверок пока нет", "Здесь появятся последние 30 запусков автогенерации.", null, null);
    }

    private void List_Click(object sender, RoutedEventArgs e)
    {
        ShowList = _session?.Best.FirstOrDefault(m => m.Installed != null)?.Installed;
        Close();
    }

    private void Export_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            var matches = _session!.Best.Where(m => m.Installed != null).ToArray();
            var configs = matches.Select(m => new ZapretConfig { Name = m.Installed!, CustomName = m.Candidate.Name, IsGenerated = true }).ToArray();
            var picker = new StrategyPreviewWindow(configs, configs[0].Name) { Owner = this };
            if (picker.ShowDialog() != true) return;
            var dialog = new Microsoft.Win32.SaveFileDialog { Filter = "Стратегии Nespamfix (*.nespam)|*.nespam", DefaultExt = ".nespam",
                AddExtension = true, FileName = "Nespamfix-Auto.nespam" };
            if (dialog.ShowDialog(this) != true) return;
            if (!Path.GetExtension(dialog.FileName).Equals(".nespam", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Укажите расширение .nespam.");
            var bytes = StrategyShare.EncodeMany(picker.Exports.Select(c => StrategyShare.Export(ZapretPaths.RootV2, 2, c)).ToArray());
            var temporary = dialog.FileName + $".{Guid.NewGuid():N}.tmp";
            try
            {
                File.WriteAllBytes(temporary, bytes);
                File.Move(temporary, dialog.FileName, overwrite: true);
            }
            finally { File.Delete(temporary); }
            Hint.Text = "Стратегии сохранены в " + Path.GetFileName(dialog.FileName);
        }
        catch (Exception ex) { Hint.Text = ex.Message; }
    }

    private void OpenReport(string path)
    {
        try
        {
            if (!File.Exists(path)) throw new FileNotFoundException("Отчёт больше не доступен.");
            Process.Start(new ProcessStartInfo(path) { UseShellExecute = true })?.Dispose();
        }
        catch (Exception ex) { System.Windows.MessageBox.Show(this, ex.Message, "Отчёт"); }
    }
    private void Report_Click(object sender, RoutedEventArgs e) => OpenReport(_report!.ReportPath);
    private void Diagnosis_Click(object sender, RoutedEventArgs e) { Diagnosis = _report; Close(); }
    private void Close_Click(object sender, RoutedEventArgs e) => Close();
    private void Window_Closing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        if (_stop == null) return;
        e.Cancel = true;
        _closeAfterRestore = true;
        RequestStop(false);
    }
}
