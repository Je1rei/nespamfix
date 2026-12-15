using System.ComponentModel;
using System.IO;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Input;
using NetFix.Services;
using C = System.Windows.Controls;
using static NetFix.Services.TgProxyConfig;

namespace NetFix.Views;

public partial class TgProxyWindow : Window
{
    readonly string _path;
    readonly Func<TgProxyConfig, JsonObject, bool, Task<TgProxyConfig>> _save;
    readonly Func<bool> _autostart;
    TgProxyConfig? _file;
    (JsonObject values, bool auto)? _undo;
    readonly Dictionary<string, Func<JsonNode?>> _get = [];
    readonly Dictionary<string, FrameworkElement> _controls = [];
    readonly string _historyPath;
    readonly TgProxyHistory _history;
    string _runKey = "", _activeKey = "";
    string[] _keys = [];
    bool _measuring;
    int _checking = -1;
    readonly List<TgProxyScore> _partial = [];
    List<TgProxyPreset> _presets = [];
    TgProxyScore[]? _scores;
    CancellationTokenSource? _work;
    bool _saving, _all, _dirty, _building, _confirm, _autoAtRead;
    string? _unsupported;
    const string RestartHint = "После сохранения включённый прокси перезапустится.";
    bool Busy => _saving || _work != null;

    internal TgProxyWindow(string path, string version, Func<bool> autostart, Func<TgProxyConfig, JsonObject, bool, Task<TgProxyConfig>> save, string? historyPath = null)
    {
        _path = path;
        _historyPath = historyPath ?? Path.Combine(ForkIdentity.DataRoot, "tgws-tests.json");
        _history = TgProxyHistory.Read(_historyPath);
        _save = save;
        _autostart = autostart;
        InitializeComponent();
        Height = Math.Min(Height, SystemParameters.WorkArea.Height - 20);
        VersionText.Text = version;
        Read();
        Activated += (_, _) =>
        {
            if (Busy || _file == null) return;
            try
            {
                if (_file.IsCurrent() && _autoAtRead == _autostart()) return;
                if (!_dirty) Read();
                else Message("Настройки изменились в TgWsProxy. «Загрузить заново» сбросит несохранённые правки.", true);
            }
            catch { Message("Не удалось проверить файл настроек.", true); }
        };
    }

    static Visibility ShowIf(bool value) => value ? Visibility.Visible : Visibility.Collapsed;
    void Message(string text, bool error = false)
    {
        Status.Text = text;
        Status.Visibility = ShowIf(!string.IsNullOrEmpty(text));
        Status.SetResourceReference(ForegroundProperty, error ? "BrushDanger" : "BrushTextSecondary");
    }

    void Failure(Exception ex)
    {
        Message(ex switch
        {
            InvalidDataException e => e.Message,
            FileNotFoundException or DirectoryNotFoundException => "Включите TgWsProxy в «Сервисах» хотя бы один раз, затем нажмите «Загрузить заново».",
            JsonException => "Не удалось прочитать формат настроек TgWsProxy. Файл оставлен без изменений.",
            UnauthorizedAccessException => "Нет доступа к файлу настроек TgWsProxy.",
            _ => "Операция не удалась. Проверьте настройки и повторите попытку."
        }, true);
    }

    void Read()
    {
        try
        {
            _file = TgProxyConfig.Read(_path);
            _undo = null;
            _scores = null;
            Populate(false);
            Message(_all ? RestartHint : "");
        }
        catch (Exception ex)
        {
            _all = true;
            _file = null;
            _undo = null;
            _dirty = false;
            Fields.Children.Clear();
            Presets.Children.Clear();
            Failure(ex);
        }
        Refresh();
    }

    void Populate(bool keepRoutes)
    {
        var o = _file!.Values;
        _dirty = _confirm = false;
        _autoAtRead = _autostart();
        SaveBtn.Content = "Сохранить";
        _building = true;
        try { BuildFields(o); }
        finally { _building = false; }
        _unsupported = Unsupported(o);
        var previous = keepRoutes ? _presets.FirstOrDefault()?.Direct : null;
        _presets = [];
        if (_unsupported == null)
        {
            try { _presets = TgProxyPreset.Create(o, previous); }
            catch (InvalidDataException ex) { _unsupported = ex.Message; }
        }
        _runKey = TgProxyHistory.RunKey(o, _presets);
        _activeKey = TgProxyHistory.RouteKey(o);
        _keys = _presets.Select(p => TgProxyHistory.RouteKey(p.Apply(o))).ToArray();
        DrawPresets();
    }

    void Refresh()
    {
        ReadBtn.Visibility = ShowIf(_all && !Busy);
        Tabs.IsEnabled = !Busy && _file != null;
        Quick.Visibility = ShowIf(!_all && _file != null);
        Fields.Visibility = ShowIf(_all);
        Presets.IsEnabled = Fields.IsEnabled = !Busy;
        UndoBtn.Visibility = ShowIf(!Busy && _undo != null);
        StopBtn.Visibility = ShowIf(_work != null);
        SaveBtn.Visibility = ShowIf(!Busy && _all && _file != null);
        SaveBtn.IsEnabled = _dirty;
        TestBtn.Visibility = ShowIf(_presets.Count > 0);
        TestBtn.IsEnabled = !Busy;
        TestBtn.Content = _checking >= 0 ? $"Проверка {_checking+1} из {_presets.Count}" : "Проверить все";
        LoadBtn.Visibility = ShowIf(!_measuring && !_all && _file != null);
        LoadBtn.IsEnabled = !Busy;
        QuickTab.SetResourceReference(ForegroundProperty, _all ? "BrushTextSecondary" : "BrushOnPrimary");
        AllTab.SetResourceReference(ForegroundProperty, _all ? "BrushOnPrimary" : "BrushTextSecondary");
        C.Grid.SetColumn(Thumb, _all ? 1 : 0);
    }

    void Header_Drag(object sender, MouseButtonEventArgs e)
    {
        if (e.ButtonState == MouseButtonState.Pressed) DragMove();
    }
    void Close_Click(object sender, RoutedEventArgs e) => Close();
    void Window_Closing(object? sender, CancelEventArgs e)
    {
        if (_saving) { e.Cancel = true; return; }
        _work?.Cancel();
    }
    void Read_Click(object sender, RoutedEventArgs e) { if (!Busy) Read(); }
    void Stop_Click(object sender, RoutedEventArgs e) => _work?.Cancel();
    void Tab_Click(object sender, RoutedEventArgs e)
    {
        _all = sender == AllTab;
        _confirm = false;
        SaveBtn.Content = "Сохранить";
        Refresh();
        Scroller.ScrollToTop();
        Message(_dirty ? "Остались несохранённые изменения во вкладке «Все настройки»." : _all ? RestartHint : "");
    }

    C.TextBlock Text(string text, bool heading = false)
    {
        var label = new C.TextBlock { Text = text, TextWrapping = TextWrapping.Wrap };
        if (heading)
        {
            label.FontWeight = FontWeights.SemiBold;
            label.FontSize = 14;
            label.SetResourceReference(ForegroundProperty, "BrushTextPrimary");
        }
        else label.Style = (Style)FindResource("Note");
        return label;
    }

    C.Button Button(string caption, RoutedEventHandler handler)
    {
        var b = new C.Button { Content = caption, Style = (Style)FindResource("OutlinePillButton"), MinWidth = 86 };
        b.Click += handler;
        return b;
    }

    C.StackPanel Card(C.StackPanel parent, string title, C.Button? action = null)
    {
        var body = new C.StackPanel();
        var row = new C.DockPanel();
        if (action != null)
        {
            action.Margin = new Thickness(8, 0, 0, 0);
            C.DockPanel.SetDock(action, C.Dock.Right);
            row.Children.Add(action);
        }
        var label = Text(title, true);
        label.VerticalAlignment = VerticalAlignment.Center;
        row.Children.Add(label);
        body.Children.Add(row);
        parent.Children.Add(new C.Border { Style = (Style)FindResource("Card"), Child = body });
        return body;
    }

    static string When(DateTimeOffset at) => at.ToLocalTime().ToString("dd.MM.yyyy в HH:mm");

    void DrawPresets()
    {
        Presets.Children.Clear();
        var o = _file!.Values;
        var last = _history.Runs.GetValueOrDefault(_runKey);
        if (last?.Scores.Length != _presets.Count) last = null;
        _scores = last?.Scores;
        int best = _scores == null ? -1 : TgProxyTests.Winner(_scores);
        LastRun.Text = _unsupported ?? (_checking >= 0 ? $"Сейчас · {_presets[_checking].Title}" :
            last == null ? "Проверка подключения" : $"Подключение · {When(last.At)}");
        var samples = _presets.Select((preset, i) =>
            _history.FileLoads.GetValueOrDefault(preset.Active(o) ? _activeKey : _keys[i])).ToArray();
        var rates = samples.OfType<TgProxySample>().Select(s => s.Transfer.DisplayRate).ToArray();
        double? fastest = rates.Length >= 2 ? rates.Max() : null;
        string activeTitle = "Свои настройки";
        for (int i = 0; i < _presets.Count; i++)
        {
            var preset = _presets[i];
            bool active = preset.Active(o);
            if (active) activeTitle = preset.Title;
            var button = Button(active ? "Выбрана" : "Применить", async (_, _) => await Apply(preset));
            button.IsEnabled = !active;
            button.ToolTip = active ? "Текущая стратегия" : RestartHint;
            var panel = Card(Presets, preset.Title, button);
            var border = (C.Border)panel.Parent;
            border.ToolTip = preset.Detail;
            var score = _checking < 0 ? _scores?[i] : i < _partial.Count ? _partial[i] : null;
            var metrics = new C.DockPanel { LastChildFill = false };
            if (i == _checking)
            {
                border.SetResourceReference(C.Border.BorderBrushProperty, "BrushSuccess");
                var checking = Text("Проверяю подключение…");
                checking.SetResourceReference(ForegroundProperty, "BrushSuccess");
                metrics.Children.Add(checking);
            }
            else if (score != null)
            {
                bool winner = _checking < 0 && i == best;
                var info = Text(score.Summary);
                if (score.Missing.Length > 0) info.ToolTip = "Не удалось подключиться к " + score.Missing;
                if (winner)
                {
                    if (rates.Length == 0) info.SetResourceReference(ForegroundProperty, "BrushSuccess");
                    info.ToolTip = "Лучшее подключение";
                }
                metrics.Children.Add(info);
            }
            if (samples[i] is { } sample)
            {
                var rate = Text(sample.Transfer.Speed);
                if (sample.Transfer.DisplayRate == fastest)
                {
                    rate.SetResourceReference(ForegroundProperty, "BrushSuccess");
                    rate.FontWeight = FontWeights.SemiBold;
                }
                rate.ToolTip = $"{When(sample.At)} · {sample.Transfer.Summary}";
                C.DockPanel.SetDock(rate, C.Dock.Right);
                metrics.Children.Add(rate);
            }
            if (metrics.Children.Count > 0) panel.Children.Add(metrics);
        }
        CurrentRoute.Text = "Стратегия · " + activeTitle;
        if (_history.FileLoads.TryGetValue(_activeKey, out var saved))
        {
            LastMeasured.Text = $"Последний результат · {When(saved.At)}";
            CurrentLoad.Text = saved.Transfer.Summary;
        }
        else
        {
            LastMeasured.Text = "Для этой стратегии ещё нет замеров.";
            CurrentLoad.Text = "";
        }
        CurrentLoad.Visibility = ShowIf(CurrentLoad.Text.Length > 0);
        MeterHint.Visibility = ShowIf(!_measuring && CurrentLoad.Text.Length == 0);
    }

    void SetMeter(bool measuring)
    {
        _measuring = measuring;
        MeterHeading.Text = measuring ? "Замер скорости · 32 МБ" : "Скорость загрузки · 32 МБ";
        MeterHint.Visibility = ShowIf(!measuring && CurrentLoad.Text.Length == 0);
        Meter.SetResourceReference(C.Border.BorderBrushProperty, measuring ? "BrushSuccess" : "BrushBorderHover");
        Live.Visibility = ShowIf(measuring);
        Elapsed.Value = 0;
        LiveRate.Text = "Подготовка…";
        LoadBtn.Visibility = ShowIf(!measuring);
        if (measuring) Scroller.ScrollToBottom();
    }

    string Store(string text) => _history.Save(_historyPath) ? text : "Не удалось сохранить результат на диске. Он виден до закрытия окна.";

    async Task Work(Func<IProgress<string>, CancellationToken, Task<string>> job)
    {
        if (Busy || _file == null) return;
        using var cts = new CancellationTokenSource();
        _work = cts;
        Refresh();
        Message("Проверяю…");
        var progress = new Progress<string>(s => { if (_work == cts) Message(s); });
        try
        {
            if (!_file.IsCurrent()) throw new InvalidDataException("Настройки изменились. Откройте «Все настройки» и нажмите «Загрузить заново».");
            var result = await job(progress, cts.Token);
            cts.Token.ThrowIfCancellationRequested();
            Message(result);
        }
        catch (OperationCanceledException) { Message("Проверка остановлена."); }
        catch (Exception ex) { Failure(ex); }
        finally
        {
            _work = null;
            if (_measuring) SetMeter(false);
            if (_checking >= 0)
            {
                _checking = -1;
                _partial.Clear();
                DrawPresets();
            }
            Refresh();
        }
    }

    async void Compare_Click(object sender, RoutedEventArgs e)
    {
        await Work(async (_, ct) =>
        {
            var scores = await TgProxyTests.Compare(_file!.Values, _presets, (index, result) =>
            {
                if (result != null) { _partial.Add(result); return; }
                _checking = index;
                DrawPresets();
                Refresh();
                Message("Проверка не меняет выбранную стратегию.");
                ((C.Border)Presets.Children[index]).BringIntoView();
            }, ct);
            ct.ThrowIfCancellationRequested();
            if (!_file.IsCurrent()) throw new InvalidDataException("Настройки изменились. Повторите проверку.");
            _history.Runs[_runKey] = new(DateTimeOffset.Now, scores);
            int best = TgProxyTests.Winner(scores);
            return Store(best >= 0 ? $"Лучшее подключение у стратегии «{_presets[best].Title}»." :
                scores.All(s => s.Passed < s.Total) ? "Ни одна стратегия не прошла все проверки." : "У нескольких стратегий одинаковый результат.");
        });
    }

    async void Load_Click(object sender, RoutedEventArgs e)
    {
        await Work(async (_, ct) =>
        {
            SetMeter(true);
            Message("В Telegram начните скачивать файл от 50 МБ. Приостановите другие загрузки.");
            var live = new Progress<TgProxyTransfer>(p =>
            {
                if (!_measuring || _work?.Token != ct) return;
                double mb = p.Bytes / (double)TgProxyMeter.MiB;
                Elapsed.Value = p.Dc == 0 ? 0 : mb;
                LiveRate.Text = p.Dc == 0
                    ? p.Bytes == 0 ? $"Ждём загрузку · осталось {TgProxyMeter.WaitSeconds - (int)p.Seconds} с"
                        : $"Подготовка · {mb:F1} из 2 МБ"
                    : $"{mb:F1} из 32 МБ · {p.Seconds:F1} с · DC{p.Dc}";
            });
            var transfer = await Task.Run(() => TgProxyTests.Measure(_file!, live, ct), ct);
            ct.ThrowIfCancellationRequested();
            if (!_file!.IsCurrent()) throw new InvalidDataException("Настройки изменились. Повторите замер.");
            _history.FileLoads[_activeKey] = new(DateTimeOffset.Now, transfer);
            DrawPresets();
            return Store("Замер завершён. Загрузку в Telegram можно приостановить.");
        });
    }

    async Task Apply(TgProxyPreset preset)
    {
        if (_dirty) { Message("Откройте «Все настройки» и сохраните изменения или нажмите «Загрузить заново».", true); return; }
        try { await Commit(preset.Apply(_file!.Values), _autoAtRead, true); }
        catch (Exception ex) { Failure(ex); }
    }

    async void Save_Click(object sender, RoutedEventArgs e)
    {
        if (_file == null || Busy) return;
        try
        {
            var next = _file.Values.DeepClone().AsObject();
            foreach (var (key, read) in _get)
                if (key != "autostart" || !HasBool(_file.Values, key)) next[key] = read();
            Validate(next);
            var auto = HasBool(next, "autostart") && _get.TryGetValue("autostart", out var a) ? a()!.GetValue<bool>() : _autoAtRead;
            var old = _file.Values;
            if (!_confirm)
            {
                List<string> warnings = [];
                if (Flag(next, "no_secure") && !Flag(old, "no_secure")) warnings.Add("Cloudflare будет работать без TLS.");
                if (!JsonNode.DeepEquals(next["host"], old["host"]) && next["host"]?.ToString().StartsWith("127.") == false)
                    warnings.Add("Прокси может стать доступен другим устройствам.");
                if (new[] { "host", "port", "secret" }.Any(k => !JsonNode.DeepEquals(old[k], next[k])))
                    warnings.Add("Потребуется заново подключить Telegram.");
                if (warnings.Count != 0)
                {
                    _confirm = true;
                    SaveBtn.Content = "Подтвердить";
                    Message(string.Join(" ", warnings), true);
                    return;
                }
            }
            await Commit(next, auto, false);
        }
        catch (Exception ex) { Failure(ex); }
    }

    async void Undo_Click(object sender, RoutedEventArgs e)
    {
        if (_undo is not { } old || Busy) return;
        if (_dirty) { Message("Сначала сохраните изменения или нажмите «Загрузить заново».", true); return; }
        try { await Commit(old.values, old.auto, false, true); }
        catch (Exception ex) { Failure(ex); }
    }

    async Task Commit(JsonObject next, bool auto, bool preset, bool undo = false)
    {
        if (_file == null || Busy) return;
        _saving = true;
        Refresh();
        Message("Применяю настройки…");
        try
        {
            var before = _file;
            if (_autoAtRead != _autostart() || !before.IsCurrent()) throw new InvalidDataException("Настройки изменились. Откройте «Все настройки» и нажмите «Загрузить заново».");
            bool reconnect = new[] { "host", "port", "secret" }.Any(k => !JsonNode.DeepEquals(before.Values[k], next[k]));
            _file = await _save(before, next, auto);
            _undo = undo ? null : (before.Values, _autoAtRead);
            Populate(preset);
            Message((undo ? "Предыдущие настройки восстановлены." : "Настройки сохранены.") + (reconnect ? " Заново подключите Telegram к прокси." : ""));
        }
        finally { _saving = false; Refresh(); }
    }
}
