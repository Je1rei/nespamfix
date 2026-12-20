using System.Windows;
using System.Windows.Controls;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using Brush = System.Windows.Media.Brush;
using Color = System.Windows.Media.Color;

namespace NetFix;

public partial class MainWindow
{
    private readonly Dictionary<(Color, double), BitmapSource> _tileGlowCache = [];

    private BitmapSource TileGlow(Color tint, double peakAlpha)
    {
        double scale = VisualTreeHelper.GetDpi(this).DpiScaleX;
        var key = (Color.FromRgb(tint.R, tint.G, tint.B), peakAlpha * 1000 + scale);
        if (_tileGlowCache.TryGetValue(key, out var cached)) return cached;
        var bitmap = Controls.CardGlow.Create(scale, tint, peakAlpha);
        _tileGlowCache[key] = bitmap;
        return bitmap;
    }

    private BitmapSource GrayTileGlow() => TileGlow(NetFix.Services.ThemeService.Rgb(0xD4, 0xD4, 0xD8), 11);

    private Border GlowGroup(UIElement content, double topMargin = 0, double padding = 4)
    {
        var card = FaqGroup(content, topMargin, padding);
        AddCardGlow(card, GrayTileGlow());
        return card;
    }

    private BitmapSource DialogGlow(DialogTone tone) => tone switch
    {
        DialogTone.Error => TileGlow(Controls.CardGlow.Danger, Controls.CardGlow.DangerPeak),
        DialogTone.Warning or DialogTone.Success => TileGlow(DialogToneColor(tone), Controls.CardGlow.TonedPeak),
        _ => NeutralDialogGlow()
    };

    private BitmapSource NeutralDialogGlow() => TileGlow(Controls.CardGlow.Gray, PanelGlowPeak);

    private void AddCardGlow(Border card, BitmapSource glow)
    {
        Controls.CardGlow.Wrap(card, glow);
    }

    private void ApplyGlowToCards(DependencyObject root, double peak = 0)
    {
        var surface = (Brush)FindResource("BrushSurface");
        var queue = new Queue<DependencyObject>();
        queue.Enqueue(root);
        var glow = peak > 0 ? TileGlow(NetFix.Services.ThemeService.Rgb(0xD4, 0xD4, 0xD8), peak) : GrayTileGlow();
        while (queue.Count > 0)
        {
            var node = queue.Dequeue();
            if (node is Border card && ReferenceEquals(card.Background, surface) && card.CornerRadius.TopLeft >= 20)
                AddCardGlow(card, glow);
            foreach (object child in LogicalTreeHelper.GetChildren(node))
                if (child is DependencyObject next) queue.Enqueue(next);
        }
    }

    private const double HomeGlowPeak = 11;
    private const double PanelGlowPeak = 13;

    private void ApplyHomeGlow()
    {
        var glow = TileGlow(NetFix.Services.ThemeService.Rgb(0xD4, 0xD4, 0xD8), HomeGlowPeak);
        foreach (var button in new[] { StrategyCard, ServicesCard, QuickTelegramBtn, QuickAppBtn, MainLogBlock })
            button.Tag = glow;
        ApplyGlowToCards(MainPage, HomeGlowPeak);
        AddCardGlow(LogDrawer, glow);
    }

}
