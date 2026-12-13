using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Net;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Data;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Media.Imaging;
using System.Windows.Navigation;
using System.Windows.Shapes;
using System.Windows.Interop;
using Microsoft.Win32;
using System.Windows.Threading;
using NetFix.Controls;
using NetFix.Models;
using NetFix.Services;
using NetFix.Services.Mods;
using NetFix.Views;
using System.Runtime.InteropServices;

using Color        = System.Windows.Media.Color;
using Brushes      = System.Windows.Media.Brushes;
using FontFamily   = System.Windows.Media.FontFamily;
using Clipboard    = System.Windows.Clipboard;
using Cursors      = System.Windows.Input.Cursors;
using Orientation  = System.Windows.Controls.Orientation;
using RadioButton  = System.Windows.Controls.RadioButton;
using Button       = System.Windows.Controls.Button;
using TextBox      = System.Windows.Controls.TextBox;
using OpenFileDialog = Microsoft.Win32.OpenFileDialog;
using Brush        = System.Windows.Media.Brush;
using Panel        = System.Windows.Controls.Panel;
using ListBox      = System.Windows.Controls.ListBox;
using Size         = System.Windows.Size;
using Path         = System.IO.Path;
using DragEventArgs = System.Windows.DragEventArgs;
using DragDropEffects = System.Windows.DragDropEffects;
using MouseEventArgs = System.Windows.Input.MouseEventArgs;
using Point = System.Windows.Point;

namespace NetFix;

public partial class MainWindow : Window
{
    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr FindWindow(string? lpClassName, string? lpWindowName);

    [DllImport("user32.dll")]
    private static extern bool SetForegroundWindow(IntPtr hWnd);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr FindWindowEx(IntPtr hwndParent, IntPtr hwndChildAfter, string? lpszClass, string? lpszWindow);

    [DllImport("user32.dll")]
    private static extern IntPtr SendMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    private static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);

    [DllImport("user32.dll")]
    private static extern void mouse_event(uint dwFlags, int dx, int dy, uint dwData, UIntPtr dwExtraInfo);

    [DllImport("user32.dll")]
    private static extern bool SetCursorPos(int X, int Y);

    [DllImport("kernel32.dll")]
    private static extern bool SetProcessWorkingSetSize(IntPtr handle, IntPtr min, IntPtr max);

    [DllImport("dwmapi.dll", PreserveSig = true)]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);
    private const int DWMWA_CLOAK = 13;

    private static bool SetCloak(IntPtr hwnd, bool cloak)
    {
        if (hwnd == IntPtr.Zero) return false;
        try
        {
            int val = cloak ? 1 : 0;
            int hr = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, ref val, sizeof(int));
            return hr == 0;
        }
        catch
        {
            return false;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RECT
    {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct POINT
    {
        public int X;
        public int Y;
    }

    private const uint WM_LBUTTONDOWN = 0x0201;
    private const uint WM_LBUTTONUP = 0x0202;
    private const uint WM_MOUSEMOVE = 0x0200;
    private const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
    private const uint MOUSEEVENTF_LEFTUP = 0x0004;
    private const uint TB_BUTTONCOUNT = 0x0418;

    private AppSettings _settings = SettingsService.Load();
    private bool _settingsOpen = false;
    private bool _onboardForceReserve = false;
    private int _onboardZapretGeneration = ZapretPaths.GenerationV1;
    private bool _onboardIsManual = false;
    private bool _isDialogOpen = false;
    private bool _hostsWarningShown = false;
    private DispatcherTimer? _monitorTimer;
    private System.Windows.Forms.NotifyIcon _trayIcon = null!;
    private DispatcherTimer? _longCheckTimer = null;
    private bool _checkInProgress = false;
    private bool _autoFixRunning = false;
    private int _zapretToggleFails = 0;
    private bool _zapretRepairRunning;
    private int _zapretBusy;
    private int _tgWsBusy;
    private readonly Stopwatch _zapretOperationClock = new();
    private readonly Stopwatch _tgWsOperationClock = new();
    private readonly Dictionary<string, string> _lastToggleSnapshot = [];
    private string? _lastMonitorZapretFact;
    private string? _lastMonitorTgWsFact;
    private int _statusRequestCounter;
    private string? _lastZapretLabel;
    private int _monitorTickCount;
    private volatile bool _networkCheckRunning;
    private string? _lastTgWsLabel;
    private int _lastAppliedStatusRequest;
    private int _mainZapretStartFails = 0;
    private Views.ZapretConfigWindow? _configWindow = null;

    private bool _isConnected;
    private DateTime _connectedSince;
    private DispatcherTimer? _connectedTimer;
    private bool _isInstalling = false;
    private DispatcherTimer? _successRingTimer;
    private SolidColorBrush? _successRingIconBrush;

    private DnsEtwMonitor? _dnsEtwMonitor;
    private DispatcherTimer? _connAnalysisTimer;
    private bool _connAnalysisActive = false;
    private bool _isSystemMode = false;
    private ProcessItemModel? _selectedConnApp;
    private List<ProcessItemModel> _allProcesses = [];
    private readonly HashSet<string> _expandedConnKeys = [];

    private static ScrollViewer? FindScrollViewer(DependencyObject parent)
    {
        if (parent is ScrollViewer sv) return sv;
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var result = FindScrollViewer(VisualTreeHelper.GetChild(parent, i));
            if (result is not null) return result;
        }
        return null;
    }

    private void SubscribeSmoothScroll(ListBox listBox)
    {
        listBox.PreviewMouseWheel += (_, e) =>
        {
            var sv = FindScrollViewer(listBox);
            if (sv is null) return;
            e.Handled = true;

            double delta = e.Delta > 0 ? -40 : 40;
            sv.ScrollToVerticalOffset(sv.VerticalOffset + delta);
        };
    }

    private readonly DiscordRpcService _discord = new();
    private bool _isEntranceAnimating;
    private bool _wasClosedToTray = false;
    private bool _cloakedForTrayStart;
    private bool _firstShowAfterTrayStart;

    private bool StartsHiddenInTray =>
        Environment.GetCommandLineArgs().Contains("--autostart") &&
        (_settings.StartMinimizedToTray || !_settings.AutostartApp && _settings.EnableVpn && _settings.AutostartVpn);

    private bool _settingsLoaded;
    private bool? _lastZapretActive = null;
    private bool? _lastTgWsActive = null;

    private List<ModEntry> _allMods = [];
    private ModType _currentModsTab = ModType.Strategy;
    private bool _modsLoaded;
    private bool _strategyDirty;
    private bool _listsDirty;
    private bool _hostsDirty;
    private DispatcherTimer? _savePosTimer;
    private bool _forceClose;
    private ModEntry? _dragMod;
    private bool _dragFromActive;
    private Point _dragStartPoint;
    private bool _isDragPending;
    private ModEntry? _pendingToggleMod;
    private DragAdorner? _currentDragAdorner;

    private DispatcherTimer _netTimer = null!;
    private DispatcherTimer _pingTimer = null!;
    private long _lastBytesReceived = 0;
    private long _lastBytesSent = 0;
    private bool _speedTestDone = false;

    private readonly List<double> _dlSamples = new();
    private readonly List<double> _ulSamples = new();
    private double _finalDownloadMbps = 0;
    private double _finalUploadMbps = 0;

    private DispatcherTimer _auroraTimer = null!;
    private double _t = 0;
    private double _splitProgress = 0;
    private double _splitTarget = 0;
    private double _colorProgress = 0;
    private double _colorTarget = 0;
    private bool _finalSuccess = true;

    private Color[] _baseColors = new Color[]
    {
        NetFix.Services.ThemeService.Rgb(59, 130, 246),
        NetFix.Services.ThemeService.Rgb(139, 92, 246),
        NetFix.Services.ThemeService.Rgb(79, 70, 229)
    };
    private Color _successColor = NetFix.Services.ThemeService.Rgb(34, 197, 94);
    private Color _errorColor = NetFix.Services.ThemeService.Rgb(239, 68, 68);

    public MainWindow()
    {
        InitializeComponent();
        SettingsAppVersionText.Text = $"Nespamfix {AppVersion.Current}";
        SoundService.Initialize(_settings.UiSoundsEnabled, _settings.UiSoundsVolume, _settings.UiSoundPack, _settings.UiSoundChoices);
        SoundService.PanelsSwoosh = _settings.UiPanelsSwoosh;
        SoundService.MuteClick(FixBtn);
        if (!_settings.MaxPerformance) UiStallWatch.Start(Dispatcher);
        ApplyNewYearSeason();
        ApplyPerformanceModes();
        ContentRendered += (_, _) => _ = PrewarmPanelsAsync();
        TrackDialogSounds();
        TrackHeaderTabs();
        InitSearchHighlights();

        if (StartsHiddenInTray)
        {
            ShowActivated = false;
            SourceInitialized += (_, _) =>
                _cloakedForTrayStart = SetCloak(new System.Windows.Interop.WindowInteropHelper(this).Handle, true);
        }

        Loaded += OnLoaded;
        SizeChanged += OnSizeChanged;
        InitTray();

        _auroraTimer = new DispatcherTimer(DispatcherPriority.Render);
        _auroraTimer.Interval = TimeSpan.FromMilliseconds(33);
        _auroraTimer.Tick += (s, e) =>
        {
            if (_settings.MaxPerformance || AuroraLayer.Visibility != Visibility.Visible)
            {
                _auroraTimer.Stop();
                return;
            }
            _t += 0.05;

            _splitProgress += (_splitTarget - _splitProgress) * 0.05;
            _colorProgress += (_colorTarget - _colorProgress) * 0.03;

            UpdateBlob(AuroraRect1, 0, 0.50, 0.25, 0.15, 0.06, 0.56, 0.44, 0, 1.2, 0);
            UpdateBlob(AuroraRect2, 1, 0.0, 0.0, 0.10, 0.08, 1.30, 0.96, 2.1, 0.5, 0);
            UpdateBlob(AuroraRect3, 2, 1.0, 0.95, 0.09, 0.09, 1.10, 1.44, 4.2, 2.8, 0);
        };
        _auroraTimer.Start();

        this.StateChanged += (s, e) =>
        {
            if (this.WindowState == WindowState.Minimized)
                _auroraTimer.Stop();
            else
                _auroraTimer.Start();
        };
    }

    private void UpdateBlob(System.Windows.Shapes.Rectangle rect, int index, double bx, double by, double ampX, double ampY, double freqX, double freqY, double phX, double phY, byte baseAlpha)
    {
        var brush = (RadialGradientBrush)rect.Fill;
        double ease = EaseInOut(_splitProgress);
        double colorEase = EaseInOut(_colorProgress);

        double currentAmpX = Lerp(0.03, ampX, ease);
        double currentAmpY = Lerp(0.03, ampY, ease);

        double cx = bx + Math.Sin(_t * freqX + phX) * currentAmpX;
        double cy = by + Math.Cos(_t * freqY + phY) * currentAmpY;

        double baseRadius = index == 0 ? 0.32 : 0.22;

        Color targetColor = _finalSuccess ? _successColor : _errorColor;
        Color currentColor = LerpColor(_baseColors[index], targetColor, colorEase);

        brush.Center = new System.Windows.Point(cx, cy);
        brush.GradientOrigin = new System.Windows.Point(cx, cy);
        brush.RadiusX = baseRadius;
        brush.RadiusY = baseRadius;

        foreach (var stop in brush.GradientStops)
        {
            byte originalAlpha = stop.Color.A;
            stop.Color = Color.FromArgb(originalAlpha, currentColor.R, currentColor.G, currentColor.B);
        }
    }

    private double Lerp(double a, double b, double t) => a + (b - a) * t;

    private double EaseInOut(double t) => t < 0.5 ? 2 * t * t : -1 + (4 - 2 * t) * t;

    private Color LerpColor(Color c1, Color c2, double t) => Color.FromRgb(
        (byte)(c1.R + (c2.R - c1.R) * t),
        (byte)(c1.G + (c2.G - c1.G) * t),
        (byte)(c1.B + (c2.B - c1.B) * t));

    private async void OnLoaded(object sender, RoutedEventArgs e)
    {
        if (_settings.DiscordRpcEnabled)
            _discord.Initialize();
        StartDiscordIdleWatch();
        UpdateMainGridClip();
        LoadSettingsToPanel();
        InitHomeScreen();
        ApplyHomeGlow();
        UpdateSelectedConfigDisplay();
        PreviewKeyDown += (_, args) => { if (TryCloseLogDrawerByEscape(args.Key)) args.Handled = true; };
        _settingsLoaded = true;
        UpgradeAutostartTask();
        await CheckStartupConflictsAsync();
        if (_settings.EnableVpn)
            _ = VpnDetails.UpdateNativeBypassAsync(true);

        UseTgWsCB.Checked += (_, _) => AnimateExpander(TgWsSilentSub, true, animate: true);
        UseTgWsCB.Unchecked += (_, _) => AnimateExpander(TgWsSilentSub, false, animate: true);
        AutoAppCB.Checked += (_, _) => SetStartMinimizedVisible(true, animate: true);
        AutoAppCB.Unchecked += (_, _) =>
        {
            StartMinimizedCB.IsChecked = false;
            SetStartMinimizedVisible(false, animate: true);
        };

        if (_settings.RememberWindowSize)
        {
            if (!double.IsNaN(_settings.WindowWidth)) Width = _settings.WindowWidth;
            if (!double.IsNaN(_settings.WindowHeight)) Height = _settings.WindowHeight;
            RestoreWindowPosition();
        }

        _savePosTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        _savePosTimer.Tick += (_, _) =>
        {
            _savePosTimer.Stop();
            SaveWindowPosition();
        };
        SizeChanged += (_, _) => { _savePosTimer?.Stop(); _savePosTimer?.Start(); };
        LocationChanged += (_, _) => { _savePosTimer?.Stop(); _savePosTimer?.Start(); };

        _ = EnsureBaselineBackupAsync();

        if (!SettingsService.IsOnboarded)
            ShowOnboarding();
        else
        {
            FadeIn();
            _ = WriteStartupLogAsync();
            OfferZapret2ToUpgradedUsers();
            CheckInternetOnStart();
            StartActiveAppsMonitor();
            CheckInitialServiceState();
            if (!_settings.MaxPerformance) _ = CheckConflictingProgramsAsync();
            _ = Task.Run(ZapretExtraDomains.EnsureTelegramLinksForZapret2);
            InitializeVersionFiles();

            if (_settings.AutoUpdates)
            {
                CheckForUpdatesBackgroundAsync();
            }
        }
        InitNetworkMonitor();

        if (_settings.AutoEacBypass)
        {
            AntiCheatBypassService.StartWatcher(OnAntiCheatDetected);
        }

        HandOverTgWsProxyAutostart();
        if (SettingsService.IsOnboarded && _settings.EnableVpn && _settings.AutostartVpn &&
            Environment.GetCommandLineArgs().Contains("--autostart"))
            _ = VpnDetails.StartOnWindowsLaunchAsync();
        if (_settings.AutostartTgWsProxy
            && _settings.EnableTgWsProxy
            && !string.IsNullOrEmpty(_settings.TgWsProxyPath)
            && File.Exists(_settings.TgWsProxyPath)
            && !TgWsProxySettingsService.IsRunning())
        {
            _ = StartTgWsProxyOnLaunchAsync();
        }

        LogBox.PreviewMouseLeftButtonDown += LogBox_PreviewMouseLeftButtonDown;
        LogBox.PreviewMouseMove += LogBox_PreviewMouseMove;

        SubscribeSmoothScroll(AvailableList);
        SubscribeSmoothScroll(ActiveList);
        SubscribeSmoothScroll(ListsAvailableList);
        SubscribeSmoothScroll(ListsActiveList);

        if (StartsHiddenInTray)
        {
            Hide();
            UncloakAfterTrayStart();
            ShowActivated = true;
            _firstShowAfterTrayStart = true;
            _auroraTimer?.Stop();
            _monitorTimer?.Stop();
            _netTimer?.Stop();
            _pingTimer?.Stop();
        }
        else if (Environment.GetCommandLineArgs().Contains("--autostart"))
        {
            _ = RefreshFrameWhenDesktopReadyAsync();
        }
    }

    private void UncloakAfterTrayStart()
    {
        if (!_cloakedForTrayStart) return;
        _cloakedForTrayStart = false;
        SetCloak(new System.Windows.Interop.WindowInteropHelper(this).Handle, false);
    }

    private async Task RefreshFrameWhenDesktopReadyAsync()
    {
        try
        {
            await UserLauncher.WaitForDesktopAsync(TimeSpan.FromSeconds(60));
            await Task.Delay(TimeSpan.FromSeconds(1));
            ForceFreshFrame();
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось обновить окно после входа в Windows: {ex.Message}", "warn");
        }
    }

    private void ForceFreshFrame()
    {
        Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () =>
        {
            if (!IsVisible || WindowState != WindowState.Normal || double.IsNaN(Width)) return;
            double width = Width;
            InvalidateVisual();
            Width = width + 1;
            Dispatcher.BeginInvoke(DispatcherPriority.Loaded, () => { Width = width; });
        });
    }

    private void OnSizeChanged(object sender, SizeChangedEventArgs e)
    {
        UpdateMainGridClip();
    }

    private bool _systemRoundedCorners;

    private void UpdateMainGridClip()
    {
        if (_systemRoundedCorners)
        {
            MainGrid.Clip = null;
            return;
        }

        var rect = new RectangleGeometry(
            new Rect(0, 0, MainGrid.ActualWidth, MainGrid.ActualHeight),
            11, 11);
        MainGrid.Clip = rect;
    }

    private void InitTray()
    {
        _trayIcon = new System.Windows.Forms.NotifyIcon
        {
            Icon = System.Drawing.Icon.ExtractAssociatedIcon(Environment.ProcessPath!),
            Visible = true,
            Text = ForkIdentity.AppName
        };

        _trayIcon.MouseClick += (_, e) =>
        {
            if (e.Button == System.Windows.Forms.MouseButtons.Left)
                ShowFromTray();
            else if (e.Button == System.Windows.Forms.MouseButtons.Right)
                ShowTrayMenu();
        };
    }

    private void ShowTrayMenu()
    {
        if ((DateTime.UtcNow - TrayPopup.LastClosedTime).TotalMilliseconds < 300)
            return;

        foreach (Window win in System.Windows.Application.Current.Windows)
        {
            if (win is TrayPopup popupWin)
            {
                popupWin.Close();
                return;
            }
        }

        var popup = new TrayPopup { Owner = this };

        popup.Left = -9999;
        popup.Top  = -9999;
        popup.Show();
        popup.UpdateLayout();

        var pos    = System.Windows.Forms.Cursor.Position;
        var screen = System.Windows.Forms.Screen.FromPoint(pos);

        double popupW = popup.ActualWidth;
        double popupH = popup.ActualHeight;

        var dpi = VisualTreeHelper.GetDpi(this);
        double sx = dpi.DpiScaleX;
        double sy = dpi.DpiScaleY;

        double cursorX = pos.X / sx;
        double cursorY = pos.Y / sy;

        var work = TaskbarArea.ExcludeAutoHidden(screen.Bounds, screen.WorkingArea);
        double workLeft   = work.Left   / sx;
        double workRight  = work.Right  / sx;
        double workTop    = work.Top    / sy;
        double workBottom = work.Bottom / sy;

        double left = cursorX - popupW;
        double top  = cursorY - popupH;

        if (left < workLeft) left = workLeft + 4;
        if (left + popupW > workRight) left = workRight - popupW - 4;
        if (top < workTop) top = workTop + 4;
        if (top + popupH > workBottom) top = workBottom - popupH - 4;

        popup.Left = left;
        popup.Top  = top;
        popup.Activate();
    }

    protected override void OnStateChanged(EventArgs e)
    {
        base.OnStateChanged(e);
        if (WindowState == WindowState.Normal)
        {
            _auroraTimer?.Start();
            _ = Task.Run(async () =>
            {
                await Task.Delay(350);
                Dispatcher.Invoke(() =>
                {
                    _monitorTimer?.Start();
                    _netTimer?.Start();
                    _pingTimer?.Start();
                });
            });
        }
    }

    public void ShowFromTray()
    {
        bool wasClosedToTray = _wasClosedToTray || !IsVisible || Visibility != Visibility.Visible;
        _wasClosedToTray = false;
        bool firstShowAfterTrayStart = _firstShowAfterTrayStart;
        _firstShowAfterTrayStart = false;
        UncloakAfterTrayStart();
        ShowActivated = true;

        Show();
        WindowState = WindowState.Normal;
        BringBackIfOffScreen();
        Activate();
        if (firstShowAfterTrayStart) ForceFreshFrame();

        var helper = new System.Windows.Interop.WindowInteropHelper(this);
        if (helper.Handle != IntPtr.Zero)
            SetForegroundWindow(helper.Handle);

        _auroraTimer?.Start();
        RunPostponedSpeedTest();
        Dispatcher.BeginInvoke(ShowPendingConflicts, DispatcherPriority.ApplicationIdle);

        if (wasClosedToTray && MainPage != null && MainPage.Visibility == Visibility.Visible && SettingsService.IsOnboarded)
        {
            if (EntranceCurtain != null)
            {
                EntranceCurtain.Visibility = Visibility.Visible;
                EntranceCurtain.Opacity = 1;
            }
            PlayEpicMainEntranceAnimation(0);
        }

        _ = Task.Run(async () =>
        {
            await Task.Delay(350);
            Dispatcher.Invoke(() =>
            {
                _monitorTimer?.Start();
                _netTimer?.Start();
                _pingTimer?.Start();
            });
        });
    }

    public void StartAuroraTimer()
    {
        _auroraTimer?.Start();
    }

    private bool _exitInProgress;

    private async void ExitApp(bool restart = false)
    {
        if (_exitInProgress) return;
        _exitInProgress = true;
        IsEnabled = false;
        try
        {
            if (VpnDetails.IsConnected || VpnDetails.IsArmed || VpnDetails.ConnectionPhase.Length > 0)
                await Services.Vpn.VpnRuntime.Instance.DisconnectAsync(release: true);
            if (restart && Environment.ProcessPath is { Length: > 0 } path)
                Process.Start(new ProcessStartInfo(path, "--restarted") { UseShellExecute = true })?.Dispose();
        }
        catch (Exception ex)
        {
            _exitInProgress = false;
            IsEnabled = true;
            await VpnDetails.RefreshProtectionAsync(ex.Message);
            ShowNotification("Не удалось завершить работу", ex.Message, isError: true);
            return;
        }

        _forceClose = true;
        _trayIcon.Visible = false;
        _trayIcon.Dispose();
        System.Windows.Application.Current.Shutdown();
    }

    private async Task StartTgWsProxyOnLaunchAsync()
    {
        try
        {
            await Task.Delay(TimeSpan.FromSeconds(2));
            await UserLauncher.WaitForDesktopAsync(TimeSpan.FromSeconds(60));
            if (TgWsProxySettingsService.IsRunning()) return;
            StartTgWsProxyWithActivation();
        }
        catch (Exception ex)
        {
            AppendLog($"TgWsProxy не запущен при старте: {ex.Message}", "error");
        }
    }

    private void HandOverTgWsProxyAutostart()
    {
        if (!_settings.AutostartTgWsProxy || !_settings.EnableTgWsProxy || !_settings.AutostartApp) return;
        if (TgWsProxySettingsService.RemoveOwnAutostart())
            AppendLog("TgWsProxy: его собственный автозапуск выключен, теперь его запускает Nespamfix. Так он не запустится дважды и не покажет окно «уже запущен».");
    }

    private async Task ActivateTgWsProxyAsync()
    {
        if (_settings.TgWsProxySilentStart) return;
        try
        {
            await Task.Delay(2500);

            string? proxyUrl = await Task.Run(() => GetTgWsProxyUrl());

            if (!string.IsNullOrEmpty(proxyUrl))
            {
                UserLauncher.Open(proxyUrl);
            }
            else
            {
                await Task.Run(() => ClickTrayIconByProcess("TgWsProxy"));
            }
        }
        catch
        {
        }
    }

    private string? GetTgWsProxyUrl()
    {
        try
        {
            string appData = Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData);
            string configPath = Path.Combine(appData, "TgWsProxy", "config.json");

            if (File.Exists(configPath))
            {
                string json = File.ReadAllText(configPath);
                string? host = ExtractJsonValue(json, "host");
                string? port = ExtractJsonValue(json, "port");
                string? secret = ExtractJsonValue(json, "secret");

                if (!string.IsNullOrEmpty(host) && !string.IsNullOrEmpty(port) && !string.IsNullOrEmpty(secret))
                {
                    string linkHost = host == "0.0.0.0" ? "127.0.0.1" : host;
                    return $"tg://proxy?server={linkHost}&port={port}&secret=dd{secret}";
                }
            }

            return null;
        }
        catch
        {
            return null;
        }
    }

    private string? ExtractJsonValue(string json, string key)
    {
        try
        {
            string pattern = $"\"{key}\"\\s*:\\s*\"?([^,\"}}]+)\"?";
            var match = System.Text.RegularExpressions.Regex.Match(json, pattern);
            if (match.Success)
            {
                return match.Groups[1].Value.Trim();
            }
        }
        catch { }
        return null;
    }

    private void ClickTrayIconByProcess(string processName)
    {
        try
        {
            IntPtr taskbarHandle = FindWindow("Shell_TrayWnd", null);
            if (taskbarHandle == IntPtr.Zero) return;

            IntPtr trayHandle = FindWindowEx(taskbarHandle, IntPtr.Zero, "TrayNotifyWnd", null);
            if (trayHandle == IntPtr.Zero) return;

            IntPtr sysPagerHandle = FindWindowEx(trayHandle, IntPtr.Zero, "SysPager", null);
            if (sysPagerHandle == IntPtr.Zero) return;

            IntPtr notificationAreaHandle = FindWindowEx(sysPagerHandle, IntPtr.Zero, "ToolbarWindow32", null);
            if (notificationAreaHandle == IntPtr.Zero) return;

            int buttonCount = (int)SendMessage(notificationAreaHandle, TB_BUTTONCOUNT, IntPtr.Zero, IntPtr.Zero);

            if (buttonCount > 0)
            {
                if (GetClientRect(notificationAreaHandle, out RECT rect))
                {
                    int centerX = (rect.Right - rect.Left) / 2;
                    int centerY = (rect.Bottom - rect.Top) / 2;

                    POINT pt = new POINT { X = centerX, Y = centerY };
                    ClientToScreen(notificationAreaHandle, ref pt);

                    SetCursorPos(pt.X, pt.Y);
                    Thread.Sleep(100);
                    mouse_event(MOUSEEVENTF_LEFTDOWN, pt.X, pt.Y, 0, UIntPtr.Zero);
                    Thread.Sleep(50);
                    mouse_event(MOUSEEVENTF_LEFTUP, pt.X, pt.Y, 0, UIntPtr.Zero);
                }
            }
        }
        catch
        {
        }
    }

    private async void ServicesBtn_Click(object s, RoutedEventArgs e)
    {

        UpdateSelectedConfigDisplay();
        UpdateServicesDnsValue();
        _ = VpnDetails.RefreshProtectionAsync();

        AnimateServicesPanel(true);

        await UpdateVersionStatusAsync();
    }

    private bool CloseServicesPanel(bool immediately = false)
    {
        if (!_servicesOpen && ServicesLayer.Visibility != Visibility.Visible) return true;
        if (VpnServicesView.Visibility == Visibility.Visible && !VpnDetails.CommitSettings()) return false;
        ResetBackupTransientState();
        ResetDnsTransientState();
        AnimateServicesPanel(false, immediately);
        return true;
    }

    private void ResetServicesPanelViews()
    {
        ServicesPanel.Width = ServicesPanelWidth;
        _vpnPageOpen = false;
        MainServicesView.Visibility = Visibility.Visible;
        SetVpnSiblingViewsVisibility(Visibility.Visible);
        VpnViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        VpnViewTrans.X = ServicesPanelWidth;
        VpnServicesView.Visibility = Visibility.Collapsed;
        VpnDetails.ResetPage();
        HeaderDnsView.Visibility = Visibility.Collapsed;
        ResetDnsTransientState();
        HeaderExtraFeaturesView.Visibility = Visibility.Collapsed;
        HeaderMainView.Visibility = Visibility.Visible;
        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        MainViewTrans.X = 0;
        DnsViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        DnsViewTrans.X = ServicesPanelWidth;
        ExtraFeaturesViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        ExtraFeaturesViewTrans.X = ServicesPanelWidth;
        HeaderBackupView.Visibility = Visibility.Collapsed;
        ResetBackupTransientState();
        BackupViewTrans.BeginAnimation(TranslateTransform.XProperty, null);
        BackupViewTrans.X = ServicesPanelWidth;
    }

    private void ServicesCloseBtn_Click(object s, RoutedEventArgs e) => CloseServicesPanel();
    private void ServicesBackdrop_Click(object s, MouseButtonEventArgs e) => CloseServicesPanel();

    private enum ServiceToggleState { Stopped, Starting, Running, Stopping }

    private async void ZapretToggle_Click(object s, RoutedEventArgs e)
    {
        if (_zapretBusy > 0)
        {
            UiLog($"Zapret: клик проигнорирован, операция уже идёт (busy={_zapretBusy})");
            return;
        }
        if (RefuseWhileBypassBusy()) return;

        var st = DiagnosticsEngine.CheckAppStatus();
        UiLog($"Zapret: КЛИК по кнопке. Факт до клика: winws={(st.ZapretRunning ? st.ZapretProcName : "нет")}, путь «{_settings.ZapretPath}» → {(st.ZapretRunning ? "останавливаю" : "запускаю")}");
        BeginZapretOperation(st.ZapretRunning ? ServiceToggleState.Stopping : ServiceToggleState.Starting);
        bool startFailed = false;

        try
        {
            if (st.ZapretRunning)
            {
                AppendLog("Выключаю Zapret…", "info");
                if (await ZapretServiceController.StopAsync())
                {
                    SoundService.PlayPowerOff();
                    AppendLog("Zapret выключен", "ok");
                }
                else
                {
                    SoundService.PlayFinal(success: false);
                    AppendLog(ZapretServiceController.LastError ?? "Не удалось остановить Zapret", "warn");
                }
                _zapretToggleFails = 0;
                return;
            }

            if (string.IsNullOrEmpty(_settings.ZapretPath) || !File.Exists(_settings.ZapretPath))
            {
                UiLog($"Zapret: путь не задан или файла нет, запуск отменён");
                return;
            }

            var isServiceBat = System.IO.Path.GetFileName(_settings.ZapretPath).Equals("service.bat", StringComparison.OrdinalIgnoreCase);
            if (isServiceBat)
            {
                var cache = ZapretConfigService.LoadCache();
                UiLog($"Zapret: кэш конфигов: {(cache is null ? "нет" : $"есть, текущий «{cache.CurrentConfig}», valid={cache.ValidConfigs.Count}")}");
                if (cache == null || !cache.HasAnyConfigs)
                {
                    UiLog("Zapret: конфигов нет, показываю окно «нужно сканирование»");
                    ShowFullScanRequiredNotification(
                        "Конфиги Zapret не найдены",
                        "Приложение не смогло обнаружить рабочие конфиги для Zapret.\n\n" +
                        "Сначала пройдите полное сканирование, чтобы Nespamfix нашёл доступные конфиги и подготовил запуск сервиса.");
                    _zapretToggleFails = 0;
                    return;
                }

                if (string.IsNullOrEmpty(cache.CurrentConfig))
                {
                    AppendLog("Стратегия Zapret не выбрана. Выберите её: «Сервисы» → «Стратегия».", "warn");
                    _zapretToggleFails = 0;
                    return;
                }

                AppendLog($"Запускаю Zapret ({cache.GetDisplayName(cache.CurrentConfig)})…", "info");
                startFailed = !await ZapretConfigService.ApplyConfigAsync(_settings.ZapretPath, cache.CurrentConfig);
            }
            else
            {
                AppendLog("Выберите service.bat из папки Nespamfix.", "warn");
                return;
            }

            startFailed |= !ZapretServiceController.IsWinwsRunning();
            AppendLog(startFailed ? ZapretConfigService.LastApplyError ?? AdminRights.ZapretStartFailedText : "Zapret запущен",
                startFailed ? "error" : "ok");
            UiLog($"Zapret: проверка после запуска: winws {(startFailed ? "НЕ запущен" : "запущен")}, неудач подряд={_zapretToggleFails + (startFailed ? 1 : 0)}");
            if (!startFailed)
            {
                _zapretToggleFails = 0;
                CheckYoutubePreviewPin();
            }
        }
        catch (Exception ex)
        {
            UiLog($"Zapret: исключение {ex.GetType().Name}: {ex.Message}");
            AppendLog($"Zapret: {ex.Message}", "error");
        }
        finally
        {
            EndZapretOperation();
        }

        if (startFailed)
        {
            SetRepairAttention(true);
            OfferAntivirusHelp(ZapretConfigService.LastApplyError);
            TrackZapretStartFail();
        }
    }

    private async void TgWsToggle_Click(object s, RoutedEventArgs e)
    {
        if (_tgWsBusy > 0)
        {
            UiLog($"TgWsProxy: клик проигнорирован, операция уже идёт (busy={_tgWsBusy})");
            return;
        }
        if (RefuseWhileBypassBusy()) return;

        var st = DiagnosticsEngine.CheckAppStatus();
        UiLog($"TgWsProxy: КЛИК по кнопке. Факт до клика: {(st.TgWsProxyRunning ? "запущен" : "не запущен")} → {(st.TgWsProxyRunning ? "останавливаю" : "запускаю")}");
        BeginTgWsOperation(st.TgWsProxyRunning ? ServiceToggleState.Stopping : ServiceToggleState.Starting);

        try
        {
            if (st.TgWsProxyRunning)
            {
                AppendLog("Выключаю TgWsProxy…", "info");
                foreach (var p in ForkIdentity.OwnedProcesses("TgWsProxy"))
                {
                    try
                    {
                        UiLog($"TgWsProxy: завершаю PID {p.Id}");
                        p.Kill(true);
                        p.WaitForExit(3000);
                    }
                    catch (Exception ex)
                    {
                        UiLog($"TgWsProxy: PID {p.Id} не завершён: {ex.Message}");
                        AppendLog($"Не удалось остановить TgWsProxy: {ex.Message}", "warn");
                    }
                    finally { p.Dispose(); }
                }

                var waitClock = Stopwatch.StartNew();
                while (DiagnosticsEngine.CheckAppStatus().TgWsProxyRunning && waitClock.ElapsedMilliseconds < 3000)
                    await Task.Delay(200);
                UiLog($"TgWsProxy: после остановки процесс {(DiagnosticsEngine.CheckAppStatus().TgWsProxyRunning ? "ВСЁ ЕЩЁ виден" : "исчез")} через {waitClock.ElapsedMilliseconds} мс");
                if (DiagnosticsEngine.CheckAppStatus().TgWsProxyRunning)
                {
                    SoundService.PlayFinal(success: false);
                    AppendLog("Не удалось остановить TgWsProxy", "warn");
                    return;
                }
                SoundService.PlayPowerOff();
                AppendLog("TgWsProxy выключен", "ok");
                return;
            }

            if (string.IsNullOrEmpty(_settings.TgWsProxyPath) || !File.Exists(_settings.TgWsProxyPath))
            {
                AppendLog("Файл TgWsProxy не найден. Проверьте путь в настройках.", "error");
                return;
            }

            UiLog($"TgWsProxy: запускаю «{_settings.TgWsProxyPath}»");
            AppendLog("Запускаю TgWsProxy…", "info");
            using var proxy = ForkIdentity.LaunchPortableProxy(_settings.TgWsProxyPath);
            await ActivateTgWsProxyAsync();
            AppendLog("TgWsProxy запущен", "ok");
        }
        catch (Exception ex)
        {
            UiLog($"TgWsProxy: исключение {ex.GetType().Name}: {ex.Message}");
            AppendLog($"TgWsProxy: {ex.Message}", "error");
        }
        finally
        {
            EndTgWsOperation();
        }
    }

    private void BeginZapretOperation(ServiceToggleState state)
    {
        _zapretBusy++;
        _zapretOperationClock.Restart();
        UiLog($"Zapret: начало операции {state}, busy={_zapretBusy}");
        ApplyToggleState(ZapretToggleBtn, ZapretToggleProgress, state, "начало операции");
    }

    private void EndZapretOperation()
    {
        if (_zapretBusy > 0) _zapretBusy--;
        UiLog($"Zapret: конец операции за {_zapretOperationClock.ElapsedMilliseconds} мс, busy={_zapretBusy}{(_zapretBusy == 0 ? "" : ", ещё идёт другая операция")}");
        if (_zapretBusy > 0) return;

        ApplyZapretStatus(ZapretServiceController.IsWinwsRunning(), "конец операции (свежий статус)");
        DiscardPendingStatusRequests();
        UpdateActiveApps();
    }

    private void BeginTgWsOperation(ServiceToggleState state)
    {
        _tgWsBusy++;
        _tgWsOperationClock.Restart();
        UiLog($"TgWsProxy: начало операции {state}, busy={_tgWsBusy}");
        ApplyToggleState(TgWsToggleBtn, TgWsToggleProgress, state, "начало операции");
    }

    private void EndTgWsOperation()
    {
        if (_tgWsBusy > 0) _tgWsBusy--;
        UiLog($"TgWsProxy: конец операции за {_tgWsOperationClock.ElapsedMilliseconds} мс, busy={_tgWsBusy}");
        if (_tgWsBusy > 0) return;

        ApplyTgWsStatus(DiagnosticsEngine.CheckAppStatus().TgWsProxyRunning, "конец операции (свежий статус)");
        DiscardPendingStatusRequests();
        UpdateActiveApps();
    }

    internal bool IsZapretSwitching => _zapretBusy > 0;

    internal bool IsTgWsSwitching => _tgWsBusy > 0;

    internal void BeginTrayZapretOperation(bool stopping) =>
        BeginZapretOperation(stopping ? ServiceToggleState.Stopping : ServiceToggleState.Starting);

    internal void EndTrayZapretOperation()
    {
        EndZapretOperation();
        if (!IsZapretSwitching) SyncButtonWithRunningServices();
    }

    internal void BeginTrayTgWsOperation(bool stopping) =>
        BeginTgWsOperation(stopping ? ServiceToggleState.Stopping : ServiceToggleState.Starting);

    internal void EndTrayTgWsOperation()
    {
        EndTgWsOperation();
        if (!IsTgWsSwitching) SyncButtonWithRunningServices();
    }

    private static void UiLog(string message) => ServiceDebugLog.Write("ui", message);

    private static readonly SolidColorBrush StatusRunningBrush = CreateFrozenBrush(0x22, 0xc5, 0x5e);
    private static readonly SolidColorBrush StatusStoppedBrush = CreateFrozenBrush(0x88, 0x88, 0x88);
    private static readonly SolidColorBrush ServicesStatusOffBrush = CreateFrozenBrush(0xa1, 0xa1, 0xaa);
    private static readonly SolidColorBrush NetworkErrorBrush = CreateFrozenBrush(0xef, 0x44, 0x44);
    private const int NETWORK_CHECK_EVERY_TICKS = 3;

    private static SolidColorBrush CreateFrozenBrush(byte r, byte g, byte b)
    {
        var brush = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(r, g, b));
        brush.Freeze();
        return brush;
    }

    private void ApplyZapretStatus(bool running, string source)
    {
        var brush = running ? StatusRunningBrush : StatusStoppedBrush;
        ZapretDot.Fill = brush;
        ZapretDot2.Fill = running ? brush : ServicesStatusOffBrush;
        ZapretStatusLbl.Text = running ? "Работает" : "Выключен";
        ZapretStatusLbl.Foreground = running ? brush : ServicesStatusOffBrush;
        LogStatusLabel("Zapret", ZapretStatusLbl.Text, source, ref _lastZapretLabel);
        ApplyToggleState(ZapretToggleBtn, ZapretToggleProgress,
            running ? ServiceToggleState.Running : ServiceToggleState.Stopped, source);
                UpdateActiveConfigDisplay(running);
        UpdateSelectedConfigDisplay();
        if (running && !_servicesZapretRunning) _servicesError = false;
        if (running) SetRepairAttention(false);
        _servicesZapretRunning = running;
        UpdateServicesCard();
    }

    private void ApplyTgWsStatus(bool running, string source)
    {
        var brush = running ? StatusRunningBrush : StatusStoppedBrush;
        TgWsDot.Fill = brush;
        TgWsDot2.Fill = running ? brush : ServicesStatusOffBrush;
        TgWsStatusLbl.Text = running ? "Работает" : "Выключен";
        TgWsStatusLbl.Foreground = running ? brush : ServicesStatusOffBrush;
        LogStatusLabel("TgWsProxy", TgWsStatusLbl.Text, source, ref _lastTgWsLabel);
        ApplyToggleState(TgWsToggleBtn, TgWsToggleProgress,
            running ? ServiceToggleState.Running : ServiceToggleState.Stopped, source);
                if (running && !_servicesTgWsRunning) _servicesError = false;
        _servicesTgWsRunning = running;
        UpdateServicesCard();
    }

    private static void LogStatusLabel(string service, string text, string source, ref string? lastText)
    {
        if (lastText == text) return;
        UiLog($"{service}: надпись статуса «{text}», точки и иконка {(text == "Работает" ? "зелёные" : "серые")} (источник: {source})");
        lastText = text;
    }

    private void ApplyToggleState(Button btn, System.Windows.Controls.ProgressBar progress, ServiceToggleState state, string source)
    {
        bool isRunningStyle = state is ServiceToggleState.Running or ServiceToggleState.Starting;
        btn.Tag = isRunningStyle ? "On" : "Off";
        btn.IsEnabled = state is ServiceToggleState.Stopped or ServiceToggleState.Running;
        btn.Content = state switch
        {
            ServiceToggleState.Running => "Остановить",
            ServiceToggleState.Starting => "Запуск...",
            ServiceToggleState.Stopping => "Остановка...",
            _ => "Запустить"
        };
        progress.Visibility = state is ServiceToggleState.Starting or ServiceToggleState.Stopping
            ? Visibility.Visible
            : Visibility.Collapsed;

        if (btn == ZapretToggleBtn) _zapretGlowRunning = state == ServiceToggleState.Running;
        if (btn == TgWsToggleBtn) _tgWsGlowRunning = state == ServiceToggleState.Running;
        RefreshServiceGlows();

        var statusLabel = btn == ZapretToggleBtn ? ZapretStatusLbl : btn == TgWsToggleBtn ? TgWsStatusLbl : null;
        if (statusLabel is not null && state is ServiceToggleState.Starting or ServiceToggleState.Stopping)
            statusLabel.Text = state == ServiceToggleState.Starting ? "Запускается…" : "Выключается…";

        var snapshot = $"state={state}, текст «{btn.Content}», активна={btn.IsEnabled}, переключатель={(isRunningStyle ? "вкл" : "выкл")}, прогресс-бар={(progress.Visibility == Visibility.Visible ? "ВИДЕН" : "скрыт")}";
        if (!_lastToggleSnapshot.TryGetValue(btn.Name, out var previous) || previous != snapshot)
        {
            _lastToggleSnapshot[btn.Name] = snapshot;
            UiLog($"{btn.Name}: {snapshot} (источник: {source})");
        }
    }

    private void ShowConfigWindow(bool testMode, Action<Views.ZapretConfigWindow>? onClosed = null, string? selectedConfig = null)
    {
        if (_experimentalStrategyCancellation is not null) return;
        if (_configWindow is not null && _configWindow.IsVisible && !Controls.WindowEnter.IsLeaving(_configWindow))
        {
            _configWindow.Activate();
            return;
        }
        if (_configWindow is not null)
        {
            _configWindow.Close();
            _configWindow = null;
        }

        if (string.IsNullOrEmpty(_settings.ZapretPath) || !File.Exists(_settings.ZapretPath))
            return;

        var w = new Views.ZapretConfigWindow(_settings.ZapretPath, testMode, selectedConfig);
        _configWindow = w;
        w.Owner = this;
        w.Closed += (_, _) =>
        {
            if (ReferenceEquals(_configWindow, w)) _configWindow = null;
            else if (_configWindow is not null) return;
            UpdateDiscordSection();
            onClosed?.Invoke(w);
            if (!w.ConfigWasApplied && w.ConfigToRestore is { Length: > 0 } previous)
                _ = RestoreZapretAfterTestAsync(previous);
        };
        w.Show();
        UpdateDiscordSection();
    }

    private async Task RestoreZapretAfterTestAsync(string configName)
    {
        try
        {
            await Task.Delay(TimeSpan.FromSeconds(2));
            if (Dispatcher.HasShutdownStarted || _configWindow is not null || IsBypassBusy) return;
            if (ZapretServiceController.IsWinwsRunning()) return;

            AppendLog("Проверка закрыта без выбора стратегии, возвращаю прежнюю…", "info");
            bool restored = await ZapretConfigService.ApplyConfigAsync(_settings.ZapretPath, configName);
            AppendLog(restored ? "Zapret снова включён" : ZapretConfigService.LastApplyError ?? "Zapret не включился", restored ? "ok" : "error");
            UpdateActiveApps();
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось вернуть Zapret: {ex.Message}", "error");
        }
    }

    private void TestConfigsBtn_Click(object s, RoutedEventArgs e)
    {
        ShowConfigWindow(testMode: true);
    }

    private async void SelectConfigBtn_Click(object s, RoutedEventArgs e)
    {
        if (string.IsNullOrEmpty(_settings.ZapretPath) || !File.Exists(_settings.ZapretPath))
            return;

        if (_configWindow is not null && _configWindow.IsVisible && !Controls.WindowEnter.IsLeaving(_configWindow))
        {
            _configWindow.Activate();
            return;
        }
        if (_configWindow is not null)
        {
            _configWindow.Close();
            _configWindow = null;
        }

        var cache = ZapretConfigService.LoadCache();
        if (cache == null || !cache.HasAnyConfigs)
        {
            ShowFullScanRequiredNotification();
            return;
        }

        ShowConfigWindow(testMode: false, onClosed: async (w) =>
        {
            UpdateSelectedConfigDisplay();

            if (w.ConfigWasApplied)
            {
                var applied = ZapretConfigService.LoadCache();
                if (applied is not null && !string.IsNullOrEmpty(applied.CurrentConfig))
                    AppendLog($"Стратегия изменена: {applied.GetDisplayName(applied.CurrentConfig)}", "ok");
                var status = DiagnosticsEngine.CheckAppStatus();
                if (!status.ZapretRunning)
                {
                    ZapretToggle_Click(this, new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
                }
                else
                {

                }
            }

        });
    }

    private void ModsBtn_Click(object s, RoutedEventArgs e)
    {
        CloseServicesPanel();
        ShowModsPage();
    }

    private void ModsNavBtn_Click(object s, RoutedEventArgs e)
    {
        StopConnectionAnalysis();
        ShowModsPage();
    }

    private void ShowModsPage()
    {
        bool alreadyOpen = ModsPage.IsVisible;
        StopConnectionAnalysis();
        MainPage.Visibility = Visibility.Collapsed;
        FaqPage.Visibility = Visibility.Collapsed;
        DiagPage.Visibility = Visibility.Collapsed;
        ModsPage.Visibility = Visibility.Visible;

        ModsNavBtn.Foreground = NetFix.Services.ThemeService.WhiteBrush;
        ServicesBtn.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        FaqNavBtn.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        DiagNavBtn.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

        if (alreadyOpen)
        {
            if (ModsHomeScreen.Visibility != Visibility.Visible)
            {
                ShowModsSubScreen(ModsHomeScreen, "Моды");
                _modsHomeActiveShown = null;
                RenderModsHome();
                PlayEnterAnimation(ModsHomeScreen, 12, 0.28);
            }
            return;
        }

        SetCornerGlow(ModsCornerGlow);
        ShowModsSubScreen(ModsHomeScreen, "Моды");

        if (!_modsLoaded)
        {
            ModScanner.EnsureDirectories();
            AutoHostsModService.EnsureAutoMods();
            RefreshMods();
            _modsLoaded = true;
            UpdateModsStatus();
            ResetArrows();
        }
        _modsHomeActiveShown = null;
        RenderModsHome();
        ApplyGlowToCards(ModsPage);
        PlayPageEnterAnimation(ModsPage, ModsCornerGlow, 18, 0.34);
        OfferRecommendedModsOnFirstVisit();
    }

    private void ShowModsSubScreen(Grid screen, string title)
    {
        ModsHomeScreen.Visibility = Visibility.Collapsed;
        ModsStrategyListScreen.Visibility = Visibility.Collapsed;
        ModsFileEditorScreen.Visibility = Visibility.Collapsed;
        ModsImportScreen.Visibility = Visibility.Collapsed;
        ModsStrategiesScreen.Visibility = Visibility.Collapsed;
        ModsListsScreen.Visibility = Visibility.Collapsed;
        ModsHostsScreen.Visibility = Visibility.Collapsed;
        ModsListsChoiceScreen.Visibility = Visibility.Collapsed;
        ModsMyModsScreen.Visibility = Visibility.Collapsed;
        ModsEditorScreen.Visibility = Visibility.Collapsed;
        screen.Visibility = Visibility.Visible;
        ModsHeaderTitle.Text = title;

        var showStatus = screen == ModsListsScreen || screen == ModsHostsScreen || screen == ModsMyModsScreen;
        ModsHeaderStatus.Visibility = showStatus ? Visibility.Visible : Visibility.Collapsed;
        ModsHeaderActions.Visibility = screen == ModsStrategyListScreen ? Visibility.Visible : Visibility.Collapsed;
        ModsEditorActions.Visibility = screen == ModsFileEditorScreen ? Visibility.Visible : Visibility.Collapsed;
        ModsImportActions.Visibility = screen == ModsImportScreen ? Visibility.Visible : Visibility.Collapsed;
        if (showStatus) ModsStatusText.Text = "";
    }

    private void ModsBackBtn_Click(object s, RoutedEventArgs e)
    {
        if (ModsImportScreen.Visibility == Visibility.Visible)
        {
            CloseModImport();
            return;
        }
        if (ModsFileEditorScreen.Visibility == Visibility.Visible && FileEditorDirty)
        {
            ConfirmLeaveEditorFile(() =>
            {
                ResetEditorFile();
                ModsBackBtn_Click(s, e);
            });
            return;
        }
        if (ModsFileEditorScreen.Visibility == Visibility.Visible && LeaveFileEditorToReturnScreen())
            return;
        if (ModsHomeScreen.Visibility == Visibility.Visible)
        {
            ModsPage.Visibility = Visibility.Collapsed;
            MainPage.Visibility = Visibility.Visible;
            ModsNavBtn.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            PlayEnterAnimation(MainPage, 0, 0.26);
        }
        else
        {
            ShowModsSubScreen(ModsHomeScreen, "Моды");
            _modsHomeActiveShown = null;
            RenderModsHome();
            PlayEnterAnimation(ModsHomeScreen, 12, 0.28);
        }
    }

    private void ModsCardStrategies_Click(object s, RoutedEventArgs e)
    {
        ShowModsStrategies();
    }

    private void ModsCardLists_Click(object s, RoutedEventArgs e)
    {
        ShowModsSubScreen(ModsListsChoiceScreen, "Списки обхода");
    }

    private void ChoiceDomainLists_Click(object s, RoutedEventArgs e)
    {
        ShowModsTypeList(ModType.List);
    }

    private void ChoiceHostsLists_Click(object s, RoutedEventArgs e)
    {
        ShowModsTypeList(ModType.Hosts);

        _ = AutoHostsModService.UpdateAutoModsMetadataAsync().ContinueWith(_ =>
            Dispatcher.Invoke(() => { if (_modsLoaded) RefreshModsLists(); }));
        _ = AutoHostsModService.RefreshAutoModFilesAsync();

        if (!_hostsWarningShown && _settings.ShowHostsInfoDialog)
        {
            _hostsWarningShown = true;
            ShowHostsWarningDialog(() => { });
        }
    }

    private void ModsCardMyMods_Click(object s, RoutedEventArgs e)
    {
        ShowModsAll();
    }

    private void ModsCardEditor_Click(object s, RoutedEventArgs e)
    {
        _fileEditorReturnScreen = null;
        try
        {
            ShowFileEditor();
        }
        catch (Exception ex)
        {
            AppendLog($"Редактор файлов не открылся: {ex}", "error");
        }
    }

    private void RefreshMods()
    {
        var activeStrategy = _settings.ActiveStrategyMods ?? [];
        var activeLists = _settings.ActiveListMods ?? [];
        var activeHosts = _settings.ActiveHostsMods ?? [];
        _allMods = ModScanner.ScanAll(activeStrategy, activeLists, activeHosts);
        RefreshModsLists();
        SyncActiveStrategyMods();
    }

    private static bool IsStrategyModCompatible(ModEntry mod) =>
        ZapretPaths.GenerationOfBatFile(ModScanner.FindStrategyBat(mod)) == ZapretPaths.Active;

    private void SyncActiveStrategyMods()
    {
        if (string.IsNullOrEmpty(_settings.ZapretPath)) return;

        ZapretConfigService.RemoveAllModConfigs();

        foreach (var mod in _allMods.Where(m => m.Type == ModType.Strategy && m.IsActive && IsStrategyModCompatible(m)))
        {
            var dirName = ModScanner.GetModDirName(mod);
            ZapretConfigService.InstallModBat(_settings.ZapretPath, mod.FolderPath, dirName);
            ZapretConfigService.InjectModConfig(_settings.ZapretPath, mod.Name, dirName);
        }
    }

    private void RefreshModsLists()
    {
        var activeNames = _currentModsTab switch
        {
            ModType.Strategy => _settings.ActiveStrategyMods ?? [],
            ModType.List => _settings.ActiveListMods ?? [],
            ModType.Hosts => _settings.ActiveHostsMods ?? [],
            _ => []
        };

        var activeMods = _allMods
            .Where(m => m.Type == _currentModsTab && m.IsActive)
            .OrderBy(m => { var idx = activeNames.IndexOf(ModScanner.GetModDirName(m)); return idx < 0 ? 999 : idx; })
            .ToList();

        var availableMods = _allMods
            .Where(m => m.Type == _currentModsTab && !m.IsActive)
            .ToList();

        if (_currentModsTab == ModType.Strategy)
        {
            AvailableList.ItemsSource = availableMods;
            ActiveList.ItemsSource = activeMods;
            AvailableList.SelectedItem = null;
            ActiveList.SelectedItem = null;

            AvailableCount.Text = availableMods.Count.ToString();
            ActiveCount.Text = activeMods.Count.ToString();
            ActiveCount.Foreground = new SolidColorBrush(activeMods.Count > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

            ModsApplyBtn.IsEnabled = _strategyDirty;
            ModsApplyBtn.Style = (Style)FindResource(_strategyDirty ? "AccentBtn" : "OutlineBtn");
        }
        else if (_currentModsTab == ModType.List)
        {
            ListsAvailableList.ItemsSource = availableMods;
            ListsActiveList.ItemsSource = activeMods;
            ListsAvailableList.SelectedItem = null;
            ListsActiveList.SelectedItem = null;

            ListsAvailableCount.Text = availableMods.Count.ToString();
            ListsActiveCount.Text = activeMods.Count.ToString();
            ListsActiveCount.Foreground = new SolidColorBrush(activeMods.Count > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

            ListsStatusText.Text = $"Листов: {availableMods.Count + activeMods.Count} | Активных: {activeMods.Count}";
            ListsApplyBtn.IsEnabled = _listsDirty;
            ListsApplyBtn.Style = (Style)FindResource(_listsDirty ? "AccentBtn" : "OutlineBtn");
            ResetListsArrows();
        }
        else if (_currentModsTab == ModType.Hosts)
        {
            HostsAvailableList.ItemsSource = availableMods;
            HostsActiveList.ItemsSource = activeMods;
            HostsAvailableList.SelectedItem = null;
            HostsActiveList.SelectedItem = null;

            HostsAvailableCount.Text = availableMods.Count.ToString();
            HostsActiveCount.Text = activeMods.Count.ToString();
            HostsActiveCount.Foreground = new SolidColorBrush(activeMods.Count > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

            HostsStatusText.Text = $"Листов Hosts: {availableMods.Count + activeMods.Count} | Активных: {activeMods.Count}";
            HostsApplyBtn.IsEnabled = _hostsDirty;
            HostsApplyBtn.Style = (Style)FindResource(_hostsDirty ? "AccentBtn" : "OutlineBtn");
            ResetHostsArrows();
        }

        UpdateModsStatus();
        if (ModsStrategyListScreen.Visibility == Visibility.Visible)
            RenderModsStrategies();
    }

    private void UpdateModsStatus()
    {
        var currentTab = _currentModsTab;
        var allCount = _allMods.Count(m => m.Type == currentTab);

        var activeCount = currentTab switch
        {
            ModType.Strategy => ActiveList.Items.Count,
            ModType.List => ListsActiveList.Items.Count,
            ModType.Hosts => HostsActiveList.Items.Count,
            _ => 0
        };

        var availCount = currentTab switch
        {
            ModType.Strategy => AvailableList.Items.Count,
            ModType.List => ListsAvailableList.Items.Count,
            ModType.Hosts => HostsAvailableList.Items.Count,
            _ => 0
        };

        ModsHeaderStatus.Text = activeCount > 0
            ? $"ВКЛЮЧЕНО: {activeCount} модов"
            : "Нет активных";
        ModsHeaderStatus.Foreground = new SolidColorBrush(activeCount > 0
            ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
            : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

        if (currentTab == ModType.Strategy)
        {
            AvailableCount.Text = availCount.ToString();
            ActiveCount.Text = activeCount.ToString();
            ActiveCount.Foreground = new SolidColorBrush(activeCount > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        }
        else if (currentTab == ModType.List)
        {
            ListsAvailableCount.Text = availCount.ToString();
            ListsActiveCount.Text = activeCount.ToString();
            ListsActiveCount.Foreground = new SolidColorBrush(activeCount > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        }
        else if (currentTab == ModType.Hosts)
        {
            HostsAvailableCount.Text = availCount.ToString();
            HostsActiveCount.Text = activeCount.ToString();
            HostsActiveCount.Foreground = new SolidColorBrush(activeCount > 0
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        }
    }

    private void ResetArrows()
    {
        MoveRightBtn.IsEnabled = false;
        MoveLeftBtn.IsEnabled = false;
        if (MoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (MoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void MoveRightBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        MoveRightBtn.IsEnabled = false;
        MoveLeftBtn.IsEnabled = false;
        if (MoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (MoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, true);
    }

    private void MoveLeftBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        MoveRightBtn.IsEnabled = false;
        MoveLeftBtn.IsEnabled = false;
        if (MoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (MoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, false);
    }

    private void CardToggleActive_Click(object sender, RoutedEventArgs e)
    {
        if (sender is Button btn && btn.Tag is ModEntry mod)
        {
            ToggleModActive(mod, !mod.IsActive);
        }
    }

    private void ToggleModActive(ModEntry mod, bool activate)
    {
        if (activate && mod.Type == ModType.Strategy && !IsStrategyModCompatible(mod))
        {
            AppendLog(ZapretPaths.Active == ZapretPaths.GenerationV2
                ? "Эта стратегия написана для Zapret 1 (в ней winws.exe). Для Zapret 2 нужна стратегия на winws2.exe. Переключитесь на Zapret 1 в настройках."
                : "Эта стратегия написана для Zapret 2 (в ней winws2.exe). Переключитесь на Zapret 2 в настройках.", "warn");
            RefreshModsLists();
            return;
        }
        if (activate && mod.Type == ModType.Hosts)
        {
            var listFile = ModScanner.FindListFile(mod);
            if (listFile != null && File.Exists(listFile))
            {
                try
                {
                    int lineCount = File.ReadLines(listFile).Count(l => !string.IsNullOrWhiteSpace(l));
                    if (lineCount > 10000)
                    {
                        ShowConfirmDialog(
                            "Внимание: Большой список",
                            $"Мод «{mod.Name}» содержит большое количество записей ({lineCount} строк).\n\nБольшое количество строк в файле hosts может сильно замедлить скорость интернета или даже полностью его отключить из-за ограничений службы DNS в Windows.\n\nВы действительно хотите включить этот мод?",
                            ok =>
                            {
                                if (ok)
                                {
                                    ExecuteToggleModActive(mod, true);
                                }
                                else
                                {
                                    mod.IsActive = false;
                                    RefreshModsLists();
                                    if (ModsMyModsScreen.Visibility == Visibility.Visible)
                                        RefreshMyMods();
                                }
                            },
                            confirmText: "Включить",
                            confirmIsDestructive: true
                        );
                        return;
                    }
                }
                catch (Exception ex)
                {
                    AppendLog($"Ошибка проверки размера мода: {ex.Message}", "error");
                }
            }
        }

        ExecuteToggleModActive(mod, activate);
    }

    private void ExecuteToggleModActive(ModEntry mod, bool activate)
    {
        mod.IsActive = activate;

        List<string> list;
        if (mod.Type == ModType.Strategy)
            list = _settings.ActiveStrategyMods;
        else if (mod.Type == ModType.List)
            list = _settings.ActiveListMods;
        else
            list = _settings.ActiveHostsMods;

        var dirName = ModScanner.GetModDirName(mod);

        if (activate)
        {
            if (!list.Contains(dirName))
                list.Add(dirName);
        }
        else
        {
            list.Remove(dirName);
        }

        SaveModsSettings();
        if (mod.Type == ModType.List) _listsDirty = true;
        else if (mod.Type == ModType.Hosts) _hostsDirty = true;
        else _strategyDirty = true;

        string? applyError = null;
        try
        {
            if (mod.Type == ModType.Strategy && !string.IsNullOrEmpty(_settings.ZapretPath))
            {
                if (activate)
                {
                    ZapretConfigService.InstallModBat(_settings.ZapretPath, mod.FolderPath, dirName);
                    ZapretConfigService.InjectModConfig(_settings.ZapretPath, mod.Name, dirName);
                }
                else
                {
                    ZapretConfigService.UninstallModBat(_settings.ZapretPath, dirName);
                    ZapretConfigService.RemoveModConfig(_settings.ZapretPath, dirName);
                }
            }
            else if (mod.Type == ModType.List)
            {
                var (ok, error) = ModActivator.ApplyListModsToAll(_allMods.Where(m => m.Type == ModType.List).ToList());
                if (!ok) applyError = error ?? "не удалось записать списки Zapret";
            }
            else if (mod.Type == ModType.Hosts)
            {
                var (ok, error) = ModActivator.ApplyHostsMods(_allMods.Where(m => m.Type == ModType.Hosts).ToList());
                if (!ok) applyError = error ?? "не удалось записать файл hosts";
                else if (activate)
                {
                    WarnAboutGeoHideConflict(mod);
                    if (dirName == YtimgPinService.ModFolderName) CheckYoutubePreviewPin();
                }
            }
        }
        catch (Exception ex)
        {
            applyError = ex.Message;
        }

        if (applyError is not null)
        {
            mod.IsActive = !activate;
            if (activate) list.Remove(dirName);
            else if (!list.Contains(dirName)) list.Add(dirName);
            SaveModsSettings();
            _modsStrategyNote = $"Не удалось {(activate ? "включить" : "выключить")} «{mod.Name}»: {applyError}";
            AppendLog(_modsStrategyNote, "error");
        }

        if (ModsMyModsScreen.Visibility == Visibility.Visible)
            RefreshMyMods();
        else
            RefreshModsLists();
    }

    private void RefreshMyMods()
    {
        var activeMods = _allMods.Where(m => m.IsActive).ToList();
        MyModsList.ItemsSource = null;
        MyModsList.ItemsSource = activeMods;
        MyModsEmptyState.Visibility = activeMods.Count == 0 ? Visibility.Visible : Visibility.Collapsed;
        MyModsCount.Text = activeMods.Count.ToString();
        MyModsCount.Foreground = activeMods.Count > 0
            ? new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e))
            : new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        ModsHeaderStatus.Text = activeMods.Count > 0
            ? $"ВКЛЮЧЕНО: {activeMods.Count} модов"
            : "Нет активных";
        ModsHeaderStatus.Foreground = new SolidColorBrush(activeMods.Count > 0
            ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
            : NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
    }

    private void MyModsScrollViewer_SizeChanged(object sender, SizeChangedEventArgs e)
    {
    }

    private void RecalcMyModsColumns()
    {
        if (!MyModsList.IsLoaded) return;
        double available = MyModsList.ActualWidth;
        if (available <= 0) return;

        const double targetTile = 280;
        const double gap = 12;
        int cols = Math.Max(1, (int)((available + gap) / (targetTile + gap)));
        var grid = FindVisualChild<UniformGrid>(MyModsList);
        if (grid is not null) grid.Columns = cols;
    }

    private static T? FindVisualChild<T>(DependencyObject parent) where T : DependencyObject
    {
        for (int i = 0; i < VisualTreeHelper.GetChildrenCount(parent); i++)
        {
            var child = VisualTreeHelper.GetChild(parent, i);
            if (child is T found) return found;
            var nested = FindVisualChild<T>(child);
            if (nested is not null) return nested;
        }
        return null;
    }

    private void ListBox_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (sender is ListBox listBox)
        {
            var item = FindListBoxItem(e.OriginalSource as DependencyObject);
            if (item?.DataContext is ModEntry mod)
            {
                _dragMod = mod;
                _dragFromActive = listBox == ActiveList;
                _dragStartPoint = e.GetPosition(null);
                _isDragPending = true;
            }
            else
            { }
        }
    }

    private void ListBox_PreviewMouseMove(object sender, MouseEventArgs e)
    {
        if (!_isDragPending || e.LeftButton != MouseButtonState.Pressed) return;

        var pos = e.GetPosition(null);
        var diff = _dragStartPoint - pos;

        if (Math.Abs(diff.X) > 4 || Math.Abs(diff.Y) > 4)
        {
            _isDragPending = false;
            if (_dragMod != null && sender is ListBox listBox)
            {
                DragDrop.DoDragDrop(listBox, _dragMod, DragDropEffects.Move);
            }
        }
    }

    private void ListBox_DragEnter(object sender, DragEventArgs e)
    {
        e.Effects = e.Data.GetData(typeof(ModEntry)) is ModEntry ? DragDropEffects.Move : DragDropEffects.None;
        e.Handled = true;
    }

    private void AvailableList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (_dragFromActive)
            ToggleModActive(_dragMod, false);
        _dragMod = null;
        RemoveDragAdorner();
    }

    private void ActiveList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (!_dragFromActive)
            ToggleModActive(_dragMod, true);
        _dragMod = null;
        RemoveDragAdorner();
    }

    private void RemoveDragAdorner()
    {
        if (_currentDragAdorner is null) return;
        var layer = AdornerLayer.GetAdornerLayer(_currentDragAdorner.AdornedElement);
        layer?.Remove(_currentDragAdorner);
        _currentDragAdorner = null;
    }

    private static ListBoxItem? FindListBoxItem(DependencyObject? element)
    {
        while (element is not null and not ListBoxItem)
        {
            try { element = VisualTreeHelper.GetParent(element); }
            catch { break; }
        }
        return element as ListBoxItem;
    }

    private void CreateModBtn_Click(object sender, RoutedEventArgs e)
    {
        var type = _currentModsTab;
        var dialog = new CreateModWindow(type);
        dialog.Owner = this;

        if (dialog.ShowDialog() == true && dialog.CreatedEntry is not null)
        {
            _allMods.Add(dialog.CreatedEntry);
            SaveModsSettings();
            if (dialog.CreatedEntry.IsActive)
            {
                if (_currentModsTab == ModType.Strategy) _strategyDirty = true;
                else if (_currentModsTab == ModType.List) _listsDirty = true;
                else if (_currentModsTab == ModType.Hosts) _hostsDirty = true;
            }
            RefreshModsLists();
            if (ModsMyModsScreen.Visibility == Visibility.Visible)
                RefreshMyMods();
        }
    }

    private async void ModsImportBtn_Click(object sender, RoutedEventArgs e)
    {
        var openDialog = new OpenFileDialog
        {
            Filter = "NetFix Mod (*.netfix-mod)|*.netfix-mod|All files (*.*)|*.*",
            Title = "Выберите файл мода",
        };

        if (openDialog.ShowDialog() == true)
            await ModsImportModAsync(openDialog.FileName);
    }

    private async Task ModsImportModAsync(string zipPath)
    {
        await ShowModImportAsync(zipPath);
    }

    private void ModsApplyBtn_Click(object sender, RoutedEventArgs e)
    {
        SaveModsSettings();

        var title = _currentModsTab switch
        {
            ModType.Strategy => "Применение стратегий",
            ModType.List => "Применение списков",
            ModType.Hosts => "Применение Hosts-файла",
            _ => "Применение изменений"
        };
        var message = _currentModsTab switch
        {
            ModType.Strategy => "Сохранить порядок .bat стратегий?",
            ModType.List => "Применить активные списки доменов?",
            ModType.Hosts => "Применить активные Hosts-моды к системному файлу hosts?",
            _ => "Применить изменения?"
        };

        ShowConfirmDialog(title, message, ok =>
        {
            if (!ok) return;

            if (_currentModsTab == ModType.List)
            {
                var allLists = _allMods.Where(m => m.Type == ModType.List).ToList();
                var (success, error) = ModActivator.ApplyListModsToAll(allLists);
                if (!success)
                    ShowModsError(error ?? "Ошибка применения");
                else
                    ShowModsSuccess("Списки доменов применены");
                _listsDirty = false;
            }
            else if (_currentModsTab == ModType.Hosts)
            {
                var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
                var activeAutoMods = allHosts.Where(m => m.IsActive).ToList();

                ModsStatusText.Text = "Загрузка авто-списков...";
                ModsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

                _ = AutoHostsModService.DownloadAutoModsFilesAsync(activeAutoMods).ContinueWith(t =>
                    Dispatcher.Invoke(() =>
                    {
                        // без свежих авто-списков в hosts лучше ничего не писать
                        if (t.IsFaulted || !t.Result)
                        {
                            ShowModsError("Не удалось загрузить авто-списки. Hosts не применены.");
                            return;
                        }

                        var (success, error) = ModActivator.ApplyHostsMods(allHosts);
                        if (!success)
                            ShowModsError(error ?? "Ошибка применения");
                        else
                            ShowModsSuccess("Hosts-файлы применены");
                        _hostsDirty = false;
                        RefreshModsLists();
                    }));
                return;
            }
            else
            {
                ShowModsSuccess("Порядок стратегий сохранён");
                _strategyDirty = false;
            }

            RefreshModsLists();
        }, confirmText: "Применить", confirmIsDestructive: false);
    }

    private void MyModsApplyBtn_Click(object sender, RoutedEventArgs e)
    {
        SaveModsSettings();
        ShowConfirmDialog("Применение модов", "Применить активные моды?", ok =>
        {
            if (!ok) return;

            var allLists = _allMods.Where(m => m.Type == ModType.List).ToList();
            var (listOk, listErr) = ModActivator.ApplyListModsToAll(allLists);
            if (!listOk)
            {
                ShowModsError(listErr ?? "Ошибка применения списков");
                return;
            }
            _listsDirty = false;

            var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
            var (hostsOk, hostsErr) = ModActivator.ApplyHostsMods(allHosts);
            if (!hostsOk)
            {
                ShowModsError(hostsErr ?? "Ошибка применения hosts");
                return;
            }
            _hostsDirty = false;
            ShowModsSuccess("Активные моды применены");
        }, confirmText: "Применить", confirmIsDestructive: false);
    }

    private void RefreshMods_Click(object sender, RoutedEventArgs e) => RefreshMods();

    private void AvailableList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        ActiveList.SelectedItem = null;
        MoveRightBtn.IsEnabled = true;
        MoveLeftBtn.IsEnabled = false;
        if (MoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
        if (MoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void ActiveList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        AvailableList.SelectedItem = null;
        MoveRightBtn.IsEnabled = false;
        MoveLeftBtn.IsEnabled = true;
        if (MoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (MoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x50, 0x90, 0xd0));
    }

    private async void ExportSingleMod_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not ModEntry mod) return;

        var dlg = new Microsoft.Win32.SaveFileDialog
        {
            FileName = mod.Name,
            DefaultExt = ".netfix-mod",
            Filter = "NetFix Mod (*.netfix-mod)|*.netfix-mod|ZIP Archive (*.zip)|*.zip"
        };

        if (dlg.ShowDialog() != true) return;

        var dir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), $"NetFix_Export_{Guid.NewGuid()}");
        try
        {
            Directory.CreateDirectory(dir);
            var result = await ModPackager.ExportAsync(mod, dir);
            File.Copy(result, dlg.FileName, overwrite: true);
            AppendLog($"Мод «{mod.Name}» экспортирован", "ok");
            ShowNotification("Мод экспортирован", dlg.FileName, isError: false);
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось экспортировать мод «{mod.Name}»: {ex.Message}", "error");
            ShowNotification("Не удалось экспортировать мод", ex.Message, isError: true);
        }
        finally
        {
            try { if (Directory.Exists(dir)) Directory.Delete(dir, true); } catch { }
        }
    }

    private void EditModCard_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not ModEntry mod) return;
        OpenModInFileEditor(mod);
    }

    private void OpenModLocation_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not FrameworkElement fe || fe.Tag is not ModEntry mod) return;
        if (Directory.Exists(mod.FolderPath))
            Process.Start("explorer.exe", mod.FolderPath);
    }

    private void MyModCard_Click(object sender, MouseButtonEventArgs e)
    {
        if (sender is not Border border || border.DataContext is not ModEntry mod) return;
        OpenModInFileEditor(mod);
    }

    private void EditorOpenFileLocation_Click(object sender, RoutedEventArgs e)
    {
        if (ModsEditorFileList.SelectedItem is FileListItem item && !string.IsNullOrEmpty(item.FilePath))
        {
            var dir = System.IO.Path.GetDirectoryName(item.FilePath);
            if (Directory.Exists(dir))
                Process.Start("explorer.exe", dir);
        }
    }

    private async void EditorAddFile_Click(object sender, RoutedEventArgs e)
    {
        var dialog = new Microsoft.Win32.SaveFileDialog
        {
            Title = "Создать новый файл",
            Filter = "Все поддерживаемые (*.bat;*.txt)|*.bat;*.txt",
            InitialDirectory = ZapretPaths.ActiveRoot,
            OverwritePrompt = true
        };

        if (dialog.ShowDialog() == true)
        {
            await File.WriteAllTextAsync(dialog.FileName, "");
            LoadEditorFileLists();

            for (int i = 0; i < ModsEditorFileList.Items.Count; i++)
            {
                if (ModsEditorFileList.Items[i] is FileListItem fi && fi.FilePath == dialog.FileName)
                {
                    ModsEditorFileList.SelectedIndex = i;
                    break;
                }
            }
        }
    }

    private void DeleteModCard_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not ModEntry mod) return;
        if (mod.IsAutoMod) return;

        ShowConfirmDialog(
            "Удалить мод?",
            $"Мод «{mod.Name}» будет удалён безвозвратно.",
            confirmed =>
            {
                if (!confirmed) return;

                try
                {
                    if (mod.Type == ModType.List)
                    {
                        var lists = _allMods.Where(m => m.Type == ModType.List)
                            .Select(m => ReferenceEquals(m, mod) ? m with { IsActive = false } : m)
                            .ToList();
                        var (ok, error) = ModActivator.ApplyListModsToAll(lists);
                        if (!ok) throw new IOException(error);
                    }

                    if (Directory.Exists(mod.FolderPath))
                        Directory.Delete(mod.FolderPath, true);
                }
                catch (Exception ex)
                {
                    var message = ex.Message;
                    if (mod.Type == ModType.List)
                    {
                        var (restored, restoreError) = ModActivator.ApplyListModsToAll(_allMods.Where(m => m.Type == ModType.List).ToList());
                        if (!restored) message += $"\n\nСписки Zapret тоже не вернулись: {restoreError}";
                    }
                    AppendLog($"Не удалось удалить мод «{mod.Name}»: {ex.Message}", "error");
                    ShowNotification("Не удалось удалить мод", message, isError: true);
                    return;
                }

                _allMods.Remove(mod);
                SaveModsSettings();
                if (mod.IsActive)
                {
                    if (mod.Type == ModType.List) _listsDirty = true;
                    else if (mod.Type == ModType.Hosts) _hostsDirty = true;
                    else _strategyDirty = true;
                }

                if (mod.Type == ModType.Hosts)
                {
                    var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
                    var (hostsApplied, hostsError) = ModActivator.ApplyHostsMods(allHosts);
                    if (!hostsApplied)
                    {
                        AppendLog($"Мод удалён, но hosts не обновлён: {hostsError}", "error");
                        ShowNotification("Мод удалён, но hosts не обновлён", hostsError ?? "Не удалось записать файл hosts", isError: true);
                    }
                }

                RefreshModsLists();
                RefreshMyMods();
                ShowModsSuccess($"Мод '{mod.Name}' удалён");
            });
    }

    private void SaveModsSettings() => SettingsService.Save(_settings);

    private void ShowModsError(string message)
    {
        ModsStatusText.Text = $"{message}";
        ModsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
    }

    private void ShowModsSuccess(string message)
    {
        ModsStatusText.Text = $"{message}";
        ModsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
    }

    private void OnModCardSizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (sender is Grid grid)
        {
            double radius = 9;
            if (grid.Parent is Border parentBorder && parentBorder.CornerRadius.TopLeft > 10)
                radius = Math.Max(0, parentBorder.CornerRadius.TopLeft - 1);

            double w = Math.Max(0, e.NewSize.Width - 2);
            double h = Math.Max(0, e.NewSize.Height - 2);
            grid.Clip = new RectangleGeometry(new Rect(1, 1, w, h), radius, radius);
        }
    }

    private string? _modsEditorFilePath;

    private ListBox? _editorFileList;
    private TextBox? _editorTextBox;
    private Button? _editorResetBtn;
    private Button? _editorSaveBtn;
    private TextBlock? _editorZoomLevel;
    private bool _editorLoaded;

    private sealed record FileListItem(
        string Display,
        string? FilePath,
        bool IsHeader,
        FontWeight FontWeight,
        Brush Foreground,
        Thickness Padding,
        string FontFamily = "Consolas",
        double FontSize = 12
    );

    private void EnsureEditorControls()
    {
        if (_editorLoaded) return;
        _editorLoaded = true;
        _editorFileList = FindName("ModsEditorFileList") as ListBox;
        _editorTextBox = FindName("ModsEditorTextBox") as TextBox;
        _editorResetBtn = FindName("ModsEditorResetBtn") as Button;
        _editorSaveBtn = FindName("ModsEditorSaveBtn") as Button;
        _editorZoomLevel = FindName("EditorZoomLevel") as TextBlock;
    }

    private void LoadEditorFileLists(string? folderPath = null)
    {
        EnsureEditorControls();
        if (_editorFileList is null) { ModsStatusText.Text = "Ошибка инициализации редактора"; return; }

        _editorFileList.Items.Clear();

        if (folderPath is not null)
        {
            var items = new List<FileListItem>();
            items.Add(new FileListItem("← Назад", null, false,
                FontWeights.Normal, new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88)),
                new Thickness(12, 6, 12, 6), "Segoe UI", 12));
            AddFolderFiles(items, folderPath);
            foreach (var item in items)
                _editorFileList.Items.Add(item);
            for (int i = 0; i < items.Count; i++)
            {
                if (items[i] is FileListItem fi && !fi.IsHeader && fi.FilePath is not null)
                { _editorFileList.SelectedIndex = i; break; }
            }
            return;
        }

        AddFolderFiles(_editorFileList.Items, Path.Combine(ZapretPaths.ActiveRoot, "lists"), "Листы:", "*.txt");
        AddFolderFiles(_editorFileList.Items, ZapretPaths.ActiveRoot, "Bat файлы:", "*.bat");

        AddModFolders(_editorFileList.Items);

        var hostsPath = Services.Mods.ModActivator.GetSystemHostsPath();
        if (File.Exists(hostsPath))
        {
            _editorFileList.Items.Add(MakeHeader("Системный hosts:"));
            _editorFileList.Items.Add(MakeFile("hosts", hostsPath));
        }

        if (_editorFileList.Items.Count > 0)
        {
            for (int i = 0; i < _editorFileList.Items.Count; i++)
            {
                if (_editorFileList.Items[i] is FileListItem fi && !fi.IsHeader)
                {
                    _editorFileList.SelectedIndex = i;
                    break;
                }
            }
        }
    }

    private static FileListItem MakeHeader(string text) => new(
        Display: text,
        FilePath: null,
        IsHeader: true,
        FontFamily: "Segoe UI",
        FontSize: 11,
        FontWeight: FontWeights.Bold,
        Foreground: new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x66, 0x66, 0x69)),
        Padding: new Thickness(12, 10, 12, 4)
    );

    private static FileListItem MakeSubHeader(string text) => new(
        Display: text,
        FilePath: null,
        IsHeader: true,
        FontFamily: "Segoe UI",
        FontSize: 10,
        FontWeight: FontWeights.SemiBold,
        Foreground: new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x77, 0x77, 0x7a)),
        Padding: new Thickness(20, 6, 12, 2)
    );

    private static FileListItem MakeFile(string fileName, string fullPath) => new(
        Display: fileName,
        FilePath: fullPath,
        IsHeader: false,
        FontFamily: "Consolas",
        FontSize: 12,
        FontWeight: FontWeights.Normal,
        Foreground: new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xbb, 0xbb, 0xbb)),
        Padding: new Thickness(24, 6, 12, 6)
    );

    private static void AddFolderFiles(System.Collections.IList items, string dir, string? header = null, string? pattern = null)
    {
        if (!Directory.Exists(dir)) return;

        if (header is null && pattern is null)
        {
            foreach (var f in Directory.GetFiles(dir).OrderBy(f => System.IO.Path.GetFileName(f)))
                items.Add(MakeFile(System.IO.Path.GetFileName(f), f));
            return;
        }

        if (header is not null)
            items.Add(MakeHeader(header));
        if (pattern is not null)
        {
            foreach (var f in Directory.GetFiles(dir, pattern)
                .Where(f => !System.IO.Path.GetFileName(f).Equals("service.bat", StringComparison.OrdinalIgnoreCase))
                .OrderBy(f => System.IO.Path.GetFileName(f)))
                items.Add(MakeFile(System.IO.Path.GetFileName(f), f));
        }
    }

    private static void AddModFolders(System.Collections.IList items)
    {
        var modsDir = Path.Combine(AppContext.BaseDirectory, "Mods");
        if (!Directory.Exists(modsDir)) return;

        items.Add(MakeHeader("Моды:"));

        var strategiesDir = Path.Combine(modsDir, "strategies");
        if (Directory.Exists(strategiesDir))
        {
            items.Add(MakeSubHeader("strategies:"));
            foreach (var dir in Directory.GetDirectories(strategiesDir).OrderBy(d => System.IO.Path.GetFileName(d)))
            {
                var name = System.IO.Path.GetFileName(dir);
                items.Add(MakeFile(name, dir));
            }
        }

        var listsDir = Path.Combine(modsDir, "lists");
        if (Directory.Exists(listsDir))
        {
            items.Add(MakeSubHeader("lists:"));
            foreach (var dir in Directory.GetDirectories(listsDir).OrderBy(d => System.IO.Path.GetFileName(d)))
            {
                var name = System.IO.Path.GetFileName(dir);
                items.Add(MakeFile(name, dir));
            }
        }

        var hostsDir = Path.Combine(modsDir, "hosts");
        if (Directory.Exists(hostsDir))
        {
            items.Add(MakeSubHeader("hosts:"));
            foreach (var dir in Directory.GetDirectories(hostsDir).OrderBy(d => System.IO.Path.GetFileName(d)))
            {
                var name = System.IO.Path.GetFileName(dir);
                items.Add(MakeFile(name, dir));
            }
        }
    }

    private void ModsEditorFileList_SelectionChanged(object s, SelectionChangedEventArgs e)
    {
        EnsureEditorControls();
        if (_editorFileList?.SelectedItem is not FileListItem fi || fi.IsHeader)
        {
            if (_editorTextBox is not null)
                _editorTextBox.Text = "";
            return;
        }

        if (fi.Display == "← Назад")
        {
            LoadEditorFileLists();
            return;
        }

        if (fi.FilePath is null)
        {
            if (_editorTextBox is not null)
                _editorTextBox.Text = "";
            return;
        }

        if (Directory.Exists(fi.FilePath))
        {
            LoadEditorFileLists(fi.FilePath);
            return;
        }

        _modsEditorFilePath = fi.FilePath;

        try
        {
            if (_editorTextBox is not null)
                _editorTextBox.Text = File.ReadAllText(_modsEditorFilePath, Encoding.UTF8);
        }
        catch
        {
            if (_editorTextBox is not null)
                _editorTextBox.Text = "Ошибка чтения файла";
        }
    }

    private void ModsEditorSaveBtn_Click(object s, RoutedEventArgs e)
    {
        EnsureEditorControls();
        if (_modsEditorFilePath is null || _editorTextBox is null) return;

        ShowConfirmDialog(
            "Сохранение",
            $"Сохранить изменения в «{System.IO.Path.GetFileName(_modsEditorFilePath)}»?",
            ok =>
            {
                if (!ok) return;
                try
                {
                    File.WriteAllText(_modsEditorFilePath, _editorTextBox.Text, Encoding.UTF8);

                    var editedMod = _allMods.FirstOrDefault(m =>
                        _modsEditorFilePath.StartsWith(m.FolderPath.TrimEnd(Path.DirectorySeparatorChar) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase));

                    if (editedMod is not null)
                    {
                        if (editedMod.Type == ModType.List)
                        {
                            var allLists = _allMods.Where(m => m.Type == ModType.List).ToList();
                            var (success, error) = ModActivator.ApplyListModsToAll(allLists);
                            if (!success)
                                ModsStatusText.Text = $"Сохранено, но ошибка применения: {error}";
                        }
                        else if (editedMod.Type == ModType.Hosts)
                        {
                            var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
                            var (success, error) = ModActivator.ApplyHostsMods(allHosts);
                            if (!success)
                                ModsStatusText.Text = $"Сохранено, но ошибка применения: {error}";
                        }
                    }

                    var strategyNames = _settings.ActiveStrategyMods ?? [];
                    var listNames = _settings.ActiveListMods ?? [];
                    var hostsNames = _settings.ActiveHostsMods ?? [];
                    _allMods = ModScanner.ScanAll(strategyNames, listNames, hostsNames);
                    SyncActiveStrategyMods();
                    RefreshModsLists();
                    if (ModsMyModsScreen.Visibility == Visibility.Visible)
                        RefreshMyMods();

                    ModsStatusText.Text = $"Сохранено и применено: {System.IO.Path.GetFileName(_modsEditorFilePath)}";
                    ModsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                }
                catch (Exception ex)
                {
                    ModsStatusText.Text = $"Ошибка: {ex.Message}";
                    ModsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                }
            },
            confirmText: "Сохранить",
            confirmIsDestructive: false);
    }

    private void ModsEditorResetBtn_Click(object s, RoutedEventArgs e)
    {
        EnsureEditorControls();
        if (_modsEditorFilePath is null || _editorTextBox is null) return;

        ShowConfirmDialog(
            "Сброс",
            "Сбросить изменения? Все несохранённые изменения будут потеряны.",
            ok =>
            {
                if (!ok) return;
                try
                {
                    _editorTextBox.Text = File.ReadAllText(_modsEditorFilePath, Encoding.UTF8);
                }
                catch { }
            },
            confirmText: "Сбросить");
    }

    private void UpdateZoomDisplay()
    {
        if (_editorTextBox is not null && _editorZoomLevel is not null)
            _editorZoomLevel.Text = _editorTextBox.FontSize.ToString("0.0");
    }

    private void EditorZoomIn_Click(object sender, RoutedEventArgs e)
    {
        EnsureEditorControls();
        if (_editorTextBox is null) return;
        _editorTextBox.FontSize = Math.Min(40, _editorTextBox.FontSize + 1);
        UpdateZoomDisplay();
    }

    private void EditorZoomOut_Click(object sender, RoutedEventArgs e)
    {
        EnsureEditorControls();
        if (_editorTextBox is null) return;
        _editorTextBox.FontSize = Math.Max(6, _editorTextBox.FontSize - 1);
        UpdateZoomDisplay();
    }

    private void ModsEditorTextBox_PreviewMouseWheel(object sender, MouseWheelEventArgs e)
    {
        if (Keyboard.Modifiers != ModifierKeys.Control || _editorTextBox is null) return;
        _editorTextBox.FontSize = Math.Clamp(
            _editorTextBox.FontSize + (e.Delta > 0 ? 1 : -1), 6, 40);
        UpdateZoomDisplay();
        e.Handled = true;
    }

    private void ResetListsArrows()
    {
        ListsMoveRightBtn.IsEnabled = false;
        ListsMoveLeftBtn.IsEnabled = false;
        if (ListsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (ListsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void ListsMoveRightBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        ListsMoveRightBtn.IsEnabled = false;
        ListsMoveLeftBtn.IsEnabled = false;
        if (ListsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (ListsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, true);
    }

    private void ListsMoveLeftBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        ListsMoveRightBtn.IsEnabled = false;
        ListsMoveLeftBtn.IsEnabled = false;
        if (ListsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (ListsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, false);
    }

    private void ListsAvailableList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        ListsActiveList.SelectedItem = null;
        ListsMoveRightBtn.IsEnabled = true;
        ListsMoveLeftBtn.IsEnabled = false;
        if (ListsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
        if (ListsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void ListsActiveList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        ListsAvailableList.SelectedItem = null;
        ListsMoveRightBtn.IsEnabled = false;
        ListsMoveLeftBtn.IsEnabled = true;
        if (ListsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (ListsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x50, 0x90, 0xd0));
    }

    private void ListsListBox_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (sender is ListBox listBox)
        {
            var item = FindListBoxItem(e.OriginalSource as DependencyObject);
            if (item?.DataContext is ModEntry mod)
            {
                _dragMod = mod;
                _dragFromActive = listBox == ListsActiveList;
                _dragStartPoint = e.GetPosition(null);
                _isDragPending = true;
            }
            else
            { }
        }
    }

    private void ListsAvailableList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (_dragFromActive)
            ToggleModActive(_dragMod, false);
        _dragMod = null;
        RemoveDragAdorner();
    }

    private void ListsActiveList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (!_dragFromActive)
            ToggleModActive(_dragMod, true);
        _dragMod = null;
        RemoveDragAdorner();
    }
    private void ListsCreateBtn_Click(object sender, RoutedEventArgs e)
    {
        _currentModsTab = ModType.List;
        CreateModBtn_Click(sender, e);
    }

    private void HostsCreateBtn_Click(object sender, RoutedEventArgs e)
    {
        _currentModsTab = ModType.Hosts;
        CreateModBtn_Click(sender, e);
    }

    private async Task ImportModInternalAsync(ModType defaultType)
    {
        var openDialog = new OpenFileDialog
        {
            Filter = "NetFix Mod (*.netfix-mod)|*.netfix-mod|All files (*.*)|*.*",
            Title = "Выберите файл мода",
        };

        var statusText = defaultType == ModType.Hosts ? HostsStatusText : ListsStatusText;

        if (openDialog.ShowDialog() == true)
        {
            var (meta, readError) = await ModPackager.ReadModMetaFromArchive(openDialog.FileName);
            if (meta is null || readError is not null)
            {
                statusText.Text = $"Ошибка: {readError ?? "Не удалось прочитать"}";
                statusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                return;
            }

            var importDialog = new ImportModWindow(meta);
            importDialog.Owner = this;

            if (importDialog.ShowDialog() == true)
            {
                var activeStrategy = _settings.ActiveStrategyMods ?? [];
                var activeLists = _settings.ActiveListMods ?? [];
                var activeHosts = _settings.ActiveHostsMods ?? [];
                var (entry, importError) = await ModPackager.ImportAsync(openDialog.FileName, activeStrategy, activeLists, activeHosts);

                if (entry is not null)
                {
                    _allMods.Add(entry);
                    SaveModsSettings();
                    if (entry.IsActive)
                    {
                        if (entry.Type == ModType.List) _listsDirty = true;
                        else if (entry.Type == ModType.Hosts) _hostsDirty = true;
                        else _strategyDirty = true;
                    }
                    RefreshModsLists();
                    statusText.Text = $"Мод '{meta.Name}' импортирован";
                    statusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                }
                else
                {
                    statusText.Text = $"{importError ?? "Ошибка импорта"}";
                    statusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                }
            }
        }
    }

    private async void ListsImportBtn_Click(object sender, RoutedEventArgs e)
    {
        await ImportModInternalAsync(ModType.List);
    }

    private async void HostsImportBtn_Click(object sender, RoutedEventArgs e)
    {
        await ImportModInternalAsync(ModType.Hosts);
    }

    private void HostsOpenFolderBtn_Click(object sender, RoutedEventArgs e)
    {
        var hostsPath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), @"drivers\etc\hosts");
        var dir = Path.GetDirectoryName(hostsPath);
        if (Directory.Exists(dir))
        {
            try
            {
                Process.Start("explorer.exe", $"/select,\"{hostsPath}\"");
            }
            catch
            {
                Process.Start("explorer.exe", dir);
            }
        }
    }

    private void HostsResetBtn_Click(object sender, RoutedEventArgs e)
    {
        ShowConfirmDialog(
            "Пересоздание Hosts-файла",
            "Вы уверены, что хотите пересоздать системный файл hosts? Все активные hosts-моды будут отключены и перенесены в доступные, а текущие записи в файле hosts стерты и заменены стандартным шаблоном.",
            ok =>
            {
                if (!ok) return;
                try
                {
                    var hostsPath = ModActivator.GetSystemHostsPath();
                    var dir = Path.GetDirectoryName(hostsPath);
                    if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir))
                    {
                        Directory.CreateDirectory(dir);
                    }

                    var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
                    foreach (var mod in allHosts)
                    {
                        mod.IsActive = false;
                    }
                    _settings.ActiveHostsMods.Clear();
                    SaveModsSettings();

                    var sb = new StringBuilder();
                    sb.AppendLine("# Copyright (c) 1993-2009 Microsoft Corp.");
                    sb.AppendLine("#");
                    sb.AppendLine("# This is a sample HOSTS file used by Microsoft TCP/IP for Windows.");
                    sb.AppendLine("#");
                    sb.AppendLine("# This file contains the mappings of IP addresses to host names. Each");
                    sb.AppendLine("# entry should be kept on an individual line. The IP address should");
                    sb.AppendLine("# be placed in the first column followed by the corresponding host name.");
                    sb.AppendLine("# The IP address and the host name should be separated by at least one");
                    sb.AppendLine("# space.");
                    sb.AppendLine("#");
                    sb.AppendLine("# Additionally, comments (such as these) may be inserted on individual");
                    sb.AppendLine("# lines or following the machine name denoted by a '#' symbol.");
                    sb.AppendLine("#");
                    sb.AppendLine("# For example:");
                    sb.AppendLine("#");
                    sb.AppendLine("#      102.54.94.97     rhino.acme.com          # source server");
                    sb.AppendLine("#       38.25.63.10     x.acme.com              # x client host");
                    sb.AppendLine();
                    sb.AppendLine("# localhost name resolution is handled within DNS itself.");
                    sb.AppendLine("#	127.0.0.1       localhost");
                    sb.AppendLine("#	::1             localhost");
                    sb.AppendLine();
                    sb.AppendLine("149.154.167.220 my.telegram.org");
                    sb.AppendLine("149.154.167.220 oauth.telegram.org");
                    sb.AppendLine("149.154.167.220 cdn.telesco.pe");
                    sb.AppendLine("149.154.167.220 cdn1.telesco.pe");
                    sb.AppendLine("149.154.167.220 cdn2.telesco.pe");
                    sb.AppendLine("149.154.167.220 cdn3.telesco.pe");
                    sb.AppendLine("149.154.167.220 cdn4.telesco.pe");
                    sb.AppendLine("149.154.167.220 cdn5.telesco.pe");
                    sb.AppendLine("149.154.167.220 core.telegram.org");
                    sb.AppendLine("149.154.167.220 zws4.web.telegram.org");
                    sb.AppendLine("149.154.167.220 vesta.web.telegram.org");
                    sb.AppendLine("149.154.167.220 vesta-1.web.telegram.org");
                    sb.AppendLine("149.154.167.220 venus-1.web.telegram.org");
                    sb.AppendLine("149.154.167.220 telegram.me");
                    sb.AppendLine("149.154.167.220 telegram.dog");
                    sb.AppendLine("149.154.167.220 telegram.space");
                    sb.AppendLine("149.154.167.220 telesco.pe");
                    sb.AppendLine("149.154.167.220 tg.dev");
                    sb.AppendLine("149.154.167.220 telegram.org");
                    sb.AppendLine("149.154.167.220 t.me");
                    sb.AppendLine("149.154.167.220 api.telegram.org");
                    sb.AppendLine("149.154.167.220 td.telegram.org");
                    sb.AppendLine("149.154.167.220 venus.web.telegram.org");
                    sb.AppendLine("149.154.167.220 web.telegram.org");
                    sb.AppendLine("149.154.167.220 kws2-1.web.telegram.org");
                    sb.AppendLine("149.154.167.220 kws2.web.telegram.org");
                    sb.AppendLine("149.154.167.220 kws4-1.web.telegram.org");
                    sb.AppendLine("149.154.167.220 kws4.web.telegram.org");
                    sb.AppendLine("149.154.167.220 zws2-1.web.telegram.org");
                    sb.AppendLine("149.154.167.220 zws2.web.telegram.org");
                    sb.AppendLine("149.154.167.220 zws4-1.web.telegram.org");
                    sb.AppendLine();
                    sb.AppendLine("185.199.109.133 raw.githubusercontent.com");
                    sb.AppendLine("185.199.109.133 release-assets.githubusercontent.com");
                    sb.AppendLine("185.199.108.133 private-user-images.githubusercontent.com");
                    sb.AppendLine("185.199.108.133 gist.githubusercontent.com");
                    sb.AppendLine("185.199.108.133 avatars.githubusercontent.com");
                    sb.AppendLine();
                    for (int i = 10000; i <= 10199; i++)
                    {
                        sb.AppendLine($"104.25.158.178 finland{i}.discord.media");
                    }

                    File.WriteAllText(hostsPath, sb.ToString(), Encoding.UTF8);

                    HostsStatusText.Text = "Hosts-файл успешно пересоздан, все моды деактивированы";
                    HostsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                    _hostsDirty = false;
                    RefreshModsLists();
                    if (ModsMyModsScreen.Visibility == Visibility.Visible)
                        RefreshMyMods();
                }
                catch (Exception ex)
                {
                    HostsStatusText.Text = "Ошибка: " + ex.Message;
                    HostsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                }
            },
            confirmText: "Пересоздать",
            confirmIsDestructive: true
        );
    }

    private void ListsApplyBtn_Click(object sender, RoutedEventArgs e)
    {
        SaveModsSettings();

        ShowConfirmDialog("Применение списков", "Применить активные списки доменов?", ok =>
        {
            if (!ok) return;

            var allLists = _allMods.Where(m => m.Type == ModType.List).ToList();
            var (success, error) = ModActivator.ApplyListModsToAll(allLists);
            if (!success)
            {
                ListsStatusText.Text = $"{error ?? "Ошибка применения"}";
                ListsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
            }
            else
            {
                ListsStatusText.Text = "Списки доменов применены";
                ListsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
            }
            _listsDirty = false;
            RefreshModsLists();
        }, confirmText: "Применить", confirmIsDestructive: false);
    }

    private void HostsApplyBtn_Click(object sender, RoutedEventArgs e)
    {
        SaveModsSettings();

        ShowConfirmDialog("Применение Hosts-файла", "Применить активные Hosts-моды к системному файлу hosts?", ok =>
        {
            if (!ok) return;

            var allHosts = _allMods.Where(m => m.Type == ModType.Hosts).ToList();
            var (success, error) = ModActivator.ApplyHostsMods(allHosts);
            if (!success)
            {
                HostsStatusText.Text = $"{error ?? "Ошибка применения"}";
                HostsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
            }
            else
            {
                HostsStatusText.Text = "Hosts-файлы применены";
                HostsStatusText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
            }
            _hostsDirty = false;
            RefreshModsLists();
        }, confirmText: "Применить", confirmIsDestructive: false);
    }

    private void ResetHostsArrows()
    {
        HostsMoveRightBtn.IsEnabled = false;
        HostsMoveLeftBtn.IsEnabled = false;
        if (HostsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (HostsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void HostsMoveRightBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        HostsMoveRightBtn.IsEnabled = false;
        HostsMoveLeftBtn.IsEnabled = false;
        if (HostsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (HostsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, true);
    }

    private void HostsMoveLeftBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_pendingToggleMod is not ModEntry mod)
        {
            return;
        }

        HostsMoveRightBtn.IsEnabled = false;
        HostsMoveLeftBtn.IsEnabled = false;
        if (HostsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (HostsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));

        _pendingToggleMod = null;
        ToggleModActive(mod, false);
    }

    private void HostsAvailableList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        HostsActiveList.SelectedItem = null;
        HostsMoveRightBtn.IsEnabled = true;
        HostsMoveLeftBtn.IsEnabled = false;
        if (HostsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
        if (HostsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
    }

    private void HostsActiveList_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        _isDragPending = false;
        _pendingToggleMod = e.AddedItems.Count > 0 ? e.AddedItems[0] as ModEntry : null;

        if (_pendingToggleMod is null) return;

        HostsAvailableList.SelectedItem = null;
        HostsMoveRightBtn.IsEnabled = false;
        HostsMoveLeftBtn.IsEnabled = true;
        if (HostsMoveRightBtn.Content is System.Windows.Shapes.Path rp)
            rp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x58));
        if (HostsMoveLeftBtn.Content is System.Windows.Shapes.Path lp)
            lp.Stroke = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
    }

    private void HostsListBox_PreviewMouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        if (sender is ListBox listBox)
        {
            var item = FindListBoxItem(e.OriginalSource as DependencyObject);
            if (item?.DataContext is ModEntry mod)
            {
                _dragMod = mod;
                _dragFromActive = listBox == HostsActiveList;
                _dragStartPoint = e.GetPosition(null);
                _isDragPending = true;
            }
            else
            { }
        }
    }

    private void HostsAvailableList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (_dragFromActive)
            ToggleModActive(_dragMod, false);
        _dragMod = null;
        RemoveDragAdorner();
    }

    private void HostsActiveList_Drop(object sender, DragEventArgs e)
    {
        if (_dragMod is null) return;
        if (!_dragFromActive)
            ToggleModActive(_dragMod, true);
        _dragMod = null;
        RemoveDragAdorner();
    }

    private void UpdateComponentsBtn_Click(object s, RoutedEventArgs e)
    {
        ShowUpdateComponentsDialog();
    }

    private async void FixServiceBtn_Click(object s, RoutedEventArgs e)
    {
        if (_zapretRepairRunning || RefuseWhileServiceSwitching()) return;

        if (string.IsNullOrEmpty(_settings.ZapretPath) || !File.Exists(_settings.ZapretPath))
        {
            AppendLog($"Zapret не найден: {_settings.ZapretPath}", "error");
            return;
        }

        UiLog("Исправить: КЛИК, начинаю ремонт службы");
        _zapretRepairRunning = true;
        FixServiceBtn.IsEnabled = false;
        BeginZapretOperation(ServiceToggleState.Starting);

        try
        {
            AppendLog("ИСПРАВЛЕНИЕ ZAPRET", "system");

            var serviceBat = ZapretPaths.ActiveServiceBat;
            if (!File.Exists(serviceBat))
            {
                AppendLog($"service.bat не найден: {serviceBat}", "error");
                return;
            }

            var cache = ZapretConfigService.LoadCache();
            var config = cache?.CurrentConfig;
            if (string.IsNullOrEmpty(config))
            {
                AppendLog("Стратегия не выбрана. Выберите её: «Сервисы» → «Стратегия».", "warn");
                return;
            }

            AppendLog($"Создаю службу заново с конфигом {config}...", "info");
            if (await ZapretConfigService.ApplyConfigAsync(_settings.ZapretPath, config))
            {
                AppendLog("Zapret запущен", "ok");
                _zapretToggleFails = 0;
                _mainZapretStartFails = 0;
            }
            else
            {
                AppendLog(ZapretConfigService.LastApplyError ?? "Не удалось запустить Zapret", "error");
            }
        }
        catch (Exception ex)
        {
            UiLog($"Исправить: исключение {ex.GetType().Name}: {ex.Message}");
            AppendLog($"Ошибка: {ex.Message}", "error");
        }
        finally
        {
            UiLog("Исправить: завершено");
            FixServiceBtn.IsEnabled = true;
            _zapretRepairRunning = false;
            EndZapretOperation();
        }
    }

    private void TrackZapretStartFail()
    {
        _zapretToggleFails++;
        UiLog($"Zapret: неудачный запуск №{_zapretToggleFails} подряд{(_zapretToggleFails >= 2 ? ", автоматически запускаю «Исправить»" : "")}");
        if (_zapretToggleFails >= 2)
        {
            _zapretToggleFails = 0;
            AppendLog("2 неудачных попытки запуска, запускаю «Исправить службу»", "warn");
            FixServiceBtn.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        }
    }

    private void TrackMainZapretStartFail()
    {
        SetRepairAttention(true);
        OfferAntivirusHelp(ZapretConfigService.LastApplyError);
        _mainZapretStartFails++;
        if (_mainZapretStartFails >= 2)
        {
            _mainZapretStartFails = 0;
            AppendLog("2 неудачных попытки запуска с главной кнопки, запускаю «Исправить службу»", "warn");
            FixServiceBtn.RaiseEvent(new RoutedEventArgs(Button.ClickEvent));
        }
    }

    private void ShowUpdateComponentsDialog()
    {
        var preserveListsRow = CreateDialogSwitch("Не обновлять ipset-exclude-user.txt и другие -user файлы", true, out var preserveListsCB);
        preserveListsRow.Margin = new Thickness(0, 12, 0, 0);
        var stack = new StackPanel
        {
            Children =
            {
                CreateDialogNote("Если обновление прервётся, службы Zapret и TgWsProxy могут остановиться.", NetFix.Services.ThemeService.Rgb(0xEA, 0xB3, 0x08)),
                preserveListsRow
            }
        };
        ShowDialogCard(
            "Обновить компоненты?",
            "Приложение скачает и установит последние версии Zapret и TgWsProxy. Существующие файлы будут обновлены.",
            "LucideRefreshCw",
            DialogTone.Normal,
            "Обновить",
            async () =>
            {
                CloseServicesPanel();
                await RunAutoInstallAsync(preserveListsCB.IsChecked == true);
            },
            extra: stack);
    }


    private void UpdateSelectedConfigDisplay()
    {
        UpdateStrategyCard();
        var cache = ZapretConfigService.LoadCache();
        string? fullConfigName = cache is not null && !string.IsNullOrEmpty(cache.CurrentConfig)
            ? cache.GetDisplayName(cache.CurrentConfig)
            : null;
        SelectedConfigText.Text = fullConfigName is null ? "не выбрана" : ShortStrategyName(fullConfigName);
        SelectConfigBtn.ToolTip = fullConfigName;
    }

    private void UpdateActiveConfigDisplay(bool zapretRunning)
    {
        var cache = ZapretConfigService.LoadCache();

        if (zapretRunning && cache != null && !string.IsNullOrEmpty(cache.CurrentConfig))
        {
            ActiveConfigText.Visibility = Visibility.Visible;

            string configName = cache.GetDisplayName(cache.CurrentConfig);
            if (configName.Length > 25)
            {
                configName = configName.Substring(0, 22) + "...";
            }

            ActiveConfigName.Text = configName;
        }
        else
        {
            ActiveConfigText.Visibility = Visibility.Collapsed;
        }
    }

    private int _versionStatusId;

    private async Task UpdateVersionStatusAsync()
    {
        int id = ++_versionStatusId;
        AppendLog(UpdateSearchText, activityOnly: true, updateSearch: true);
        try
        {
            VersionStatusIcon.Data = Geometry.Parse("M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-2h2v2zm0-4h-2V7h2v6z");
            VersionStatusIcon.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            VersionStatusTitle.Text = "Проверяем...";
            VersionStatusTitle.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

            ZapretVersionText.Text = "...";
            ZapretVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            ZapretVersionIcon.Visibility = Visibility.Collapsed;

            TgWsProxyVersionText.Text = "...";
            TgWsProxyVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            TgWsProxyVersionIcon.Visibility = Visibility.Collapsed;

            var versionInfo = await GetDetailedVersionInfoAsync();
            if (id != _versionStatusId)
            {
                AppendLog("Проверка компонентов завершена", activityOnly: true, updateSearch: false);
                return;
            }
            bool unavailable = (versionInfo.zapretCurrent.Length > 0 && versionInfo.zapretLatest.Length == 0) ||
                               (versionInfo.tgWsProxyCurrent.Length > 0 && versionInfo.tgWsProxyLatest.Length == 0);
            ApplyServicesVersionInfo(unavailable, versionInfo.zapretCurrent, versionInfo.zapretNeedsUpdate,
                versionInfo.tgWsProxyCurrent, versionInfo.tgWsProxyNeedsUpdate);

            if (versionInfo.allUpToDate)
            {
                VersionStatusIcon.Data = Geometry.Parse("M9 16.17L4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z");
                VersionStatusIcon.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                VersionStatusTitle.Text = "Компоненты обновлены!";
                VersionStatusTitle.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
            }
            else
            {
                VersionStatusIcon.Data = Geometry.Parse("M12 6v3l4-4-4-4v3c-4.42 0-8 3.58-8 8 0 1.57.46 3.03 1.24 4.26L6.7 14.8c-.45-.83-.7-1.79-.7-2.8 0-3.31 2.69-6 6-6zm6.76 1.74L17.3 9.2c.44.84.7 1.79.7 2.8 0 3.31-2.69 6-6 6v-3l-4 4 4 4v-3c4.42 0 8-3.58 8-8 0-1.57-.46-3.03-1.24-4.26z");
                VersionStatusIcon.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6));
                VersionStatusTitle.Text = "Нужно обновить!";
                VersionStatusTitle.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6));
            }

            if (!string.IsNullOrEmpty(versionInfo.zapretCurrent))
            {
                if (versionInfo.zapretNeedsUpdate && !string.IsNullOrEmpty(versionInfo.zapretLatest))
                {
                    ZapretVersionText.Text = $"{versionInfo.zapretCurrent} → {versionInfo.zapretLatest}";
                    ZapretVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xea, 0xb3, 0x08));
                    ZapretVersionIcon.Visibility = Visibility.Collapsed;
                }
                else
                {
                    ZapretVersionText.Text = versionInfo.zapretCurrent;
                    ZapretVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                    ZapretVersionIcon.Visibility = Visibility.Visible;
                }
            }
            else
            {
                ZapretVersionText.Text = "Не установлен";
                ZapretVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
                ZapretVersionIcon.Visibility = Visibility.Collapsed;
            }

            if (!string.IsNullOrEmpty(versionInfo.tgWsProxyCurrent))
            {
                if (versionInfo.tgWsProxyNeedsUpdate && !string.IsNullOrEmpty(versionInfo.tgWsProxyLatest))
                {
                    TgWsProxyVersionText.Text = $"{versionInfo.tgWsProxyCurrent} → {versionInfo.tgWsProxyLatest}";
                    TgWsProxyVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xea, 0xb3, 0x08));
                    TgWsProxyVersionIcon.Visibility = Visibility.Collapsed;
                }
                else
                {
                    TgWsProxyVersionText.Text = versionInfo.tgWsProxyCurrent;
                    TgWsProxyVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                    TgWsProxyVersionIcon.Visibility = Visibility.Visible;
                }
            }
            else
            {
                TgWsProxyVersionText.Text = "Не установлен";
                TgWsProxyVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
                TgWsProxyVersionIcon.Visibility = Visibility.Collapsed;
            }

            var activity = DescribeComponentUpdateActivity(versionInfo.zapretNeedsUpdate, versionInfo.zapretCurrent, versionInfo.zapretLatest,
                versionInfo.tgWsProxyNeedsUpdate, versionInfo.tgWsProxyCurrent, versionInfo.tgWsProxyLatest);
            AppendLog(activity.Text, activity.Kind, activityOnly: true, updateSearch: false);
        }
        catch (Exception ex)
        {
            AppendLog("Не удалось проверить обновления компонентов", "warn", activityOnly: true, updateSearch: false);
            if (id != _versionStatusId) return;
            VersionStatusIcon.Data = Geometry.Parse("M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm1 15h-2v-2h2v2zm0-4h-2V7h2v6z");
            VersionStatusIcon.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            VersionStatusTitle.Text = "Не удалось проверить";
            ApplyServicesVersionInfo(true, "", false, "", false);
            VersionStatusTitle.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

            ZapretVersionText.Text = "-";
            ZapretVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            ZapretVersionIcon.Visibility = Visibility.Collapsed;

            TgWsProxyVersionText.Text = "-";
            TgWsProxyVersionText.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
            TgWsProxyVersionIcon.Visibility = Visibility.Collapsed;
        }
    }

    private async Task<(bool allUpToDate, bool zapretNeedsUpdate, bool tgWsProxyNeedsUpdate,
                        string zapretCurrent, string zapretLatest, string tgWsProxyCurrent, string tgWsProxyLatest)>
        GetDetailedVersionInfoAsync()
    {
        bool zapretInstalled = !string.IsNullOrEmpty(_settings.ZapretPath) && File.Exists(_settings.ZapretPath);
        bool tgWsProxyInstalled = !string.IsNullOrEmpty(_settings.TgWsProxyPath) && File.Exists(_settings.TgWsProxyPath);

        string zapretCurrent = "";
        string zapretLatest = "";
        bool zapretNeedsUpdate = false;

        string tgWsProxyCurrent = "";
        string tgWsProxyLatest = "";
        bool tgWsProxyNeedsUpdate = false;

        if (zapretInstalled)
        {
            zapretCurrent = GetInstalledZapretVersion(_settings.ZapretPath) ?? "";
            if (ZapretPaths.Active == ZapretPaths.GenerationV2)
            {
                zapretLatest = await ZapretVersionService.GetLatestVersionAsync(ZapretPaths.GenerationV2) ?? "";
                zapretNeedsUpdate = !ComponentVersionService.IsZapretPinned(_settings, zapretCurrent)
                    && !string.IsNullOrEmpty(zapretLatest) && !string.IsNullOrEmpty(zapretCurrent)
                    && IsNewerVersion(zapretLatest, zapretCurrent);
            }
            else
                zapretLatest = await ZapretVersionService.GetLatestVersionAsync(ZapretPaths.GenerationV1) ?? "";

            if (ZapretPaths.Active == ZapretPaths.GenerationV1
                && !ComponentVersionService.IsZapretPinned(_settings, zapretCurrent)
                && !string.IsNullOrEmpty(zapretLatest) && !string.IsNullOrEmpty(zapretCurrent)
                && ZapretVersionService.IsSupportedStableVersion(zapretLatest))
            {
                zapretNeedsUpdate = IsNewerVersion(zapretLatest, zapretCurrent);
            }
        }

        if (tgWsProxyInstalled)
        {
            tgWsProxyCurrent = GetInstalledTgWsProxyVersion(_settings.TgWsProxyPath) ?? "";
            tgWsProxyLatest = await ComponentVersionService.GetLatestTgWsProxyVersionAsync() ?? "";

            if (!string.IsNullOrEmpty(tgWsProxyLatest) && !string.IsNullOrEmpty(tgWsProxyCurrent))
            {
                tgWsProxyNeedsUpdate = IsNewerVersion(tgWsProxyLatest, tgWsProxyCurrent);
            }
        }

        bool allUpToDate = !zapretNeedsUpdate && !tgWsProxyNeedsUpdate && (zapretInstalled || tgWsProxyInstalled);

        return (allUpToDate, zapretNeedsUpdate, tgWsProxyNeedsUpdate,
                zapretCurrent, zapretLatest, tgWsProxyCurrent, tgWsProxyLatest);
    }

    private string? GetInstalledZapretVersion(string serviceBatPath)
    {
        try
        {
            var zapretDir = Path.GetDirectoryName(serviceBatPath);
            if (string.IsNullOrEmpty(zapretDir))
                return null;

            var versionFile = Path.Combine(zapretDir, "version.txt");
            if (File.Exists(versionFile))
            {
                var version = File.ReadAllText(versionFile).Trim();
                if (!string.IsNullOrEmpty(version))
                    return version;
            }

            var readmeFiles = Directory.GetFiles(zapretDir, "README*", SearchOption.TopDirectoryOnly);
            foreach (var readme in readmeFiles)
            {
                try
                {
                    var content = File.ReadAllText(readme);
                    var patterns = new[]
                    {
                        @"version[:\s]+([0-9]+\.[0-9]+\.[0-9]+[a-z]?)",
                        @"v([0-9]+\.[0-9]+\.[0-9]+[a-z]?)",
                        @"([0-9]+\.[0-9]+\.[0-9]+[a-z]?)"
                    };

                    foreach (var pattern in patterns)
                    {
                        var match = System.Text.RegularExpressions.Regex.Match(content, pattern, System.Text.RegularExpressions.RegexOptions.IgnoreCase);
                        if (match.Success)
                        {
                            return match.Groups[1].Value;
                        }
                    }
                }
                catch { }
            }

            return "установлен";
        }
        catch
        {
            return null;
        }
    }

    private string? GetInstalledTgWsProxyVersion(string exePath)
    {
        try
        {
            var dir = Path.GetDirectoryName(exePath);
            if (string.IsNullOrEmpty(dir))
                return null;

            var versionFile = Path.Combine(dir, "tgwsproxy_version.txt");
            if (File.Exists(versionFile))
            {
                var version = File.ReadAllText(versionFile).Trim();
                if (!string.IsNullOrEmpty(version))
                    return version;
            }

            var versionInfo = System.Diagnostics.FileVersionInfo.GetVersionInfo(exePath);
            if (!string.IsNullOrEmpty(versionInfo.ProductVersion))
            {
                var version = versionInfo.ProductVersion.Trim();
                var parts = version.Split('.');

                int lastNonZero = parts.Length - 1;
                while (lastNonZero > 0 && parts[lastNonZero] == "0")
                {
                    lastNonZero--;
                }

                return string.Join(".", parts.Take(lastNonZero + 1));
            }

            if (!string.IsNullOrEmpty(versionInfo.FileVersion))
            {
                var version = versionInfo.FileVersion.Trim();
                var parts = version.Split('.');

                int lastNonZero = parts.Length - 1;
                while (lastNonZero > 0 && parts[lastNonZero] == "0")
                {
                    lastNonZero--;
                }

                return string.Join(".", parts.Take(lastNonZero + 1));
            }

            return "установлен";
        }
        catch
        {
            return null;
        }
    }

    private bool IsNewerVersion(string version1, string version2)
    {
        try
        {
            version1 = version1.TrimStart('v');
            version2 = version2.TrimStart('v');

            if (Version.TryParse(version1, out var v1) && Version.TryParse(version2, out var v2))
            {
                return v1 > v2;
            }

            return string.Compare(version1, version2, StringComparison.OrdinalIgnoreCase) > 0;
        }
        catch
        {
            return false;
        }
    }

    private async void InitializeVersionFiles()
    {
        try
        {
            if (!string.IsNullOrEmpty(_settings.ZapretPath) && File.Exists(_settings.ZapretPath))
            {
                var zapretDir = Path.GetDirectoryName(_settings.ZapretPath);
                if (!string.IsNullOrEmpty(zapretDir))
                {
                    var versionFile = Path.Combine(zapretDir, "version.txt");

                    if (!File.Exists(versionFile))
                    {
                        try
                        {
                            var latestVersion = await ZapretVersionService.GetLatestVersionAsync(ZapretPaths.GenerationV1);
                            if (!string.IsNullOrEmpty(latestVersion) && ZapretVersionService.IsSupportedStableVersion(latestVersion))
                            {
                                File.WriteAllText(versionFile, latestVersion);

                            }
                        }
                        catch { }
                    }
                }
            }

            if (!string.IsNullOrEmpty(_settings.TgWsProxyPath) && File.Exists(_settings.TgWsProxyPath))
            {
                var tgWsDir = Path.GetDirectoryName(_settings.TgWsProxyPath);
                if (!string.IsNullOrEmpty(tgWsDir))
                {
                    var versionFile = Path.Combine(tgWsDir, "tgwsproxy_version.txt");

                    if (!File.Exists(versionFile))
                    {
                        try
                        {
                            var versionInfo = System.Diagnostics.FileVersionInfo.GetVersionInfo(_settings.TgWsProxyPath);
                            string? version = null;

                            if (!string.IsNullOrEmpty(versionInfo.ProductVersion))
                            {
                                var parts = versionInfo.ProductVersion.Trim().Split('.');
                                int lastNonZero = parts.Length - 1;
                                while (lastNonZero > 0 && parts[lastNonZero] == "0")
                                {
                                    lastNonZero--;
                                }
                                version = string.Join(".", parts.Take(lastNonZero + 1));
                            }

                            if (string.IsNullOrEmpty(version))
                            {
                                version = await ComponentVersionService.GetLatestTgWsProxyVersionAsync();
                            }

                            if (!string.IsNullOrEmpty(version))
                            {
                                File.WriteAllText(versionFile, version);

                            }
                        }
                        catch { }
                    }
                }
            }
        }
        catch { }
    }

    private void StartLongCheckTimer()
    {
        StopLongCheckTimer();

        _longCheckTimer = new DispatcherTimer
        {
            Interval = TimeSpan.FromSeconds(10)
        };

        _longCheckTimer.Tick += (s, e) =>
        {
            StopLongCheckTimer();

            if (_checkInProgress && _settings.ShowLongCheckDialog)
            {
                ShowLongCheckDialog();
            }
            else
            {

            }
        };

        _longCheckTimer.Start();
    }

    private void StopLongCheckTimer()
    {
        if (_longCheckTimer != null)
        {
            _longCheckTimer.Stop();
            _longCheckTimer = null;
        }
    }

    private void ShowLongCheckDialog()
    {
        var showAgainRow = CreateDialogSwitch("Больше не показывать", !_settings.ShowLongCheckDialog, out var showAgainCb);
        void Save()
        {
            _settings.ShowLongCheckDialog = showAgainCb.IsChecked != true;
            SettingsService.Save(_settings);
            ShowServiceReminderCB.IsChecked = _settings.ShowLongCheckDialog;
        }
        ShowDialogCard(
            "Проверка продолжается",
            "Отменить запуск можно здесь или нажатием на большую кнопку.\n\nПроверка может длиться долго. Если вы нажимаете эту кнопку не первый раз, решить проблему быстрее можно во вкладке «Сервисы», не дожидаясь полной проверки.\n\nЕсли включён режим «Полностью», переключите кнопку на «Быстро» в настройках: так всё запускается за несколько секунд.",
            "LucideClock",
            DialogTone.Normal,
            "Понятно",
            Save,
            secondaryText: "Отменить запуск",
            onSecondary: () =>
            {
                Save();
                CancelStart();
            },
            extra: showAgainRow,
            onDismiss: Save);
    }

    public enum FallbackDialogResult
    {
        InstallReserve,
        Retry,
        Cancel
    }

    private Task<FallbackDialogResult> ShowFallbackDialogAsync(string componentName, string version, string date, bool hasInternet = true)
    {
        TaskCompletionSource<FallbackDialogResult> tcs = new();
        string title = hasInternet ? "GitHub недоступен" : "Нет подключения к интернету";
        string status = hasInternet
            ? $"Nespamfix не может подключиться к GitHub, чтобы скачать {componentName} напрямую. Возможно, это временная блокировка или проблема сети."
            : "Нет подключения к интернету. Проверьте сетевое подключение.";
        string message = $"{status}\n\nМожно установить резервную копию: она хранится внутри Nespamfix, но может быть не самой свежей (версия {version}, актуальна на {date}).";
        Dispatcher.Invoke(() => ShowDialogCard(
            title,
            message,
            "LucideTriangleAlert",
            DialogTone.Warning,
            "Установить",
            () => tcs.TrySetResult(FallbackDialogResult.InstallReserve),
            "Повторить",
            () => tcs.TrySetResult(FallbackDialogResult.Retry),
            linkText: "Отмена",
            onLink: () => tcs.TrySetResult(FallbackDialogResult.Cancel),
            onDismiss: () => tcs.TrySetResult(FallbackDialogResult.Cancel)));
        return tcs.Task;
    }

    private Task<bool> ShowConfirmDialogAsync(string title, string text, string okBtnText = "Да", string cancelBtnText = "Отмена")
    {
        TaskCompletionSource<bool> tcs = new();
        Dispatcher.Invoke(() => ShowChoiceDialog(title, text, okBtnText, true, tcs.SetResult, cancelBtnText));
        return tcs.Task;
    }

    private void ShowFullScanRequiredNotification(
        string title = "Требуется полное сканирование",
        string description = "Пройдите сначала полное сканирование, чтобы менять конфиги.\n\n" +
                             "Это займёт около 10 минут, но зато приложение найдёт все рабочие конфиги " +
                             "и вы сможете легко переключаться между ними когда что-то перестанет работать.")
    {
        ShowDialogCard(
            title,
            description,
            "LucideTriangleAlert",
            DialogTone.Warning,
            "Сканировать",
            () => ShowConfigWindow(testMode: true));
    }

    protected override void OnClosing(System.ComponentModel.CancelEventArgs e)
    {
        if (_forceClose)
        {
            StopConnectionAnalysis();
            _discord.Dispose();
            _trayIcon.Visible = false;
            _trayIcon.Dispose();
            base.OnClosing(e);
            return;
        }

        e.Cancel = true;
        PerformCloseToTray();
    }

    private void PerformCloseToTray()
    {
        _wasClosedToTray = true;
        StopConnectionAnalysis();
        _auroraTimer?.Stop();
        _monitorTimer?.Stop();
        _netTimer?.Stop();
        _pingTimer?.Stop();

        if (MainPage != null && MainPage.Visibility == Visibility.Visible && SettingsService.IsOnboarded)
        {
            if (EntranceCurtain != null)
            {
                EntranceCurtain.Visibility = Visibility.Visible;
                EntranceCurtain.Opacity = 1;
            }
            PrepareMainEntranceState();
            UpdateLayout();
        }

        int frameCount = 0;
        void OnRenderFrame(object? sender, EventArgs e)
        {
            frameCount++;
            if (!_wasClosedToTray)
            {
                CompositionTarget.Rendering -= OnRenderFrame;
                return;
            }
            if (frameCount >= 2)
            {
                CompositionTarget.Rendering -= OnRenderFrame;
                Hide();
            }
        }

        CompositionTarget.Rendering += OnRenderFrame;
    }

    public void OpenStrategyPickerFromTray()
    {
        ShowFromTray();
        ShowZapretWizard();
    }

    public void ForceExit() => ExitApp();

    private void FadeIn()
    {
        PlayEpicMainEntranceAnimation(0);
    }

    private void Header_Drag(object sender, MouseButtonEventArgs e)
    {
        if (e.ButtonState == MouseButtonState.Pressed) DragMove();
    }

    private void HomeLogoButton_Click(object sender, RoutedEventArgs e)
    {
        if (ModsPage.IsVisible && ModsFileEditorScreen.IsVisible && FileEditorDirty)
        {
            ConfirmLeaveEditorFile(() =>
            {
                ResetEditorFile();
                ShowMainScreen();
            });
            return;
        }

        ShowMainScreen();
    }

    private void ShowMainScreen()
    {
        if (!CloseServicesPanel(immediately: true)) return;
        AnimateSettings(false, immediately: true);
        SetLogDrawerOpen(false);
        StopConnectionAnalysis();

        bool wasVisible = MainPage.IsVisible;
        ModsPage.Visibility = Visibility.Collapsed;
        FaqPage.Visibility = Visibility.Collapsed;
        DiagPage.Visibility = Visibility.Collapsed;
        MainPage.Visibility = Visibility.Visible;
        foreach (var button in HeaderTabs()) button.SetResourceReference(ForegroundProperty, "Nb_FFA1A1AA");
        QueueHeaderTabsUpdate();
        if (!wasVisible) PlayEnterAnimation(MainPage, 0, 0.26);
    }

    private void MinBtn_Click(object s, RoutedEventArgs e) => WindowState = WindowState.Minimized;

    private void CloseBtn_Click(object s, RoutedEventArgs e)
    {
        PerformCloseToTray();
    }

    private void DiagNavBtn_Click(object s, RoutedEventArgs e)
    {

        ShowDiagnosticsTab();
    }

    private void BackBtn_Click(object s, RoutedEventArgs e)
    {
        StopConnectionAnalysis();
        DiagPage.Visibility = Visibility.Collapsed;
        MainPage.Visibility = Visibility.Visible;
        DiagNavBtn.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));
        PlayEnterAnimation(MainPage, 0, 0.26);
    }

    private void CheckInternetOnStart()
    {
        AppendLog(UpdateSearchText, activityOnly: true, updateSearch: true);
        Task.Run(async () =>
        {
            bool ok = await DiagnosticsEngine.CheckInternetAsync();
            if (_settings.ForceNetworkOk) ok = true;
            Dispatcher.Invoke(() =>
            {
                if (ok)
                {
                    NetDot.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e));
                    NetLbl.Text = "Сеть";
                }
                else
                {
                    NetDot.Fill = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                    NetLbl.Text = "Нет сети";
                    NetLbl.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
                }
            });

            if (ok && !_settings.MaxPerformance)
            {
                try
                {
                    var availability = await GitHubAvailabilityChecker.CheckAvailabilityAsync();
                    if (availability == GitHubAvailabilityResult.Available)
                    {
                        var (needsUpdate, reason) = await ComponentVersionService.CheckIfUpdateNeededAsync(_settings);
                        if (needsUpdate)
                        {
                            await Task.Delay(2000);
                            Dispatcher.Invoke(() =>
                            {
                                AppendLog($"{reason}. Нажмите главную кнопку, чтобы продолжить.", "info", activityText: "");
                                _servicesUpdateAvailable = true;
                                UpdateServicesCard();
                            });
                        }
                        ReportComponentUpdateActivity(needsUpdate, reason);
                    }
                    else
                    {
                        AppendLog("Не удалось проверить обновления компонентов", "warn", activityOnly: true, updateSearch: false);
                    }
                }
                catch (Exception ex)
                {
                    UiLog($"Проверка обновлений при запуске: {ex.Message}");
                    AppendLog("Не удалось проверить обновления компонентов", "warn", activityOnly: true, updateSearch: false);
                }
            }
            else if (!ok)
            {
                AppendLog("Нет интернета для проверки обновлений", "warn", activityOnly: true, updateSearch: false);
            }
        });
    }

    private static void LogMonitorFact(string service, string fact, ref string? lastFact)
    {
        if (lastFact == fact) return;
        UiLog($"Таймер статуса: {service}: {fact}{(lastFact is null ? "" : $" (было: {lastFact})")}");
        lastFact = fact;
    }

    private void StartActiveAppsMonitor()
    {
        if (_monitorTimer is not null)
        {
            UiLog("Таймер статуса: уже был создан, останавливаю старый, чтобы не было двух таймеров");
            _monitorTimer.Stop();
        }
        _monitorTimer = new DispatcherTimer { Interval = StatusInterval };
        _monitorTimer.Tick += (_, _) =>
        {
            RefreshServiceStatus();
            if (++_monitorTickCount % NetworkCheckEveryTicks == 0)
                RefreshNetworkStatus();
        };
        _monitorTimer.Start();
        UpdateActiveApps();
    }

    private void UpdateActiveApps()
    {
        RefreshServiceStatus();
        RefreshNetworkStatus();
    }

    private void RefreshServiceStatus()
    {
        int requestId = Interlocked.Increment(ref _statusRequestCounter);
        Task.Run(() =>
        {
            var st = DiagnosticsEngine.CheckAppStatus();

            Dispatcher.Invoke(() =>
            {
                if (requestId < _lastAppliedStatusRequest)
                {
                    UiLog($"Таймер статуса: устаревший результат #{requestId} отброшен (уже применён #{_lastAppliedStatusRequest})");
                    return;
                }
                _lastAppliedStatusRequest = requestId;

                LogMonitorFact("Zapret", st.ZapretRunning ? $"winws запущен ({st.ZapretProcName})" : "winws не запущен", ref _lastMonitorZapretFact);
                if (_zapretBusy == 0)
                    ApplyZapretStatus(st.ZapretRunning, "таймер статуса");
                else
                    UiLog($"Таймер статуса: Zapret не трогаю, идёт операция (busy={_zapretBusy}), факт: winws {(st.ZapretRunning ? "запущен" : "не запущен")}");

                LogMonitorFact("TgWsProxy", st.TgWsProxyRunning ? $"запущен ({st.TgWsProxyProcName})" : "не запущен", ref _lastMonitorTgWsFact);
                if (_tgWsBusy == 0)
                    ApplyTgWsStatus(st.TgWsProxyRunning, "таймер статуса");
                else
                    UiLog($"Таймер статуса: TgWsProxy не трогаю, идёт операция (busy={_tgWsBusy}), факт: {(st.TgWsProxyRunning ? "запущен" : "не запущен")}");

                if (!_discord.IsScanning)
                    _discord.SetAllGood(st.ZapretRunning, st.TgWsProxyRunning);

                bool allEnabledRunning = AllEnabledServicesRunning(st);
                bool idle = !_isInstalling && !_autoFixRunning && !_checkInProgress && !_homeActionRunning
                    && !IsZapretSwitching && !IsTgWsSwitching;

                if (!allEnabledRunning && _isConnected && idle)
                    SetFixBtnDisconnected();

                if (allEnabledRunning && !_isConnected && idle)
                    SetConnectedFromStatus();
            });
        });
    }

    private const int NetworkFailuresToReport = 2;
    private int _networkFailStreak;

    private bool ConfirmNetworkState(bool probeSucceeded)
    {
        int streak = probeSucceeded ? 0 : _networkFailStreak + 1;
        if (streak == NetworkFailuresToReport)
            UiLog("Проверка сети: интернет не отвечает");
        else if (streak == 0 && _networkFailStreak >= NetworkFailuresToReport)
            UiLog("Проверка сети: интернет снова доступен");
        _networkFailStreak = streak;
        return streak < NetworkFailuresToReport;
    }

    private void RefreshNetworkStatus()
    {
        if (_networkCheckRunning) return;
        _networkCheckRunning = true;

        Task.Run(async () =>
        {
            try
            {
                bool vpn = DiagnosticsEngine.DetectVpn(out string vpnAdapter);
                Dispatcher.Invoke(() =>
                {
                    _detectedVpnAdapter = vpn ? vpnAdapter : "";
                    UpdateVpnIndicator();
                });
                bool netOk = ConfirmNetworkState(await DiagnosticsEngine.CheckInternetAsync() || _settings.ForceNetworkOk);

                Dispatcher.Invoke(() =>
                {
                    NetDot.Fill = netOk ? StatusRunningBrush : NetworkErrorBrush;
                    NetLbl.Text = netOk ? "Сеть" : "Нет сети";
                    NetLbl.Foreground = netOk ? StatusStoppedBrush : NetworkErrorBrush;
                });
            }
            catch (Exception ex)
            {
                UiLog($"Проверка сети: исключение {ex.GetType().Name}: {ex.Message}");
            }
            finally
            {
                _networkCheckRunning = false;
            }
        });
    }

    private static void AnimateServiceIconState(UIElement? iconColorBorder, bool active, ref bool? lastState)
    {
        if (iconColorBorder is null) return;
        if (lastState == active) return;

        bool isFirstTime = lastState == null;
        lastState = active;
        double targetOpacity = active ? 1.0 : 0.0;

        if (isFirstTime)
        {
            iconColorBorder.BeginAnimation(UIElement.OpacityProperty, null);
            iconColorBorder.Opacity = targetOpacity;
            return;
        }

        var anim = new DoubleAnimation
        {
            To = targetOpacity,
            Duration = TimeSpan.FromMilliseconds(250),
            EasingFunction = new QuadraticEase { EasingMode = EasingMode.EaseInOut }
        };
        iconColorBorder.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    private void ApplyServiceIconsState()
    {
        var st = DiagnosticsEngine.CheckAppStatus();
        bool zapretColor = st.ZapretRunning && !_settings.EffectiveAlwaysGrayscaleIcons;
        bool tgWsColor = st.TgWsProxyRunning && !_settings.EffectiveAlwaysGrayscaleIcons;
        AnimateServiceIconState(ZapretIconColor, zapretColor, ref _lastZapretActive);
        AnimateServiceIconState(TgWsIconColor, tgWsColor, ref _lastTgWsActive);
    }

    private static string RunProcess(string name, string args)
    {
        try
        {
            var p = Process.Start(new ProcessStartInfo(name, args)
            { RedirectStandardOutput = true, UseShellExecute = false, CreateNoWindow = true })!;
            string o = p.StandardOutput.ReadToEnd();
            p.WaitForExit(3000);
            return o;
        }
        catch { return ""; }
    }

    private async Task WriteStartupLogAsync()
    {
        const int d = 60;
        var hour = DateTime.Now.Hour;
        string greeting = hour >= 5 && hour < 12 ? "Доброе утро" :
                          hour >= 12 && hour < 18 ? "Добрый день" :
                          "Добрый вечер";

        await Task.Delay(d);
        AppendLog($"{greeting}! Добро пожаловать в Nespamfix", "final");
        await Task.Delay(d);
        AppendLog("Инициализация компонентов системы...", "info");
        await Task.Delay(d);
        if (ZapretPaths.TakeNotice() is { } zapretNotice)
        {
            AppendLog(zapretNotice, "warn");
            await Task.Delay(d);
        }
        AppendLink("Мой Telegram-канал: ", "t.me/NetFixRuBi", " - информация об обновлениях, новые способы обходов и гайды. Максимально полезная информация, советую подписаться", "https://t.me/NetFixRuBi");
        await Task.Delay(d);
        AppendLog("spacer");

        var status = DiagnosticsEngine.CheckAppStatus();
        bool admin = AdminRights.IsElevated;

        await Task.Delay(d);
        AppendLog("СТАТУС СЕРВИСОВ И ПРИЛОЖЕНИЙ", "system");
        await Task.Delay(d);
        AppendLog($"Обход блокировок (Zapret):    [ {(status.ZapretRunning ? "ЗАПУЩЕН" : "ВЫКЛЮЧЕН")} ]", status.ZapretRunning ? "ok" : "warn");
        await Task.Delay(d);
        AppendLog($"Прокси для Telegram:          [ {(status.TgWsProxyRunning ? "ЗАПУЩЕН" : "ВЫКЛЮЧЕН")} ]", status.TgWsProxyRunning ? "ok" : "warn");
        await Task.Delay(d);
        AppendLog($"Права администратора (UAC):   [ {(admin ? "ПОДТВЕРЖДЕНЫ" : "НЕ ПОЛУЧЕНЫ")} ]", admin ? "ok" : "warn");
        await Task.Delay(d);
        if (!admin)
        {
            AppendLog($"{AdminRights.NotElevatedAdvice}, иначе Zapret не запустится.", "warn");
            await Task.Delay(d);
        }
        AppendLog("spacer");

        if (status.ZapretRunning && status.TgWsProxyRunning && admin)
        {
            await Task.Delay(d);
            AppendLog("Всё запущено и всё работает НОРМАЛЬНО!", "final");
            await Task.Delay(d);
            AppendLog("Zapret включен. Discord и YouTube должны работать нормально.", "ok");
            await Task.Delay(d);
            AppendLog("Прокси настроен. Telegram должен работать стабильно.", "ok");
        }
        else
        {
            await Task.Delay(d);
            AppendLog("Если что-то всё еще не грузит, перейдите во вкладку «FAQ».", "info");
        }
        if (!AnyRecommendedModActive())
        {
            await Task.Delay(d);
            AppendLog(RecommendedModsLogHint, "info");
        }
        await Task.Delay(d);
        AppendLog("spacer");
    }

    private void AppendLink(string prefix, string linkText, string suffix, string url)
    {
        string ts = DateTime.Now.ToString("HH:mm:ss");
        Dispatcher.Invoke(() =>
        {
            var para = new System.Windows.Documents.Paragraph { Margin = new Thickness(0, 1, 0, 1) };
            para.Inlines.Add(new System.Windows.Documents.Run($"[{ts}] [INFO] ")
            {
                Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x55)),
                FontSize = 10,
                FontFamily = new FontFamily("Consolas")
            });
            para.Inlines.Add(new System.Windows.Documents.Run(prefix)
            {
                Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xcc, 0xcc, 0xcc)),
                FontSize = 12,
                FontFamily = new FontFamily("Segoe UI")
            });
            var linkRun = new System.Windows.Documents.Run(linkText)
            {
                Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6)),
                FontSize = 12,
                FontFamily = new FontFamily("Segoe UI"),
                TextDecorations = TextDecorations.Underline,
                Tag = url
            };
            para.Inlines.Add(linkRun);
            para.Inlines.Add(new System.Windows.Documents.Run(suffix)
            {
                Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xcc, 0xcc, 0xcc)),
                FontSize = 12,
                FontFamily = new FontFamily("Segoe UI")
            });
            LogBox.Document.Blocks.Add(para);
            LogBox.ScrollToEnd();
            UpdateLogBar($"{prefix}{linkText}{suffix}", "info");
        });
    }

    private void LogBox_PreviewMouseLeftButtonDown(object sender, System.Windows.Input.MouseButtonEventArgs e)
    {
        var pos = e.GetPosition(LogBox);
        var pointer = LogBox.GetPositionFromPoint(pos, true);
        if (pointer?.Parent is System.Windows.Documents.Run run && run.Tag is string url && !string.IsNullOrEmpty(url))
        {
            Process.Start(new ProcessStartInfo(url) { UseShellExecute = true });
            e.Handled = true;
        }
    }

    private void LogBox_PreviewMouseMove(object sender, System.Windows.Input.MouseEventArgs e)
    {
        var pos = e.GetPosition(LogBox);
        var pointer = LogBox.GetPositionFromPoint(pos, true);
        LogBox.Cursor = pointer?.Parent is System.Windows.Documents.Run run && run.Tag is string url && !string.IsNullOrEmpty(url)
            ? System.Windows.Input.Cursors.Hand
            : System.Windows.Input.Cursors.Arrow;
    }

    private void AppendLog(string msg, string kind = "info", string? activityText = null, bool activityOnly = false, bool? updateSearch = null)
    {
        if (activityOnly)
        {
            if (Dispatcher.HasShutdownStarted) return;
            Dispatcher.Invoke(() =>
            {
                if (updateSearch is bool started)
                    UpdateActivitySearch(msg, kind, started);
                else
                    PushActivity(msg, kind, activityText ?? msg);
            });
            return;
        }

        if (msg == "spacer") {
            Dispatcher.Invoke(() => LogBox.Document.Blocks.Add(new System.Windows.Documents.Paragraph(new System.Windows.Documents.LineBreak()) { Margin = new Thickness(0, 5, 0, 5) }));
            return;
        }

        if (string.IsNullOrWhiteSpace(msg)) return;
        if (kind is "error" or "ok" && !(_checkInProgress || _autoFixRunning || _isInstalling)) SoundService.PlayOutcome(kind == "ok");
        if (kind != "frame")
            ServiceDebugLog.Write("log", $"{kind}: {msg}");

        Dispatcher.Invoke(() =>
        {
            string ts = DateTime.Now.ToString("HH:mm:ss");
            Color textColor = NetFix.Services.ThemeService.Rgb(0xcc, 0xcc, 0xcc);
            string prefix = "";
            double fontSize = 12;
            bool isBold = false;

            switch (kind)
            {
                case "frame":
                    textColor = NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6);
                    isBold = true;
                    break;
                case "system":
                    textColor = NetFix.Services.ThemeService.Rgb(0xff, 0xff, 0xff);
                    prefix = "[#] ";
                    isBold = true;
                    break;
                case "net": prefix = "[NET] "; break;
                case "speed": prefix = "[SPEED] "; break;
                case "dpi": prefix = "[DPI] "; break;
                case "ok":
                    textColor = NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e);
                    prefix = "[OK] ";
                    break;
                case "warn":
                    textColor = NetFix.Services.ThemeService.Rgb(0xea, 0xb3, 0x08);
                    prefix = "[WARN] ";
                    break;
                case "error":
                    textColor = NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44);
                    prefix = "[ERROR] ";
                    break;
                case "final":
                    textColor = NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e);
                    fontSize = 15;
                    isBold = true;
                    prefix = "";
                    break;
                case "info":
                    prefix = "[INFO] ";
                    break;
                default:
                    prefix = "";
                    break;
            }

            var para = new System.Windows.Documents.Paragraph { Margin = new Thickness(0, 1, 0, 1) };

            if (kind != "frame" && kind != "final")
            {
                para.Inlines.Add(new System.Windows.Documents.Run($"[{ts}] ")
                {
                    Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x55, 0x55, 0x55)),
                    FontSize = 10,
                    FontFamily = new FontFamily("Consolas")
                });
            }

            para.Inlines.Add(new System.Windows.Documents.Run($"{prefix}{msg}")
            {
                Foreground = new SolidColorBrush(textColor),
                FontSize = fontSize,
                FontWeight = isBold ? FontWeights.Bold : FontWeights.Normal,
                FontFamily = (kind == "frame" || kind == "progress") ? new FontFamily("Consolas") : new FontFamily("Segoe UI")
            });

            LogBox.Document.Blocks.Add(para);
            while (LogBox.Document.Blocks.Count > 600 && LogBox.Document.Blocks.FirstBlock is { } oldest)
                LogBox.Document.Blocks.Remove(oldest);
            LogBox.ScrollToEnd();
            UpdateLogBar(msg, kind, activityText);
            TrackServiceError(msg, kind);
        });
    }

    private string GetProgressBar(double percent)
    {
        int totalBlocks = 20;
        int filledBlocks = (int)(percent / 100 * totalBlocks);
        return "[" + new string('█', filledBlocks) + new string('░', totalBlocks - filledBlocks) + $"] {percent:0}%";
    }

    private void ClearLog_Click(object s, RoutedEventArgs e) => LogBox.Document.Blocks.Clear();

    private void CopyLog_Click(object s, RoutedEventArgs e)
    {
        var textRange = new System.Windows.Documents.TextRange(LogBox.Document.ContentStart, LogBox.Document.ContentEnd);
        if (!string.IsNullOrWhiteSpace(textRange.Text))
        {
            try { Clipboard.SetText(textRange.Text); } catch { }
        }
    }

    private async void FixBtn_Click(object s, RoutedEventArgs e)
    {
        UiLog($"Главная кнопка: КЛИК (проверка={_checkInProgress}, автонастройка={_autoFixRunning}, установка={_isInstalling}, режим={_settings.Mode})");
        if (CanCancelStart)
        {
            if (DateTime.UtcNow - _startRequestedAt > StartCancelGuard) CancelStart();
            return;
        }
        if (_checkInProgress || _autoFixRunning || _isInstalling || _homeActionRunning) return;
        if (RefuseWhileServiceSwitching()) return;

        if (_isConnected)
        {
            await RunHomeActionAsync(TurnOffAllAsync);
            return;
        }


        if (!_settings.EnableZapret && !_settings.EnableTgWsProxy)
        {
            AppendLog("Оба компонента отключены в настройках. Включите хотя бы один.", "warn",
                activityText: "Включите компонент в настройках");
            return;
        }

        var statusBeforeStart = DiagnosticsEngine.CheckAppStatus();
        _runningBeforeStart = (statusBeforeStart.ZapretRunning, statusBeforeStart.TgWsProxyRunning);
        _startRequestedAt = DateTime.UtcNow;
        _startCancel = new CancellationTokenSource();
        var cancel = _startCancel.Token;
        _checkInProgress = true;
        StartLongCheckTimer();

        if (_settings.Mode == FixMode.Fast)
        {
            await StartFastModeAsync();
            return;
        }

        if (ComponentsPresent() && !await ConfirmInternetOrStopAsync(cancel))
            return;

        AppendLog(UpdateSearchText, activityOnly: true, updateSearch: true);
        bool needsUpdate;
        string reason;
        try
        {
            (needsUpdate, reason) = await ComponentVersionService.CheckIfUpdateNeededAsync(_settings).WaitAsync(cancel);
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested)
        {
            await FinishCancelledStartAsync();
            return;
        }
        ReportComponentUpdateActivity(needsUpdate, reason);

        if (needsUpdate)
        {
            StopLongCheckTimer();
            _checkInProgress = false;
            await RunAutoInstallAsync();
            return;
        }

        var st = DiagnosticsEngine.CheckAppStatus();

        if (_settings.EnableZapret
            && !st.ZapretRunning
            && !string.IsNullOrWhiteSpace(_settings.ZapretPath)
            && File.Exists(_settings.ZapretPath)
            && !await TryStartRememberedZapretAsync())
        {
            StopLongCheckTimer();
            _checkInProgress = false;
            FixBtn.IsEnabled = true;
            AppendLog("Выберите стратегию Zapret", activityOnly: true);
            ShowZapretWizard();
            return;
        }

        if (_settings.EnableTgWsProxy
            && !st.TgWsProxyRunning
            && !string.IsNullOrWhiteSpace(_settings.TgWsProxyPath)
            && File.Exists(_settings.TgWsProxyPath))
        {
            StartTgWsProxyWithActivation();
        }

        RunAutoFix();
    }

    private async void RunAutoFix()
    {
        if (_autoFixRunning)
        {
            return;
        }

        _autoFixRunning = true;
        var cancel = _startCancel?.Token ?? CancellationToken.None;

        EnterWorkingState("Подготовка...");
        FixBtn.IsEnabled = true;
        LogBox.Document.Blocks.Clear();

        string timeStr = DateTime.Now.ToString("HH:mm:ss");
        AppendLog($"СИСТЕМНАЯ ДИАГНОСТИКА [ ВРЕМЯ: {timeStr} ]", "system");
        AppendLog("spacer");

        _discord.IsScanning = true;
        _discord.SetFixing();

        AppendLog("СЕТЕВАЯ СРЕДА", "system");
        DiagReport report;
        try
        {
            bool netOk = await DiagnosticsEngine.CheckInternetAsync(cancel).WaitAsync(cancel);
            AppendLog($"Интернет-соединение: {(netOk ? "[ ПОДКЛЮЧЕНО ]" : "[ ОШИБКА ]")}", netOk ? "ok" : "error",
                activityText: netOk ? "Интернет есть" : "Нет интернета");

            AppendLog("АНАЛИЗ ТРАФИКА И DPI", "system");
            report = await DiagnosticsEngine.RunFullDiagnosticsAsync(
                (ratio, label) => Dispatcher.Invoke(() => {
                    if (cancel.IsCancellationRequested) return;
                    SetupProg.Value = ratio * 50;
                    SetupProgLbl.Text = label;

                    var lastPara = LogBox.Document.Blocks.LastBlock as System.Windows.Documents.Paragraph;
                    if (lastPara?.Tag?.ToString() == "prog") LogBox.Document.Blocks.Remove(lastPara);

                    var p = new System.Windows.Documents.Paragraph(new System.Windows.Documents.Run("    " + GetProgressBar(ratio * 100)))
                    {
                        Tag = "prog",
                        Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6)),
                        Margin = new Thickness(0, 4, 0, 4),
                        FontFamily = new FontFamily("Consolas")
                    };
                    LogBox.Document.Blocks.Add(p);
                })
            ).WaitAsync(cancel);
        }
        catch (OperationCanceledException) when (cancel.IsCancellationRequested)
        {
            await FinishCancelledStartAsync();
            return;
        }

        Dispatcher.Invoke(() => RenderDiagReport(report));

        if (report.BlockTypes.Contains(BlockType.SniBlock))
            AppendLog("Обнаружена блокировка протоколов (DPI/ТСПУ)", "dpi");
        AppendLog("spacer");

        AppendLog("СОСТОЯНИЕ СЕРВИСОВ", "system");
        AppendLog($"Telegram Desktop: {(report.AppStatus?.TelegramRunning == true ? "[ ЗАПУЩЕН ]" : "[ НЕ В СЕТИ ]")}", "net");
        AppendLog($"Discord App:      {(report.AppStatus?.DiscordRunning == true ? "[ ЗАПУЩЕН ]" : "[ НЕ В СЕТИ ]")}", "net");

        int srvOk = report.DcResults.Count(d => d.Ok);
        AppendLog($"Доступность серверов Telegram: {srvOk} из {report.DcResults.Count}", srvOk > 0 ? "ok" : "warn",
            activityText: $"Серверы Telegram: {srvOk} из {report.DcResults.Count}");
        AppendLog("spacer");

        AppendLog("ЗАПУСК ИСПРАВЛЕНИЙ", "system");
        AutoSetupService.Run(
            logCb: (msg, kind) => AppendLog(msg, kind == "step" ? "speed" : kind),
            progressCb: ratio => Dispatcher.Invoke(() => {
                if (cancel.IsCancellationRequested) return;
                SetupProg.Value = 50 + (ratio * 50);
                SetupProgLbl.Text = $"Настройка: {(int)(ratio * 100)}%";
            }),
            doneCb: (success, _) => Dispatcher.Invoke(async () => {
                if (cancel.IsCancellationRequested)
                {
                    StopLongCheckTimer();
                    await FinishCancelledStartAsync();
                    return;
                }
                _startCancel = null;
                StopGlow(success);

                _discord.IsScanning = false;

                if (success)
                {
                    SetFixBtnConnected();
                    _discord.SetAllGood(true, true);
                }
                else _discord.SetProblems("Ошибка автонастройки");

                FixBtn.IsEnabled = true;

                StopLongCheckTimer();
                _checkInProgress = false;

                _autoFixRunning = false;

                if (success) {
                    PlaySuccessRing();
                    AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(34, 197, 94), "Готово", 0.5);
                    AppendLog("spacer");
                    if (_settings.EnableZapret)
                        AppendLog("Zapret работает", "ok", activityText: "Zapret работает");
                    if (_settings.EnableTgWsProxy)
                        AppendLog("TgWsProxy работает", "ok", activityText: "TgWsProxy работает");
                    AppendLog("Настройка завершена", "final", activityText: "Настройка завершена");
                    AppendLog("Если что-то всё еще не грузит, перейдите во вкладку «FAQ».", "info");
                    StartPostStartActions();
                } else {
                    PlayErrorRing();
                    AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(239, 68, 68), "Ошибка", 0.5);
                    AppendLog("Произошла ошибка при автоматической настройке. Проверьте пути в настройках.", "error",
                        activityText: "Настройка не завершена");
                }

                await Task.Delay(2500);

                var appStatus = DiagnosticsEngine.CheckAppStatus();
                _discord.SetAllGood(appStatus.ZapretRunning, appStatus.TgWsProxyRunning);

                if (_settings.EnableZapret)
                {
                    if (!appStatus.ZapretRunning)
                    {
                        TrackMainZapretStartFail();
                    }
                    else
                    {
                        _mainZapretStartFails = 0;
                    }
                }
            }),
            settings: _settings,
            cancel: cancel);
    }

    private async Task StartFastModeAsync()
    {
        var status = DiagnosticsEngine.CheckAppStatus();
        bool zapretDown = _settings.EnableZapret && !status.ZapretRunning;
        bool tgWsDown = _settings.EnableTgWsProxy && !status.TgWsProxyRunning;

        if ((zapretDown && !File.Exists(_settings.ZapretPath)) || (tgWsDown && !File.Exists(_settings.TgWsProxyPath)))
        {
            StopLongCheckTimer();
            _checkInProgress = false;
            await RunAutoInstallAsync();
            return;
        }

        if (zapretDown && NeedsStrategyChoice())
        {
            StopLongCheckTimer();
            _checkInProgress = false;
            FixBtn.IsEnabled = true;
            AppendLog("Выберите стратегию Zapret", activityOnly: true);
            ShowZapretWizard();
            return;
        }

        RunFastFix();
    }

    private async Task<bool> TryStartRememberedZapretAsync()
    {
        if (NeedsStrategyChoice()) return false;

        bool isServiceBat = Path.GetFileName(_settings.ZapretPath)
            .Equals("service.bat", StringComparison.OrdinalIgnoreCase);
        if (!isServiceBat) return false;

        string config = ZapretConfigService.LoadCache()?.CurrentConfig ?? "";
        AppendLog($"Запускаю Zapret со стратегией {Path.GetFileNameWithoutExtension(config)}…", "info");
        bool started = await ZapretConfigService.ApplyConfigAsync(_settings.ZapretPath, config);
        if (started)
        {
            _mainZapretStartFails = 0;
            AppendLog("Zapret запущен", "ok");
            UpdateActiveApps();
            return true;
        }

        string reason = ZapretConfigService.LastApplyError ?? (AdminRights.IsElevated ? "причина записана в журнал работы" : AdminRights.NotElevatedAdvice);
        AppendLog($"Не удалось запустить Zapret: {reason}. Выберите другую стратегию.", "error");
        return false;
    }

    private bool NeedsStrategyChoice() =>
        Path.GetFileName(_settings.ZapretPath).Equals("service.bat", StringComparison.OrdinalIgnoreCase)
        && string.IsNullOrEmpty(ZapretConfigService.LoadCache()?.CurrentConfig);

    private async void RunFastFix()
    {
        try
        {
            await RunFastFixCoreAsync();
        }
        catch (Exception ex)
        {
            UiLog($"Быстрый запуск: исключение {ex.GetType().Name}: {ex.Message}");
            AppendLog($"Запуск прервался из-за ошибки: {ex.Message}", "error", activityText: "Запуск не завершён");
            StopGlow(false);
            StopLongCheckTimer();
            _checkInProgress = false;
            _autoFixRunning = false;
            FixBtn.IsEnabled = true;
        }
    }

    private async Task RunFastFixCoreAsync()
    {
        if (_autoFixRunning) return;
        _autoFixRunning = true;
        var cancel = _startCancel?.Token ?? CancellationToken.None;

        EnterWorkingState("Быстрый запуск...");
        FixBtn.IsEnabled = true;
        LogBox.Document.Blocks.Clear();

        string timeStr = DateTime.Now.ToString("HH:mm:ss");
        AppendLog($"БЫСТРЫЙ ЗАПУСК [ {timeStr} ]", "system");
        AppendLog("spacer");

        _discord.IsScanning = true;
        _discord.SetFixing();

        var st = DiagnosticsEngine.CheckAppStatus();
        bool zapretNeeded = _settings.EnableZapret
            && !st.ZapretRunning
            && !string.IsNullOrWhiteSpace(_settings.ZapretPath)
            && File.Exists(_settings.ZapretPath);
        bool tgwsNeeded = _settings.EnableTgWsProxy
            && !st.TgWsProxyRunning
            && !string.IsNullOrWhiteSpace(_settings.TgWsProxyPath)
            && File.Exists(_settings.TgWsProxyPath);

        AppendLog("СОСТОЯНИЕ СЕРВИСОВ", "system");
        bool tgRunning = Process.GetProcessesByName("Telegram").Length > 0;
        AppendLog($"Telegram Desktop: [ {(tgRunning ? "ЗАПУЩЕН" : "НЕ ЗАПУЩЕН")} ]", "net");
        bool dcRunning = Process.GetProcessesByName("Discord").Length > 0;
        AppendLog($"Discord App:      [ {(dcRunning ? "ЗАПУЩЕН" : "НЕ ЗАПУЩЕН")} ]", "net");

        AppendLog("spacer");
        AppendLog("СЕТЕВАЯ СРЕДА", "system");
        bool netOk = await DiagnosticsEngine.CheckInternetAsync(cancel);
        if (cancel.IsCancellationRequested)
        {
            await FinishCancelledStartAsync();
            return;
        }
        AppendLog($"Интернет-соединение: [ {(netOk ? "ПОДКЛЮЧЕНО" : "НЕТ ПОДКЛЮЧЕНИЯ")} ]", netOk ? "ok" : "error",
            activityText: netOk ? "Интернет есть" : "Нет интернета");

        AppendLog("spacer");
        AppendLog("ЗАПУСК ИСПРАВЛЕНИЙ", "system");
        if (!zapretNeeded && !tgwsNeeded)
        {
            if (_settings.EnableZapret) ReportFastComponentActivity("Zapret", st.ZapretRunning);
            if (_settings.EnableTgWsProxy) ReportFastComponentActivity("TgWsProxy", st.TgWsProxyRunning);

            StopGlow(true);
            Dispatcher.Invoke(() => SetFixBtnConnected());
            _discord.IsScanning = false;
            _discord.SetAllGood(true, true);
            AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(34, 197, 94), "Всё уже работает", 0.5);
            PlaySuccessRing();
            StopLongCheckTimer();
            _checkInProgress = false;
            _autoFixRunning = false;
            FixBtn.IsEnabled = true;
            StartPostStartActions();
            return;
        }

        bool zapretOk = !zapretNeeded;
        bool tgwsOk = !tgwsNeeded;

        if (zapretNeeded)
        {
            AppendLog("Zapret не запущен, запускаю...", "info");
            var isServiceBat = Path.GetFileName(_settings.ZapretPath)
                .Equals("service.bat", StringComparison.OrdinalIgnoreCase);

            if (isServiceBat)
            {
                var cache = ZapretConfigService.LoadCache();
                bool success = await ZapretConfigService.ApplyConfigAsync(
                    _settings.ZapretPath, cache?.CurrentConfig ?? "");
                zapretOk = success;
            }
            else
            {
                try
                {
                    Process.Start(new ProcessStartInfo(_settings.ZapretPath) { UseShellExecute = true });
                    zapretOk = true;
                }
                catch (Exception ex) { AppendLog($"Ошибка: {ex.Message}", "error"); }
            }

            if (zapretOk)
            {
                _mainZapretStartFails = 0;
                AppendLog("Zapret запущен", "ok");
            }
            else
            {
                string reason = ZapretConfigService.LastApplyError ?? (AdminRights.IsElevated ? "причина записана в журнал работы" : AdminRights.NotElevatedAdvice);
                AppendLog($"Не удалось запустить Zapret: {reason}", "error");
                TrackMainZapretStartFail();
            }
        }
        else if (_settings.EnableZapret)
        {
            ReportFastComponentActivity("Zapret", st.ZapretRunning);
        }

        if (!cancel.IsCancellationRequested)
        {
            SetupProg.Value = 50;
            SetupProgLbl.Text = "TgWsProxy...";
        }
        await Task.Delay(300);
        if (cancel.IsCancellationRequested)
        {
            await FinishCancelledStartAsync();
            return;
        }

        if (tgwsNeeded)
        {
            AppendLog("TgWsProxy не запущен, запускаю...", "info");
            if (!string.IsNullOrWhiteSpace(_settings.TgWsProxyPath) && File.Exists(_settings.TgWsProxyPath))
            {
                try
                {
                    string tgwsProcess = System.IO.Path.GetFileNameWithoutExtension(_settings.TgWsProxyPath);
                    using var proxy = ForkIdentity.LaunchPortableProxy(_settings.TgWsProxyPath);
                    await UserLauncher.WaitForProcessAsync(tgwsProcess, TimeSpan.FromSeconds(3));
                    tgwsOk = Process.GetProcessesByName(tgwsProcess).Length > 0 || DiagnosticsEngine.CheckAppStatus().TgWsProxyRunning;
                    AppendLog(tgwsOk ? "TgWsProxy запущен" : "TgWsProxy не запустился. Возможно, его заблокировал антивирус", tgwsOk ? "ok" : "error");
                }
                catch (Exception ex) { AppendLog($"Не удалось запустить TgWsProxy: {ex.Message}", "error"); }
            }
            else
            {
                AppendLog("Путь к TgWsProxy не указан или файл не найден", "warn", activityText: "Файл TgWsProxy не найден");
            }
        }
        else if (_settings.EnableTgWsProxy)
        {
            ReportFastComponentActivity("TgWsProxy", st.TgWsProxyRunning);
        }

        await Task.Delay(300);
        if (cancel.IsCancellationRequested)
        {
            await FinishCancelledStartAsync();
            return;
        }
        _startCancel = null;
        AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(34, 197, 94), "Готово", 0.5);

        StopGlow(zapretOk || tgwsOk);
        _discord.IsScanning = false;

        bool allOk = zapretOk && tgwsOk;
        bool partlyOk = !allOk && ((zapretNeeded && zapretOk) || (tgwsNeeded && tgwsOk));
        if (allOk)
        {
            Dispatcher.Invoke(() => SetFixBtnConnected());
            _discord.SetAllGood(true, true);
            AppendLog("spacer");
            AppendLog("Если что-то всё еще не грузит, перейдите во вкладку «FAQ».", "info");
            PlaySuccessRing();
            StartPostStartActions();
            NoteZapretV2StartForYoutubeHint();
            CheckYoutubePreviewPin();
        }
        else if (partlyOk)
        {
            Dispatcher.Invoke(SyncButtonWithRunningServices);
            _discord.SetProblems("Работает не всё");
            AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(234, 179, 8), "Работает не всё", 0.5);
            AppendLog(zapretOk
                ? "Zapret работает, а TgWsProxy не запустился: Telegram может не открываться. Подробности выше."
                : "TgWsProxy работает, а Zapret не запустился: YouTube и Discord могут не открываться. Подробности выше.", "warn", activityText: "Работает не всё");
            StartPostStartActions();
            if (zapretOk) CheckYoutubePreviewPin();
        }
        else
        {
            _discord.SetProblems("Ошибка запуска");
            AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(239, 68, 68), "Ошибка", 0.5);
            AppendLog("Не удалось запустить сервисы. Причина записана выше, в «FAQ» есть разбор частых ошибок.", "error", activityText: "Запуск не завершён");
            PlayErrorRing();
        }

        StopLongCheckTimer();
        _checkInProgress = false;
        _autoFixRunning = false;
        FixBtn.IsEnabled = true;
    }

    private async Task RunAutoInstallAsync(bool preserveLists = true)
    {
        _isInstalling = true;
        EnterWorkingState("Подготовка к установке...");
        LogBox.Document.Blocks.Clear();

        string timeStr = DateTime.Now.ToString("HH:mm:ss");
        AppendLog($"АВТОМАТИЧЕСКАЯ УСТАНОВКА КОМПОНЕНТОВ [ ВРЕМЯ: {timeStr} ]", "system");
        AppendLog("spacer");

        AppendLog("Проверяю доступность GitHub...", "info");
        var availability = await GitHubAvailabilityChecker.CheckAvailabilityAsync();

        bool useReserve = false;

        if (availability != GitHubAvailabilityResult.Available)
        {
            string reason = availability == GitHubAvailabilityResult.Timeout ? "таймаут подключения" : "блокировка или проблемы с сетью";
            AppendLog($"GitHub недоступен ({reason}). Автоматически переключаюсь на встроенную резервную копию...", "warn");
            useReserve = true;
        }

        AppendLog("Запуск автоматической установки компонентов...", "info", activityText: "Устанавливаю компоненты");
        AppendLog("Это может занять несколько минут.", "info");
        AppendLog("spacer");

        bool success = await AutoDownloadService.AutoInstallAllAsync(
            onLog: msg => Dispatcher.Invoke(() => AppendLog(msg, "info")),
            onProgress: ratio => Dispatcher.Invoke(() => {
                SetupProg.Value = ratio * 100;
                SetupProgLbl.Text = $"Установка: {(int)(ratio * 100)}%";
            }),
            onError: err => Dispatcher.Invoke(() => {
                AppendLog("spacer");
                AppendLog(err, "error");
            }),
            preserveLists: preserveLists,
            forceReserve: useReserve
        );

        if (success && !useReserve && ZapretPaths.Active == ZapretPaths.GenerationV2)
        {
            AppendLog("Обновляю Zapret 2...", "info");
            if (!await ZapretVersionService.UpdateToLatestAsync(ZapretPaths.GenerationV2, msg => Dispatcher.Invoke(() => AppendLog(msg, "info"))))
                AppendLog("Zapret 2 не обновился. Zapret 1 обновлён, Zapret 2 остался прежним.", "warn");
        }
        else if (success && useReserve && ZapretPaths.Active == ZapretPaths.GenerationV2 && !ZapretPaths.IsInstalled(ZapretPaths.GenerationV2)
            && ReserveComponentProvider.ZapretMetadataFor(ZapretPaths.GenerationV2) is { } reserveV2)
        {
            AppendLog($"GitHub недоступен, восстанавливаю Zapret 2 из встроенной копии {reserveV2.Version}...", "info");
            if (!await ZapretVersionService.InstallAsync(new ZapretRelease(reserveV2.Version, null, null, IsEmbedded: true), pinVersion: false,
                    msg => Dispatcher.Invoke(() => AppendLog(msg, "info")), ZapretPaths.GenerationV2))
                AppendLog("Zapret 2 из встроенной копии не установился.", "warn");
        }

        if (success) ZapretExtraDomains.EnsureTelegramLinksForZapret2();

        bool zapret2Missing = success && ZapretPaths.Active == ZapretPaths.GenerationV2 && !ZapretPaths.IsInstalled(ZapretPaths.GenerationV2);

        Dispatcher.Invoke(() => {
            _isInstalling = false;
            bool complete = success && !zapret2Missing;
            StopGlow(complete);
            FixBtn.IsEnabled = true;

            if (success)
            {
                _settings = SettingsService.Load();
                LoadSettingsToPanel();

                if (complete) PlaySuccessRing();
                AnimateProgressBar(100, complete ? NetFix.Services.ThemeService.Rgb(34, 197, 94) : NetFix.Services.ThemeService.Rgb(234, 179, 8), complete ? "Установка завершена" : "Установлено не всё", 0.5);
                AppendLog("spacer");
                if (zapret2Missing)
                    AppendLog("Zapret 2 не установлен: его не удалось скачать с GitHub. Повторите установку позже или выберите Zapret 1 в настройках.", "warn", activityText: "Zapret 2 не установлен");
                else
                    AppendLog("Компоненты установлены", "final", activityText: "Компоненты установлены");
                AppendLog("Теперь можно запустить сервисы через панель управления.", "ok");
                AppendLog("Или нажмите кнопку «Включить» на главной ещё раз.", "info");
                _ = SettleHomeStateAsync(complete);

                UpdateActiveApps();

                if ((_settings.ActiveStrategyMods is { Count: > 0 }) || (_settings.ActiveListMods is { Count: > 0 }))
                {
                    AppendLog("Переустанавливаю активные моды...", "info");
                    RefreshMods();

                    var listMods = _allMods.Where(m => m.Type == ModType.List).ToList();
                    if (listMods.Count > 0)
                        ModActivator.ApplyListModsToAll(listMods);

                    AppendLog("✓ Моды применены к обновлённым компонентам", "ok");
                }
            }
            else
            {
                _isConnected = false;
                _connectedTimer?.Stop();
                _connectedTimer = null;
                var line1 = FixBtn.Template.FindName("BtnLine1", FixBtn) as TextBlock;
                var line2 = FixBtn.Template.FindName("BtnLine2", FixBtn) as TextBlock;
                if (line1 is not null) line1.Text = IdleLine1;
                if (line2 is not null) line2.Text = IdleLine2;
                SetHomeVisualState(GlobeStatus.Error);

                AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(239, 68, 68), "Ошибка установки", 0.5);
                AppendLog("spacer");
                AppendLog("Произошла ошибка при установке компонентов.", "error", activityText: "Не удалось установить компоненты");
                AppendLog("Попробуйте установить компоненты вручную через настройки.", "error", activityText: "");
                AppendLog("spacer");
                AppendLog("Чтобы поставить компоненты вручную, откройте настройки → «Пройти знакомство заново»,", "info");
                AppendLog("и на шаге установки нажмите «Указать файлы».", "info");
                PlayErrorRing();
            }
        });
    }

    private void PlaySuccessRing()
    {
        SoundService.PlayFinal(success: true);
        StopSuccessRing();

        HideAllRings();
        AnimateSuccessArc(0.6);
        AnimateIconColor(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e), 0.5);
    }

    private void StartGlow()
    {
        _splitTarget = 1;
        _colorTarget = 0;
        _finalSuccess = true;

        HideAllRings();

        FadeElementIn(SpinArc, 0.3);
        FadeElementIn(SpinArc2, 0.3);

        var spin1 = new DoubleAnimation(0, 360, new Duration(TimeSpan.FromSeconds(1.4)))
            { RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1 };
        SpinOffset.BeginAnimation(RotateTransform.AngleProperty, spin1);

        var spin2 = new DoubleAnimation(0, 360, new Duration(TimeSpan.FromSeconds(1.9)))
            { RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1 };
        SpinRotation2.BeginAnimation(RotateTransform.AngleProperty, spin2);

        SetHomeVisualState(GlobeStatus.Connecting);

        if (GetFixButtonIcon() is System.Windows.Shapes.Path iconEl)
        {
            var animBrush = new SolidColorBrush(WorkingIconColorA);
            iconEl.Stroke = animBrush;

            var colorAnim = new ColorAnimation(
                WorkingIconColorA,
                WorkingIconColorB,
                new Duration(TimeSpan.FromSeconds(1.8)))
            {
                AutoReverse = true,
                RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1
            };
            animBrush.BeginAnimation(SolidColorBrush.ColorProperty, colorAnim);
        }
    }

    private void StopGlow(bool success)
    {
        _finalSuccess = success;
        _splitTarget = 0;
        _colorTarget = 1;

        SpinOffset.BeginAnimation(RotateTransform.AngleProperty, null);
        SpinRotation2.BeginAnimation(RotateTransform.AngleProperty, null);

        FadeElementOut(SpinArc, 0.3);
        FadeElementOut(SpinArc2, 0.3);

        StopSuccessRing();

        if (GetFixButtonIcon() is System.Windows.Shapes.Path iconEl)
        {
            iconEl.BeginAnimation(System.Windows.Shapes.Path.StrokeProperty, null);
            iconEl.Stroke = new SolidColorBrush(success
                ? NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e)
                : NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44));
        }
    }

    private async Task StopAllBypassServicesAsync()
    {
        var st = DiagnosticsEngine.CheckAppStatus();
        if (st.ZapretRunning)
            await ZapretServiceController.StopAsync();
        if (st.TgWsProxyRunning)
            await KillTgWsProxyProcessesAsync();

        StopGlow(false);
    }

    private void PlayErrorRing()
    {
        SoundService.PlayFinal(success: false);
        StopSuccessRing();

        HideAllRings();
        FadeElementIn(ErrorRing, 0.3);
        SetHomeVisualState(GlobeStatus.Error);

        AnimateIconColor(NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44), 0.4);

        var shakeTransform = new TranslateTransform();
        FixBtn.RenderTransform = shakeTransform;

        var shakeAnimation = new DoubleAnimationUsingKeyFrames();
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.Zero)));
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(-4, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(80))));
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(4, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(160))));
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(-4, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(240))));
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(4, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(320))));
        shakeAnimation.KeyFrames.Add(new SplineDoubleKeyFrame(0, KeyTime.FromTimeSpan(TimeSpan.FromMilliseconds(400))));

        shakeTransform.BeginAnimation(TranslateTransform.XProperty, shakeAnimation);
    }

    private System.Windows.Shapes.Path? GetFixButtonIcon()
    {
        FixBtn.ApplyTemplate();
        return FixBtn.Template.FindName("BtnIcon", FixBtn) as System.Windows.Shapes.Path;
    }

    private void SetFixButtonIconColor(Color color)
    {
        if (GetFixButtonIcon() is not System.Windows.Shapes.Path icon)
            return;

        icon.BeginAnimation(System.Windows.Shapes.Path.StrokeProperty, null);
        icon.Stroke = new SolidColorBrush(color);
    }

    private void SetFixBtnConnected()
    {
        _servicesUpdateAvailable = false;
        UpdateServicesCard();
        _isConnected = true;
        _connectedSince = DateTime.Now;

        AnimateButtonLabel(ConnectedLine1, FormatConnectedTime(TimeSpan.Zero));
        SetButtonLine2Mono(true);
        SetHomeVisualState(GlobeStatus.Connected);

        _connectedTimer?.Stop();
        _connectedTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        _connectedTimer.Tick += (_, _) => UpdateConnectedTimer();
        _connectedTimer.Start();
    }

    private void SetFixBtnDisconnected()
    {
        _isConnected = false;
        _connectedTimer?.Stop();
        _connectedTimer = null;

        StopSuccessRing();

        AnimateButtonLabel(IdleLine1, IdleLine2);
        SetButtonLine2Mono(false);
        SetHomeVisualState(GlobeStatus.Off);

        AnimateProgressBar(0, NetFix.Services.ThemeService.Rgb(0x2e, 0x2e, 0x2e), "", 0.5);
        SetupProgLbl.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x88, 0x88, 0x88));

        HideAllRings();
        FadeElementIn(IdleRingOuter, 0.4);
        FadeElementIn(IdleRingInner, 0.5);

        AnimateIconColor(IdleIconColor, 0.4);

        _splitTarget = 0;
        _colorTarget = 0;
        _finalSuccess = true;
    }

    private void HideAllRings()
    {
        IdleRingOuter.Visibility = Visibility.Collapsed;
        IdleRingInner.Visibility = Visibility.Collapsed;
        SpinArc.Visibility = Visibility.Collapsed;
        SpinArc2.Visibility = Visibility.Collapsed;
        SuccessArc.Visibility = Visibility.Collapsed;
        ErrorRing.Visibility = Visibility.Collapsed;
        SuccessCheck.Visibility = Visibility.Collapsed;
    }

    private void StopSuccessRing()
    {
        _successRingTimer?.Stop();
        _successRingTimer = null;
        if (_successRingIconBrush is not null)
        {
            _successRingIconBrush.BeginAnimation(SolidColorBrush.ColorProperty, null);
            _successRingIconBrush = null;
        }
    }

    private void EnterWorkingState(string label)
    {
        _isConnected = false;
        _connectedTimer?.Stop();
        _connectedTimer = null;

        AnimateButtonLabel(WorkingLine1, label);
        SetButtonLine2Mono(false);
        SetHomeVisualState(GlobeStatus.Connecting);

        FixBtn.IsEnabled = false;

        SetupProg.BeginAnimation(System.Windows.Controls.ProgressBar.ValueProperty, null);
        SetupProg.BeginAnimation(System.Windows.Controls.ProgressBar.ForegroundProperty, null);
        SetupProg.Value = 0;

        var dur = new Duration(TimeSpan.FromSeconds(0.4));
        var ease = new CubicEase { EasingMode = EasingMode.EaseInOut };
        var fromColor = SetupProg.Foreground is SolidColorBrush bc ? bc.Color : NetFix.Services.ThemeService.Rgb(0x2e, 0x2e, 0x2e);
        var animBrush = new SolidColorBrush(fromColor);
        SetupProg.Foreground = animBrush;
        animBrush.BeginAnimation(SolidColorBrush.ColorProperty,
            new ColorAnimation(fromColor, NetFix.Services.ThemeService.Rgb(59, 130, 246), dur) { EasingFunction = ease });
        SetupProgLbl.Text = label;

        StopSuccessRing();

        _splitTarget = 1;
        _colorTarget = 0;
        _finalSuccess = true;

        HideAllRings();
        FadeElementIn(SpinArc, 0.3);
        FadeElementIn(SpinArc2, 0.3);

        var spin1 = new DoubleAnimation(0, 360, new Duration(TimeSpan.FromSeconds(1.4)))
            { RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1 };
        SpinOffset.BeginAnimation(RotateTransform.AngleProperty, spin1);

        var spin2 = new DoubleAnimation(0, 360, new Duration(TimeSpan.FromSeconds(1.9)))
            { RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1 };
        SpinRotation2.BeginAnimation(RotateTransform.AngleProperty, spin2);

        if (GetFixButtonIcon() is System.Windows.Shapes.Path iconEl)
        {
            var iconBrush = new SolidColorBrush(WorkingIconColorA);
            iconEl.Stroke = iconBrush;
            var colorAnim = new ColorAnimation(
                WorkingIconColorA,
                WorkingIconColorB,
                new Duration(TimeSpan.FromSeconds(1.8)))
            {
                AutoReverse = true,
                RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1
            };
            iconBrush.BeginAnimation(SolidColorBrush.ColorProperty, colorAnim);
        }
    }

    private void AnimateButtonLabel(string text1, string text2)
    {
        var line1 = FixBtn.Template.FindName("BtnLine1", FixBtn) as TextBlock;
        var line2 = FixBtn.Template.FindName("BtnLine2", FixBtn) as TextBlock;
        if (line1 is null || line2 is null) return;

        var dur = new Duration(TimeSpan.FromSeconds(0.2));
        var ease = new CubicEase { EasingMode = EasingMode.EaseInOut };

        var fadeOut = new DoubleAnimation(1, 0, dur) { EasingFunction = ease };
        fadeOut.Completed += (_, _) =>
        {
            line1.Text = text1;
            line2.Text = text2;
            line1.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(0, 1, dur) { EasingFunction = ease });
            line2.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(0, 1, dur) { EasingFunction = ease });
        };
        line1.BeginAnimation(UIElement.OpacityProperty, fadeOut);
        line2.BeginAnimation(UIElement.OpacityProperty, new DoubleAnimation(1, 0, dur) { EasingFunction = ease });
    }

    private void AnimateProgressBar(double targetValue, Color targetColor, string label, double durationSec = 0.6)
    {
        SetupProg.BeginAnimation(System.Windows.Controls.ProgressBar.ValueProperty, null);
        SetupProg.BeginAnimation(System.Windows.Controls.ProgressBar.ForegroundProperty, null);

        var dur = new Duration(TimeSpan.FromSeconds(durationSec));
        var ease = new CubicEase { EasingMode = EasingMode.EaseInOut };

        var valAnim = new DoubleAnimation(SetupProg.Value, targetValue, dur) { EasingFunction = ease };
        SetupProg.BeginAnimation(System.Windows.Controls.ProgressBar.ValueProperty, valAnim);
        var fromColor = SetupProg.Foreground is SolidColorBrush bc ? bc.Color : NetFix.Services.ThemeService.Rgb(0x2e, 0x2e, 0x2e);
        var animBrush = new SolidColorBrush(fromColor);
        SetupProg.Foreground = animBrush;
        animBrush.BeginAnimation(SolidColorBrush.ColorProperty,
            new ColorAnimation(fromColor, targetColor, dur) { EasingFunction = ease });

        if (label is not null)
            SetupProgLbl.Text = label;
    }

    private void FadeElementIn(FrameworkElement element, double durationSec = 0.3)
    {
        element.Visibility = Visibility.Visible;
        element.Opacity = 0;
        var anim = new DoubleAnimation(0, 1, new Duration(TimeSpan.FromSeconds(durationSec)))
            { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut } };
        element.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    private void FadeElementOut(FrameworkElement element, double durationSec = 0.2)
    {
        var anim = new DoubleAnimation(1, 0, new Duration(TimeSpan.FromSeconds(durationSec)))
            { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn } };
        anim.Completed += (_, _) => element.Visibility = Visibility.Collapsed;
        element.BeginAnimation(UIElement.OpacityProperty, anim);
    }

    private void AnimateSuccessArc(double durationSec = 0.6)
    {
        double strokeRadius = (SuccessArc.Width - SuccessArc.StrokeThickness) / 2;
        double circumference = 2 * Math.PI * strokeRadius / SuccessArc.StrokeThickness;
        SuccessArc.StrokeDashArray = new DoubleCollection { 0, circumference };
        FadeElementIn(SuccessArc, 0.3);

        var sw = System.Diagnostics.Stopwatch.StartNew();
        var timer = new System.Windows.Threading.DispatcherTimer
            { Interval = TimeSpan.FromMilliseconds(16) };
        _successRingTimer = timer;
        timer.Tick += (s, e) =>
        {
            double t = Math.Min(sw.Elapsed.TotalSeconds / durationSec, 1.0);
            double ease = t == 0 ? 0 : 1 - Math.Pow(2, -10 * t);
            SuccessArc.StrokeDashArray = new DoubleCollection { ease * circumference, circumference };
            if (t >= 1.0)
            {
                timer.Stop();
                _successRingTimer = null;
            }
        };
        timer.Start();
    }

    private void AnimateIconColor(Color targetColor, double durationSec = 0.5)
    {
        if (GetFixButtonIcon() is not System.Windows.Shapes.Path iconEl) return;
        iconEl.BeginAnimation(System.Windows.Shapes.Path.StrokeProperty, null);
        var fromColor = iconEl.Stroke is SolidColorBrush bc ? bc.Color : IdleIconColor;
        var brush = new SolidColorBrush(fromColor);
        iconEl.Stroke = brush;
        _successRingIconBrush = brush;
        brush.BeginAnimation(SolidColorBrush.ColorProperty,
            new ColorAnimation(targetColor, new Duration(TimeSpan.FromSeconds(durationSec)))
            { EasingFunction = new CubicEase { EasingMode = EasingMode.EaseInOut } });
    }

    private void CheckInitialServiceState()
    {
        var t = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(500) };
        t.Tick += (_, _) =>
        {
            t.Stop();
            var st = DiagnosticsEngine.CheckAppStatus();
            bool allRunning = (!_settings.EnableZapret || st.ZapretRunning)
                           && (!_settings.EnableTgWsProxy || st.TgWsProxyRunning);
            if (!allRunning) return;

            HideAllRings();
            AnimateSuccessArc(0.6);
            AnimateIconColor(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e), 0.5);

            _splitTarget = 0;
            _colorTarget = 1;
            _finalSuccess = true;

            AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e), "Всё уже работает", 0.6);
            SetFixBtnConnected();
        };
        t.Start();
    }

    private void SetConnectedFromStatus()
    {
        StopSuccessRing();

        AnimateProgressBar(100, NetFix.Services.ThemeService.Rgb(34, 197, 94), "Всё уже работает", 0.6);

        HideAllRings();
        AnimateSuccessArc(0.6);

        AnimateIconColor(NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e), 0.5);

        _splitTarget = 0;
        _colorTarget = 1;
        _finalSuccess = true;

        SetFixBtnConnected();
    }

    private void UpdateConnectedTimer()
    {
        if (!_isConnected) return;
        var elapsed = DateTime.Now - _connectedSince;
        var line2 = FixBtn.Template.FindName("BtnLine2", FixBtn) as TextBlock;
        if (line2 is not null)
            line2.Text = FormatConnectedTime(elapsed);
    }


    private Color ColorFromKey(string ck) => ck switch
    {
        "green"  => NetFix.Services.ThemeService.Rgb(0x22, 0xc5, 0x5e),
        "yellow" => NetFix.Services.ThemeService.Rgb(0xea, 0xb3, 0x08),
        "red"    => NetFix.Services.ThemeService.Rgb(0xef, 0x44, 0x44),
        _        => NetFix.Services.ThemeService.Rgb(0x6b, 0x72, 0x80),
    };

    private void SettingsBtn_Click(object s, RoutedEventArgs e)
    {
        if (_settingsOpen) CloseSettings();
        else OpenSettings();
    }

    private void SettingsBackdrop_Click(object s, MouseButtonEventArgs e) => CloseSettings();
    private void SettingsCloseBtn_Click(object s, RoutedEventArgs e) => CloseSettings();

    private void LoadSettingsToPanel()
    {
        _settingsLoaded = false;
        ZapretBox.Text   = _settings.ZapretPath;
        TgWsBox.Text     = _settings.TgWsProxyPath;
        AutoTgWsCB.IsChecked    = _settings.AutostartTgWsProxy;
        AutoVpnCB.IsChecked = _settings.AutostartVpn;
        AutoAppCB.IsChecked     = _settings.AutostartApp;
        StartMinimizedCB.IsChecked = _settings.StartMinimizedToTray;
        SetStartMinimizedVisible(AutoAppCB.IsChecked == true, animate: false);
        _settings.TgWsProxyCheckUpdates = TgWsProxySettingsService.GetCheckUpdates();
        TgWsCheckUpdatesCB.IsChecked    = _settings.TgWsProxyCheckUpdates;
        TgWsNoSecureCB.IsChecked = TgWsProxySettingsService.GetNoSecure();
        DiscordRpcCB.IsChecked      = _settings.DiscordRpcEnabled;
        AutoUpdatesCB.IsChecked     = _settings.AutoUpdates;
        UseZapretCB.IsChecked = _settings.EnableZapret;
        UseTgWsCB.IsChecked = _settings.EnableTgWsProxy;
        UseVpnCB.IsChecked = _settings.EnableVpn;
        TgWsSilentCB.IsChecked = _settings.TgWsProxySilentStart;
        AnimateExpander(TgWsSilentSub, UseTgWsCB.IsChecked == true, animate: false);
        AutoEacBypassCB.IsChecked = _settings.AutoEacBypass;
        PerformanceModeCB.IsChecked = _settings.PerformanceMode;
        MaxPerformanceCB.IsChecked = _settings.MaxPerformance;
        AutoRepairCB.IsChecked = _settings.AutoRepair;
        UpdateThemeButtons();
        BuildSettingsSearch();
        UpdateHomeBackgroundSegment();
        MouseTrailCB.IsChecked = _settings.MouseTrail;
        NewYearCB.IsChecked = _settings.NewYearAtmosphere;
        StartNewYearRowEffect();
        ApplyPerformanceModes();
        ApplyAutoRepair();
        StartProgramTriggerWatcher();
        ShowServiceReminderCB.IsChecked = _settings.ShowLongCheckDialog;
        ShowActivityFeedCB.IsChecked = _settings.ShowActivityFeed;
        UiSoundsCB.IsChecked = _settings.UiSoundsEnabled;
        BuildUiSoundsPanel();
        QuickLaunchTitleBox.Text = _settings.QuickLaunchTitle;
        QuickLaunchTargetBox.Text = _settings.QuickLaunchTarget;
        UpdateFixModeVisual(_settings.Mode);
        RememberSizeCB.IsChecked = _settings.RememberWindowSize;
        ForceNetOkCB.IsChecked = _settings.ForceNetworkOk;
        AdvancedSettingsCB.IsChecked = _settings.ShowAdvancedSettings;
        AdvancedSettingsPanel.Visibility = _settings.ShowAdvancedSettings ? Visibility.Visible : Visibility.Collapsed;
        AlwaysGrayscaleIconsCB.IsChecked = _settings.AlwaysGrayscaleServiceIcons;
        QuickDnsTrayCB.IsChecked = _settings.QuickDnsInTray;
        ZapretBootCB.IsChecked = !_settings.SkipZapretOnBoot;
        UpdateSettingsAboutTexts();
        _settingsLoaded = true;
    }

    private void AutoSaveSettings()
    {
        _settings.ZapretPath       = ZapretBox.Text.Trim();
        _settings.TgWsProxyPath    = TgWsBox.Text.Trim();
        _settings.AutostartTgWsProxy = AutoTgWsCB.IsChecked == true;
        bool wasAutostart = _settings.AutostartApp || _settings.EnableVpn && _settings.AutostartVpn;
        _settings.AutostartApp     = AutoAppCB.IsChecked == true;
        _settings.EnableVpn = UseVpnCB.IsChecked == true;
        _settings.AutostartVpn = AutoVpnCB.IsChecked == true;
        HandOverTgWsProxyAutostart();
        _settings.StartMinimizedToTray = StartMinimizedCB.IsChecked == true;
        _settings.AutoUpdates      = AutoUpdatesCB.IsChecked == true;
        _settings.ShowLongCheckDialog  = ShowServiceReminderCB.IsChecked == true;
        _settings.ShowActivityFeed = ShowActivityFeedCB.IsChecked == true;
        _settings.UiSoundsEnabled = UiSoundsCB.IsChecked == true;
        SoundService.Enabled = _settings.UiSoundsEnabled;
        ApplyActivityFeedMode();
        _settings.EnableZapret = UseZapretCB.IsChecked == true;
        _settings.EnableTgWsProxy = UseTgWsCB.IsChecked == true;
        _settings.TgWsProxySilentStart = TgWsSilentCB.IsChecked == true;
        _settings.AutoEacBypass = AutoEacBypassCB.IsChecked == true;
        _settings.PerformanceMode = PerformanceModeCB.IsChecked == true;
        _settings.MaxPerformance = MaxPerformanceCB.IsChecked == true;
        _settings.AutoRepair = AutoRepairCB.IsChecked == true;
        ApplyPerformanceModes();
        ApplyAutoRepair();
        _settings.RememberWindowSize = RememberSizeCB.IsChecked == true;
        _settings.ForceNetworkOk = ForceNetOkCB.IsChecked == true;
        _settings.ShowAdvancedSettings = AdvancedSettingsCB.IsChecked == true;
        _settings.AlwaysGrayscaleServiceIcons = AlwaysGrayscaleIconsCB.IsChecked == true;
        _settings.QuickDnsInTray = QuickDnsTrayCB.IsChecked == true;
        SettingsService.Save(_settings);
        LoadDnsServers();
        bool autostart = _settings.AutostartApp || _settings.EnableVpn && _settings.AutostartVpn;
        if (wasAutostart != autostart)
            SetAutostart(autostart);

        if (_settings.AutoEacBypass)
            AntiCheatBypassService.StartWatcher(OnAntiCheatDetected);
        else
            AntiCheatBypassService.StopWatcher();
    }

    private void QuickDnsTrayCB_Changed(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        _settings.QuickDnsInTray = QuickDnsTrayCB.IsChecked == true;
        SettingsService.Save(_settings);
        LoadDnsServers();
    }

    private void OnAntiCheatDetected(string processName)
    {
        Dispatcher.BeginInvoke(() =>
        {
            AppendLog($"Запуск игры ({processName}). Zapret перезапущен для обхода античита.", "info");
        });
    }

    private void SaveWindowPosition()
    {
        if (!_settings.RememberWindowSize) return;
        if (WindowState == WindowState.Normal)
        {
            _settings.WindowWidth = Width;
            _settings.WindowHeight = Height;
            _settings.WindowLeft = Left;
            _settings.WindowTop = Top;
            SettingsService.Save(_settings);
        }
    }

    private void SelectFixMode(FixMode mode)
    {
        _settings.Mode = mode;
        SettingsService.Save(_settings);
        UpdateFixModeVisual(mode);
    }

    private void SettingCB_Checked(object sender, RoutedEventArgs e) { if (_settingsLoaded) AutoSaveSettings(); }
    private void SettingCB_Unchecked(object sender, RoutedEventArgs e) { if (_settingsLoaded) AutoSaveSettings(); }

    private void AutoRepairCB_Checked(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        AutoSaveSettings();
        ShowDialogCard("Экспериментальная функция", "Автопочинка пока проверена мало, и нет уверенности, что она реально поможет. Включайте на своё усмотрение: если что-то пойдёт не так, выключите её здесь же.", "LucideFlaskConical", DialogTone.Warning, "Понятно", null, secondaryText: null);
    }

    private void TgWsSetting_Checked(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        HandleTgWsToggle(sender, true);
    }

    private void TgWsSetting_Unchecked(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded) return;
        HandleTgWsToggle(sender, false);
    }

    private void HandleTgWsToggle(object sender, bool newValue)
    {
        if (sender == TgWsCheckUpdatesCB)
        {
            TgWsProxySettingsService.SetCheckUpdates(newValue);
            bool actual = TgWsProxySettingsService.GetCheckUpdates();
            _settings.TgWsProxyCheckUpdates = actual;
            TgWsCheckUpdatesCB.IsChecked = actual;
        }
        else if (sender == TgWsNoSecureCB)
        {
            _ = ApplyTgWsNoSecureAsync(newValue);
            return;
        }
        SettingsService.Save(_settings);
    }

    private async Task ApplyTgWsNoSecureAsync(bool value)
    {
        try
        {
            if (!TgWsProxySettingsService.SetNoSecure(value))
            {
                _settingsLoaded = false;
                TgWsNoSecureCB.IsChecked = TgWsProxySettingsService.GetNoSecure();
                _settingsLoaded = true;
                AppendLog("TgWsProxy: не удалось изменить настройку TLS. Запустите TgWsProxy хотя бы раз, чтобы появился его файл настроек.", "warn");
                return;
            }

            AppendLog(value ? "TgWsProxy: TLS для CF-прокси выключен" : "TgWsProxy: TLS для CF-прокси включён", "ok");
            if (!TgWsProxySettingsService.IsRunning() || string.IsNullOrEmpty(_settings.TgWsProxyPath) || !File.Exists(_settings.TgWsProxyPath)) return;

            AppendLog("Перезапускаю TgWsProxy, чтобы применить настройку…", activityOnly: true);
            await KillTgWsProxyProcessesAsync();
            using var proxy = ForkIdentity.LaunchPortableProxy(_settings.TgWsProxyPath);
            AppendLog("TgWsProxy перезапущен. Если Telegram не переподключился сам, перезапустите его.", "ok");
        }
        catch (Exception ex)
        {
            AppendLog($"TgWsProxy: настройка TLS не применилась: {ex.Message}", "error");
        }
    }

    private void ZapretBox_TextChanged(object sender, System.Windows.Controls.TextChangedEventArgs e)
    {
        if (!_settingsLoaded) return;
        _settings.ZapretPath = ZapretBox.Text.Trim();
        SyncZapretGenerationToPath();
        SettingsService.Save(_settings);
    }

    private void SyncZapretGenerationToPath()
    {
        if (string.IsNullOrEmpty(_settings.ZapretPath) || !File.Exists(_settings.ZapretPath)) return;
        int generation = ZapretPaths.DetectGeneration(_settings.ZapretPath);
        if (generation == ZapretPaths.Active && _settings.ZapretGeneration == generation) return;
        _settings.ZapretGeneration = generation;
        ZapretPaths.Active = generation;
    }

    private void TgWsBox_TextChanged(object sender, System.Windows.Controls.TextChangedEventArgs e)
    {
        if (!_settingsLoaded) return;
        _settings.TgWsProxyPath = TgWsBox.Text.Trim();
        SettingsService.Save(_settings);
    }

    private void DiscordRpcCB_Checked(object sender, RoutedEventArgs e)
    {
        _settings.DiscordRpcEnabled = true;
        _discord.Enable();
        SettingsService.Save(_settings);
    }

    private void DiscordRpcCB_Unchecked(object sender, RoutedEventArgs e)
    {
        if (!_settingsLoaded)
            return;

        _settings.DiscordRpcEnabled = false;
        _discord.Disable();
        SettingsService.Save(_settings);
    }

    private string? BrowseExe(string title)
    {
        var dlg = new OpenFileDialog
        {
            Title  = title,
            Filter = "Исполняемый файл (*.exe;*.bat)|*.exe;*.bat|Все файлы (*.*)|*.*"
        };
        return dlg.ShowDialog() == true ? dlg.FileName : null;
    }

    private void ReOnboard_Click(object s, RoutedEventArgs e)
    {
        CloseSettings();
        SettingsService.ResetOnboarding();
        Dispatcher.InvokeAsync(() => ShowOnboarding(), DispatcherPriority.Background);
    }

    private void ResetSettings_Click(object s, RoutedEventArgs e)
    {
        ShowResetConfirm(false);
        _settings = new AppSettings();
        SettingsService.Save(_settings);
        SettingsService.ResetOnboarding();
        LoadSettingsToPanel();
        CloseSettings();
    }

    private void ImportLegacyTestResults(string fileName)
    {
        try
        {
            var json = File.ReadAllText(fileName);
            var importedCache = System.Text.Json.JsonSerializer.Deserialize<ZapretConfigCache>(json);

            if (importedCache == null || !importedCache.HasAnyConfigs)
            {
                ShowNotification("Ошибка импорта",
                    "Файл не содержит валидных результатов тестирования",
                    "#ef4444");
                return;
            }

            var cacheFile = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData),
                "Nespamfix", ZapretPaths.ConfigCacheFileName(ZapretPaths.Active));

            var cacheDir = Path.GetDirectoryName(cacheFile);
            if (!string.IsNullOrEmpty(cacheDir) && !Directory.Exists(cacheDir))
            {
                Directory.CreateDirectory(cacheDir);
            }

            if (File.Exists(cacheFile))
            {
                var backupFile = cacheFile + $".backup_{DateTime.Now:yyyy-MM-dd_HH-mm-ss}";
                File.Copy(cacheFile, backupFile, true);
            }

            File.Copy(fileName, cacheFile, true);

            UpdateSelectedConfigDisplay();

            var validCount = importedCache.ValidConfigs.Count;
            var partialCount = importedCache.PartialConfigs.Count;
            var currentConfig = string.IsNullOrEmpty(importedCache.CurrentConfig) ? "не выбран" : importedCache.CurrentConfig;

            ShowNotification("Импорт успешен",
                $"Результаты тестирования успешно загружены!\n\n" +
                $"Импортировано:\n" +
                $"• Идеальных конфигов: {validCount}\n" +
                $"• Частично рабочих: {partialCount}\n" +
                $"• Активный конфиг: {currentConfig}\n" +
                $"• Дата тестирования: {importedCache.LastTested}\n\n" +
                $"Теперь можете выбрать конфиг на вкладке 'Серверы'",
                "#22c55e");
        }
        catch (Exception ex)
        {
            ShowNotification("Ошибка импорта",
                $"Не удалось загрузить результаты:\n{ex.Message}",
                "#ef4444");
        }
    }

    private void ShowNotification(string title, string message, string color)
    {
        var normalized = color.Trim().ToLowerInvariant();
        bool isError = normalized is "#ef4444" or "#dc2626";
        bool isWarning = normalized is "#eab308" or "#fb923c" or "#f59e0b";
        ShowNotification(title, message, isError, isWarning);
    }

    private void DonateBtn_Click(object s, RoutedEventArgs e)
    {
        var w = new DonateWindow { Owner = this };
        w.ShowDialog();
    }

    private void LinkZapret_Click(object s, RoutedEventArgs e) =>
        OpenUrl("https://github.com/Flowseal/zapret-discord-youtube");
    private void LinkTgWs_Click(object s, RoutedEventArgs e) =>
        OpenUrl("https://github.com/Flowseal/tg-ws-proxy");
    private void LinkNespamfix_Click(object s, RoutedEventArgs e) =>
        OpenUrl(ForkIdentity.SourceRepositoryUrl);
    private void LinkNetFix_Click(object s, RoutedEventArgs e) =>
        OpenUrl("https://github.com/rupleide/NetFix");
    private void LinkNetFixMobile_Click(object s, RoutedEventArgs e) =>
        OpenUrl("https://github.com/rupleide/NetFixMobile");

    private void OpenTelegramChannel_Click(object s, RoutedEventArgs e)
    {
        try {
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo {
                FileName = "https://t.me/NetFixRuBi",
                UseShellExecute = true
            });
        } catch { }
    }

    private void ShowNotification(string title, string message, bool isError, bool isWarning = false)
    {
        var tone = isError ? DialogTone.Error : isWarning ? DialogTone.Warning : DialogTone.Success;
        ShowDialogCard(title, message, isError || isWarning ? "LucideCircleAlert" : "LucideCircleCheck", tone, "Понятно", null, secondaryText: null);
    }

    private void ShowHostsWarningDialog(Action onClose)
    {
        var win = new NetFix.Views.HostsInfoWindow { Owner = this };
        win.ShowDialog();
        if (win.DontShowAgain)
        {
            _settings.ShowHostsInfoDialog = false;
            SettingsService.Save(_settings);
        }
        onClose();
    }

    private void ShowConfirmDialog(string title, string message, Action<bool> callback,
        string confirmText = "Удалить", bool confirmIsDestructive = true) =>
        ShowChoiceDialog(title, message, confirmText, confirmIsDestructive, callback);

    private void ShowChoiceDialog(string title, string message, string actionText, bool destructive, Action<bool> callback, string cancelText = "Отмена")
    {
        bool answered = false;
        Border? overlay = null;
        void Answer(bool result)
        {
            if (answered) return;
            answered = true;
            RemoveLayerAnimated(MainGrid, overlay);
            try
            {
                callback(result);
            }
            catch (Exception ex)
            {
                AppendLog($"Действие «{actionText}» не выполнено: {ex.Message}", "error");
                ShowNotification("Ошибка", ex.Message, isError: true);
            }
        }

        var heading = FaqText(title, 18, primary: true);
        heading.FontFamily = (FontFamily)FindResource("FontAccent");
        heading.FontWeight = FontWeights.Bold;
        heading.TextWrapping = TextWrapping.Wrap;
        var body = FaqText(message, 13, primary: false, top: 8);
        body.TextWrapping = TextWrapping.Wrap;

        var action = new Button { Style = (Style)FindResource("PillButton"), Content = new TextBlock { Text = actionText }, Margin = new Thickness(0, 0, 8, 0) };
        var cancel = new Button { Style = (Style)FindResource("OutlinePillButton"), Content = new TextBlock { Text = cancelText } };
        System.Windows.Shell.WindowChrome.SetIsHitTestVisibleInChrome(action, true);
        System.Windows.Shell.WindowChrome.SetIsHitTestVisibleInChrome(cancel, true);
        action.Click += (_, _) => Answer(true);
        cancel.Click += (_, _) => Answer(false);
        var buttons = new StackPanel { Orientation = System.Windows.Controls.Orientation.Horizontal, HorizontalAlignment = System.Windows.HorizontalAlignment.Right, Margin = new Thickness(0, 20, 0, 0), Children = { action, cancel } };

        var card = new Border
        {
            Background = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x1E, 0x1E, 0x1E)), BorderBrush = (Brush)FindResource("BrushBorder"), BorderThickness = new Thickness(1),
            CornerRadius = new CornerRadius(20), Padding = new Thickness(24, 20, 24, 20), MaxWidth = 420,
            HorizontalAlignment = System.Windows.HorizontalAlignment.Center, VerticalAlignment = System.Windows.VerticalAlignment.Center,
            Child = new StackPanel { Children = { heading, body, buttons } }
        };
        AddCardGlow(card, NeutralDialogGlow());
        card.MouseLeftButtonDown += (_, e) => e.Handled = true;
        overlay = new Border { Background = new SolidColorBrush(ModalShade()), Child = card };
        overlay.MouseLeftButtonDown += (_, _) => Answer(false);
        overlay.KeyDown += (_, e) =>
        {
            if (e.Key != Key.Escape) return;
            e.Handled = true;
            Answer(false);
        };
        Panel.SetZIndex(overlay, 110);
        Grid.SetRowSpan(overlay, 10);
        Grid.SetColumnSpan(overlay, 10);
        MainGrid.Children.Add(overlay);
        cancel.Focus();
    }

    private async void CheckForUpdatesBackgroundAsync()
    {
        bool updateActivityFinished = false;
        AppendLog(UpdateSearchText, activityOnly: true, updateSearch: true);
        try
        {
            int id = ++_appCheckId;
            var result = await UpdateService.CheckLatestAsync();
            if (id != _appCheckId || _appUpdateBusy || _exitInProgress)
            {
                AppendLog("Проверка Nespamfix завершена", activityOnly: true, updateSearch: false);
                return;
            }
            if (result.Error.Length > 0)
                AppendLog("Не удалось проверить обновления Nespamfix", "warn", activityOnly: true, updateSearch: false);
            else if (result.HasUpdate)
                AppendLog($"Найдено обновление Nespamfix {result.Version}", "update", activityOnly: true, updateSearch: false);
            else
                AppendLog("Установлена актуальная версия Nespamfix", "ok", activityOnly: true, updateSearch: false);
            updateActivityFinished = true;
            ApplyAppRelease(result);
            if (_settings.AutoUpdates && result.HasUpdate)
            {
                SetAppBusy(true);
                try { ShowAppOffer(result, verifyOnOpen: false); }
                finally { SetAppBusy(false); }
            }
        }
        catch (Exception ex)
        {
            UiLog($"Проверка обновлений Nespamfix: {ex.Message}");
            if (!updateActivityFinished)
                AppendLog("Не удалось проверить обновления Nespamfix", "warn", activityOnly: true, updateSearch: false);
        }
    }

    private static void OpenUrl(string url)
    {
        try { Process.Start(new ProcessStartInfo(url) { UseShellExecute = true }); }
        catch { }
    }

    private void Hyperlink_RequestNavigate(object sender, System.Windows.Navigation.RequestNavigateEventArgs e)
    {
        OpenUrl(e.Uri.AbsoluteUri);
        e.Handled = true;
    }

    private void ShowZapretWizard()
    {
        bool hasConfigs = ZapretConfigService.LoadCache() is { HasAnyConfigs: true };
        ShowConfigWindow(testMode: !hasConfigs, onClosed: _ => ContinueFixAfterConfigWindow());
    }

    private async void ContinueFixAfterConfigWindow()
    {
        try
        {
            if (!DiagnosticsEngine.CheckAppStatus().ZapretRunning) return;
            UpdateActiveApps();
            await Task.Delay(500);
            FixBtn_Click(FixBtn, new RoutedEventArgs(System.Windows.Controls.Primitives.ButtonBase.ClickEvent));
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось продолжить настройку: {ex.Message}", "error");
        }
    }

    private async void StartTgWsProxyWithActivation()
    {
        try
        {
            if (!string.IsNullOrEmpty(_settings.TgWsProxyPath) && File.Exists(_settings.TgWsProxyPath))
            {
                if (TgWsProxySettingsService.IsRunning())
                {
                    AppendLog("TgWsProxy уже запущен", activityOnly: true);
                    return;
                }
                AppendLog("Запускаю TgWsProxy…", activityOnly: true);
                using var proxy = ForkIdentity.LaunchPortableProxy(_settings.TgWsProxyPath);

                await ActivateTgWsProxyAsync();
                ReportTgWsProxyLaunchActivity();

            }
        }
        catch (Exception ex)
        {
            AppendLog($"Ошибка запуска TgWsProxy: {ex.Message}", "error", activityText: "Ошибка запуска TgWsProxy");
        }
    }

    private void BuildOnboardZapretChoice(StackPanel p)
    {
        AddOnboardTitle(p, "Компонент Zapret");
        AddOnboardSub(p, "У вас уже скачан архив zapret-discord-youtube?");
        AddOnboardBtn(p, "Указать папку с файлами", "#22c55e", () =>
        {
            var dlg = new OpenFileDialog { Title = "Выберите service.bat", Filter = "service.bat|service.bat|Все файлы|*.*" };
            if (dlg.ShowDialog() == true)
            {
                _settings.ZapretPath = dlg.FileName;
                SyncZapretGenerationToPath();
                SettingsService.Save(_settings);
                ZapretBox.Text = dlg.FileName;
                ShowOnboardScreen(9);
            }
        });
        AddOnboardBtn(p, "Скачать архив", "#2e2e2e", () => ShowOnboardScreen(5), foreground: "#888888");
    }

    private void BuildOnboardLetsDoIt(StackPanel p)
    {
        AddOnboardTitle(p, "Скачивание Zapret");
        AddOnboardSub(p, "Откройте страницу релиза на GitHub и скачайте свежий архив из блока Assets.");
        AddOnboardBtn(p, "Открыть страницу загрузки", "#3b82f6", () =>
        {
            OpenUrl("https://github.com/Flowseal/zapret-discord-youtube/releases/latest");
            ShowOnboardScreen(6);
        });
    }

    private void BuildOnboardDownloadArchive(StackPanel p)
    {
        AddOnboardTitle(p, "Загрузка архива");
        AddOnboardSub(p, "Скачайте файл .zip или .rar в блоке Assets внизу страницы.");
        AddOnboardBtn(p, "Архив скачан", "#3b82f6", () => ShowOnboardScreen(7));
    }

    private void BuildOnboardExtract(StackPanel p)
    {
        try
        {
            Directory.CreateDirectory(@"C:\Nespamfix\Zapret");
            Process.Start("explorer.exe", @"C:\Nespamfix\Zapret");
        }
        catch (Exception)
        {
        }

        AddOnboardTitle(p, "Распаковка файлов");
        AddOnboardSub(p, "Мы открыли папку C:\\Nespamfix\\Zapret. Распакуйте всё содержимое скачанного архива прямо в неё.");
        AddOnboardBtn(p, "Файлы на месте", "#3b82f6", () => ShowOnboardScreen(8));
    }

    private void BuildOnboardZapretSelectBat(StackPanel p)
    {
        AddOnboardTitle(p, "Привязка компонента");
        AddOnboardSub(p, "Выберите файл service.bat внутри папки C:\\Nespamfix\\Zapret.");
        AddOnboardBtn(p, "Выбрать service.bat", "#22c55e", () =>
        {
            var dlg = new OpenFileDialog { Title = "Выберите service.bat", Filter = "service.bat|service.bat|Все файлы|*.*", InitialDirectory = @"C:\Nespamfix\Zapret" };
            if (dlg.ShowDialog() == true)
            {
                _settings.ZapretPath = dlg.FileName;
                SyncZapretGenerationToPath();
                SettingsService.Save(_settings);
                ZapretBox.Text = dlg.FileName;
                ShowOnboardScreen(9);
            }
        });
    }

    private void BuildOnboardZapretSuccess(StackPanel p)
    {
        AddOnboardTitle(p, "Zapret подключен");
        AddOnboardSub(p, "Файлы проверены, переходим ко второму компоненту.");
        AddOnboardBtn(p, "Далее", "#3b82f6", () => ShowOnboardScreen(10));
    }

    private void BuildOnboardTgWsChoice(StackPanel p)
    {
        AddOnboardTitle(p, "Компонент TgWsProxy");
        AddOnboardSub(p, "У вас уже скачан файл TgWsProxy.exe?");
        AddOnboardBtn(p, "Выбрать файл", "#22c55e", () =>
        {
            var dlg = new OpenFileDialog { Title = "Выберите файл TgWsProxy.exe", Filter = "TgWsProxy.exe|*TgWsProxy*.exe|Исполняемые файлы (*.exe)|*.exe|Все файлы|*.*" };
            if (dlg.ShowDialog() == true)
            {
                _settings.TgWsProxyPath = dlg.FileName;
                _settings.EnableTgWsProxy = true;
                SettingsService.Save(_settings);
                TgWsBox.Text = dlg.FileName;
                ShowOnboardScreen(15);
            }
        });
        AddOnboardBtn(p, "Скачать", "#2e2e2e", () => ShowOnboardScreen(11), foreground: "#888888");

        var skip = new Button
        {
            Style = (Style)FindResource("TextLinkButton"),
            HorizontalAlignment = System.Windows.HorizontalAlignment.Center,
            Margin = new Thickness(0, 10, 0, 0),
            Content = "Пропустить, прокси для Telegram не нужен"
        };
        skip.Click += (_, _) =>
        {
            _settings.EnableTgWsProxy = false;
            SettingsService.Save(_settings);
            LoadSettingsToPanel();
            ShowOnboardScreen(OnboardScreenDone);
        };
        p.Children.Add(skip);
    }

    private void BuildOnboardTgWsDownload(StackPanel p)
    {
        AddOnboardTitle(p, "Скачивание TgWsProxy");
        AddOnboardSub(p, "В блоке Assets на GitHub скачайте исполняемый файл TgWsProxy.exe (не архив).");
        AddOnboardBtn(p, "Скачать с GitHub", "#3b82f6", () =>
        {
            OpenUrl("https://github.com/Flowseal/tg-ws-proxy/releases/latest");
            ShowOnboardScreen(12);
        });
    }

    private void BuildOnboardTgWsMove(StackPanel p)
    {
        try { Process.Start("explorer.exe", @"C:\Nespamfix\Zapret"); } catch {}

        AddOnboardTitle(p, "Размещение файла");
        AddOnboardSub(p, "Переместите скачанный TgWsProxy.exe в открытую папку C:\\Nespamfix\\Zapret.");
        AddOnboardBtn(p, "Файл перемещен", "#3b82f6", () => ShowOnboardScreen(13));
    }

    private void BuildOnboardTgWsSelectExe(StackPanel p)
    {
        AddOnboardTitle(p, "Привязка TgWsProxy");
        AddOnboardSub(p, "Укажите путь к TgWsProxy.exe в папке C:\\Nespamfix\\Zapret.");
        AddOnboardBtn(p, "Выбрать TgWsProxy.exe", "#22c55e", () =>
        {
            var dlg = new OpenFileDialog { Title = "Выберите TgWsProxy.exe", Filter = "TgWsProxy.exe|*TgWsProxy*.exe|Исполняемые файлы (*.exe)|*.exe|Все файлы|*.*", InitialDirectory = @"C:\Nespamfix\Zapret" };
            if (dlg.ShowDialog() == true)
            {
                _settings.TgWsProxyPath = dlg.FileName;
                _settings.EnableTgWsProxy = true;
                SettingsService.Save(_settings);
                TgWsBox.Text = dlg.FileName;
                ShowOnboardScreen(15);
            }
        });
    }

    private void PlayEpicOnboardFinishAnimation()
    {
        var easeCubicIn = new CubicEase { EasingMode = EasingMode.EaseIn };
        var easeCubicOut = new CubicEase { EasingMode = EasingMode.EaseOut };

        if (_onboardRootGrid != null)
        {
            var contentTrans = new TranslateTransform(0, 0);
            _onboardRootGrid.RenderTransform = contentTrans;

            var fadeOutRoot = new DoubleAnimation(1.0, 0.0, TimeSpan.FromMilliseconds(250))
            {
                EasingFunction = easeCubicIn
            };
            var moveOutRoot = new DoubleAnimation(0, 16, TimeSpan.FromMilliseconds(250))
            {
                EasingFunction = easeCubicIn
            };

            _onboardRootGrid.BeginAnimation(OpacityProperty, fadeOutRoot);
            contentTrans.BeginAnimation(TranslateTransform.YProperty, moveOutRoot);
        }

        var fadeOutLayer = new DoubleAnimation(1.0, 0.0, TimeSpan.FromMilliseconds(280))
        {
            BeginTime = TimeSpan.FromMilliseconds(130),
            EasingFunction = easeCubicOut
        };

        fadeOutLayer.Completed += (_, _) =>
        {
            OnboardLayer.Visibility = Visibility.Collapsed;
            OnboardLayer.Opacity = 1;
            OnboardLayer.RenderTransform = null;
            OnboardContent.Content = null;
            _onboardRootGrid = null;
            _onboardContentHost = null;

            PlayEpicMainEntranceAnimation(20);
        };

        OnboardLayer.BeginAnimation(OpacityProperty, fadeOutLayer);
    }

    private void PrepareMainEntranceState()
    {
        if (AuroraLayer != null)
        {
            AuroraLayer.BeginAnimation(OpacityProperty, null);
            AuroraLayer.Opacity = 0;
        }
        if (MainPageContainer != null)
        {
            MainPageContainer.BeginAnimation(OpacityProperty, null);
            MainPageContainer.Opacity = 1;
            MainPageContainer.RenderTransform = null;
        }
        if (AppHeaderBar != null)
        {
            AppHeaderBar.BeginAnimation(OpacityProperty, null);
            AppHeaderBar.Opacity = 1;
            AppHeaderBar.RenderTransform = null;
        }
        if (AppBottomBar != null)
        {
            AppBottomBar.BeginAnimation(OpacityProperty, null);
            AppBottomBar.Opacity = 1;
            AppBottomBar.RenderTransform = null;
        }
        if (AppBottomContent != null)
        {
            AppBottomContent.BeginAnimation(OpacityProperty, null);
            AppBottomContent.Opacity = 0;
            AppBottomContent.RenderTransform = new TranslateTransform(0, 12);
        }
        if (AppLogoTitle != null)
        {
            AppLogoTitle.BeginAnimation(OpacityProperty, null);
            AppLogoTitle.Opacity = 0;
            AppLogoTitle.RenderTransform = new TranslateTransform(-10, 0);
        }
        if (AppAuthorTitle != null)
        {
            AppAuthorTitle.BeginAnimation(OpacityProperty, null);
            AppAuthorTitle.Opacity = 0;
            AppAuthorTitle.RenderTransform = new TranslateTransform(-8, 0);
        }
        if (MainTitleBlock != null)
        {
            MainTitleBlock.BeginAnimation(OpacityProperty, null);
            MainTitleBlock.Opacity = 0;
            MainTitleBlock.RenderTransform = new TranslateTransform(0, 20);
        }
        if (MainCoreBlock != null)
        {
            MainCoreBlock.BeginAnimation(OpacityProperty, null);
            MainCoreBlock.Opacity = 0;
            MainCoreBlock.RenderTransform = new TranslateTransform(0, 22);
        }
        if (MainLogBlock != null)
        {
            MainLogBlock.BeginAnimation(OpacityProperty, null);
            MainLogBlock.Opacity = 1.0;
            MainLogBlock.Clip = null;
            MainLogBlock.RenderTransform = null;
        }
        if (SetupProgContainer != null)
        {
            SetupProgContainer.BeginAnimation(OpacityProperty, null);
            SetupProgContainer.Opacity = 0;
            SetupProgContainer.RenderTransform = new TranslateTransform(0, 18);
        }
        if (LogHeaderContainer != null)
        {
            LogHeaderContainer.BeginAnimation(OpacityProperty, null);
            LogHeaderContainer.Opacity = 0;
            LogHeaderContainer.RenderTransform = new TranslateTransform(0, 14);
        }
        if (LogBoxClipGeom != null)
        {
            LogBoxClipGeom.BeginAnimation(RectangleGeometry.RectProperty, null);
            LogBoxClipGeom.Rect = new Rect(0, 0, 1200, 0);
        }
        if (LogBoxWrapper != null)
        {
            LogBoxWrapper.BeginAnimation(OpacityProperty, null);
            LogBoxWrapper.Opacity = 1.0;
            LogBoxWrapper.RenderTransform = new TranslateTransform(0, 14);
        }

        UIElement?[] navButtons = [ServicesBtn, ModsNavBtn, FaqNavBtn, DiagNavBtn, SettingsBtn, MinBtn, CloseBtn];
        foreach (var btn in navButtons)
        {
            if (btn == null) continue;
            btn.BeginAnimation(OpacityProperty, null);
            btn.Opacity = 0;
            btn.RenderTransform = new TranslateTransform(14, 0);
        }

        UIElement?[] statusBeads = [NetDot, NetLbl, VpnStatusPanel, ZapretDot, ZapretLbl, TgWsDot, TgWsLbl];
        foreach (var bead in statusBeads)
        {
            if (bead == null) continue;
            bead.BeginAnimation(OpacityProperty, null);
            bead.Opacity = 0;
            bead.RenderTransform = new TranslateTransform(-8, 0);
        }

        if (IdleRingOuter != null)
        {
            IdleRingOuter.BeginAnimation(OpacityProperty, null);
            IdleRingOuter.Opacity = 0;
            IdleRingOuter.RenderTransform = new ScaleTransform(0.92, 0.92);
        }
        if (IdleRingInner != null)
        {
            IdleRingInner.BeginAnimation(OpacityProperty, null);
            IdleRingInner.Opacity = 0;
            IdleRingInner.RenderTransform = new ScaleTransform(0.94, 0.94);
        }

        UIElement?[] speedElements = [DownloadLbl, UploadLbl, PingLbl, RescanBtn];
        foreach (var elem in speedElements)
        {
            if (elem == null) continue;
            elem.BeginAnimation(OpacityProperty, null);
            elem.Opacity = 0;
            elem.RenderTransform = new TranslateTransform(12, 0);
        }
    }

    private bool _entranceRetried;

    private int _entranceGuardId;

    private void GuardMainEntrance()
    {
        int id = ++_entranceGuardId;
        var guard = new DispatcherTimer(DispatcherPriority.Normal) { Interval = TimeSpan.FromSeconds(4) };
        guard.Tick += (_, _) =>
        {
            guard.Stop();
            if (id != _entranceGuardId) return;
            Dispatcher.BeginInvoke(DispatcherPriority.ApplicationIdle, CheckMainEntranceStuck);
        };
        guard.Start();
    }

    private void CheckMainEntranceStuck()
    {
        {
            if (!IsVisible || WindowState == WindowState.Minimized) return;
            bool curtainStuck = EntranceCurtain is not null && EntranceCurtain.Visibility == Visibility.Visible;
            bool contentHidden = MainPage.Visibility == Visibility.Visible && MainCoreBlock is not null && MainCoreBlock.Opacity < 0.5;
            if (!curtainStuck && !contentHidden)
            {
                _entranceRetried = false;
                return;
            }
            if (_entranceRetried)
            {
                _entranceRetried = false;
                AppendLog("Заставка входа снова зависла, показываю окно без анимации.", "warn");
                FinishMainEntranceNow();
                ForceFreshFrame();
                return;
            }
            _entranceRetried = true;
            AppendLog("Заставка входа зависла, показываю окно повторно.", "warn");
            ForceFreshFrame();
            PlayEpicMainEntranceAnimation(0);
        }
    }

    private void FinishMainEntranceNow()
    {
        if (EntranceCurtain is not null)
        {
            EntranceCurtain.BeginAnimation(OpacityProperty, null);
            EntranceCurtain.Opacity = 0;
            EntranceCurtain.Visibility = Visibility.Collapsed;
        }

        UIElement?[] shownElements =
        [
            AuroraLayer, AppLogoTitle, AppAuthorTitle, MainTitleBlock, MainCoreBlock,
            SetupProgContainer, LogHeaderContainer, AppBottomContent, LogBoxWrapper,
            NetDot, NetLbl, VpnStatusPanel, ZapretDot, ZapretLbl, TgWsDot, TgWsLbl,
            ServicesBtn, ModsNavBtn, FaqNavBtn, DiagNavBtn, SettingsBtn, MinBtn, CloseBtn,
            DownloadLbl, UploadLbl, PingLbl, RescanBtn
        ];
        foreach (var element in shownElements)
        {
            if (element is null) continue;
            element.BeginAnimation(OpacityProperty, null);
            element.Opacity = 1;
            element.RenderTransform = null;
        }

        if (IdleRingOuter is not null)
        {
            IdleRingOuter.BeginAnimation(OpacityProperty, null);
            IdleRingOuter.Opacity = 0.5;
            IdleRingOuter.RenderTransform = null;
        }
        if (IdleRingInner is not null)
        {
            IdleRingInner.BeginAnimation(OpacityProperty, null);
            IdleRingInner.Opacity = 0.2;
            IdleRingInner.RenderTransform = null;
        }
        if (LogBoxClipGeom is not null && LogBoxWrapper is not null && !double.IsNaN(LogBoxWrapper.Height))
        {
            LogBoxClipGeom.BeginAnimation(RectangleGeometry.RectProperty, null);
            LogBoxClipGeom.Rect = new Rect(0, 0, 1200, LogBoxWrapper.Height);
        }

        if (!_isEntranceAnimating) return;
        _isEntranceAnimating = false;
        CheckInternetOnStart();
        StartActiveAppsMonitor();
    }

    private void PlayEpicMainEntranceAnimation(int baseDelayMs = 0)
    {
        PrepareMainEntranceState();
        _isEntranceAnimating = true;
        GuardMainEntrance();
        PlayEntranceExtras(baseDelayMs);

        var easeQuint = new QuinticEase { EasingMode = EasingMode.EaseOut };
        var easeCubicOut = new CubicEase { EasingMode = EasingMode.EaseOut };

        if (EntranceCurtain != null && EntranceCurtain.Visibility == Visibility.Visible)
        {
            var curtainFade = new DoubleAnimation(1.0, 0.0, TimeSpan.FromMilliseconds(220))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs),
                EasingFunction = easeCubicOut
            };
            curtainFade.Completed += (_, _) =>
            {
                EntranceCurtain.Visibility = Visibility.Collapsed;
                EntranceCurtain.Opacity = 0;
            };
            EntranceCurtain.BeginAnimation(OpacityProperty, curtainFade);
        }

        if (AuroraLayer != null)
        {
            var auroraFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1400))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs),
                EasingFunction = easeCubicOut
            };
            AuroraLayer.BeginAnimation(OpacityProperty, auroraFade);
        }

        if (AppLogoTitle != null)
        {
            var logoTrans = new TranslateTransform(-10, 0);
            AppLogoTitle.RenderTransform = logoTrans;

            var logoFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(850))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 40),
                EasingFunction = easeCubicOut
            };
            var logoSlide = new DoubleAnimation(-10, 0, TimeSpan.FromMilliseconds(950))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 40),
                EasingFunction = easeQuint
            };

            AppLogoTitle.BeginAnimation(OpacityProperty, logoFade);
            logoTrans.BeginAnimation(TranslateTransform.XProperty, logoSlide);
        }

        if (AppAuthorTitle != null)
        {
            var authorTrans = new TranslateTransform(-8, 0);
            AppAuthorTitle.RenderTransform = authorTrans;

            var authorFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(850))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 80),
                EasingFunction = easeCubicOut
            };
            var authorSlide = new DoubleAnimation(-8, 0, TimeSpan.FromMilliseconds(950))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 80),
                EasingFunction = easeQuint
            };

            AppAuthorTitle.BeginAnimation(OpacityProperty, authorFade);
            authorTrans.BeginAnimation(TranslateTransform.XProperty, authorSlide);
        }

        UIElement?[] statusBeads = [NetDot, NetLbl, VpnStatusPanel, ZapretDot, ZapretLbl, TgWsDot, TgWsLbl];
        int statusDelay = baseDelayMs + 120;
        foreach (var bead in statusBeads)
        {
            if (bead == null) continue;
            bead.Opacity = 0;
            var beadTrans = new TranslateTransform(-8, 0);
            bead.RenderTransform = beadTrans;

            var beadFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(750))
            {
                BeginTime = TimeSpan.FromMilliseconds(statusDelay),
                EasingFunction = easeCubicOut
            };
            var beadSlide = new DoubleAnimation(-8, 0, TimeSpan.FromMilliseconds(850))
            {
                BeginTime = TimeSpan.FromMilliseconds(statusDelay),
                EasingFunction = easeQuint
            };

            bead.BeginAnimation(OpacityProperty, beadFade);
            beadTrans.BeginAnimation(TranslateTransform.XProperty, beadSlide);
            statusDelay += 45;
        }

        UIElement?[] navButtons = [ServicesBtn, ModsNavBtn, FaqNavBtn, DiagNavBtn, SettingsBtn, MinBtn, CloseBtn];
        int navDelay = baseDelayMs + 140;
        foreach (var btn in navButtons)
        {
            if (btn == null) continue;
            btn.Opacity = 0;
            var btnTrans = new TranslateTransform(14, 0);
            btn.RenderTransform = btnTrans;

            var btnFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(950))
            {
                BeginTime = TimeSpan.FromMilliseconds(navDelay),
                EasingFunction = easeCubicOut
            };
            var btnSlide = new DoubleAnimation(14, 0, TimeSpan.FromMilliseconds(1050))
            {
                BeginTime = TimeSpan.FromMilliseconds(navDelay),
                EasingFunction = easeQuint
            };

            btn.BeginAnimation(OpacityProperty, btnFade);
            btnTrans.BeginAnimation(TranslateTransform.XProperty, btnSlide);
            navDelay += 35;
        }

        if (MainTitleBlock != null)
        {
            var titleTrans = new TranslateTransform(0, 20);
            MainTitleBlock.RenderTransform = titleTrans;

            var titleFadeIn = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1300))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 180),
                EasingFunction = easeCubicOut
            };
            var titleMoveUp = new DoubleAnimation(20, 0, TimeSpan.FromMilliseconds(1400))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 180),
                EasingFunction = easeQuint
            };

            MainTitleBlock.BeginAnimation(OpacityProperty, titleFadeIn);
            titleTrans.BeginAnimation(TranslateTransform.YProperty, titleMoveUp);
        }

        if (MainCoreBlock != null)
        {
            var coreTrans = new TranslateTransform(0, 22);
            MainCoreBlock.RenderTransform = coreTrans;

            var coreFadeIn = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1350))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 320),
                EasingFunction = easeCubicOut
            };
            var coreMoveUp = new DoubleAnimation(22, 0, TimeSpan.FromMilliseconds(1450))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 320),
                EasingFunction = easeQuint
            };

            MainCoreBlock.BeginAnimation(OpacityProperty, coreFadeIn);
            coreTrans.BeginAnimation(TranslateTransform.YProperty, coreMoveUp);
        }

        if (IdleRingOuter != null)
        {
            var ringScale = new ScaleTransform(0.92, 0.92);
            IdleRingOuter.RenderTransformOrigin = new Point(0.5, 0.5);
            IdleRingOuter.RenderTransform = ringScale;
            IdleRingOuter.Opacity = 0;

            var ringFade = new DoubleAnimation(0.0, 0.5, TimeSpan.FromMilliseconds(1300))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 360),
                EasingFunction = easeCubicOut
            };
            var ringPop = new DoubleAnimation(0.92, 1.0, TimeSpan.FromMilliseconds(1400))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 360),
                EasingFunction = easeQuint
            };

            IdleRingOuter.BeginAnimation(OpacityProperty, ringFade);
            ringScale.BeginAnimation(ScaleTransform.ScaleXProperty, ringPop);
            ringScale.BeginAnimation(ScaleTransform.ScaleYProperty, ringPop);
        }

        if (IdleRingInner != null)
        {
            var ringScale = new ScaleTransform(0.94, 0.94);
            IdleRingInner.RenderTransformOrigin = new Point(0.5, 0.5);
            IdleRingInner.RenderTransform = ringScale;
            IdleRingInner.Opacity = 0;

            var ringFade = new DoubleAnimation(0.0, 0.2, TimeSpan.FromMilliseconds(1400))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 400),
                EasingFunction = easeCubicOut
            };
            var ringPop = new DoubleAnimation(0.94, 1.0, TimeSpan.FromMilliseconds(1500))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 400),
                EasingFunction = easeQuint
            };

            IdleRingInner.BeginAnimation(OpacityProperty, ringFade);
            ringScale.BeginAnimation(ScaleTransform.ScaleXProperty, ringPop);
            ringScale.BeginAnimation(ScaleTransform.ScaleYProperty, ringPop);
        }

        UIElement?[] speedElements = [DownloadLbl, UploadLbl, PingLbl, RescanBtn];
        int speedDelay = baseDelayMs + 420;
        foreach (var elem in speedElements)
        {
            if (elem == null) continue;
            elem.Opacity = 0;
            var elemTrans = new TranslateTransform(12, 0);
            elem.RenderTransform = elemTrans;

            var elemFade = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(900))
            {
                BeginTime = TimeSpan.FromMilliseconds(speedDelay),
                EasingFunction = easeCubicOut
            };
            var elemSlide = new DoubleAnimation(12, 0, TimeSpan.FromMilliseconds(1000))
            {
                BeginTime = TimeSpan.FromMilliseconds(speedDelay),
                EasingFunction = easeQuint
            };

            elem.BeginAnimation(OpacityProperty, elemFade);
            elemTrans.BeginAnimation(TranslateTransform.XProperty, elemSlide);
            speedDelay += 50;
        }

        if (SetupProgContainer != null)
        {
            var progTrans = new TranslateTransform(0, 18);
            SetupProgContainer.RenderTransform = progTrans;

            var progFadeIn = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1300))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 480),
                EasingFunction = easeCubicOut
            };
            var progMoveUp = new DoubleAnimation(18, 0, TimeSpan.FromMilliseconds(1400))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 480),
                EasingFunction = easeQuint
            };

            SetupProgContainer.BeginAnimation(OpacityProperty, progFadeIn);
            progTrans.BeginAnimation(TranslateTransform.YProperty, progMoveUp);
        }

        if (LogHeaderContainer != null)
        {
            var headTrans = new TranslateTransform(0, 14);
            LogHeaderContainer.RenderTransform = headTrans;

            var headFadeIn = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1100))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 520),
                EasingFunction = easeCubicOut
            };
            var headMoveUp = new DoubleAnimation(14, 0, TimeSpan.FromMilliseconds(1200))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 520),
                EasingFunction = easeQuint
            };

            LogHeaderContainer.BeginAnimation(OpacityProperty, headFadeIn);
            headTrans.BeginAnimation(TranslateTransform.YProperty, headMoveUp);
        }

        if (LogBoxClipGeom != null && LogBoxWrapper != null)
        {
            var boxTrans = new TranslateTransform(0, 14);
            LogBoxWrapper.RenderTransform = boxTrans;

            LogBoxClipGeom.BeginAnimation(RectangleGeometry.RectProperty,
                new RectAnimation(new Rect(0, 0, 1200, 0), new Rect(0, 0, 1200, LogBoxWrapper.Height), TimeSpan.FromMilliseconds(800))
                {
                    BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 560),
                    EasingFunction = easeQuint
                });
            boxTrans.BeginAnimation(TranslateTransform.YProperty,
                new DoubleAnimation(14, 0, TimeSpan.FromMilliseconds(850))
                {
                    BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 560),
                    EasingFunction = easeQuint
                });
        }

        if (AppBottomContent != null)
        {
            var footerTrans = new TranslateTransform(0, 12);
            AppBottomContent.RenderTransform = footerTrans;

            var footerFadeIn = new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(1100))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 550),
                EasingFunction = easeCubicOut
            };
            var footerSlideUp = new DoubleAnimation(12, 0, TimeSpan.FromMilliseconds(1200))
            {
                BeginTime = TimeSpan.FromMilliseconds(baseDelayMs + 550),
                EasingFunction = easeQuint
            };

            footerFadeIn.Completed += (_, _) =>
            {
                _isEntranceAnimating = false;

                _ = Task.Run(async () =>
                {
                    await Task.Delay(120);
                    Dispatcher.Invoke(() =>
                    {
                        CheckInternetOnStart();
                        StartActiveAppsMonitor();
                    });
                });
            };

            AppBottomContent.BeginAnimation(OpacityProperty, footerFadeIn);
            footerTrans.BeginAnimation(TranslateTransform.YProperty, footerSlideUp);
        }
    }

    private static ControlTemplate CreateSimpleBtnTemplate()
    {
        var tmpl = new ControlTemplate(typeof(Button));
        var rootGrid = new FrameworkElementFactory(typeof(Grid));
        rootGrid.SetValue(Grid.ClipToBoundsProperty, true);

        var bd = new FrameworkElementFactory(typeof(Border));
        bd.Name = "BgBorder";
        bd.SetValue(Border.BackgroundProperty, new TemplateBindingExtension(Button.BackgroundProperty));
        bd.SetValue(Border.BorderBrushProperty, new TemplateBindingExtension(Button.BorderBrushProperty));
        bd.SetValue(Border.BorderThicknessProperty, new TemplateBindingExtension(Button.BorderThicknessProperty));
        bd.SetValue(Border.CornerRadiusProperty, new CornerRadius(8));
        rootGrid.AppendChild(bd);

        var sheen = new FrameworkElementFactory(typeof(System.Windows.Shapes.Rectangle));
        sheen.Name = "Sheen";
        sheen.SetValue(UIElement.IsHitTestVisibleProperty, false);
        sheen.SetValue(UIElement.OpacityProperty, 0.0);
        sheen.SetValue(FrameworkElement.WidthProperty, 60.0);
        sheen.SetValue(FrameworkElement.HorizontalAlignmentProperty, System.Windows.HorizontalAlignment.Left);
        sheen.SetValue(FrameworkElement.VerticalAlignmentProperty, VerticalAlignment.Stretch);

        var sheenBrush = new LinearGradientBrush
        {
            StartPoint = new Point(0, 0),
            EndPoint = new Point(1, 0),
            GradientStops = new GradientStopCollection
            {
                new GradientStop(NetFix.Services.ThemeService.Argb(0x00, 0xFF, 0xFF, 0xFF), 0.0),
                new GradientStop(NetFix.Services.ThemeService.Argb(0x60, 0xFF, 0xFF, 0xFF), 0.5),
                new GradientStop(NetFix.Services.ThemeService.Argb(0x00, 0xFF, 0xFF, 0xFF), 1.0)
            }
        };
        sheenBrush.Freeze();
        sheen.SetValue(System.Windows.Shapes.Shape.FillProperty, sheenBrush);

        rootGrid.AppendChild(sheen);

        var cp = new FrameworkElementFactory(typeof(ContentPresenter));
        cp.SetValue(ContentPresenter.HorizontalAlignmentProperty, System.Windows.HorizontalAlignment.Center);
        cp.SetValue(ContentPresenter.VerticalAlignmentProperty, VerticalAlignment.Center);
        rootGrid.AppendChild(cp);

        tmpl.VisualTree = rootGrid;
        return tmpl;
    }

    private void AddOnboardLink(StackPanel p, string text, string url)
    {
        var btn = new Button
        {
            Content             = text,
            Background          = Brushes.Transparent,
            Foreground          = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0x3b, 0x82, 0xf6)),
            FontFamily          = new FontFamily("Segoe UI"),
            FontSize            = 12,
            BorderThickness     = new Thickness(0),
            Cursor              = Cursors.Hand,
            HorizontalAlignment = System.Windows.HorizontalAlignment.Center,
            Margin              = new Thickness(0, 4, 0, 0),
        };
        btn.Template = CreateTransparentBtnTemplate();
        btn.Click   += (_, _) => OpenUrl(url);
        p.Children.Add(btn);
    }

    private static ControlTemplate CreateTransparentBtnTemplate()
    {
        var tmpl = new ControlTemplate(typeof(Button));
        var bd = new FrameworkElementFactory(typeof(Border));
        bd.SetValue(Border.BackgroundProperty, Brushes.Transparent);
        var cp = new FrameworkElementFactory(typeof(ContentPresenter));
        cp.SetValue(ContentPresenter.HorizontalAlignmentProperty, System.Windows.HorizontalAlignment.Center);
        cp.SetValue(ContentPresenter.VerticalAlignmentProperty, VerticalAlignment.Center);
        bd.AppendChild(cp);
        tmpl.VisualTree = bd;
        return tmpl;
    }

    private bool WantsAutostart => _settings.AutostartApp || _settings.EnableVpn && _settings.AutostartVpn;

    private async void UpgradeAutostartTask()
    {
        try
        {
            if (!WantsAutostart) return;
            string? currentPath = Environment.ProcessPath;
            if (!App.TryReadPackagedVersion(currentPath, out var currentVersion)) return;
            string? exePath = await Task.Run(() => ReadAutostartTaskCommand(ForkIdentity.AppName));
            if (!WantsAutostart || exePath == "") return;
            if (!string.Equals(exePath, currentPath, StringComparison.OrdinalIgnoreCase))
            {
                if (exePath is not null && File.Exists(exePath))
                {
                    if (!App.TryReadPackagedVersion(exePath, out var registered) ||
                        !currentVersion.CanReplaceAutostart(registered, exePath))
                    {
                        UiLog($"Автозапуск: сохранена задача для «{exePath}».");
                        return;
                    }
                    UiLog($"Автозапуск: перенос с {registered} на {currentVersion}.");
                }
                bool verified = await Task.Run(() =>
                    CreateAutostartTaskFromXml(ForkIdentity.AppName, currentPath, overwrite: exePath is not null) &&
                    string.Equals(ReadAutostartTaskCommand(ForkIdentity.AppName), currentPath, StringComparison.OrdinalIgnoreCase));
                if (!verified)
                {
                    UiLog($"Автозапуск: Windows не подтвердила путь «{currentPath}».");
                    return;
                }
                if (!WantsAutostart)
                {
                    SetAutostart(false);
                    return;
                }
                UiLog($"Автозапуск: подтверждена версия {currentVersion} из «{currentPath}».");
            }
            RemoveLegacyAutostart();
            if (_settings.AutostartTaskVersion == AppVersion.Current) return;
            _settings.AutostartTaskVersion = AppVersion.Current;
            SettingsService.Save(_settings);
        }
        catch (Exception ex)
        {
            UiLog($"Автозапуск: обновление задачи не удалось: {ex.Message}");
        }
    }

    private static bool HasLegacyAutostart(RegistryKey? key) =>
        key?.GetValue(ForkIdentity.AppName) is string command &&
        ExternalZapretRepair.ReadExecutable(command) is { } path &&
        string.Equals(Path.GetFileName(path), "Nespamfix.exe", StringComparison.OrdinalIgnoreCase) &&
        (!File.Exists(path) || App.TryReadPackagedVersion(path, out _));

    private static void RemoveLegacyAutostart()
    {
        using var key = Registry.CurrentUser.OpenSubKey(@"SOFTWARE\Microsoft\Windows\CurrentVersion\Run", writable: true);
        if (key != null && HasLegacyAutostart(key))
            key.DeleteValue(ForkIdentity.AppName, throwOnMissingValue: false);
    }

    private static string? ReadAutostartTaskCommand(string taskName)
    {
        try
        {
            using var proc = Process.Start(new ProcessStartInfo("schtasks.exe", $"/query /tn \"{taskName}\" /xml")
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardOutput = true
            });
            if (proc is null) return null;
            string output = proc.StandardOutput.ReadToEnd();
            if (!proc.WaitForExit(15000) || proc.ExitCode != 0) return null;
            var root = System.Xml.Linq.XDocument.Parse(output).Root;
            if (root is null) return "";
            var ns = root.Name.Namespace;
            var actions = root.Element(ns + "Actions")?.Elements().ToArray() ?? [];
            var triggers = root.Element(ns + "Triggers")?.Elements().ToArray() ?? [];
            var principals = root.Element(ns + "Principals")?.Elements().ToArray() ?? [];
            if (actions is not [var action] || action.Name != ns + "Exec" ||
                triggers is not [var trigger] || trigger.Name != ns + "LogonTrigger" ||
                principals is not [var principal] || !ExternalZapretRepair.IsCurrentUser(principal.Element(ns + "UserId")?.Value) ||
                trigger.Element(ns + "UserId") is { } user && !ExternalZapretRepair.IsCurrentUser(user.Value) ||
                action.Element(ns + "Arguments")?.Value.Trim() != "--autostart" ||
                root.Element(ns + "Settings")?.Element(ns + "Enabled")?.Value == "false" ||
                trigger.Element(ns + "Enabled")?.Value == "false")
                return "";
            var path = action.Element(ns + "Command")?.Value.Trim().Trim('"');
            return Path.IsPathFullyQualified(path ?? "") && string.Equals(Path.GetFileName(path), "Nespamfix.exe",
                StringComparison.OrdinalIgnoreCase) ? path : "";
        }
        catch (Exception ex)
        {
            UiLog($"Автозапуск: задача не прочитана: {ex.Message}");
            return null;
        }
    }

    private static bool CreateAutostartTaskFromXml(string taskName, string? exePath, bool overwrite = true)
    {
        if (string.IsNullOrEmpty(exePath)) return false;
        string xmlPath = Path.Combine(Path.GetTempPath(), $"NetFix_autostart_{Guid.NewGuid():N}.xml");
        try
        {
            string user = System.Security.SecurityElement.Escape(System.Security.Principal.WindowsIdentity.GetCurrent().Name) ?? "";
            string command = System.Security.SecurityElement.Escape(exePath) ?? "";
            string xml = $"""
                <?xml version="1.0" encoding="UTF-16"?>
                <Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
                  <Triggers>
                    <LogonTrigger>
                      <Enabled>true</Enabled>
                      <UserId>{user}</UserId>
                    </LogonTrigger>
                  </Triggers>
                  <Principals>
                    <Principal id="Author">
                      <UserId>{user}</UserId>
                      <LogonType>InteractiveToken</LogonType>
                      <RunLevel>HighestAvailable</RunLevel>
                    </Principal>
                  </Principals>
                  <Settings>
                    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
                    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
                    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
                    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
                    <AllowHardTerminate>true</AllowHardTerminate>
                    <StartWhenAvailable>false</StartWhenAvailable>
                    <Enabled>true</Enabled>
                    <Priority>7</Priority>
                  </Settings>
                  <Actions Context="Author">
                    <Exec>
                      <Command>{command}</Command>
                      <Arguments>--autostart</Arguments>
                    </Exec>
                  </Actions>
                </Task>
                """;
            File.WriteAllText(xmlPath, xml, System.Text.Encoding.Unicode);
            using var proc = Process.Start(new ProcessStartInfo("schtasks.exe",
                $"/create /tn \"{taskName}\" /xml \"{xmlPath}\"{(overwrite ? " /f" : "")}")
            {
                UseShellExecute = false,
                CreateNoWindow = true
            });
            if (proc is null) return false;
            if (!proc.WaitForExit(15000))
            {
                proc.Kill();
                return false;
            }
            UiLog($"Автозапуск: schtasks /xml вернул {proc.ExitCode}");
            return proc.ExitCode == 0;
        }
        catch (Exception ex)
        {
            UiLog($"Автозапуск: задача из XML не создана: {ex.Message}");
            return false;
        }
        finally
        {
            try { if (File.Exists(xmlPath)) File.Delete(xmlPath); }
            catch (IOException ex) { UiLog($"Автозапуск: временный файл не удалён: {ex.Message}"); }
        }
    }

    private void SetAutostart(bool enable)
    {
        try
        {
            string taskName = ForkIdentity.AppName;
            string path = Environment.ProcessPath;

            if (enable)
            {
                if (!CreateAutostartTaskFromXml(taskName, path))
                {
                    var psi = new ProcessStartInfo("schtasks.exe",
                        $"/create /tn \"{taskName}\" /tr \"\\\"{path}\\\" --autostart\" /sc onlogon /rl highest /f")
                    {
                        UseShellExecute = false,
                        CreateNoWindow = true
                    };
                    using var proc = Process.Start(psi);
                    if (proc is not null && !proc.WaitForExit(15000))
                        proc.Kill();
                    else if (proc is { ExitCode: not 0 })
                        AppendLog("Не удалось включить автозапуск Nespamfix с Windows: Планировщик заданий вернул ошибку.", "error");
                }
            }
            else
            {
                var psi = new ProcessStartInfo("schtasks.exe",
                    $"/delete /tn \"{taskName}\" /f")
                {
                    UseShellExecute = false,
                    CreateNoWindow = true
                };
                using var proc = Process.Start(psi);
                if (proc is not null && !proc.WaitForExit(15000))
                    proc.Kill();
            }

            if (!enable || string.Equals(ReadAutostartTaskCommand(taskName), path, StringComparison.OrdinalIgnoreCase))
                RemoveLegacyAutostart();
        }
        catch (Exception ex)
        {
            ShowNotification("Автозапуск", $"Не удалось изменить автозапуск: {ex.Message}", isError: true);
        }
    }

    private static object CreateButtonContentWithIcon(string iconKey, string text, Brush iconBrush)
    {
        var stack = new StackPanel { Orientation = Orientation.Horizontal };

        var geometry = System.Windows.Application.Current.TryFindResource(iconKey) as PathGeometry;

        if (geometry == null && iconKey == "RefreshIcon")
        {
            geometry = Geometry.Parse("M21,11c-0.6,0-1,0.4-1,1c0,2.9-1.5,5.5-4,6.9c-3.8,2.2-8.7,0.9-10.9-2.9C2.9,12.2,4.2,7.3,8,5.1c3.3-1.9,7.3-1.2,9.8,1.4h-2.4c-0.6,0-1,0.4-1,1s0.4,1,1,1h4.5c0.6,0,1-0.4,1-1V3c0-0.6-0.4-1-1-1s-1,0.4-1,1v1.8C17,3,14.6,2,12,2C6.5,2,2,6.5,2,12s4.5,10,10,10c5.5,0,10-4.5,10-10C22,11.4,21.6,11,21,11z") as PathGeometry;
        }

        if (geometry == null)
        {
            return new TextBlock { Text = text, VerticalAlignment = VerticalAlignment.Center };
        }

        var path = new System.Windows.Shapes.Path
        {
            Data = geometry,
            Width = 12,
            Height = 12,
            Stretch = Stretch.Uniform,
            Margin = new Thickness(0, 0, 6, 0),
            VerticalAlignment = VerticalAlignment.Center
        };

        if (iconKey == "PlayIcon" || iconKey == "RefreshIcon" || iconKey == "BoltIcon")
            path.Fill = iconBrush;
        else
            path.Stroke = iconBrush;

        if (iconKey != "PlayIcon" && iconKey != "RefreshIcon" && iconKey != "BoltIcon")
            path.StrokeThickness = 2;

        stack.Children.Add(path);
        stack.Children.Add(new TextBlock
        {
            Text = text,
            VerticalAlignment = VerticalAlignment.Center
        });

        return stack;
    }

    private void InitNetworkMonitor()
    {
        var (rx, tx) = GetNetworkBytes();
        _lastBytesReceived = rx;
        _lastBytesSent = tx;

        DownloadLbl.Text = "-";
        UploadLbl.Text   = "-";
        PingLbl.Text     = "-";

        _netTimer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(1) };
        _netTimer.Tick += NetTimer_Tick;
        _netTimer.Start();

        _pingTimer = new DispatcherTimer { Interval = PingInterval };
        _pingTimer.Tick += async (s, e) => await UpdatePingAsync();
        _pingTimer.Start();

        this.StateChanged += (s, e) =>
        {
            if (this.WindowState == WindowState.Minimized)
            {
                StopConnectionAnalysis();
                _monitorTimer?.Stop();
                _netTimer?.Stop();
                _pingTimer?.Stop();
            }
            else
            {
                _monitorTimer?.Start();
                _netTimer?.Start();
                _pingTimer?.Start();
                if (DiagPage.Visibility == Visibility.Visible && DiagConnectionScreen.Visibility == Visibility.Visible)
                {
                    StartConnectionAnalysis();
                }
            }
        };

        RunStartupSpeedTest();
        Task.Run(async () => await UpdatePingAsync());
    }

    private static readonly HttpClient _speedHttp = new()
    {
        Timeout = TimeSpan.FromSeconds(16)
    };

    private async Task RunSpeedTestAsync()
    {
        _speedTestDone = false;
        _dlSamples.Clear();
        _ulSamples.Clear();

        Dispatcher.Invoke(() =>
        {
            DownloadLbl.Text = "-";
            UploadLbl.Text   = "-";
        });

        var sw = System.Diagnostics.Stopwatch.StartNew();

        try
        {
            var urls = Enumerable.Repeat("https://speedtest.selectel.ru/100MB", 4).ToArray();
            long totalDlBytes = 0;
            var dlCancel = new CancellationTokenSource(TimeSpan.FromSeconds(14));

            var sampleCts = new CancellationTokenSource();
            long prevBytes = 0;
            var sampleTask = Task.Run(async () =>
            {
                while (!sampleCts.Token.IsCancellationRequested)
                {
                    try { await Task.Delay(1000, sampleCts.Token); }
                    catch { break; }
                    long now = Interlocked.Read(ref totalDlBytes);
                    double instantMbps = (now - prevBytes) * 8.0 / 1_000_000.0;
                    prevBytes = now;
                    if (instantMbps > 0.1)
                    {
                        lock (_dlSamples) _dlSamples.Add(instantMbps);
                        double speed = CalcFinalSpeed(_dlSamples);
                        Dispatcher.Invoke(() => DownloadLbl.Text = $"{speed:0.0}");
                    }
                }
            });

            var dlTasks = urls.Select(async url =>
            {
                try
                {
                    _speedHttp.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0");
                    using var resp = await _speedHttp.GetAsync(
                        url + "?nocache=" + Guid.NewGuid(),
                        HttpCompletionOption.ResponseHeadersRead,
                        dlCancel.Token);
                    using var stream = await resp.Content.ReadAsStreamAsync(dlCancel.Token);
                    var pool = System.Buffers.ArrayPool<byte>.Shared;
                    var buf = pool.Rent(131072);
                    try
                    {
                        int read;
                        while ((read = await stream.ReadAsync(buf, 0, 131072, dlCancel.Token)) > 0)
                            Interlocked.Add(ref totalDlBytes, read);
                    }
                    finally { pool.Return(buf); }
                }
                catch (OperationCanceledException) { }
                catch { }
            }).ToArray();

            await Task.WhenAll(dlTasks);
            sampleCts.Cancel();
            try { await sampleTask; } catch { }

            sw.Stop();
            double dlSec = sw.Elapsed.TotalSeconds;
            _finalDownloadMbps = dlSec > 0
                ? totalDlBytes * 8.0 / dlSec / 1_000_000.0
                : CalcFinalSpeed(_dlSamples);
            Dispatcher.Invoke(() => DownloadLbl.Text = _finalDownloadMbps > 0
                ? $"{_finalDownloadMbps:0.0}" : "-");
        }
        catch { }

        try
        {
            sw.Restart();
            long totalUlBytes = 0;
            var ulCancel = new CancellationTokenSource(TimeSpan.FromSeconds(10));

            var ulSampleCts = new CancellationTokenSource();
            long prevUlBytes = 0;
            var ulSampleTask = Task.Run(async () =>
            {
                while (!ulSampleCts.Token.IsCancellationRequested)
                {
                    try { await Task.Delay(1000, ulSampleCts.Token); }
                    catch { break; }
                    long now = Interlocked.Read(ref totalUlBytes);
                    double instantMbps = (now - prevUlBytes) * 8.0 / 1_000_000.0;
                    prevUlBytes = now;
                    if (instantMbps > 0.1)
                    {
                        lock (_ulSamples) _ulSamples.Add(instantMbps);
                        double speed = CalcFinalSpeed(_ulSamples);
                        Dispatcher.Invoke(() => UploadLbl.Text = $"{speed:0.0}");
                    }
                }
            });

            var ulTasks = Enumerable.Range(0, 4).Select(async _ =>
            {
                try
                {
                    var pool = System.Buffers.ArrayPool<byte>.Shared;
                    int size = 4 * 1024 * 1024;
                    var data = pool.Rent(size);
                    try
                    {
                        Random.Shared.NextBytes(data);
                        while (!ulCancel.Token.IsCancellationRequested)
                        {
                            try
                            {
                                var content = new ByteArrayContent(data, 0, size);
                                var req = new HttpRequestMessage(HttpMethod.Post, "https://httpbin.org/post") { Content = content };
                                using var resp = await _speedHttp.SendAsync(req, HttpCompletionOption.ResponseHeadersRead, ulCancel.Token);
                                Interlocked.Add(ref totalUlBytes, size);
                            }
                            catch (OperationCanceledException) { break; }
                            catch { break; }
                        }
                    }
                    finally { pool.Return(data); }
                }
                catch { }
            }).ToArray();

            await Task.WhenAll(ulTasks);
            ulSampleCts.Cancel();
            try { await ulSampleTask; } catch { }

            sw.Stop();
            double ulSec = sw.Elapsed.TotalSeconds;
            _finalUploadMbps = ulSec > 0
                ? totalUlBytes * 8.0 / ulSec / 1_000_000.0
                : CalcFinalSpeed(_ulSamples);
        }
        catch { }

        _speedTestDone = true;
        Dispatcher.Invoke(() =>
        {
            DownloadLbl.Text = _finalDownloadMbps > 0 ? $"{_finalDownloadMbps:0.0}" : "-";
            UploadLbl.Text   = _finalUploadMbps > 0   ? $"{_finalUploadMbps:0.0}"   : "-";
        });

        GC.Collect();
        GC.WaitForPendingFinalizers();
    }

    private async void NetTimer_Tick(object? sender, EventArgs e)
    {
        if (_settings.MaxPerformance)
        {
            _netTimer?.Stop();
            return;
        }

        long rx, tx;
        try
        {
            (rx, tx) = await Task.Run(GetNetworkBytes);
        }
        catch (Exception ex)
        {
            Console.WriteLine($"Замер сети пропущен: {ex.Message}");
            return;
        }
        _lastBytesReceived = rx;
        _lastBytesSent = tx;

        if (_speedTestDone)
            _netTimer.Stop();
    }

    private static (long rx, long tx) GetNetworkBytes()
    {
        long rx = 0, tx = 0;
        foreach (var ni in NetworkInterface.GetAllNetworkInterfaces())
        {
            if (ni.OperationalStatus != OperationalStatus.Up) continue;
            if (ni.NetworkInterfaceType == NetworkInterfaceType.Loopback) continue;
            if (ni.NetworkInterfaceType == NetworkInterfaceType.Tunnel) continue;
            if (ni.Description.Contains("Virtual", StringComparison.OrdinalIgnoreCase)) continue;
            if (ni.Description.Contains("Hyper-V", StringComparison.OrdinalIgnoreCase)) continue;
            if (ni.Description.Contains("VPN", StringComparison.OrdinalIgnoreCase)) continue;

            var stats = ni.GetIPv4Statistics();
            rx += stats.BytesReceived;
            tx += stats.BytesSent;
        }
        return (rx, tx);
    }

    private static string FormatSpeed(double bytesPerSec)
    {
        double mbps = (bytesPerSec * 8.0) / 1_000_000.0;
        return mbps >= 1 ? $"{mbps:0.0} Мбит/с" : $"{mbps * 1000:0} Кбит/с";
    }

    internal static long? LastLatencyMs { get; private set; }

    private static readonly object LatencyGate = new();
    private static Task<long?>? _latencyTask;

    internal static Task<long?> MeasureLatencyAsync()
    {
        lock (LatencyGate)
        {
            if (_latencyTask is null or { IsCompleted: true })
                _latencyTask = Task.Run(MeasureLatencyOnceAsync);
            return _latencyTask;
        }
    }

    private static async Task<long?> MeasureLatencyOnceAsync()
    {
        long? latency = await MeasureHttpLatencyAsync() ?? await MeasureIcmpLatencyAsync();
        LastLatencyMs = latency;
        return latency;
    }

    private const int IcmpAttempts = 2;
    private bool _pingRunning;

    private static async Task<long?> MeasureIcmpLatencyAsync()
    {
        using var ping = new System.Net.NetworkInformation.Ping();
        for (int i = 0; i < IcmpAttempts; i++)
        {
            try
            {
                var reply = await ping.SendPingAsync("1.1.1.1", 2000);
                if (reply.Status == IPStatus.Success) return reply.RoundtripTime;
                await Task.Delay(200);
            }
            catch (Exception ex)
            {
                Debug.WriteLine($"ICMP latency: {ex.Message}");
            }
        }
        return null;
    }

    private async Task UpdatePingAsync()
    {
        if (_pingRunning) return;
        _pingRunning = true;
        try
        {
            long? latency = await Task.Run(MeasureLatencyAsync);
            Dispatcher.Invoke(() =>
            {
                if (latency is not long value)
                {
                    PingLbl.Text = "-";
                    PingLbl.Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xf0, 0xf0, 0xf0));
                    return;
                }

                PingLbl.Text = value.ToString();
                _discord.UpdatePing((int)value);
                PingLbl.Foreground = new SolidColorBrush(value < 100
                    ? NetFix.Services.ThemeService.Rgb(0xf0, 0xf0, 0xf0)
                    : NetFix.Services.ThemeService.Rgb(0xf5, 0x9e, 0x0b));
            });
        }
        catch (Exception ex)
        {
            Debug.WriteLine($"Задержка не обновлена: {ex.Message}");
        }
        finally
        {
            _pingRunning = false;
        }
    }

    private static double CalcFinalSpeed(List<double> samples)
    {
        if (samples.Count == 0) return 0;

        var stable = samples.Count > 2 ? samples.Skip(2).ToList() : samples;
        if (stable.Count == 0) return 0;

        var sorted = stable.OrderByDescending(x => x).ToList();
        int takeCount = Math.Max(1, (int)(sorted.Count * 0.2));

        return sorted.Take(takeCount).Average();
    }

    private async void RescanBtn_Click(object sender, RoutedEventArgs e)
    {
        RescanBtn.IsEnabled = false;

        var rotateAnim = new DoubleAnimation(0, 360, TimeSpan.FromSeconds(1))
        {
            RepeatBehavior = RepeatBehavior.Forever, SpeedRatio = 1
        };
        var transform = new RotateTransform();
        RescanBtn.RenderTransformOrigin = new System.Windows.Point(0.5, 0.5);
        RescanBtn.RenderTransform = transform;
        transform.BeginAnimation(RotateTransform.AngleProperty, rotateAnim);

        PingLbl.Text = "…";
        DownloadLbl.Text = "…";
        UploadLbl.Text = "…";

        await RunSpeedTestOnceAsync();
        await Task.Run(async () => await UpdatePingAsync());

        transform.BeginAnimation(RotateTransform.AngleProperty, null);
        RescanBtn.RenderTransform = null;
        RescanBtn.IsEnabled = true;
    }

    private void DnsMenuBtn_Click(object s, RoutedEventArgs e)
    {
        HeaderMainView.Visibility = Visibility.Collapsed;
        HeaderDnsView.Visibility = Visibility.Visible;

        LoadDnsServers();
        OnDnsViewOpened();

        var slideOut = CreateServicesViewSlide(0, -ServicesPanelWidth);
        var slideIn = CreateServicesViewSlide(ServicesPanelWidth, 0);

        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, slideOut);
        DnsViewTrans.BeginAnimation(TranslateTransform.XProperty, slideIn);
    }

    private string? _cachedRemoteHostsContent;
    private GameFilterMode? _savedGameFilterMode;
    private IPSetMode? _savedIPSetMode;
    private string? _savedYoutubeWsMode;

    private string GetZapretDirectoryPath()
    {
        if (!string.IsNullOrEmpty(_settings.ZapretPath))
        {
            if (File.Exists(_settings.ZapretPath))
                return System.IO.Path.GetDirectoryName(_settings.ZapretPath) ?? ZapretPaths.ActiveRoot;
            if (Directory.Exists(_settings.ZapretPath))
                return _settings.ZapretPath;
        }
        return ZapretPaths.ActiveRoot;
    }

    private static readonly SolidColorBrush ExtraStatusMutedBrush = CreateFrozenBrush(0xa1, 0xa1, 0xaa);
    private static readonly SolidColorBrush ExtraStatusActiveBrush = CreateFrozenBrush(0xf4, 0xf4, 0xf5);
    private static readonly SolidColorBrush ExtraStatusWarnBrush = CreateFrozenBrush(0xea, 0xb3, 0x08);
    private static readonly SolidColorBrush ExtraStatusUpdateBrush = CreateFrozenBrush(0xfb, 0x92, 0x3c);

    private static readonly System.Globalization.CultureInfo RuCulture = System.Globalization.CultureInfo.GetCultureInfo("ru-RU");

    private static void MoveSegmentThumb(Border thumb, TranslateTransform shift, int index)
    {
        bool animate = thumb.Tag is int previous && previous != index && thumb.ActualWidth > 0;
        thumb.Tag = index;
        double target = index * thumb.ActualWidth;
        if (!animate)
        {
            shift.BeginAnimation(TranslateTransform.XProperty, null);
            shift.X = target;
            return;
        }

        var slide = new DoubleAnimationUsingKeyFrames();
        slide.KeyFrames.Add(new SplineDoubleKeyFrame(target, KeyTime.FromTimeSpan(TimeSpan.FromSeconds(0.32)), new KeySpline(0.32, 0.72, 0, 1)));
        shift.BeginAnimation(TranslateTransform.XProperty, slide);
    }

    private static void HideSegmentHover(Button btn)
    {
        if (btn.Template?.FindName("HoverLayer", btn) is not UIElement hover) return;
        hover.BeginAnimation(OpacityProperty, new DoubleAnimation(0, TimeSpan.FromSeconds(0.06)));

        void ReleaseHover(object sender, MouseEventArgs e)
        {
            btn.MouseLeave -= ReleaseHover;
            hover.BeginAnimation(OpacityProperty, null);
        }

        btn.MouseLeave += ReleaseHover;
    }

    private void SegmentThumb_SizeChanged(object sender, SizeChangedEventArgs e)
    {
        if (sender is not Border thumb || thumb.RenderTransform is not TranslateTransform shift) return;

        Grid? labels = thumb == SteamSegmentThumb ? SteamSegmentLabels
            : thumb == GfSegmentThumb ? GfSegmentLabels
            : thumb == ConnModeThumb ? ConnModeLabels
            : thumb == FixModeSegmentThumb ? FixModeSegmentLabels
            : thumb == JournalSegmentThumb ? null
            : thumb == YoutubeWsThumb ? YoutubeWsLabels
            : thumb == BackgroundSegmentThumb ? BackgroundSegmentLabels
            : IpsetSegmentLabels;
        if (labels is not null)
            labels.Clip = new RectangleGeometry(new Rect(0, 0, thumb.ActualWidth, thumb.ActualHeight),
                thumb.CornerRadius.TopLeft, thumb.CornerRadius.TopLeft) { Transform = shift };

        if (thumb.Tag is not int index) return;
        shift.BeginAnimation(TranslateTransform.XProperty, null);
        shift.X = index * thumb.ActualWidth;
    }

    private void UpdateGameFilterUi(GameFilterMode mode)
    {
        MoveSegmentThumb(GfSegmentThumb, GfSegmentThumbShift, mode switch
        {
            GameFilterMode.TcpOnly => 1,
            GameFilterMode.UdpOnly => 2,
            GameFilterMode.All => 3,
            _ => 0
        });

        GameFilterStatusText.Text = mode switch
        {
            GameFilterMode.All => "TCP и UDP",
            GameFilterMode.TcpOnly => "только TCP",
            GameFilterMode.UdpOnly => "только UDP",
            _ => "выключен"
        };
        GameFilterStatusText.Foreground = mode == GameFilterMode.Disabled ? ExtraStatusMutedBrush : ExtraStatusActiveBrush;
    }

    private void UpdateIPSetUi(IPSetMode mode, int lineCount)
    {
        MoveSegmentThumb(IpsetSegmentThumb, IpsetSegmentThumbShift, mode switch
        {
            IPSetMode.Loaded => 1,
            IPSetMode.Any => 2,
            _ => 0
        });

        IPSetStatusText.Text = mode switch
        {
            IPSetMode.Loaded => lineCount > 0 ? $"по списку · {lineCount.ToString("N0", RuCulture)}" : "по списку",
            IPSetMode.Any => "все IP",
            _ => "выключен"
        };
        IPSetStatusText.Foreground = mode == IPSetMode.None ? ExtraStatusMutedBrush : ExtraStatusActiveBrush;
    }

    private void SetHostsStatus(string text, Brush brush)
    {
        ExtraHostsStatusText.Text = text;
        ExtraHostsStatusText.Foreground = brush;
        SetUpdatePillFilled(ExtraUpdateHostsBtn, ReferenceEquals(brush, ExtraStatusUpdateBrush));
    }

    private void SetUpdatePillFilled(Button button, bool filled) =>
        button.Style = (Style)FindResource(filled ? "PillButton" : "OutlinePillButton");

    private async Task LoadExtraFeaturesStateAsync()
    {
        var zapretDir = GetZapretDirectoryPath();

        LoadYoutubeWsState(zapretDir);
        SteamSection.Visibility = ZapretPaths.IsInsideV2(zapretDir) ? Visibility.Visible : Visibility.Collapsed;
        UpdateSteamUi(SteamRules.GetMode(zapretDir));

        var gfMode = ZapretOptionsService.GetGameFilterMode(zapretDir);
        UpdateGameFilterUi(gfMode);

        var ipsetMode = ZapretOptionsService.GetIPSetMode(zapretDir, out int lineCount);
        UpdateIPSetUi(ipsetMode, lineCount);

        if (ExtraRestartNoticeBorder.Visibility != Visibility.Visible || ExtraRestartNoticeBorder.Tag is "closing")
        {
            _savedGameFilterMode = null;
            _savedIPSetMode = null;
            _savedYoutubeWsMode = null;
            _savedSteam = null;
        }

        var ipsetFile = System.IO.Path.Combine(zapretDir, "lists", "ipset-all.txt");
        if (File.Exists(ipsetFile))
        {
            var fi = new FileInfo(ipsetFile);
            var kb = fi.Length / 1024.0;
            IPSetDetailsText.Text = $"{lineCount.ToString("N0", RuCulture)} записей · {fi.LastWriteTime:dd.MM.yyyy}";
        }
        else
        {
            IPSetDetailsText.Text = "Файла нет, нажмите «Обновить»";
        }
        SetUpdatePillFilled(UpdateIPSetBtn, !File.Exists(ipsetFile));

        SetHostsStatus("Проверяю…", ExtraStatusMutedBrush);

        var (needsUpdate, remoteContent, statusMsg) = await ZapretOptionsService.CheckHostsStatusAsync();
        _cachedRemoteHostsContent = remoteContent;

        if (needsUpdate)
        {
            SetHostsStatus("Есть обновление", ExtraStatusUpdateBrush);
        }
        else
        {
            SetHostsStatus("Актуален", ExtraStatusMutedBrush);
        }
    }

    private void ExtraFeaturesBtn_Click(object s, RoutedEventArgs e)
    {
        HeaderMainView.Visibility = Visibility.Collapsed;
        HeaderExtraFeaturesView.Visibility = Visibility.Visible;

        _ = LoadExtraFeaturesStateAsync();

        var slideOut = CreateServicesViewSlide(0, -ServicesPanelWidth);
        var slideIn = CreateServicesViewSlide(ServicesPanelWidth, 0);

        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, slideOut);
        ExtraFeaturesViewTrans.BeginAnimation(TranslateTransform.XProperty, slideIn);
    }

    private void GfMode_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string tag) return;
        HideSegmentHover(btn);

        var zapretDir = GetZapretDirectoryPath();
        var currentGfMode = ZapretOptionsService.GetGameFilterMode(zapretDir);

        var mode = tag switch
        {
            "All" => GameFilterMode.All,
            "TcpOnly" => GameFilterMode.TcpOnly,
            "UdpOnly" => GameFilterMode.UdpOnly,
            _ => GameFilterMode.Disabled
        };

        if (mode == currentGfMode) return;

        CaptureExtraStateBeforeChange(zapretDir);
        ZapretOptionsService.SetGameFilterMode(zapretDir, mode);
        UpdateGameFilterUi(mode);
        RefreshExtraRestartNotice(zapretDir);
    }

    private async void IpsetMode_Click(object sender, RoutedEventArgs e)
    {
        if (sender is not Button btn || btn.Tag is not string tag) return;
        HideSegmentHover(btn);

        var zapretDir = GetZapretDirectoryPath();
        var currentIpsetMode = ZapretOptionsService.GetIPSetMode(zapretDir, out _);

        var mode = tag switch
        {
            "Loaded" => IPSetMode.Loaded,
            "Any" => IPSetMode.Any,
            _ => IPSetMode.None
        };

        if (mode == currentIpsetMode) return;

        CaptureExtraStateBeforeChange(zapretDir);

        btn.IsEnabled = false;
        try
        {
            await ZapretOptionsService.SetIPSetModeAsync(zapretDir, mode);
            var newMode = ZapretOptionsService.GetIPSetMode(zapretDir, out int lineCount);
            UpdateIPSetUi(newMode, lineCount);

            var ipsetFile = System.IO.Path.Combine(zapretDir, "lists", "ipset-all.txt");
            if (File.Exists(ipsetFile))
            {
                var fi = new FileInfo(ipsetFile);
                var kb = fi.Length / 1024.0;
                IPSetDetailsText.Text = $"{lineCount.ToString("N0", RuCulture)} записей · {fi.LastWriteTime:dd.MM.yyyy}";
            }

            RefreshExtraRestartNotice(zapretDir);
        }
        finally
        {
            btn.IsEnabled = true;
        }
    }

    private async void UpdateIPSetBtn_Click(object sender, RoutedEventArgs e)
    {
        var zapretDir = GetZapretDirectoryPath();

        CaptureExtraStateBeforeChange(zapretDir);

        UpdateIPSetBtn.IsEnabled = false;
        UpdateIPSetProgress.Visibility = Visibility.Visible;

        try
        {
            bool ok = await ZapretOptionsService.DownloadLatestIPSetAsync(zapretDir);
            if (ok)
            {
                var mode = ZapretOptionsService.GetIPSetMode(zapretDir, out int lineCount);
                UpdateIPSetUi(mode, lineCount);

                var ipsetFile = System.IO.Path.Combine(zapretDir, "lists", "ipset-all.txt");
                if (File.Exists(ipsetFile))
                {
                    var fi = new FileInfo(ipsetFile);
                    var kb = fi.Length / 1024.0;
                    IPSetDetailsText.Text = $"Обновлено · {lineCount.ToString("N0", RuCulture)} записей";
                }
                SetUpdatePillFilled(UpdateIPSetBtn, !File.Exists(ipsetFile));

                var st = DiagnosticsEngine.CheckAppStatus();
                if (st.ZapretRunning)
                {
                    SmoothToggle(ExtraRestartNoticeBorder, true);
                }
            }
            else
            {
                IPSetDetailsText.Text = "Не удалось загрузить с GitHub";
            }
        }
        finally
        {
            UpdateIPSetProgress.Visibility = Visibility.Collapsed;
            UpdateIPSetBtn.IsEnabled = true;
        }
    }

    private async void UpdateHostsBtn_Click(object sender, RoutedEventArgs e)
    {
        ExtraUpdateHostsBtn.IsEnabled = false;
        ExtraUpdateHostsProgress.Visibility = Visibility.Visible;

        try
        {
            string content = _cachedRemoteHostsContent ?? "";
            if (string.IsNullOrWhiteSpace(content))
            {
                var check = await ZapretOptionsService.CheckHostsStatusAsync();
                content = check.remoteContent;
            }

            if (string.IsNullOrWhiteSpace(content))
            {
                SetHostsStatus("Не удалось загрузить", ExtraStatusWarnBrush);
                return;
            }

            var (ok, error) = await ZapretOptionsService.ApplyHostsUpdateAsync(content);
            if (ok)
            {
                SetHostsStatus("Актуален", ExtraStatusMutedBrush);
            }
            else
            {
                SetHostsStatus("Не удалось записать", ExtraStatusWarnBrush);
            }
        }
        finally
        {
            ExtraUpdateHostsProgress.Visibility = Visibility.Collapsed;
            ExtraUpdateHostsBtn.IsEnabled = true;
        }
    }

    private async void ExtraRestartServiceBtn_Click(object sender, RoutedEventArgs e)
    {
        if (RefuseWhileServiceSwitching() || RefuseWhileBypassBusy()) return;
        ExtraRestartServiceBtn.IsEnabled = false;
        ExtraRestartServiceBtn.Content = "Перезапускаю…";

        try
        {
            // ApplyConfigAsync validates the selected strategy before stopping the service.
            var cache = ZapretConfigService.LoadCache();
            if (cache is null || string.IsNullOrEmpty(cache.CurrentConfig) || string.IsNullOrEmpty(_settings.ZapretPath))
            {
                AppendLog("Стратегия Zapret не выбрана. Выберите её: «Сервисы» → «Стратегия».", "warn");
                return;
            }

            bool started = await ZapretConfigService.ApplyConfigAsync(_settings.ZapretPath, cache.CurrentConfig);
            await Task.Delay(1500);
            UpdateActiveApps();
            if (!started)
            {
                AppendLog($"Zapret не перезапустился: {ZapretConfigService.LastApplyError ?? "причина в журнале работы"}", "error");
                return;
            }

            _savedGameFilterMode = null;
            _savedIPSetMode = null;
            _savedYoutubeWsMode = null;
            _savedSteam = null;
            SmoothToggle(ExtraRestartNoticeBorder, false);
        }
        catch (Exception ex)
        {
            AppendLog($"Перезапуск Zapret не удался: {ex.Message}", "error");
        }
        finally
        {
            ExtraRestartServiceBtn.IsEnabled = true;
            ExtraRestartServiceBtn.Content = "Перезапустить";
        }
    }

    private async void ExtraRestartCancelBtn_Click(object sender, RoutedEventArgs e)
    {
        ExtraRestartCancelBtn.IsEnabled = false;
        try
        {
            var zapretDir = GetZapretDirectoryPath();

            if (_savedSteam is SteamMode previous)
            {
                if (!SteamRules.SetMode(zapretDir, previous))
                {
                    AppendLog("Не удалось вернуть настройку Steam. Проверьте права на папку Zapret 2.", "error");
                    return;
                }
                UpdateSteamUi(previous);
            }

            if (_savedYoutubeWsMode is not null)
            {
                ZapretYoutubeWs.SetMode(zapretDir, _savedYoutubeWsMode);
                UpdateYoutubeWsUi(_savedYoutubeWsMode);
            }

            if (_savedGameFilterMode.HasValue)
            {
                ZapretOptionsService.SetGameFilterMode(zapretDir, _savedGameFilterMode.Value);
                UpdateGameFilterUi(_savedGameFilterMode.Value);
            }

            if (_savedIPSetMode.HasValue)
            {
                await ZapretOptionsService.SetIPSetModeAsync(zapretDir, _savedIPSetMode.Value);
                var currentMode = ZapretOptionsService.GetIPSetMode(zapretDir, out int lineCount);
                UpdateIPSetUi(currentMode, lineCount);

                var ipsetFile = System.IO.Path.Combine(zapretDir, "lists", "ipset-all.txt");
                if (File.Exists(ipsetFile))
                {
                    var fi = new FileInfo(ipsetFile);
                    var kb = fi.Length / 1024.0;
                    IPSetDetailsText.Text = $"{lineCount.ToString("N0", RuCulture)} записей · {fi.LastWriteTime:dd.MM.yyyy}";
                }
            }

            _savedGameFilterMode = null;
            _savedIPSetMode = null;
            _savedYoutubeWsMode = null;
            _savedSteam = null;
            SmoothToggle(ExtraRestartNoticeBorder, false);
        }
        finally
        {
            ExtraRestartCancelBtn.IsEnabled = true;
        }
    }

    private void ExtraFeaturesBackBtn_Click(object s, RoutedEventArgs e)
    {
        HeaderExtraFeaturesView.Visibility = Visibility.Collapsed;
        HeaderMainView.Visibility = Visibility.Visible;

        var slideIn = CreateServicesViewSlide(-ServicesPanelWidth, 0);
        var slideOut = CreateServicesViewSlide(0, ServicesPanelWidth);

        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, slideIn);
        ExtraFeaturesViewTrans.BeginAnimation(TranslateTransform.XProperty, slideOut);
    }

    private void DnsBackBtn_Click(object s, RoutedEventArgs e)
    {
        ResetDnsTransientState();
        HeaderDnsView.Visibility = Visibility.Collapsed;
        HeaderMainView.Visibility = Visibility.Visible;

        var slideIn = CreateServicesViewSlide(-ServicesPanelWidth, 0);
        var slideOut = CreateServicesViewSlide(0, ServicesPanelWidth);

        MainViewTrans.BeginAnimation(TranslateTransform.XProperty, slideIn);
        DnsViewTrans.BeginAnimation(TranslateTransform.XProperty, slideOut);
    }

    private static NetworkInterface? GetActivePhysicalInterface() => DnsManagerService.GetActivePhysicalInterface();

    private static List<string> GetCurrentDnsAddresses() => DnsManagerService.GetCurrentDnsAddresses();

    internal void RefreshDnsServersList() => LoadDnsServers();

    private void ShowAddCustomDnsDialog()
    {
        var nameField = CreateDialogField("Название", "например: Мой AdGuard DNS", false, out var nameBox);
        var primaryField = CreateDialogField("Основной DNS", "IPv4 или IPv6", true, out var primaryBox);
        var secondaryField = CreateDialogField("Дополнительный DNS", "необязательно", true, out var secondaryBox);
        var dohField = CreateDialogField("DoH-адрес", "необязательно: https://…/dns-query", true, out var dohBox);
        var errorText = new TextBlock
        {
            FontSize = 12,
            Foreground = new SolidColorBrush(NetFix.Services.ThemeService.Rgb(0xEF, 0x44, 0x44)),
            TextWrapping = TextWrapping.Wrap,
            Margin = new Thickness(0, 2, 0, 0),
            Visibility = Visibility.Collapsed
        };
        dohField.Margin = new Thickness(0);
        var fields = new StackPanel { Children = { nameField, primaryField, secondaryField, dohField, errorText } };

        bool Fail(string message, TextBox target)
        {
            errorText.Text = message;
            errorText.Visibility = Visibility.Visible;
            target.Focus();
            return false;
        }

        bool Validate()
        {
            string name = nameBox.Text.Trim();
            string primary = primaryBox.Text.Trim();
            string secondary = secondaryBox.Text.Trim();
            string doh = dohBox.Text.Trim();
            if (name.Length == 0) return Fail("Введите название.", nameBox);
            if (!DnsCatalogService.IsIpAddress(primary)) return Fail("Основной адрес должен быть корректным IP.", primaryBox);
            if (secondary.Length > 0 && !DnsCatalogService.IsIpAddress(secondary)) return Fail("Дополнительный адрес должен быть корректным IP.", secondaryBox);
            if (doh.Length > 0 && !DnsCatalogService.IsValidDohTemplate(doh)) return Fail("DoH-адрес должен выглядеть как https://имя/путь, без пробелов и кавычек.", dohBox);
            if (DnsManagerService.PredefinedDnsServers.Any(x => x.Name.Equals(name, StringComparison.OrdinalIgnoreCase)) ||
                _settings.CustomDnsServers.Any(x => x.Name.Equals(name, StringComparison.OrdinalIgnoreCase)))
                return Fail("Сервер с таким названием уже есть.", nameBox);
            return true;
        }

        ShowDialogCard(
            "Добавить свой DNS",
            "Укажите параметры собственного или корпоративного DNS-сервера.",
            "LucideGlobe",
            DialogTone.Normal,
            "Добавить",
            () =>
            {
                string name = nameBox.Text.Trim();
                _settings.CustomDnsServers.Add(new CustomDnsEntry
                {
                    Name = name,
                    Primary = primaryBox.Text.Trim(),
                    Secondary = secondaryBox.Text.Trim(),
                    DohTemplate = dohBox.Text.Trim()
                });
                SettingsService.Save(_settings);
                LoadDnsServers();
                ShowNotification("DNS добавлен", $"Сервер «{name}» добавлен в список.", false);
            },
            extra: fields,
            canClose: Validate);
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Loaded, new Action(() => nameBox.Focus()));
    }

    private void ShowDeleteCustomDnsConfirmDialog(DnsServerInfo dns)
    {
        ShowDialogCard(
            "Удалить DNS-сервер?",
            $"Сервер «{dns.Name}» ({dns.Primary}) будет удалён из списка.",
            "LucideTriangleAlert",
            DialogTone.Error,
            "Удалить",
            () =>
            {
                _settings.CustomDnsServers.RemoveAll(x => x.Name == dns.Name && x.Primary == dns.Primary);
                SettingsService.Save(_settings);
                LoadDnsServers();
                ShowNotification("DNS удалён", $"Сервер «{dns.Name}» удалён из списка.", false);
            });
    }

    private record DnsResolveResult(bool Success, string Output, long ElapsedMs, List<string> Ips);

    private static async Task<DnsResolveResult> PerformDnsResolveAsync(string dnsIp, string domain, CancellationToken token)
    {
        var sw = Stopwatch.StartNew();
        try
        {
            var localIp = GetPhysicalAdapterIP();
            var localEp = localIp is not null ? new IPEndPoint(localIp, 0) : new IPEndPoint(IPAddress.Any, 0);

            using var udp = new UdpClient(localEp);
            udp.Client.SendTimeout = 2500;
            udp.Client.ReceiveTimeout = 2500;

            var txId = (ushort)Random.Shared.Next(0, 65536);
            var query = BuildDnsQuery(domain, txId);
            var serverEp = new IPEndPoint(IPAddress.Parse(dnsIp), 53);

            await udp.SendAsync(query, serverEp, token);

            var receiveTask = udp.ReceiveAsync(token);
            var result = await receiveTask.AsTask().WaitAsync(TimeSpan.FromSeconds(2.5), token);

            var ips = ParseDnsResponse(result.Buffer);
            sw.Stop();

            if (ips.Count == 0)
            {
                return new DnsResolveResult(false, "DNS-сервер вернул пустой ответ или не содержит записей типа A.", sw.ElapsedMilliseconds, []);
            }

            return new DnsResolveResult(true, string.Join("\n", ips), sw.ElapsedMilliseconds, ips);
        }
        catch (OperationCanceledException)
        {
            return new DnsResolveResult(false, "Время ожидания запроса (2.5 сек) истекло.", sw.ElapsedMilliseconds, []);
        }
        catch (Exception ex)
        {
            return new DnsResolveResult(false, $"Ошибка DNS: {ex.Message}", sw.ElapsedMilliseconds, []);
        }
    }

    private static IPAddress? GetPhysicalAdapterIP()
    {
        try
        {
            var activeInterface = NetworkInterface.GetAllNetworkInterfaces()
                .FirstOrDefault(ni =>
                    ni.OperationalStatus == OperationalStatus.Up &&
                    (ni.NetworkInterfaceType == NetworkInterfaceType.Ethernet || ni.NetworkInterfaceType == NetworkInterfaceType.Wireless80211) &&
                    ni.GetIPProperties().GatewayAddresses.Any());

            if (activeInterface is not null)
            {
                var ipProp = activeInterface.GetIPProperties();
                var ipv4 = ipProp.UnicastAddresses
                    .FirstOrDefault(ua => ua.Address.AddressFamily == AddressFamily.InterNetwork);
                if (ipv4 is not null)
                {
                    return ipv4.Address;
                }
            }
        }
        catch { }
        return null;
    }

    private static byte[] BuildDnsQuery(string domain, ushort txId)
    {
        var buf = new List<byte>
        {
            (byte)(txId >> 8), (byte)(txId & 0xff),
            0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00
        };
        foreach (var part in domain.Split('.'))
        {
            buf.Add((byte)part.Length);
            buf.AddRange(Encoding.ASCII.GetBytes(part));
        }
        buf.Add(0);
        buf.AddRange([0x00, 0x01, 0x00, 0x01]);
        return [.. buf];
    }

    private static List<string> ParseDnsResponse(byte[] data)
    {
        var ips = new List<string>();
        try
        {
            int ancount = (data[6] << 8) | data[7];
            if (ancount == 0) return ips;
            int i = 12;
            while (i < data.Length && data[i] != 0) i += data[i] + 1;
            i += 5;
            for (int a = 0; a < ancount && i + 10 < data.Length; a++)
            {
                if ((data[i] & 0xc0) == 0xc0)
                {
                    i += 2;
                }
                else
                {
                    while (i < data.Length && data[i] != 0) i += data[i] + 1;
                    i++;
                }
                int rtype = (data[i] << 8) | data[i + 1];
                int rdlen = (data[i + 8] << 8) | data[i + 9];
                i += 10;
                if (rtype == 1 && rdlen == 4 && i + 4 <= data.Length)
                    ips.Add($"{data[i]}.{data[i+1]}.{data[i+2]}.{data[i+3]}");
                i += rdlen;
            }
        }
        catch { }
        return ips;
    }

    private record ServiceTestResult(bool Success, string Details);

    private static async Task<ServiceTestResult> TestServiceAccessAsync(string serviceName, string domain, string dnsIp, CancellationToken token)
    {
        var resolveResult = await PerformDnsResolveAsync(dnsIp, domain, token);
        if (!resolveResult.Success)
        {
            return new ServiceTestResult(false, $"Не удалось разрешить домен {domain}: {resolveResult.Output}");
        }

        if (resolveResult.Ips.Count == 0)
        {
            return new ServiceTestResult(false, $"В ответе DNS для {domain} не найдено IP-адресов.");
        }

        string firstIp = resolveResult.Ips[0];
        string ipListStr = string.Join(", ", resolveResult.Ips);

        try
        {
            var localIp = GetPhysicalAdapterIP();
            var localEp = localIp is not null ? new IPEndPoint(localIp, 0) : new IPEndPoint(IPAddress.Any, 0);

            using var tcp = new TcpClient(localEp);
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(token);
            cts.CancelAfter(TimeSpan.FromSeconds(2.5));

            await tcp.ConnectAsync(firstIp, 443, cts.Token);
            return new ServiceTestResult(true, $"Успешно! {domain} -> [{ipListStr}]. Подключение к {firstIp}:443 установлено.");
        }
        catch (OperationCanceledException)
        {
            return new ServiceTestResult(false, $"Таймаут подключения (2.5 сек) к {firstIp}:443 ({domain}). IP: [{ipListStr}].");
        }
        catch (Exception ex)
        {
            return new ServiceTestResult(false, $"Ошибка подключения к {firstIp}:443 ({domain}): {ex.Message}. IP: [{ipListStr}].");
        }
    }

    private void ShowResetAllDnsConfirmDialog()
    {
        ShowDialogCard(
            "Сбросить настройки DNS?",
            "Все сетевые адаптеры вернутся на автоматическое получение DNS (DHCP), системный кэш DNS очистится, настройки DoH удалятся.",
            "LucideTriangleAlert",
            DialogTone.Warning,
            "Сбросить",
            async () =>
            {
                AppendLog("Сбрасываю настройки DNS…", "info");
                bool ok = await ApplyFullDnsResetAsync();
                if (!ok) return;
                LoadDnsServers();
                ShowFullDnsResetSuccessNotification();
            });
    }

    private async Task<bool> ApplyFullDnsResetAsync()
    {
        try
        {
            string psCommand =
                "Get-NetIPInterface -AddressFamily IPv4 | ForEach-Object { Set-DnsClientServerAddress -InterfaceIndex $_.InterfaceIndex -ResetServerAddresses -ErrorAction SilentlyContinue }; " +
                "Get-ChildItem 'HKLM:\\SYSTEM\\CurrentControlSet\\Services\\Dnscache\\InterfaceSpecificParameters' -ErrorAction SilentlyContinue | ForEach-Object { Remove-Item -Path \"$($_.PsPath)\\DohInterfaceSettings\" -Recurse -Force -ErrorAction SilentlyContinue }; " +
                "Get-DnsClientDohServerAddress -ErrorAction SilentlyContinue | Remove-DnsClientDohServerAddress -ErrorAction SilentlyContinue; " +
                "Clear-DnsClientCache";

            var psi = new ProcessStartInfo
            {
                FileName = "powershell",
                Arguments = $"-NoProfile -ExecutionPolicy Bypass -Command \"{psCommand}\"",
                CreateNoWindow = true,
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true
            };

            using var process = Process.Start(psi);
            if (process is not null)
            {
                var stdErrTask = process.StandardError.ReadToEndAsync();
                var stdOutTask = process.StandardOutput.ReadToEndAsync();

                await process.WaitForExitAsync();
                var stdErr = await stdErrTask;
                var stdOut = await stdOutTask;

                if (process.ExitCode != 0)
                {
                    Dispatcher.Invoke(() => ShowNotification("Ошибка сброса", $"Не удалось сбросить настройки DNS (код {process.ExitCode}): {stdErr}", true));
                    return false;
                }
                return true;
            }
        }
        catch (Exception ex)
        {
            Dispatcher.Invoke(() => ShowNotification("Ошибка сброса", $"Исключение при сбросе DNS: {ex.Message}", true));
        }
        return false;
    }

    private void ShowFullDnsResetSuccessNotification()
    {
        ShowNotification("Настройки сброшены", "Все настройки DNS успешно возвращены к значениям по умолчанию (DHCP). Системный DNS-кэш очищен.", false);
    }

    private class DragAdorner : Adorner
    {
        private readonly UIElement _child;
        private double _leftOffset;
        private double _topOffset;

        public DragAdorner(UIElement adornedElement, UIElement child)
            : base(adornedElement)
        {
            _child = child;
            AddVisualChild(child);
            IsHitTestVisible = false;
        }

        protected override int VisualChildrenCount => 1;
        protected override Visual GetVisualChild(int index) => _child;

        protected override Size MeasureOverride(Size constraint)
        {
            _child.Measure(constraint);
            return _child.DesiredSize;
        }

        protected override Size ArrangeOverride(Size finalSize)
        {
            _child.Arrange(new Rect(_leftOffset, _topOffset, finalSize.Width, finalSize.Height));
            return finalSize;
        }

        public void UpdatePosition(double left, double top)
        {
            _leftOffset = left;
            _topOffset = top;
            InvalidateArrange();
        }
    }
}

public class BrushAnimation : AnimationTimeline
{
    public Brush? From { get; set; }
    public Brush? To { get; set; }

    public override Type TargetPropertyType => typeof(Brush);

    public override object GetCurrentValue(object defaultOriginValue, object defaultDestinationValue, AnimationClock animationClock)
    {
        if (animationClock == null || animationClock.CurrentProgress == null)
            return Brushes.Transparent;

        var fromBrush = From ?? (defaultOriginValue as Brush) ?? Brushes.Transparent;
        var toBrush = To ?? (defaultDestinationValue as Brush) ?? Brushes.Transparent;

        if (fromBrush is SolidColorBrush fromSolid && toBrush is SolidColorBrush toSolid)
        {
            var colorAnimation = new ColorAnimation(
                fromSolid.Color,
                toSolid.Color,
                Duration);
            colorAnimation.AccelerationRatio = AccelerationRatio;
            colorAnimation.DecelerationRatio = DecelerationRatio;
            colorAnimation.AutoReverse = AutoReverse;
            colorAnimation.RepeatBehavior = RepeatBehavior;

            var currentColor = (Color)colorAnimation.GetCurrentValue(fromSolid.Color, toSolid.Color, animationClock);
            return new SolidColorBrush(currentColor);
        }

        return toBrush;
    }

    protected override Freezable CreateInstanceCore() => new BrushAnimation();
}
