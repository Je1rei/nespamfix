using System.Windows;
using System.Windows.Controls;
using NetFix.Services;
using ToggleButton = System.Windows.Controls.Primitives.ToggleButton;
using ImageSource = System.Windows.Media.ImageSource;
using NetFix.Services.Vpn;
using CheckBox = System.Windows.Controls.CheckBox;
using Review = NetFix.Services.Vpn.VpnDisconnectReview;

namespace NetFix.Views;

internal partial class VpnDisconnectWindow : Window
{
    private sealed record Header(string Label, string Details, ImageSource? Icon);
    private readonly HashSet<string> _expanded = new(StringComparer.OrdinalIgnoreCase);
    private readonly VpnDisconnectPolicy _policy;
    private readonly Dictionary<string, VpnAppPreview> _previews;
    private readonly List<(Review.Item Item, CheckBox Box)> _entries = [];
    private readonly HashSet<Review.Identity> _pending = [];
    private bool _busy, _confirm, _unverified;

    internal HashSet<Review.Identity> Allowed { get; } = [];

    internal VpnDisconnectWindow(VpnDisconnectPolicy policy, Review.Item[] items, Dictionary<string, VpnAppPreview>? previews)
    {
        InitializeComponent();
        _policy = policy;
        _previews = new(previews ?? [], StringComparer.OrdinalIgnoreCase);
        Explanation.Text = policy.Mode == VpnAppMode.OnlySelected
            ? "Эти приложения и их помощники ещё запущены. После отключения они смогут выйти в интернет напрямую. Закройте их сами или выберите процессы для завершения."
            : "Показаны приложения с сетевыми соединениями и запущенные ИИ-клиенты по правилам VPN. Закройте Codex, ChatGPT и Claude, если они есть в списке. Остальные можно оставить открытыми.";
        Closing += (_, e) => e.Cancel = _busy;
        if (items.Length <= 9) _expanded.UnionWith(items.Select(i => i.Family));
        Render(items);
    }

    private void Render(Review.Item[] items)
    {
        _entries.Clear();
        Rows.Children.Clear();
        _confirm = false;
        foreach (var group in items.GroupBy(i => i.Family, StringComparer.OrdinalIgnoreCase))
        {
            var list = new StackPanel { Margin = new Thickness(36, 0, 6, 6),
                Visibility = _expanded.Contains(group.Key) ? Visibility.Visible : Visibility.Collapsed };
            var toggle = new ToggleButton
            {
                Style = (Style)FindResource("VpnAppDetailsToggle"),
                IsChecked = list.Visibility == Visibility.Visible,
                Margin = new Thickness(0, 0, 4, 0), VerticalAlignment = VerticalAlignment.Center,
                ToolTip = "Показать или скрыть процессы"
            };
            System.Windows.Automation.AutomationProperties.SetName(toggle, $"Процессы {group.Key}");
            toggle.Click += (_, _) =>
            {
                bool open = toggle.IsChecked == true;
                list.Visibility = open ? Visibility.Visible : Visibility.Collapsed;
                if (open) _expanded.Add(group.Key); else _expanded.Remove(group.Key);
            };
            var root = group.FirstOrDefault(item => string.Equals(item.Process.Name, group.Key + ".exe",
                StringComparison.OrdinalIgnoreCase)) ?? group.First();
            var preview = _previews.GetValueOrDefault(ConnectionAnalysisService.NormalizeAppKey(group.Key));
            var package = CodexFamily.PackageIconPath(root.Process.ImagePath);
            var icon = ConnectionAnalysisService.GetIconForProcess(package ?? root.Process.ImagePath) ?? preview?.RestoreIcon();
            var title = new CheckBox
            {
                Style = (Style)FindResource("SettingsSwitchRow"), Focusable = true,
                ContentTemplate = (DataTemplate)FindResource("VpnProcessHeader"),
                ToolTip = root.Process.ImagePath
            };
            System.Windows.Automation.AutomationProperties.SetName(title, $"Завершить группу {group.Key}");
            var boxes = new List<CheckBox>();
            string status = group.Any(i => i.Required) ? "Нужно закрыть" : "Можно оставить";
            void UpdateHeader()
            {
                int count = boxes.Count(box => box.IsChecked == true);
                title.IsChecked = count == boxes.Count ? true : count > 0 ? null : false;
                title.Content = new Header(group.Key, count == 0 ? $"{status} · процессов: {boxes.Count}"
                    : $"{status} · выбрано {count} из {boxes.Count}", icon);
            }
            foreach (var item in group)
            {
                var p = item.Process;
                var box = new CheckBox
                {
                    Style = (Style)FindResource("SettingsSwitchRow"), Focusable = true, MinHeight = 38,
                    Content = new TextBlock { Text = $"{p.Name}   ·   PID {p.Pid}", TextTrimming = TextTrimming.CharacterEllipsis,
                        FontSize = 12.5, Foreground = Foreground },
                    ToolTip = p.ImagePath
                };
                boxes.Add(box);
                _entries.Add((item, box));
                var line = new Border { Child = box, BorderThickness = new Thickness(0, 1, 0, 0) };
                line.SetResourceReference(Border.BorderBrushProperty, "BrushBorder");
                list.Children.Add(line);
                box.Click += (_, _) =>
                {
                    UpdateHeader();
                    SelectionChanged();
                };
            }
            title.Click += (_, _) =>
            {
                foreach (var box in boxes) box.IsChecked = title.IsChecked == true;
                UpdateHeader();
                SelectionChanged();
            };
            UpdateHeader();
            var header = new DockPanel();
            DockPanel.SetDock(toggle, Dock.Left);
            header.Children.Add(toggle);
            header.Children.Add(title);
            Rows.Children.Add(header);
            Rows.Children.Add(list);
        }
        if (items.Length == 0)
            Rows.Children.Add(new TextBlock { Text = "Приложения закрыты. Можно отключить VPN.", Margin = new Thickness(10) });
        SelectionChanged();
    }

    private void SelectionChanged()
    {
        _confirm = false;
        int n = _entries.Count(e => e.Box.IsChecked == true);
        bool required = _entries.Any(e => e.Item.Required);
        Summary.Text = $"Выбрано процессов: {n} из {_entries.Count}";
        Proceed.Content = n > 0 ? $"Завершить выбранные ({n})" : "Отключить VPN";
        Proceed.IsEnabled = !_unverified && (n > 0 || !required && _pending.Count == 0);
        Hint.Text = n > 0 ? "Сохраните работу. Принудительное завершение может привести к потере данных." :
            required ? "VPN останется включённым, пока обязательные процессы не закроются." :
            _entries.Count > 0 ? "После отключения оставшиеся приложения смогут подключаться напрямую." :
            "Перед отключением проверим список ещё раз.";
    }

    private async void Refresh_Click(object sender, RoutedEventArgs e) => await VerifyAsync(false);

    private async void Proceed_Click(object sender, RoutedEventArgs e)
    {
        if (_entries.Any(e => e.Box.IsChecked == true) && !_confirm)
        {
            _confirm = true;
            Proceed.Content = "Подтвердить завершение";
            Hint.Text = "Завершатся только отмеченные процессы. Несохранённые данные будут потеряны. VPN пока останется включённым.";
            return;
        }
        await VerifyAsync(true);
    }

    private async Task VerifyAsync(bool proceed)
    {
        if (_busy) return;
        _busy = true;
        Rows.IsEnabled = Keep.IsEnabled = RefreshButton.IsEnabled = Proceed.IsEnabled = false;
        var selected = _entries.Where(e => e.Box.IsChecked == true).Select(e => e.Item.Process).ToArray();
        var previous = _entries.Select(e => Review.Key(e.Item.Process)).ToHashSet();
        bool close = false;
        try
        {
            if (proceed && selected.Length != 0)
            {
                Summary.Text = "Завершаю выбранные процессы…";
                _pending.UnionWith(selected.Select(Review.Key));
                await Task.Run(async () =>
                {
                    foreach (var process in selected.OrderByDescending(p => p.Created))
                        await Review.EndSelectedAsync(process);
                });
                await Task.Delay(600);
            }
            Summary.Text = "Проверяю процессы…";
            var found = await Task.Run(() => Review.Read(_policy));
            _pending.RemoveWhere(id => !Review.StillRunning(id));
            _unverified = false;
            Render(found);
            if (_pending.Count != 0)
                Hint.Text = "Не удалось подтвердить завершение. Закройте приложение вручную и обновите список.";
            else if (proceed && selected.Length == 0 && !found.Any(i => i.Required || !previous.Contains(Review.Key(i.Process))))
            {
                Allowed.UnionWith(found.Select(i => Review.Key(i.Process)));
                close = true;
            }
            else if (found.Any(i => !previous.Contains(Review.Key(i.Process))))
                Hint.Text = "Появились новые процессы. Проверьте обновлённый список.";
        }
        catch (Exception ex)
        {
            _unverified = true;
            Hint.Text = "Проверка не завершена. VPN остаётся включённым. Обновите список.";
            NetFix.Services.ServiceDebugLog.Write("vpn", $"Проверка перед отключением: {ex.GetType().Name}");
        }
        finally
        {
            _busy = false;
            Rows.IsEnabled = Keep.IsEnabled = RefreshButton.IsEnabled = true;
        }
        if (close) DialogResult = true;
    }
}
