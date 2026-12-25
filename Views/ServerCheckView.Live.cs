using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using NetFix.Services;

namespace NetFix.Views;

public partial class ServerCheckView
{
    private sealed class LiveProbe(ServerResult target)
    {
        internal readonly ServerResult Target = target;
        internal bool Running;
        internal bool Rechecking;
        internal ServerResult? Result;
        internal Action Redraw = null!;
        internal TextBlock? Detail;
    }

    private readonly Dictionary<string, LiveProbe> _probes = new(StringComparer.Ordinal);
    private int _probePhase, _steamDone, _siteDone, _steamTotal, _siteTotal, _passed;
    private int _optionalDone, _optionalTotal;
    private static string GroupTitle(ServerResult r) => r.Optional ? "X, Instagram, Facebook и WhatsApp" : r.Group;

    internal void BeginFullCheck(bool after, int phase)
    {
        if (!busy || !_tuning || phase <= _probePhase) return;
        _probePhase = phase;
        ShowStability(0);
        _fullPhase = null;
        StartProbes(false);
        SetFullProgress(after, 0);
    }

    private void StartProbes(bool quick)
    {
        _probes.Clear();
        _steamDone = _siteDone = _passed = 0;
        var rows = ServerDiagnostics.Catalog(quick);
        _steamTotal = rows.Count(r => r.Steam);
        _optionalTotal = rows.Count(r => r.Optional);
        _optionalDone = 0;
        _siteTotal = rows.Length - _steamTotal - _optionalTotal;
        SteamRows.Children.Clear();
        SiteRows.Children.Clear();
        OptionalRows.Children.Clear();
        OptionalBlock.Visibility = _optionalTotal > 0 ? Visibility.Visible : Visibility.Collapsed;
        OptionalHint.Text = "Не влияют на оценку и подбор стратегии.";
        foreach (var group in rows.GroupBy(r => (r.Steam, r.Optional, Title: GroupTitle(r))))
            AddLiveGroup(group.Key.Steam ? SteamRows : group.Key.Optional ? OptionalRows : SiteRows, group.Key.Title, group.ToArray());
        CurrentProbe.Visibility = Visibility.Visible;
        ShowProbeCounts();
    }

    internal void UpdateProbe(ProbeUpdate update, int phase)
    {
        if (!busy || phase != _probePhase || (_tuning && _fullPhase == null) ||
            !_probes.TryGetValue(update.Key, out var item) || item.Result != null) return;
        if (update.Result == null)
        {
            if (item.Running && (!update.Rechecking || item.Rechecking)) return;
            item.Running = true;
            item.Rechecking = update.Rechecking;
        }
        else
        {
            item.Result = update.Result;
            item.Running = false;
            item.Rechecking = false;
            if (item.Target.Optional) _optionalDone++;
            else
            {
                if (update.Result.Unstable) ShowStability(_unstable + 1);
                if (update.Result.Ok && update.Result.Measured) _passed++;
                if (item.Target.Steam) _steamDone++; else _siteDone++;
            }
            int done = _steamDone + _siteDone + _optionalDone;
            if (_fullPhase is bool after) SetFullProgress(after, done);
            else SetProgress(done);
        }
        ShowProbeDetail(item);
        item.Redraw();
        ShowProbeCounts();
    }

    private void ShowProbeCounts()
    {
        SteamCount.Text = $"Проверено {_steamDone}/{_steamTotal}";
        SiteCount.Text = $"Проверено {_siteDone}/{_siteTotal}";
        OptionalCount.Text = $"Проверено {_optionalDone}/{_optionalTotal}";
        var running = _probes.Values.Where(p => p.Running).OrderByDescending(p => p.Rechecking).ToArray();
        var names = running.Select(p => p.Target.Label).ToArray();
        var action = running.FirstOrDefault()?.Rechecking == true ? "Перепроверяем" : "Сейчас проверяем";
        CurrentProbe.Text = names.Length switch
        {
            0 => _steamDone + _siteDone + _optionalDone == _probes.Count ? "Подводим итоги…" : "Ждём запуска проверок…",
            1 => $"{action} · {names[0]}",
            _ => $"{action} · {names[0]}   ·   Ещё в работе {names.Length - 1}"
        };
        CurrentProbe.ToolTip = names.Length == 0 ? null : string.Join("\n", names);
    }

    private static void ShowProbeDetail(LiveProbe item)
    {
        if (item.Detail == null) return;
        var result = item.Result;
        var state = result == null ? item.Rechecking ? "Перепроверяем…" : item.Running ? "Проверяем…" : "В очереди" :
            !result.Measured ? "Проверка не завершена" : result.Unstable ? "Нестабильно" : result.Ok ? "Успешно" : "Ошибка";
        item.Detail.Text = $"{item.Target.Label}  ·  {state}";
        item.Detail.SetResourceReference(ForegroundProperty, result == null
            ? item.Running ? "BrushTextPrimary" : "BrushTextSecondary"
            : result.Ok && result.Measured ? "BrushSuccess" : "BrushWarning");
        item.Detail.ToolTip = result == null ? item.Target.Host : $"{result.Host}\n{result.Detail}";
    }

    private void AddLiveGroup(StackPanel stack, string name, ServerResult[] targets)
    {
        var items = targets.Select(t => new LiveProbe(t)).ToArray();
        var (row, grid, icon, count, details) = GroupHeader(name, $"0/{items.Length}",
            "LucideClock", "BrushTextMuted", "BrushTextSecondary");
        var scale = new ScaleTransform(0, 1);
        var fill = new Border { CornerRadius = new CornerRadius(8), Opacity = .11,
            Margin = new Thickness(-5, 0, -3, 0), RenderTransform = scale };
        var layer = new Grid { Height = 28 };
        layer.Children.Add(fill);
        layer.Children.Add(grid);
        row.Content = layer;
        row.Height = 31;
        void Render()
        {
            int active = items.Count(p => p.Running);
            int done = items.Count(p => p.Result != null);
            int mixed = items.Count(p => p.Result is { Unstable:true });
            int failed = items.Count(p => p.Result is { Ok:false } or { Measured:false }) - mixed;
            bool complete = done == items.Length;
            string color = failed + mixed > 0 ? "BrushWarning" : complete ? "BrushSuccess" :
                active > 0 ? "BrushTextPrimary" : "BrushTextSecondary";
            icon.Data = (Geometry)FindResource(complete && failed + mixed == 0 ? "LucideCircleCheck" :
                active + failed + mixed > 0 ? "LucideActivity" : "LucideClock");
            icon.SetResourceReference(ShapeStroke, color);
            fill.SetResourceReference(Border.BackgroundProperty, color);
            scale.ScaleX = (double)done / items.Length;
            count.SetResourceReference(ForegroundProperty, color);
            var status = items.Any(p => p.Rechecking) ? "Повтор" : active > 0 ? "Идёт" : "";
            count.Text = (status == "" ? "" : status + "  ·  ") + $"{done}/{items.Length}" +
                (failed > 0 ? $"  ·  {failed} ош." : "") + (mixed > 0 ? $"  ·  ≈{mixed}" : "");
            row.ToolTip = $"Проверено {done} из {items.Length} · Успешно {done - failed - mixed} · Нестабильно {mixed} · Ошибок {failed}";
        }
        foreach (var item in items)
        {
            item.Redraw = Render;
            _probes.Add(item.Target.Key, item);
        }
        row.Click += (_, _) =>
        {
            if (details.Children.Count != 0) return;
            foreach (var item in items)
            {
                item.Detail = new TextBlock { Style = (Style)FindResource("Hint"), Margin = new Thickness(0, 3, 0, 2) };
                ShowProbeDetail(item);
                details.Children.Add(item.Detail);
            }
        };
        stack.Children.Add(row);
        stack.Children.Add(details);
    }
}
