using System.Windows;
using System.Windows.Media.Animation;
using System.Windows.Controls;
using NetFix.Services;
using Button = System.Windows.Controls.Button;

namespace NetFix;

public partial class MainWindow
{
    private string[] _youtubeWsModeNames = [];
    private SteamMode? _savedSteam;

    private void UpdateSteamUi(SteamMode mode)
    {
        MoveSegmentThumb(SteamSegmentThumb, SteamSegmentThumbShift, (int)mode);
        SteamStatusText.Text = SteamRules.Label(mode);
        SteamStatusText.Foreground = mode == SteamMode.Off ? ExtraStatusMutedBrush : ExtraStatusActiveBrush;
    }

    private void SteamMode_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { Tag: string value } button || !Enum.TryParse<SteamMode>(value, out var mode)) return;
        HideSegmentHover(button);
        var root = GetZapretDirectoryPath();
        if (mode == SteamRules.GetMode(root)) return;
        CaptureExtraStateBeforeChange(root);
        if (!SteamRules.SetMode(root, mode))
        {
            AppendLog("Не удалось сохранить настройку Steam. Проверьте права на папку Zapret 2.", "error");
            return;
        }
        UpdateSteamUi(mode);
        RefreshExtraRestartNotice(root);
        AppendLog($"Steam · {SteamRules.Label(mode)}. Режим вступит в силу при запуске Zapret.", "info");
    }

    private static (string Label, string Title, string Hint) DescribeYoutubeWsMode(string mode) => mode switch
    {
        ZapretYoutubeWs.Disabled => ("Выкл.", "Выключен", "Обычный режим видео без WS. Попробуйте его, если 1080p или 4K часто останавливается для загрузки."),
        ZapretYoutubeWs.FourK => ("4K", "4K", "Попробуйте при паузах и долгой перемотке. Вариант Fake с настройками окна TCP от Windows. Качество выбирайте в плеере."),
        "ws-fake" => ("Fake", "ws-fake", "Другой способ того же режима. Пробуйте, если с Disorder видео не грузится."),
        ZapretYoutubeWs.DefaultMode => ("Disorder", "ws-disorder", "Стоит по умолчанию в самом Zapret. Начните с него."),
        "ws-disorder2" => ("Disorder 2", "ws-disorder2", "Пробуйте, если с Disorder плеер зависает, падает качество или не грузятся превью."),
        _ => (mode.StartsWith("ws-", StringComparison.Ordinal) ? mode[3..] : mode, mode, "Новый режим из установленной версии Zapret.")
    };

    private void LoadYoutubeWsState(string zapretDir)
    {
        bool supported = ZapretYoutubeWs.IsSupported(zapretDir);
        YoutubeWsSection.Visibility = supported ? Visibility.Visible : Visibility.Collapsed;
        if (!supported) return;

        BuildYoutubeWsSegments(ZapretYoutubeWs.GetModes(zapretDir).Select(m => m.Name).ToArray());
        UpdateYoutubeWsUi(ZapretYoutubeWs.GetMode(zapretDir));
    }

    private void BuildYoutubeWsSegments(string[] modes)
    {
        if (_youtubeWsModeNames.SequenceEqual(modes)) return;
        _youtubeWsModeNames = modes;

        foreach (var old in YoutubeWsGrid.Children.OfType<Button>().ToList())
            YoutubeWsGrid.Children.Remove(old);
        YoutubeWsGrid.ColumnDefinitions.Clear();
        YoutubeWsLabels.ColumnDefinitions.Clear();
        YoutubeWsLabels.Children.Clear();

        int labelsPosition = YoutubeWsGrid.Children.IndexOf(YoutubeWsLabels);
        for (int i = 0; i < modes.Length; i++)
        {
            var (label, title, hint) = DescribeYoutubeWsMode(modes[i]);
            var button = new Button
            {
                Content = label,
                Tag = modes[i],
                Style = (Style)FindResource("SegmentOption"),
                ToolTip = CreateSegmentToolTip(title, hint)
            };
            System.Windows.Shell.WindowChrome.SetIsHitTestVisibleInChrome(button, true);
            button.Click += YoutubeWsMode_Click;
            Grid.SetColumn(button, i);
            YoutubeWsGrid.Children.Insert(labelsPosition + i, button);

            var text = new TextBlock
            {
                Text = label,
                FontFamily = (System.Windows.Media.FontFamily)FindResource("FontText"),
                FontSize = 12.5,
                FontWeight = FontWeights.SemiBold,
                HorizontalAlignment = System.Windows.HorizontalAlignment.Center,
                VerticalAlignment = VerticalAlignment.Center
            };
            // Share the same measured column widths between the buttons and the clipped labels.
            text.Measure(new System.Windows.Size(double.PositiveInfinity, double.PositiveInfinity));
            var width = new GridLength(Math.Ceiling(text.DesiredSize.Width) + 16, GridUnitType.Star);
            YoutubeWsGrid.ColumnDefinitions.Add(new ColumnDefinition { Width = width });
            YoutubeWsLabels.ColumnDefinitions.Add(new ColumnDefinition { Width = width });
            text.SetResourceReference(TextBlock.ForegroundProperty, "BrushOnPrimary");
            Grid.SetColumn(text, i);
            YoutubeWsLabels.Children.Add(text);
        }
        Grid.SetColumnSpan(YoutubeWsThumb, Math.Max(1, modes.Length));
        Grid.SetColumnSpan(YoutubeWsLabels, Math.Max(1, modes.Length));
    }

    private System.Windows.Controls.ToolTip CreateSegmentToolTip(string title, string hint)
    {
        var panel = new StackPanel();
        panel.Children.Add(new TextBlock { Text = title, Style = (Style)FindResource("NfToolTipTitle") });
        panel.Children.Add(new TextBlock { Text = hint, Style = (Style)FindResource("NfToolTipBody") });
        return new System.Windows.Controls.ToolTip { Style = (Style)FindResource("NfRichToolTip"), Content = panel };
    }

    private int _youtubeWsIndex = -1;

    private void YoutubeWsGrid_SizeChanged(object sender, SizeChangedEventArgs e) => PositionYoutubeWsThumb(false);

    private void PositionYoutubeWsThumb(bool animate)
    {
        if (_youtubeWsIndex < 0 || _youtubeWsIndex >= YoutubeWsGrid.ColumnDefinitions.Count) return;
        var column = YoutubeWsGrid.ColumnDefinitions[_youtubeWsIndex];
        if (column.ActualWidth <= 0) return;
        DoubleAnimation? Slide(double from, double to) => animate && SystemParameters.ClientAreaAnimation
            ? new DoubleAnimation(from, to, TimeSpan.FromMilliseconds(220)) { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut } }
            : null;
        var move = Slide(YoutubeWsThumbShift.X, column.Offset);
        var resize = Slide(YoutubeWsThumb.ActualWidth, column.ActualWidth);
        YoutubeWsThumbShift.X = column.Offset;
        YoutubeWsThumb.Width = column.ActualWidth;
        YoutubeWsThumbShift.BeginAnimation(System.Windows.Media.TranslateTransform.XProperty, move);
        YoutubeWsThumb.BeginAnimation(WidthProperty, resize);
    }

    private void UpdateYoutubeWsUi(string mode)
    {
        int index = Math.Max(0, Array.IndexOf(_youtubeWsModeNames, mode));
        bool animate = _youtubeWsIndex >= 0 && _youtubeWsIndex != index && YoutubeWsThumb.ActualWidth > 0;
        _youtubeWsIndex = index;
        PositionYoutubeWsThumb(animate);

        bool enabled = mode != ZapretYoutubeWs.Disabled;
        YoutubeWsStatusText.Text = enabled ? DescribeYoutubeWsMode(mode).Title : "выключен";
        YoutubeWsStatusText.Foreground = enabled ? ExtraStatusActiveBrush : ExtraStatusMutedBrush;
    }

    private void YoutubeWsMode_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button { Tag: string mode } button) return;
        HideSegmentHover(button);

        var zapretDir = GetZapretDirectoryPath();
        if (mode == ZapretYoutubeWs.GetMode(zapretDir)) return;

        CaptureExtraStateBeforeChange(zapretDir);
        if (!ZapretYoutubeWs.SetMode(zapretDir, mode))
        {
            YoutubeWsStatusText.Text = "не удалось сохранить";
            YoutubeWsStatusText.Foreground = ExtraStatusWarnBrush;
            return;
        }
        UpdateYoutubeWsUi(mode);
        RefreshExtraRestartNotice(zapretDir);
        MarkYoutubeWsModeTouched();
    }

    private void CaptureExtraStateBeforeChange(string zapretDir)
    {
        if (ExtraRestartNoticeBorder.Visibility == Visibility.Visible && ExtraRestartNoticeBorder.Tag is not "closing") return;

        _savedSteam = ZapretPaths.IsInsideV2(zapretDir) ? SteamRules.GetMode(zapretDir) : null;
        _savedGameFilterMode = ZapretOptionsService.GetGameFilterMode(zapretDir);
        _savedIPSetMode = ZapretOptionsService.GetIPSetMode(zapretDir, out _);
        _savedYoutubeWsMode = ZapretYoutubeWs.IsSupported(zapretDir) ? ZapretYoutubeWs.GetMode(zapretDir) : null;
    }

    private string? ExtraRestartStrategy()
    {
        bool running = ZapretServiceController.IsWinwsRunning();
        var strategy = running ? ZapretConfigService.LoadCache()?.CurrentConfig : null;
        return ZapretOptionsService.CanRestartForExtras(running, _settings.ZapretPath, strategy) ? strategy : null;
    }

    private void RefreshExtraRestartNotice(string zapretDir, bool ipSetUpdated = false)
    {
        bool hasChanges = ipSetUpdated ||
            (_savedGameFilterMode.HasValue && ZapretOptionsService.GetGameFilterMode(zapretDir) != _savedGameFilterMode.Value)
            || (_savedIPSetMode.HasValue && ZapretOptionsService.GetIPSetMode(zapretDir, out _) != _savedIPSetMode.Value)
            || (_savedSteam.HasValue && SteamRules.GetMode(zapretDir) != _savedSteam.Value)
            || (_savedYoutubeWsMode is not null && ZapretYoutubeWs.GetMode(zapretDir) != _savedYoutubeWsMode);

        if (hasChanges && ExtraRestartStrategy() != null)
            SmoothToggle(ExtraRestartNoticeBorder, true);
        else
            ClearAppliedZapretChanges();
    }
}
