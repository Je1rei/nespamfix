using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using Point = System.Windows.Point;
using Brush = System.Windows.Media.Brush;
using Color = System.Windows.Media.Color;
using Brushes = System.Windows.Media.Brushes;

namespace NetFix.Controls;

internal sealed class MapTrafficParticles : FrameworkElement
{
    private const int MaxParticles = 24;
    private const int CurveSteps = 20;
    private const int FrameRate = 60;
    private readonly List<Particle> _particles = [];
    private readonly DrawingGroup _drawing = new();
    private bool _active;
    private bool _running;

    private readonly record struct RouteKey(Point Start, Point Control, Point End, Color Color);
    private sealed record Particle(RouteKey Key, DrawingGroup Marker, TranslateTransform Transform, DoubleAnimationUsingKeyFrames X, DoubleAnimationUsingKeyFrames Y);

    public MapTrafficParticles()
    {
        IsHitTestVisible = false;
        IsVisibleChanged += (_, _) => RefreshAnimation();
        Unloaded += (_, _) => StopAnimation();
        Loaded += (_, _) => RefreshAnimation();
    }

    internal void SetActive(bool active)
    {
        _active = active;
        RefreshAnimation();
    }

    internal void SetRoutes(params (Geometry? Geometry, Brush Color)[] routes)
    {
        var previous = _particles.ToDictionary(particle => particle.Key);
        var next = new List<Particle>();
        var keys = new HashSet<RouteKey>();
        foreach (var (geometry, brush) in routes)
        {
            if (geometry == null || geometry.IsEmpty()) continue;
            var color = brush is SolidColorBrush solid ? solid.Color : Colors.White;
            Drawing? sprite = null;
            foreach (var figure in PathGeometry.CreateFromGeometry(geometry).Figures)
            {
                if (next.Count >= MaxParticles) break;
                if (figure.Segments.Count != 1 || figure.Segments[0] is not QuadraticBezierSegment curve) continue;
                var key = new RouteKey(figure.StartPoint, curve.Point1, curve.Point2, color);
                if (!keys.Add(key)) continue;
                if (previous.Remove(key, out var existing)) next.Add(existing);
                else
                {
                    sprite ??= CreateSprite(brush);
                    var particle = CreateParticle(key, sprite, next.Count);
                    next.Add(particle);
                    _drawing.Children.Add(particle.Marker);
                    if (_running) StartParticle(particle);
                }
            }
        }
        foreach (var obsolete in previous.Values)
        {
            StopParticle(obsolete);
            _drawing.Children.Remove(obsolete.Marker);
        }
        _particles.Clear();
        _particles.AddRange(next);
        RefreshAnimation();
        InvalidateVisual();
    }
    private static Drawing CreateSprite(Brush brush)
    {
        Color color = brush is SolidColorBrush solid ? solid.Color : Colors.White;
        var glow = new RadialGradientBrush
        {
            GradientStops =
            [
                new GradientStop(Color.FromArgb(150, color.R, color.G, color.B), 0),
                new GradientStop(Color.FromArgb(70, color.R, color.G, color.B), .35),
                new GradientStop(Color.FromArgb(0, color.R, color.G, color.B), 1)
            ]
        };
        glow.Freeze();
        var drawing = new DrawingGroup();
        drawing.Children.Add(new GeometryDrawing(glow, null, new EllipseGeometry(new Point(), 8, 8)));
        drawing.Children.Add(new GeometryDrawing(new SolidColorBrush(color), null, new EllipseGeometry(new Point(), 2.4, 2.4)));
        drawing.Children.Add(new GeometryDrawing(Brushes.White, null, new EllipseGeometry(new Point(), 1.65, 1.65)));
        drawing.Freeze();
        return drawing;
    }

    private static Particle CreateParticle(RouteKey route, Drawing sprite, int index)
    {
        Point start = route.Start;
        Point control = route.Control;
        Point end = route.End;
        double length = (start - control).Length + (control - end).Length;
        var period = TimeSpan.FromSeconds(Math.Clamp(length / 75, 1.1, 7.5));
        double phase = (index * .381966) % 1;
        var offset = new TranslateTransform(start.X, start.Y);
        var marker = new DrawingGroup { Transform = offset };
        marker.Children.Add(sprite);


        var x = CreateAnimation(period, phase);
        var y = CreateAnimation(period, phase);
        for (int step = 0; step <= CurveSteps; step++)
        {
            double t = (double)step / CurveSteps;
            double remaining = 1 - t;
            double px = remaining * remaining * start.X + 2 * remaining * t * control.X + t * t * end.X;
            double py = remaining * remaining * start.Y + 2 * remaining * t * control.Y + t * t * end.Y;
            var key = KeyTime.FromPercent(t);
            x.KeyFrames.Add(new LinearDoubleKeyFrame(px, key));
            y.KeyFrames.Add(new LinearDoubleKeyFrame(py, key));
        }
        x.Freeze();
        y.Freeze();
        return new(route, marker, offset, x, y);
    }

    private static DoubleAnimationUsingKeyFrames CreateAnimation(TimeSpan duration, double phase)
    {
        var animation = new DoubleAnimationUsingKeyFrames
        {
            BeginTime = TimeSpan.FromTicks(-(long)(duration.Ticks * phase)),
            Duration = duration,
            RepeatBehavior = RepeatBehavior.Forever
        };
        Timeline.SetDesiredFrameRate(animation, FrameRate);
        return animation;
    }

    private void RefreshAnimation()
    {
        bool run = _active && IsVisible && IsLoaded && _particles.Count > 0;
        if (run == _running) return;
        if (!run) { StopAnimation(); return; }
        _drawing.Opacity = 1;
        _running = true;
        foreach (var particle in _particles) StartParticle(particle);
    }

    private void StopAnimation()
    {
        _running = false;
        _drawing.Opacity = 0;
        foreach (var particle in _particles) StopParticle(particle);
    }

    private static void StartParticle(Particle particle)
    {
        particle.Transform.BeginAnimation(TranslateTransform.XProperty, particle.X);
        particle.Transform.BeginAnimation(TranslateTransform.YProperty, particle.Y);
    }

    private static void StopParticle(Particle particle)
    {
        particle.Transform.BeginAnimation(TranslateTransform.XProperty, null);
        particle.Transform.BeginAnimation(TranslateTransform.YProperty, null);
    }
    protected override void OnRender(DrawingContext drawing)
    {
        base.OnRender(drawing);
        drawing.DrawDrawing(_drawing);
    }
}
