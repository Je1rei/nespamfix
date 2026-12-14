using System.Windows;
using System.Windows.Controls;
using NetFix.Models;
using NetFix.Services;
using CheckBox = System.Windows.Controls.CheckBox;

namespace NetFix.Views;

public partial class StrategyPreviewWindow : Window
{
    private sealed record Row(CheckBox Box, TextBlock Result, StrategyShare.Preview? Preview, ZapretConfig? Config)
    {
        public StrategyShare.Outcome? Outcome { get; set; }
    }

    private readonly List<Row> _rows = [];
    private readonly string? _service;
    private CancellationTokenSource? _stop;
    private bool _tested;
    private bool _ready;
    internal bool ApplyNow { get; private set; }
    internal StrategyShare.Outcome[] Selection => Selected().Select(r => r.Outcome!).ToArray();
    internal ZapretConfig[] Exports => Selected().Select(r => r.Config!).ToArray();

    internal StrategyPreviewWindow(StrategyShare.Preview[] previews, string service)
    {
        InitializeComponent();
        _service = service;
        var root = ZapretPaths.ActiveRoot;
        Subtitle.Text = $"Zapret {ZapretPaths.Active}   ·   Сейчас на этом ПК\n" +
            Filters(ZapretOptionsService.GetGameFilterMode(root), SteamRules.GetMode(root));
        foreach (var item in previews)
            AddRow(item.Title, Filters(item.Data.Game, item.Data.Steam), item, null, true);
        Hint.Text = "Проверим отмеченные стратегии по очереди с настройками из файла. На время теста Zapret приостановится. После проверки вернём прежние настройки.";
        _ready = true;
        Refresh();
    }

    internal StrategyPreviewWindow(ZapretConfig[] configs, string? selected)
    {
        InitializeComponent();
        Heading.Text = Title = "Экспорт стратегий";
        NextBtn.Content = "Сохранить";
        var root = ZapretPaths.ActiveRoot;
        Subtitle.Text = $"Zapret {ZapretPaths.Active}   ·   Настройки для всего набора\n" +
            Filters(ZapretOptionsService.GetGameFilterMode(root), SteamRules.GetMode(root));
        foreach (var config in configs)
            AddRow(config.DisplayName, config.IsGenerated ? "Автогенерация" : "Штатная стратегия", null, config, config.Name == selected);
        Hint.Text = "Сохраним выбранные стратегии в один файл .nespam. Пинг и результаты тестов останутся на этом ПК.";
        _ready = true;
        Refresh();
    }

    private static string Filters(GameFilterMode game, SteamMode steam)
    {
        string mode = game switch
        {
            GameFilterMode.All => "TCP и UDP", GameFilterMode.TcpOnly => "TCP",
            GameFilterMode.UdpOnly => "UDP", _ => "выкл."
        };
        var steamText = steam switch
        {
            SteamMode.All => "все", SteamMode.Off => "выкл.", _ => SteamRules.Label(steam)
        };
        return $"Игровой фильтр · {mode}" + (ZapretPaths.Active == 2 ? $"     Steam · {steamText}" : "");
    }

    private void AddRow(string title, string description, StrategyShare.Preview? preview, ZapretConfig? config, bool selected)
    {
        var grid = new DockPanel();
        var result = new TextBlock { FontSize = 12, FontWeight = FontWeights.SemiBold, VerticalAlignment = VerticalAlignment.Center,
            MaxWidth = 148, TextWrapping = TextWrapping.Wrap, Margin = new Thickness(6,0,0,0) };
        DockPanel.SetDock(result, Dock.Right);
        grid.Children.Add(result);
        var label = new StackPanel();
        label.Children.Add(new TextBlock { Text = title, FontSize = 14, FontWeight = FontWeights.SemiBold, TextWrapping = TextWrapping.Wrap });
        var sub = new TextBlock { Text = description, FontSize = 12.5, Margin = new Thickness(0,4,0,0), TextWrapping = TextWrapping.Wrap };
        sub.SetResourceReference(TextBlock.ForegroundProperty, "BrushTextSecondary");
        label.Children.Add(sub);
        grid.Children.Add(label);
        var check = new CheckBox { Style = (Style)FindResource("SettingsSwitchRow"), Content = grid, IsChecked = selected, VerticalContentAlignment = VerticalAlignment.Center,
            HorizontalContentAlignment = System.Windows.HorizontalAlignment.Stretch };
        check.SetResourceReference(ForegroundProperty, "BrushTextPrimary");
        check.Checked += (_, _) => Refresh();
        check.Unchecked += (_, _) => Refresh();
        Rows.Children.Add(check);
        _rows.Add(new(check, result, preview, config));
    }

    private IEnumerable<Row> Selected() => _rows.Where(r => r.Box.IsChecked == true && r.Box.IsEnabled);

    private void Refresh()
    {
        if (!_ready || _stop != null) return;
        int n = Selected().Count();
        CountLabel.Text = $"Выбрано · {n}";
        SelectAll.Content = _rows.Any(r => r.Box.IsEnabled && r.Box.IsChecked != true) ? "Выбрать все" : "Снять все";
        SelectAll.Visibility = _rows.Count > 1 ? Visibility.Visible : Visibility.Collapsed;
        SaveBtn.IsEnabled = n > 0;
        NextBtn.IsEnabled = _tested ? n == 1 : n is > 0 and <= StrategyShare.Limit;
        NextBtn.ToolTip = _tested ? "Отметьте одну стратегию для применения вместе с фильтрами" : $"До {StrategyShare.Limit} стратегий за раз";
    }

    private void SelectAll_Click(object sender, RoutedEventArgs e)
    {
        bool select = _rows.Any(r => r.Box.IsEnabled && r.Box.IsChecked != true);
        foreach (var row in _rows.Where(r => r.Box.IsEnabled)) row.Box.IsChecked = select;
    }

    private async void Next_Click(object sender, RoutedEventArgs e)
    {
        if (_stop != null || !NextBtn.IsEnabled) return;
        if (_service == null || _tested)
        {
            ApplyNow = _tested;
            DialogResult = true;
            return;
        }
        var rows = Selected().ToArray();
        _stop = new CancellationTokenSource();
        CancelBtn.Content = "Остановить";
        NextBtn.IsEnabled = SelectAll.IsEnabled = false;
        Busy.Visibility = Visibility.Visible;
        Hint.Text = "После проверки вернём исходное состояние Zapret. Можно остановить проверку без импорта.";
        foreach (var row in _rows)
        {
            row.Box.IsEnabled = false;
            row.Result.Text = "";
        }
        try
        {
            var results = await StrategyShare.TestAsync(rows.Select(r => r.Preview!).ToArray(), _service, (i, text) =>
            {
                CountLabel.Text = $"Проверка {i + 1} из {rows.Length}";
                rows[i].Result.Text = text.Length > 42 ? "Нет результата" : text;
                rows[i].Result.ToolTip = text.Length > 42 ? text : null;
                rows[i].Result.BringIntoView();
            }, _stop.Token);
            _tested = true;
            Heading.Text = "Результаты проверки";
            for (int i = 0; i < results.Length; i++)
            {
                var outcome = results[i];
                var row = rows[i];
                row.Outcome = outcome;
                row.Box.IsEnabled = outcome.Result != null;
                if (outcome.Result == null) System.Windows.Controls.ToolTipService.SetShowOnDisabled(row.Result, true);
                row.Box.IsChecked = outcome.Result is { SuccessCount: > 0 };
                row.Result.SetResourceReference(ForegroundProperty, outcome.Result == null ? "BrushDanger" :
                    outcome.Result.DisplayPassed == outcome.Result.DisplayTotal ? "BrushSuccess" : "BrushWarning");
                if (outcome.Result is { } config)
                {
                    var lines = config.Tests.Values.Where(t => !t.TransferOk.HasValue)
                        .Select(t => $"{(t.IsSuccess || t.Tls12Status == "N/A" && t.Ping > 0 ? "✓" : "×")}  {t.ServiceName}")
                        .Concat(SteamScan.GroupResults(config, outcome.Item.Data.Steam));
                    row.Result.ToolTip = string.Join("\n", lines);
                }
            }
            foreach (var row in _rows.Where(r => r.Outcome == null)) row.Result.Text = "Пропущено";
            NextBtn.Content = "Применить";
            SaveBtn.Visibility = Visibility.Visible;
            Hint.Text = results.All(r => r.Result == null) ? "Нет полных результатов. Закройте окно и повторите проверку." :
                "Наведите на результат для подробностей. «В список» сохранит отмеченные стратегии и тесты. Чтобы применить настройки из файла, отметьте одну стратегию.";
        }
        catch (OperationCanceledException)
        {
            Hint.Text = "Проверка остановлена. Стратегии не добавлены.";
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("import", ex.Message);
            Hint.Text = ex.Message;
        }
        finally
        {
            if (!_tested) foreach (var row in _rows) { row.Box.IsEnabled = true; row.Result.Text = ""; row.Result.ToolTip = null; }
            _stop.Dispose();
            _stop = null;
            Busy.Visibility = Visibility.Collapsed;
            SelectAll.IsEnabled = CancelBtn.IsEnabled = true;
            CancelBtn.Content = "Отмена";
            Refresh();
        }
    }

    private void Add_Click(object sender, RoutedEventArgs e)
    {
        if (_tested && Selection.Length > 0) DialogResult = true;
    }

    private void Cancel_Click(object sender, RoutedEventArgs e)
    {
        if (_stop == null) DialogResult = false;
        else Stop();
    }

    private void Stop()
    {
        CancelBtn.IsEnabled = false;
        Hint.Text = "Останавливаем тест и восстанавливаем настройки…";
        _stop?.Cancel();
    }

    private void Window_Closing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        if (_stop != null) { e.Cancel = true; Stop(); }
    }
}
