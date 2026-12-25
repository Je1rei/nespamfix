using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using NetFix.Services;
using Button = System.Windows.Controls.Button;
using Path = System.Windows.Shapes.Path;
using UserControl = System.Windows.Controls.UserControl;
using HorizontalAlignment = System.Windows.HorizontalAlignment;

namespace NetFix.Views;

public partial class ServerCheckView : UserControl
{
    internal event Action<bool>? Navigate;
    internal event Action<bool>? Run;
    internal event Action? Cancel;
    internal event Action? EnableTgRequested;
    private bool _tgRunning = true, _tgBusy;
    private bool? _fullPhase;
    internal ServerReport? Report { get; private set; }
    private bool busy, optimize;
    private int _unstable;
    private void ShowStability(int count)
    {
        _unstable = count;
        Stability.Visibility = count > 0 ? Visibility.Visible : Visibility.Collapsed;
        Stability.Text = count > 0 ? $"≈ Нестабильно {count}  ·  Успешна одна из двух попыток" : "";
    }

    internal bool Quick { get; private set; } = true;
    internal event Action? Restore;
    private int Total => Quick ? DiagnosticTargets.Quick.Count : ServerDiagnostics.Count;
    public ServerCheckView()
    {
        InitializeComponent();
        _clock.Tick += (_, _) => UpdateClock();
        RefreshTabs();
        SizeChanged += (_,_) => ResizeResults();
    }
    private void Quick_Click(object sender,RoutedEventArgs e) => SelectMode(true);
    private void Full_Click(object sender,RoutedEventArgs e) => SelectMode(false);
    private void Undo_Click(object sender,RoutedEventArgs e) { if (!busy) Restore?.Invoke(); }
    private void SelectMode(bool quick)
    {
        if (busy || Quick == quick) return;
        Quick = quick;
        RefreshTabs();
        Selected?.Invoke(_history.FirstOrDefault(entry => entry.Quick == quick));
    }
    private void RefreshTabs()
    {
        QuickTab.Content = $"Быстрая  ·  {DiagnosticTargets.Quick.Count}";
        FullTab.Content = $"Полная  ·  {ServerDiagnostics.Count}";
        QuickTab.Style = (Style)FindResource(Quick ? "PillButton" : "OutlinePillButton");
        FullTab.Style = (Style)FindResource(Quick ? "OutlinePillButton" : "PillButton");
        QuickTab.IsEnabled = FullTab.IsEnabled = !busy;
    }
    private void ResizeResults()
    {
        HistoryCaption.Visibility = ActualWidth >= 465 ? Visibility.Visible : Visibility.Collapsed;
        bool narrow = ActualWidth < 575 || (ActualWidth < 710 && Undo.Visibility == Visibility.Visible);
        Grid.SetRow(TrialButtons, narrow ? 1 : 0);
        Grid.SetColumn(TrialButtons, narrow ? 0 : 1);
        TrialButtons.Margin = narrow ? new Thickness(0, 6, 0, 0) : new Thickness(8, 0, 0, 0);
        bool wide = ActualWidth >= 646;
        SiteColumn.Width = wide ? new GridLength(1,GridUnitType.Star) : new GridLength(0);
        Grid.SetColumn(SiteBlock,wide?1:0);
        Grid.SetRow(SiteBlock,wide?0:1);
        SteamBlock.Margin = new Thickness(0,0,wide?7:0,0);
        SiteBlock.Margin = new Thickness(wide?7:0,0,0,0);
        SpeedPanel.Visibility = wide && SpeedValue.Text.Length>0 ? Visibility.Visible : Visibility.Collapsed;
    }
    internal void ShowUndo(bool available)
    {
        Undo.Visibility = available ? Visibility.Visible : Visibility.Collapsed;
        ResizeResults();
        RefreshActions();
    }
    internal void UpdateTg(bool running, bool switching)
    {
        if (_tgRunning == running && _tgBusy == switching) return;
        _tgRunning = running;
        _tgBusy = switching;
        RefreshActions();
    }

    private void RefreshActions()
    {
        bool hasReport = !busy && Report != null;
        TrialButtons.Visibility = hasReport || (!busy && !_tgRunning) ? Visibility.Visible : Visibility.Collapsed;
        Trial.Visibility = hasReport ? Visibility.Visible : Visibility.Collapsed;
        Trial.IsEnabled = optimize && !_tgBusy;
        Undo.IsEnabled = !_tgBusy;
        EnableTg.Visibility = !_tgRunning && !busy ? Visibility.Visible : Visibility.Collapsed;
        EnableTg.IsEnabled = !_tgBusy;
        EnableTg.Content = _tgBusy ? "Включаем…" : "Включить TGWS";
        Action.IsEnabled = busy || !_tgBusy;
        Action.Style = (Style)FindResource(hasReport && optimize ? "OutlinePillButton" : "PillButton");
    }

    private void EnableTg_Click(object sender, RoutedEventArgs e)
    {
        if (!busy && !_tgRunning && !_tgBusy) EnableTgRequested?.Invoke();
    }

    internal void TgNotice(string text) => Notice.Text = text;

    private void Trial_Click(object sender, RoutedEventArgs e)
    {
        if (!busy && !_tgBusy && optimize) Run?.Invoke(true);
    }
    private void Back_Click(object sender, RoutedEventArgs e)
    {
        if (HistoryPanel.Visibility == Visibility.Visible) ShowHistory(false);
        else Navigate?.Invoke(false);
    }
    private void Close_Click(object sender, RoutedEventArgs e) => Navigate?.Invoke(true);
    private void Action_Click(object sender, RoutedEventArgs e)
    {
        if (busy) Cancel?.Invoke();
        else Run?.Invoke(false);
    }

    private void Ring(double value, string color, string text)
    {
        Percent.Text = text;
        Arc.SetResourceReference(ShapeStroke, color);
        var radians = Math.Min(0.99999, value) * Math.PI * 2;
        var end = new System.Windows.Point(26 + 24 * Math.Sin(radians), 26 - 24 * Math.Cos(radians));
        Arc.Data = value <= 0 ? null : new PathGeometry([new PathFigure(new System.Windows.Point(26,2),
            [new ArcSegment(end, new System.Windows.Size(24,24),0,value > .5,SweepDirection.Clockwise,true)],false)]);
    }
    private static readonly DependencyProperty ShapeStroke = System.Windows.Shapes.Shape.StrokeProperty;

    internal void Begin(bool tuning)
    {
        ShowHistory(false);
        busy = true;
        HistoryButton.IsEnabled = false;
        StartClock(tuning);
        ShowStability(0);
        RefreshTabs();
        ShowUndo(false);
        SpeedValue.Text = "";
        ResizeResults();
        ResultsPanel.Visibility = Visibility.Visible;
        Loading.Visibility = Visibility.Collapsed;
        Action.Content = "Отменить";
        TrialLog.Visibility = Visibility.Collapsed;
        OutcomeReason.Visibility = Visibility.Collapsed;
        Comparison.Visibility = Visibility.Collapsed;
        _fullPhase = null;
        _probePhase = 0;
        Headline.Text = tuning ? "Подбираем правила" : "Проверяем соединение";
        Summary.Text = tuning ? "Запускаем проверку" : $"Проверено 0 из {Total}  ·  Успешно 0";
        Notice.Text = tuning ? "Если результат не улучшится, вернём прежние настройки." : "Проверяем публичные адреса. Настройки не меняются.";
        Progress.Visibility = Visibility.Visible;
        Progress.IsIndeterminate = tuning;
        Progress.Maximum = Total;
        Progress.Value = 0;
        if (!tuning)
        {
            StartProbes(Quick);
            Ring(0, "BrushTextSecondary", "0%");
        }
        Scroll.ScrollToTop();
    }

    internal void SetProgress(int count)
    {
        if (!busy || count < Progress.Value) return;
        Progress.Value = Math.Min(count, Total);
        if (!_tuning) EstimateProgress(count, Total);
        Summary.Text = Quick ? $"Проверено {count} из {Total}  ·  Успешно {_passed}" :
            $"Проверено {count} из {Total}  ·  Основных пройдено {_passed}/{Total - _optionalTotal}";
        Ring(count / Progress.Maximum, "BrushSuccess", $"{count / Progress.Maximum:P0}".Replace(" ", ""));
    }
    internal void SetStatus(string message)
    {
        if (!busy) return;
        _fullPhase = null;
        CurrentProbe.Visibility = Visibility.Collapsed;
        Progress.IsIndeterminate = true;
        Summary.Text = message;
    }

    internal void SetFullProgress(bool after, int done)
    {
        if (!busy || !_tuning) return;
        if (_fullPhase != after)
        {
            _fullPhase = after;
            Progress.Maximum = ServerDiagnostics.Count;
            Progress.Value = 0;
            Progress.IsIndeterminate = false;
        }
        if (done < Progress.Value) return;
        Progress.Value = done;
        Summary.Text = $"Проверка {(after ? "после" : "до")} подбора · {done} из {ServerDiagnostics.Count}  ·  Основных пройдено {_passed}/{ServerDiagnostics.Count - _optionalTotal}";
        Ring(done / Progress.Maximum, "BrushSuccess", $"{done / Progress.Maximum:P0}".Replace(" ", ""));
    }

    private void ShowChanges(ServerReport report, HashSet<string> before)
    {
        int total = report.Scored;
        int recovered = report.Results.Count(r => !r.Optional && r.Ok && !before.Contains(r.Key));
        int lost = report.Results.Count(r => !r.Optional && !r.Ok && before.Contains(r.Key));
        int delta = recovered - lost;
        BeforeScore.Text = $"До {before.Count}/{total}";
        AfterScore.Text = $"После {report.Passed}/{total}  ({delta:+0;−0;0})";
        BeforeScore.SetResourceReference(ForegroundProperty, delta > 0 ? "BrushDanger" : delta < 0 ? "BrushSuccess" : "BrushTextPrimary");
        AfterScore.SetResourceReference(ForegroundProperty, delta > 0 ? "BrushSuccess" : delta < 0 ? "BrushDanger" : "BrushTextPrimary");
        Recovered.Text = $"Улучшений {recovered}";
        Lost.Text = $"Ухудшений {lost}";
        Unchanged.Text = $"Без изменений {total - recovered - lost}";
        Recovered.SetResourceReference(ForegroundProperty, recovered > 0 ? "BrushSuccess" : "BrushTextSecondary");
        Lost.SetResourceReference(ForegroundProperty, lost > 0 ? "BrushDanger" : "BrushTextSecondary");
        Comparison.Visibility = Visibility.Visible;
    }

    internal void Display(ServerReport? report, string strategy, string? message = null, int gained = 0,
        string[]? passedBefore = null)
    {
        Comparison.Visibility = Visibility.Collapsed;
        OutcomeReason.Visibility = Visibility.Collapsed;
        TrialLog.Visibility = Visibility.Collapsed;
        TrialItems.ItemsSource = null;
        _clock.Stop();
        _elapsed.Stop();
        Timing.Visibility = Visibility.Collapsed;
        busy = false;
        _probes.Clear();
        CurrentProbe.Visibility = Visibility.Collapsed;
        HistoryButton.IsEnabled = _history.Length > 0;
        if (report != null) Quick = report.Quick;
        RefreshTabs();
        SpeedValue.Text = report?.Results.FirstOrDefault(r=>r.Key=="site:"+DiagnosticTargets.Speed && r.Ok)?.Detail.Split(" · ")[0] ?? "";
        ResizeResults();
        ResultsPanel.Visibility = report == null ? Visibility.Collapsed : Visibility.Visible;
        Loading.Visibility = report == null ? Visibility.Visible : Visibility.Collapsed;
        Report = report;
        ShowStability(report?.Results.Count(r => r.Unstable && !r.Optional) ?? 0);
        Progress.Visibility = Visibility.Collapsed;
        SteamRows.Children.Clear();
        SiteRows.Children.Clear();
        OptionalRows.Children.Clear();
        OptionalBlock.Visibility = Visibility.Collapsed;
        optimize = report is { Complete: true, Context.Length: > 0 } && (report.Quick || report.CanRunTrials);
        ShowUndo(report != null && ExperimentalStrategyScan.CanUndo(report.Context));

        Action.Content = report == null ? "Проверить" : "Проверить заново";
        if (report == null)
        {
            Ring(0,"BrushTextSecondary","—");
            Headline.Text = _history.Length == 0 ? "Проверка соединения" :
                Quick ? "Быстрой проверки ещё не было" : "Полной проверки ещё не было";
            Summary.Text = $"Всего проверок — {Total}";
            SteamCount.Text = SiteCount.Text = "";
            Notice.Text = message ?? "Проверка не меняет настройки.";
            return;
        }
        var rows = report.Results;
        int failed = report.Scored - report.Passed;
        var value = (double)report.Passed / Math.Max(1, report.Scored);
        Ring(value, failed == 0 ? "BrushSuccess" : "BrushWarning", $"{Math.Round(value*100)}%");
        Headline.Text = !report.Complete ? "Проверка не завершена" : gained > 0 ? "Настройки применены" :
            failed == 0 ? report.Quick ? "Все проверки пройдены" : "Все основные проверки пройдены" : $"Пройдено {report.Passed} из {report.Scored}";
        Summary.Text = $"{strategy}  ·  {report.Time.LocalDateTime:dd.MM.yyyy HH:mm}";
        bool IsSteam(ServerResult r) => r.Steam;
        var before = !report.Quick && rows.All(r => r.Measured) ? passedBefore?.ToHashSet(StringComparer.Ordinal) : null;
        if (before != null && !before.IsSubsetOf(rows.Select(r => r.Key))) before = null;
        var optional = rows.Where(r => r.Optional).ToArray();
        before?.ExceptWith(optional.Select(r => r.Key));
        if (before != null) ShowChanges(report, before);
        Fill(SteamRows, SteamCount, rows.Where(IsSteam).ToArray(), before);
        Fill(SiteRows, SiteCount, rows.Where(r => !IsSteam(r) && !r.Optional).ToArray(), before);
        if (optional.Length > 0)
        {
            OptionalBlock.Visibility = Visibility.Visible;
            Fill(OptionalRows, OptionalCount, optional, null);
            OptionalHint.Text = optional.Any(r => !r.Ok)
                ? "Не влияют на оценку. Если сервис недоступен, попробуйте подключиться через VPN."
                : "Не влияют на оценку и подбор стратегии.";
        }
        Notice.Text = message ?? (!report.Complete ? "Часть проверок не завершилась. Запустите проверку снова." : optimize
            ? report.Quick || report.CanOptimize ? "Проверим все серверы до и после подбора. Связь может ненадолго прерваться."
                : "Сохраним первый вариант Cloud после двух успешных раундов и полной проверки. Связь может ненадолго прерваться."
            : report.CanRunTrials || report.Quick ? "Для подбора запустите обычную стратегию Zapret 2 и примените настройки."
            : _unstable > 0 ? "Раскройте группу с отметкой ≈, чтобы сравнить обе попытки. Нестабильные адреса не запускают подбор."
            : failed > 0 ? "Раскройте группу с ошибкой. Для этих адресов нет автоматического подбора."
            : "Основные проверки пройдены. Нажмите на группу, чтобы увидеть подробности.");
        Scroll.ScrollToTop();
    }

    private static void AddChangeBadge(DockPanel grid, int count, bool improved)
    {
        if (count == 0) return;
        var label = new TextBlock
        {
            Text = improved ? $"+{count}" : $"−{count}", FontWeight = FontWeights.SemiBold, FontSize = 12,
            Margin = new Thickness(6,1,6,1), HorizontalAlignment = HorizontalAlignment.Center
        };
        var color = improved ? "BrushSuccess" : "BrushDanger";
        label.SetResourceReference(ForegroundProperty, color);
        var tint = new Border { CornerRadius = new CornerRadius(6), Opacity = .15 };
        tint.SetResourceReference(Border.BackgroundProperty, color);
        var badge = new Grid { Margin = new Thickness(4,0,4,0), VerticalAlignment = VerticalAlignment.Center };
        badge.Children.Add(tint);
        badge.Children.Add(label);
        DockPanel.SetDock(badge, Dock.Right);
        grid.Children.Add(badge);
    }

    private (Button Row, DockPanel Grid, Path Icon, TextBlock Count, StackPanel Details) GroupHeader(
        string group, string score, string symbol, string color, string countColor, int worse = 0, int improved = 0)
    {
        var row = new Button { Style = (Style)FindResource("ServiceRowButton"), Height = 31,
            Padding = new Thickness(8,0,6,0), ToolTip = "Показать адреса и результаты" };
        var grid = new DockPanel();
        var icon = new Path { Width = 24, Height = 24, StrokeThickness = 2,
            Data = (Geometry)FindResource(symbol) };
        icon.SetResourceReference(ShapeStroke, color);
        grid.Children.Add(new Viewbox { Width = 16, Height = 16, Child = icon, Margin = new Thickness(0,0,9,0) });
        var arrow = new Path { Width=24, Height=24, StrokeThickness=2, Data=(Geometry)FindResource("LucideChevronRight") };
        arrow.SetResourceReference(ShapeStroke,"BrushTextSecondary");
        var chevron = new Viewbox { Width=14, Height=14, Child=arrow, Margin=new Thickness(7,0,0,0) };
        DockPanel.SetDock(chevron, Dock.Right);
        grid.Children.Add(chevron);
        var count = new TextBlock { Text=score, FontSize=12, VerticalAlignment=VerticalAlignment.Center };
        count.SetResourceReference(ForegroundProperty, countColor);
        DockPanel.SetDock(count,Dock.Right);
        grid.Children.Add(count);
        AddChangeBadge(grid, worse, false);
        AddChangeBadge(grid, improved, true);
        var title = new TextBlock { Text=group, FontSize=13, FontWeight=FontWeights.Medium,
            TextTrimming=TextTrimming.CharacterEllipsis, VerticalAlignment=VerticalAlignment.Center };
        title.SetResourceReference(ForegroundProperty,"BrushTextPrimary");
        grid.Children.Add(title);
        var details = new StackPanel { Visibility=Visibility.Collapsed, Margin=new Thickness(32,0,6,8) };
        row.Click += (_,_) =>
        {
            bool open = details.Visibility != Visibility.Visible;
            details.Visibility = open ? Visibility.Visible : Visibility.Collapsed;
            arrow.Data = (Geometry)FindResource(open ? "LucideChevronDown" : "LucideChevronRight");
            if (open) row.BringIntoView();
        };
        return (row, grid, icon, count, details);
    }

    private void Fill(StackPanel stack, TextBlock counter, ServerResult[] rows, HashSet<string>? before)
    {
        counter.Text = $"{rows.Count(r => r.Ok)} из {rows.Length}";
        bool Changed(ServerResult r) => before != null && before.Contains(r.Key) != r.Ok;
        foreach (var group in rows.GroupBy(GroupTitle).OrderByDescending(g => g.Any(Changed))
            .ThenByDescending(g => g.Count(r => !r.Ok)))
        {
            int ok = group.Count(r => r.Ok);
            int improved = group.Count(r => r.Ok && Changed(r));
            int worse = group.Count(r => !r.Ok && Changed(r));
            bool passed = ok == group.Count();
            var color = worse > 0 ? "BrushDanger" : passed ? "BrushSuccess" : "BrushWarning";
            var (row, grid, _, _, details) = GroupHeader(group.Key, $"{ok}/{group.Count()}",
                passed ? "LucideCircleCheck" : "LucideActivity", color, passed ? "BrushTextSecondary" : color, worse, improved);
            int mixed = group.Count(r => r.Unstable);
            if (mixed > 0)
            {
                var label = new TextBlock { Text = $"≈{mixed}", FontSize = 12, Margin = new Thickness(4,0,8,0),
                    VerticalAlignment = VerticalAlignment.Center, ToolTip = $"Нестабильно · {mixed}" };
                label.SetResourceReference(ForegroundProperty, "BrushWarning");
                DockPanel.SetDock(label, Dock.Right);
                grid.Children.Insert(grid.Children.Count - 1, label);
            }
            if (improved + worse > 0)
            {
                var layer = new Grid();
                var tint = new Border { Margin = new Thickness(-6,0,-4,0), CornerRadius = new CornerRadius(9), Opacity = .09 };
                tint.SetResourceReference(Border.BackgroundProperty, worse > 0 ? "BrushDanger" : "BrushSuccess");
                layer.Children.Add(tint);
                layer.Children.Add(grid);
                row.Height = 35;
                layer.Height = 31;
                row.Content = layer;
                row.ToolTip = $"{group.Key} · Улучшений {improved} · Ухудшений {worse}";
            }
            else row.Content = grid;
            if (group.Key is ServerDiagnostics.Games or ServerDiagnostics.SteamPages or "Голос и RTC" or "Telegram" or "Discord" or "YouTube" or "Загрузка игр и клиента" or "Отклик DNS" or "Облако и сохранения")
            {
                string hint = group.Key switch
                {
                    ServerDiagnostics.Games => "Проверяем связь с магазином, лаунчером, библиотекой и службами Epic без входа в аккаунт. Оверлей EOS проверяется отдельно.",
                    "Telegram" => "Запросы идут через локальный TGWS без входа в аккаунт. Прокси сам выбирает маршрут. Подбор Zapret к Telegram не применяется.",
                    "Голос и RTC" => "Тест STUN проверяет UDP. Голос и демонстрацию экрана можно подтвердить только в звонке.",
                    "Discord" => "Проверяем шлюз чата и медиа. Голос и показ экрана зависят также от UDP.",
                    "YouTube" => "Каждое превью загружаем дважды. Для видео проверяем HTTPS на сервере перенаправления. Сам ролик не запускаем.",
                    "Загрузка игр и клиента" => "Проверяем каталог серверов и манифест клиента без загрузки игр.",
                    "Отклик DNS" => "Сервер может не отвечать на ping и при этом обрабатывать DNS-запросы.",
                    "Облако и сохранения" => "Проверка AWS загружает 64 КБ из публичного файла Amazon. Она не проверяет синхронизацию игровых сохранений. Ответы облачных серверов показаны отдельно.",
                    _ => "Публичные страницы без входа. Сообщения и скриншоты не отправляются."
                };
                details.Children.Add(new TextBlock { Text=hint, Style=(Style)FindResource("Hint") });
            }
            foreach (var result in group.OrderByDescending(Changed).ThenBy(r => r.Ok))
            {
                var name = new TextBlock { Text=result.Label, TextWrapping=TextWrapping.Wrap, FontSize=12.5, FontWeight=FontWeights.SemiBold, Margin=new Thickness(0,6,0,1) };
                if (Changed(result))
                {
                    name.Text = (result.Ok ? "+  " : "−  ") + result.Label;
                    name.SetResourceReference(ForegroundProperty, result.Ok ? "BrushSuccess" : "BrushDanger");
                }
                else name.SetResourceReference(ForegroundProperty,result.Ok ? "BrushTextPrimary" : "BrushWarning");
                if (result.Unstable) name.Text += "  ·  Нестабильно";
                details.Children.Add(name);
                details.Children.Add(new TextBlock { Text=result.Host + "\n" + (!result.Measured ? "Проверка не завершена" : result.Detail), Style=(Style)FindResource("Hint") });
            }
            stack.Children.Add(row);
            stack.Children.Add(details);
        }
    }
}
