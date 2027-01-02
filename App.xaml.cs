using System;
using System.Diagnostics;
using System.IO;
using System.IO.Pipes;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using Microsoft.Win32;
using NetFix.Services;
using NetFix.Services.Vpn;
using Microsoft.Win32.SafeHandles;

using Application = System.Windows.Application;

namespace NetFix;

public partial class App : Application
{
    private const int MaxAnimationFrameRate = 240;
    private const string MutexName = "Nespamfix_SingleInstance_Mutex";
    private const string PipeName = "Nespamfix_SingleInstance_Pipe";
    private static Mutex? _mutex;
    private static CancellationTokenSource? _pipeCts;
    private CancellationTokenSource? _routeJournalCts;
    private bool _watchingPower;

    protected override void OnStartup(StartupEventArgs e)
    {
        if (string.Equals(Path.GetFileName(Environment.ProcessPath), VpnAppRelay.WorkerFileName, StringComparison.OrdinalIgnoreCase))
        {
            Environment.Exit(e.Args is [VpnAppRelay.WorkerArgument] ? VpnAppRelay.RunWorker() : 2);
            return;
        }

        if (e.Args.FirstOrDefault() is "--netfix-check" or "--netfix-transition")
        {
            Environment.Exit(Task.Run(() => NetFixTransition.RunAsync(e.Args)).GetAwaiter().GetResult());
            return;
        }

        if (e.Args.FirstOrDefault() == UpdateInstaller.WorkerArgument)
        {
            Environment.Exit(UpdateInstaller.RunWorker(e.Args));
            return;
        }

        bool openVpn = e.Args.Contains("--vpn", StringComparer.OrdinalIgnoreCase);
        bool fullCleanup = e.Args.Contains(CleanupService.FullArgument);
        if (fullCleanup || e.Args.Contains(CleanupService.BasicArgument))
        {
            ShutdownMode = ShutdownMode.OnExplicitShutdown;
            CleanUpAndExit(fullCleanup);
            return;
        }

        bool resumeZapret = e.Args.Contains(UpdateInstaller.ResumeZapretArgument);
        bool resumeVpn = e.Args.Contains(UpdateInstaller.ResumeVpnArgument);
        var edition = EditionBridge.Installed();
        _mutex = new Mutex(true, MutexName, out bool isNewInstance);
        if (!isNewInstance && (e.Args.Contains("--restarted") || edition.IsActive))
            isNewInstance = WaitForExistingInstance(8000);
        else if (!isNewInstance && !e.Args.Contains("--autostart") && VpnRuntime.HasBundledVpn)
            isNewInstance = TryTakeOverOlderVersion(out resumeZapret, out resumeVpn);
        if (!isNewInstance)
        {
            if (!e.Args.Contains("--autostart")) SignalExistingInstance(openVpn ? "VPN" : "ACTIVATE");
            Shutdown();
            return;
        }
        // A stale task can itself be the first launch after switching off login.
        // Do not open the window, run services or enter WPF shutdown cleanup.
        if (e.Args is ["--autostart"] && !edition.IsActive &&
            SettingsService.ReadLoginPreference(ClassicAutostart.Profile) == false)
        {
            try
            {
                if (Environment.ProcessPath is { } path)
                    ClassicAutostart.Reconcile(ForkIdentity.AppName, path, ClassicAutostart.Profile);
            }
            catch (Exception ex) { ServiceDebugLog.Write("autostart", $"Не удалось проверить задачу ({ex.GetType().Name})."); }
            _mutex.ReleaseMutex();
            Environment.Exit(0);
            return;
        }
        // Never start the WPF service manager or run its shutdown cleanup while
        // forwarding a launch to Rust. Installer/relay workers were handled above.
        if (edition.IsActive && !e.Args.Any(a => a.StartsWith("--update-cleanup=", StringComparison.Ordinal)) &&
            !EditionStartup.OpenClassic(edition, e.Args, openVpn))
        {
            _mutex.ReleaseMutex();
            Environment.Exit(0);
            return;
        }
        ServiceDebugLog.Write("app", $"Запуск Nespamfix {AppVersion.Display} из «{Environment.ProcessPath}».");
        _ = CleanRelayRulesAfterInterruptedExitAsync();
        _ = UpdateInstaller.CleanupAfterWorkerAsync(e.Args);

        System.Windows.Media.Animation.Timeline.DesiredFrameRateProperty.OverrideMetadata(
            typeof(System.Windows.Media.Animation.Timeline),
            new FrameworkPropertyMetadata { DefaultValue = MaxAnimationFrameRate });

        System.Windows.Controls.ToolTipService.InitialShowDelayProperty.OverrideMetadata(typeof(DependencyObject), new FrameworkPropertyMetadata(300));
        System.Windows.Controls.ToolTipService.BetweenShowDelayProperty.OverrideMetadata(typeof(DependencyObject), new FrameworkPropertyMetadata(0));
        System.Windows.Controls.ToolTipService.ShowDurationProperty.OverrideMetadata(typeof(DependencyObject), new FrameworkPropertyMetadata(15000));

        if (SettingsService.Load().MaxPerformance) Motion.MakeTransitionsInstant();

        var startupSettings = SettingsService.Load();
        if (startupSettings.Theme == NetFix.Services.ThemeService.FollowSystem)
        {
            startupSettings.Theme = NetFix.Services.ThemeService.Resolve(startupSettings.Theme);
            SettingsService.Save(startupSettings);
        }
        NetFix.Services.ThemeService.Apply(startupSettings.Theme);
        if (NetFix.Services.ThemeService.IsLight)
            NetFix.Services.ThemeService.EnableCloseGlyphContrast();
        if (NetFix.Services.ThemeService.IsLight && !startupSettings.MaxPerformance)
            NetFix.Services.ThemeService.EnableCardShadows();

        DispatcherUnhandledException += OnDispatcherUnhandledException;
        TaskScheduler.UnobservedTaskException += OnUnobservedTaskException;

        base.OnStartup(e);
        try
        {
            SystemEvents.PowerModeChanged += OnPowerModeChanged;
            _watchingPower = true;
        }
        catch (Exception ex) when (ex is InvalidOperationException or ExternalException)
        {
            ServiceDebugLog.Write("vpn", $"События питания Windows недоступны ({ex.GetType().Name}).");
        }
        StartPipeServer();
        var main = new MainWindow();
        if (openVpn && SettingsService.IsOnboarded)
            main.Loaded += (_, _) => main.Dispatcher.BeginInvoke(main.ShowVpnWindow);
        if (SettingsService.IsOnboarded)
            main.Loaded += ResumeServices;
        MainWindow = main;
        main.Show();
        _routeJournalCts = new CancellationTokenSource();
        var journalToken = _routeJournalCts.Token;
        _ = Task.Run(() => ServiceRouteJournal.RunAsync(journalToken));
        _ = Task.Run(() => ServiceRouteLog.DrainAsync(journalToken));

        async void ResumeServices(object sender, RoutedEventArgs args)
        {
            main.Loaded -= ResumeServices;
            await main.ResumeUpgradedServicesAsync(resumeZapret, resumeVpn);
        }
    }

    private static async Task CleanRelayRulesAfterInterruptedExitAsync()
    {
        try { await VpnAppRelay.CleanupStaleAsync(CancellationToken.None).ConfigureAwait(false); }
        catch (Exception e) { ServiceDebugLog.Write("vpn", $"Не удалось проверить правила маршрутизации прошлого запуска ({e.GetType().Name})."); }
    }

    private void OnDispatcherUnhandledException(object sender, System.Windows.Threading.DispatcherUnhandledExceptionEventArgs e)
    {
        ServiceDebugLog.Write("crash", $"Необработанная ошибка: {e.Exception}");
        e.Handled = true;
        if (MainWindow is null)
        {
            Shutdown(-1);
            return;
        }
        try
        {
            if (MainWindow is MainWindow main)
                main.ReportAction($"Произошла ошибка: {e.Exception.Message}. Nespamfix продолжает работу, подробности в журнале работы.", "error");
        }
        catch (Exception reportError)
        {
            ServiceDebugLog.Write("crash", $"Ошибку не удалось показать: {reportError.Message}");
        }
    }

    private static void OnUnobservedTaskException(object? sender, UnobservedTaskExceptionEventArgs e)
    {
        ServiceDebugLog.Write("crash", $"Ошибка в фоновой задаче: {e.Exception}");
        e.SetObserved();
    }

    private async void CleanUpAndExit(bool full)
    {
        try
        {
            await CleanupService.RunAsync(full);
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("cleanup", $"Очистка прервалась: {ex.Message}");
        }
        finally
        {
            Shutdown();
        }
    }

    private static void SignalExistingInstance(string command)
    {
        try
        {
            using var client = new NamedPipeClientStream(".", PipeName, PipeDirection.Out);
            client.Connect(500);
            using var writer = new StreamWriter(client);
            writer.WriteLine(command);
            writer.Flush();
        }
        catch
        {
        }
    }

    private static bool WaitForExistingInstance(int timeout)
    {
        try { return _mutex?.WaitOne(timeout) == true; }
        catch (AbandonedMutexException) { return true; }
    }

    private static bool TryTakeOverOlderVersion(out bool resumeZapret, out bool resumeVpn)
    {
        resumeZapret = false;
        resumeVpn = false;
        try
        {
            using var client = new NamedPipeClientStream(".", PipeName, PipeDirection.Out, PipeOptions.CurrentUserOnly);
            client.Connect(750);
            if (!GetNamedPipeServerProcessId(client.SafePipeHandle, out uint pid)) return false;
            using var previous = Process.GetProcessById((int)pid);
            if (!TryReadPeerVersion(previous, out var previousVersion) ||
                !AppVersion.ReleaseVersion.TryParse(AppVersion.Current, out var current) ||
                (previousVersion.CompareTo(current) >= 0 && !(previousVersion.IsLegacyPreview && current.Candidate is null)))
                return false;

            resumeZapret = ZapretServiceController.IsOwnServiceRegistered() && ZapretServiceController.IsWinwsRunning();
            resumeVpn = VpnRuntime.HasActiveTun;
            ServiceDebugLog.Write("app", $"Передаю управление от Nespamfix {previousVersion} к {current}.");

            if (previousVersion.SupportsHandoff)
            {
                using var writer = new StreamWriter(client, leaveOpen: true);
                writer.WriteLine("REPLACE");
                writer.Flush();
            }
            else
            {
                // Earlier releases expose only activation on the pipe. Closing this exact process
                // also closes its Xray job and the control pipe of its VPN filter.
                previous.Kill();
            }
            client.Close();
            if (WaitForExistingInstance(8000)) return true;
            ServiceDebugLog.Write("app", "Предыдущий Nespamfix ещё не завершил работу.");
        }
        catch (Exception ex) when (ex is IOException or TimeoutException or UnauthorizedAccessException or
                                   InvalidOperationException or ArgumentException or System.ComponentModel.Win32Exception)
        {
            ServiceDebugLog.Write("app", $"Не удалось передать управление предыдущим экземпляром ({ex.GetType().Name}).");
        }
        resumeZapret = false;
        resumeVpn = false;
        return false;
    }

    private static bool TryReadPeerVersion(Process process, out AppVersion.ReleaseVersion version)
    {
        version = default;
        using var current = Process.GetCurrentProcess();
        return process.Id != current.Id && process.SessionId == current.SessionId &&
               TryReadPackagedVersion(process.MainModule?.FileName, out version);
    }

    internal static bool TryReadPackagedVersion(string? file, out AppVersion.ReleaseVersion version)
    {
        version = default;
        if (file is null || !File.Exists(file) ||
            !Path.GetFileName(file).Equals("Nespamfix.exe", StringComparison.OrdinalIgnoreCase)) return false;
        var metadata = FileVersionInfo.GetVersionInfo(file);
        return metadata is { ProductName: "Nespamfix", OriginalFilename: "Nespamfix.dll", ProductVersion: { } product } &&
               AppVersion.ReleaseVersion.TryParse(product.Split('+', 2)[0], out version);
    }

    private static void StartPipeServer()
    {
        _pipeCts = new CancellationTokenSource();
        Task.Run(async () =>
        {
            while (!_pipeCts.Token.IsCancellationRequested)
            {
                try
                {
                    using var server = new NamedPipeServerStream(PipeName, PipeDirection.In, 1, PipeTransmissionMode.Byte,
                        PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
                    await server.WaitForConnectionAsync(_pipeCts.Token);
                    using var reader = new StreamReader(server);
                    var line = await reader.ReadLineAsync(_pipeCts.Token);
                    bool replace = false;
                    if (line == "REPLACE" && GetNamedPipeClientProcessId(server.SafePipeHandle, out uint pid))
                    {
                        using var next = Process.GetProcessById((int)pid);
                        replace = TryReadPeerVersion(next, out var nextVersion) &&
                                  AppVersion.ReleaseVersion.TryParse(AppVersion.Current, out var current) &&
                                  nextVersion.CompareTo(current) > 0;
                    }
                    if (replace || line is "ACTIVATE" or "VPN")
                    {
                        Current?.Dispatcher.BeginInvoke(() =>
                        {
                            if (Current.MainWindow is MainWindow main)
                            {
                                if (replace) main.ForceExit();
                                else
                                {
                                    main.ShowFromTray();
                                    if (line == "VPN") main.ShowVpnWindow();
                                }
                            }
                        });
                    }
                }
                catch (OperationCanceledException)
                {
                    break;
                }
                catch
                {
                    await Task.Delay(100);
                }
            }
        });
    }

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetNamedPipeServerProcessId(SafePipeHandle pipe, out uint pid);

    [DllImport("kernel32.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetNamedPipeClientProcessId(SafePipeHandle pipe, out uint pid);

    protected override void OnExit(ExitEventArgs e)
    {
        if (_watchingPower) SystemEvents.PowerModeChanged -= OnPowerModeChanged;
        _routeJournalCts?.Cancel();
        _routeJournalCts?.Dispose();
        Services.Vpn.VpnRuntime.Instance.Shutdown();
        _pipeCts?.Cancel();
        try { _mutex?.ReleaseMutex(); } catch { }
        base.OnExit(e);
    }

    private static void OnPowerModeChanged(object sender, PowerModeChangedEventArgs e) =>
        VpnRuntime.Instance.OnPowerModeChanged(e.Mode);
}
