using System.Windows;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Controls;

namespace NetFix;

// Change layout once. The compositor moves the edge, never the layout width.
internal sealed class ServicePanelMotion
{
    private int generation;
    private FrameworkElement? compactPage;
    private TranslateTransform? clipOffset;
    internal double Target { get; private set; } = MainWindow.ServicesPanelWidth;

    internal double VisibleWidth(Border panel, TranslateTransform offset) =>
        panel.Width - offset.X - (clipOffset?.X ?? 0);

    internal void Reset(Border panel, TranslateTransform offset)
    {
        generation++;
        offset.BeginAnimation(TranslateTransform.XProperty, null);
        offset.X = 0;
        if (compactPage != null)
        {
            compactPage.ClearValue(FrameworkElement.WidthProperty);
            compactPage.ClearValue(FrameworkElement.HorizontalAlignmentProperty);
            compactPage = null;
            panel.Clip = null;
            clipOffset = null;
        }
        Target = MainWindow.ServicesPanelWidth;
    }

    internal void Move(Border panel, TranslateTransform offset, FrameworkElement page,
        double width, bool animate, Action? ready = null)
    {
        double start = VisibleWidth(panel, offset);
        Reset(panel, offset);
        int current = generation;
        Target = width;
        double distance = Math.Abs(width-start);
        if (!animate || distance < 0.5)
        {
            panel.Width = width;
            ready?.Invoke();
            return;
        }

        bool opening = width > start;
        var motion = offset;
        if (opening) panel.Width = width;
        else
        {
            // Keep the new 360px page pinned to the right while the extra surface recedes.
            compactPage = page;
            page.Width = width - panel.BorderThickness.Left - panel.BorderThickness.Right;
            page.HorizontalAlignment = System.Windows.HorizontalAlignment.Right;
            motion = clipOffset = new TranslateTransform();
            panel.Clip = new RectangleGeometry(new Rect(0,0,panel.Width,Math.Max(panel.ActualHeight, SystemParameters.VirtualScreenHeight)))
                { Transform = motion };
        }

        double end = panel.Width - width;
        double from = panel.Width - start;
        var slide = new DoubleAnimation(from, end, TimeSpan.FromMilliseconds(Math.Clamp(130 + distance * .19, 145, 215)))
        {
            EasingFunction = new SineEase { EasingMode = EasingMode.EaseInOut }
        };
        slide.Completed += (_,_) =>
        {
            if (current != generation) return;
            motion.BeginAnimation(TranslateTransform.XProperty,null);
            motion.X = 0;
            if (!opening) Reset(panel,offset);
            panel.Width = width;
            ready?.Invoke();
        };
        motion.X = from;
        motion.BeginAnimation(TranslateTransform.XProperty,slide);
    }
}
