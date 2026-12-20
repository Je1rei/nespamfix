using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using Point = System.Windows.Point;
using Color = System.Windows.Media.Color;
using Brush = System.Windows.Media.Brush;
using Pen = System.Windows.Media.Pen;

namespace NetFix.Controls;

// A small retained drawing with native transform animations. No per-frame layout
// or custom render loop is necessary.
internal sealed class MapHolidayFlight : FrameworkElement
{
    private static readonly TimeSpan Cycle = TimeSpan.FromSeconds(42);
    private readonly DrawingGroup _drawing = new();
    private readonly TranslateTransform _sleighPosition = new();
    private readonly ScaleTransform _sleighDirection = new(1, 1, 54, 0);
    private readonly List<(DrawingGroup Drawing, TranslateTransform Position)> _gifts = [];
    private bool _enabled, _active, _running;

    public MapHolidayFlight()
    {
        IsHitTestVisible = false;
        var sleighTransform = new TransformGroup();
        sleighTransform.Children.Add(_sleighDirection);
        sleighTransform.Children.Add(_sleighPosition);
        var sleigh = new DrawingGroup { Transform = sleighTransform };
        sleigh.Children.Add(CreateSleigh());
        foreach (var color in new[] { "#E6AD51", "#EA5051", "#46AB90", "#EA5051", "#E6AD51", "#46AB90" })
        {
            var position = new TranslateTransform();
            var gift = new DrawingGroup { Transform = position, Opacity = 0 };
            gift.Children.Add(CreateGift(color));
            _drawing.Children.Add(gift);
            _gifts.Add((gift, position));
        }
        // A falling parcel first passes behind the raised back of the sleigh.
        _drawing.Children.Add(sleigh);
        _drawing.Opacity = 0;
        IsVisibleChanged += (_, _) => Refresh();
        Loaded += (_, _) => Refresh();
        Unloaded += (_, _) => Stop();
    }

    internal void SetState(bool enabled, bool active)
    {
        _enabled = enabled;
        _active = active;
        Refresh();
    }

    private static SolidColorBrush Paint(string hex)
    {
        var brush = new SolidColorBrush((Color)System.Windows.Media.ColorConverter.ConvertFromString(hex));
        brush.Freeze();
        return brush;
    }

    private static Pen Stroke(Brush color, double width)
    {
        var pen = new Pen(color, width)
        {
            StartLineCap = PenLineCap.Round,
            EndLineCap = PenLineCap.Round,
            LineJoin = PenLineJoin.Round
        };
        pen.Freeze();
        return pen;
    }

    private static Drawing CreateSleigh()
    {
        var scarlet = Paint("#EA5051");
        var crimson = Paint("#A7273C");
        var cream = Paint("#FFF6E5");
        var gold = Paint("#F4C478");
        var chestnut = Paint("#DA905C");
        var umber = Paint("#99533F");
        var ink = Paint("#362126");
        var drawing = new DrawingGroup();
        using (var d = drawing.Open())
        {
            // The reins sag behind the collar, clear of the runner and hooves.
            d.DrawGeometry(null, Stroke(gold, 1.15), Geometry.Parse("M44,12 C60,19 74,5 92,7"));

            // Knotted velvet sack, coat and mitten holding the reins.
            d.DrawGeometry(Paint("#31736A"), null, Geometry.Parse(
                "M4,18 Q3,10 13,7 L10,3 Q13,2 15,4 Q17,1 19,3 L17,7 Q25,9 25,22 L6,22 Z"));
            d.DrawGeometry(null, Stroke(gold, 1.6), Geometry.Parse("M13,7 L17,7"));
            d.DrawGeometry(crimson, null, Geometry.Parse("M17,22 Q18,9 28,8 Q37,9 39,23 Z"));
            d.DrawGeometry(scarlet, null, Geometry.Parse(
                "M22,19 Q23,10 30,11 Q36,16 41,11 L44,16 Q39,21 35,20 L35,24 H22 Z"));
            d.DrawGeometry(scarlet, null, Geometry.Parse("M40,12 C43,7 49,10 46,14 L42,16 Z"));
            d.DrawGeometry(null, Stroke(cream, 2.6), Geometry.Parse("M40,12 L42,16"));

            // Profile with a turned-up nose, curled beard and a trailing hat.
            d.DrawEllipse(cream, null, new Point(30, 7), 7.5, 7);
            d.DrawGeometry(Paint("#FFBD90"), null, Geometry.Parse(
                "M28,3 L37,2 L38,6 C43,6 41,10 37,9 Q29,12 28,3 Z"));
            d.DrawEllipse(ink, null, new Point(35.3, 5.9), 1, 1.15);
            d.DrawGeometry(cream, null, Geometry.Parse(
                "M28,6 Q30,10 35,8 Q39,9 39,12 Q38,17 33,19 Q34,17 31,16 Q26,16 26,11 Z"));
            d.DrawGeometry(scarlet, null, Geometry.Parse(
                "M16,2 C20,-7 32,-11 37,1 L24,5 Q24,-2 16,2 Z"));
            d.DrawGeometry(null, Stroke(cream, 3.8), Geometry.Parse("M24,5 Q29,1 37,1"));
            d.DrawEllipse(cream, null, new Point(16, 2), 2.6, 2.6);

            // Swept lacquer sides with a single gilt star and a curled runner.
            d.DrawGeometry(null, Stroke(gold, 1.8), Geometry.Parse(
                "M15,29 L12,34 M39,29 L42,34 M5,34 H45 C58,34 60,24 54,26"));
            d.DrawGeometry(crimson, null, Geometry.Parse(
                "M2,15 C13,14 13,21 28,21 C44,21 48,18 51,13 C52,24 47,31 36,31 H17 Q6,31 2,15 Z"));
            d.DrawGeometry(scarlet, null, Geometry.Parse(
                "M2,15 C13,14 13,21 28,21 C44,21 48,18 51,13 Q49,27 29,27 H14 Q6,26 2,15 Z"));
            d.DrawGeometry(null, Stroke(gold, 1.9), Geometry.Parse(
                "M2,15 C13,14 13,21 28,21 C44,21 48,18 51,13 C54,8 58,13 54,15"));
            d.DrawGeometry(cream, null, Geometry.Parse("M17,20 Q17.5,24 21,24.5 Q17.5,25 17,29 Q16.5,25 13,24.5 Q16.5,24 17,20"));

            // Stagger the legs in depth so the leap reads at native map scale.
            d.DrawGeometry(umber, null, Geometry.Parse(
                "M78,14 Q78,23 68,24 L62,29 Q60,29 60,27 L66,21 Q72,21 72,13 Z " +
                "M88,14 Q92,17 97,17 L102,23 Q101,25 99,23 L95,20 Q87,21 84,16 Z"));
            d.DrawGeometry(cream, null, Geometry.Parse("M74,11 Q67,11 66,5 Q71,5 74,11"));
            d.DrawGeometry(chestnut, null, Geometry.Parse(
                "M71,13 C73,5 82,13 88,6 Q90,3 91,1 Q98,-3 99,3 L104,4 Q105,8 97,8 " +
                "Q96,12 93,14 Q96,12 100,12 L108,15 Q109,18 106,18 L99,15 L93,18 " +
                "C88,20 86,15 80,17 Q76,19 72,18 L67,20 L60,19 Q58,17 61,16 L67,17 Z"));
            d.DrawGeometry(cream, null, Geometry.Parse(
                "M94,5 Q98,8 104,4 Q105,8 97,8 Q96,14 91,16 Q89,11 94,5 Z"));
            d.DrawGeometry(null, Stroke(gold, 1.55), Geometry.Parse(
                "M94,1 Q85,-1 85,-9 M86,-4 L81,-6 M90,-1 L90,-7 M95,0 Q97,-4 97,-9 M97,-5 L101,-7"));
            d.DrawGeometry(chestnut, null, Geometry.Parse("M94,3 Q88,5 85,0 Q90,-1 94,3 Z"));
            d.DrawEllipse(ink, null, new Point(96.8, 3), 1, 1);
            d.DrawEllipse(scarlet, null, new Point(104, 4), 2.2, 2.2);
            d.DrawGeometry(null, Stroke(crimson, 2.4), Geometry.Parse("M89,5 Q91,9 96,10"));
            d.DrawEllipse(gold, null, new Point(94, 11), 1.65, 1.65);
        }
        drawing.Freeze();
        return drawing;
    }

    private static Drawing CreateGift(string color)
    {
        var drawing = new DrawingGroup();
        var box = Paint(color);
        var ribbon = Paint("#FFF1CA");
        using (var d = drawing.Open())
        {
            d.DrawRoundedRectangle(box, null, new Rect(-5, -3, 10, 8), 1.3, 1.3);
            d.DrawRectangle(Paint("#55331D24"), null, new Rect(-5, -2, 10, 1.5));
            d.DrawRoundedRectangle(box, null, new Rect(-5.8, -4, 11.6, 2.8), .8, .8);
            d.DrawRectangle(ribbon, null, new Rect(-1, -4, 2, 9));
            d.DrawGeometry(null, Stroke(ribbon, 1.3), Geometry.Parse(
                "M0,-4 C-7,-4 -4,-11 0,-4 C4,-11 7,-4 0,-4 Z"));
        }
        drawing.Freeze();
        return drawing;
    }

    private static void Animate(Animatable target, DependencyProperty property, params (double Time, double Value)[] keys)
    {
        var timeline = new DoubleAnimationUsingKeyFrames
        {
            Duration = Cycle,
            RepeatBehavior = RepeatBehavior.Forever
        };
        foreach (var key in keys)
            timeline.KeyFrames.Add(new LinearDoubleKeyFrame(key.Value, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(key.Time))));
        Timeline.SetDesiredFrameRate(timeline, 45);
        target.BeginAnimation(property, timeline);
    }

    private void Refresh()
    {
        bool run = _enabled && _active && IsVisible && IsLoaded;
        if (run == _running) return;
        if (!run) { Stop(); return; }
        _running = true;
        _drawing.Opacity = 1;
        // Sweep across the northern hemisphere and back across the south.
        // Direction changes are made off-screen so the reindeer always leads.
        Animate(_sleighPosition, TranslateTransform.XProperty,
            (0, -115), (16, 820), (18, 820), (34, -115), (42, -115));
        Animate(_sleighPosition, TranslateTransform.YProperty,
            (0, 40), (4, 82), (8, 24), (12, 118), (16, 165), (18, 232),
            (22, 185), (26, 245), (30, 142), (34, 224), (42, 40));
        var direction = new DoubleAnimationUsingKeyFrames
        {
            Duration = Cycle, RepeatBehavior = RepeatBehavior.Forever
        };
        direction.KeyFrames.Add(new DiscreteDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        direction.KeyFrames.Add(new DiscreteDoubleKeyFrame(-1, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(17))));
        direction.KeyFrames.Add(new DiscreteDoubleKeyFrame(1, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(35))));
        _sleighDirection.BeginAnimation(ScaleTransform.ScaleXProperty, direction);

        double[] drops = [4, 8, 12, 22, 26, 30];
        double[] heights = [82, 24, 118, 185, 245, 142];
        for (int i = 0; i < _gifts.Count; i++)
        {
            double at = drops[i];
            bool returning = i >= 3;
            double x = returning ? 820 - 935 * (at - 18) / 16 + 96 : -115 + 935 * at / 16 + 10;
            double y = heights[i] + 24;
            double landX = Math.Clamp(x + (returning ? -18 : 18), 12, 788);
            double landY = Math.Min(318, y + 52);
            double land = at + 1.65;
            double fade = at + 9.0;
            var (gift, transform) = _gifts[i];
            Animate(transform, TranslateTransform.XProperty, (0, x), (at, x), (land, landX), (42, landX));
            Animate(transform, TranslateTransform.YProperty, (0, y), (at, y), (at + .55, y + 8),
                (land, landY), (42, landY));
            Animate(gift, DrawingGroup.OpacityProperty, (0, 0), (at - .02, 0), (at, 1),
                (fade, 1), (fade + .8, 0), (42, 0));
        }        InvalidateVisual();
    }

    private void Stop()
    {
        _running = false;
        _drawing.Opacity = 0;
        _sleighDirection.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        _sleighPosition.BeginAnimation(TranslateTransform.XProperty, null);
        _sleighPosition.BeginAnimation(TranslateTransform.YProperty, null);
        foreach (var (gift, transform) in _gifts)
        {
            transform.BeginAnimation(TranslateTransform.XProperty, null);
            transform.BeginAnimation(TranslateTransform.YProperty, null);
            gift.BeginAnimation(DrawingGroup.OpacityProperty, null);
        }
    }

    protected override void OnRender(DrawingContext drawingContext)
    {
        base.OnRender(drawingContext);
        drawingContext.DrawDrawing(_drawing);
    }
}
