using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.Win32;

namespace NetFix.Services.Vpn;

internal sealed class VpnRuntime
{
    private const string BundledVersion = "26.11.9";
    private static readonly Version BundledCoreVersion = Version.Parse(BundledVersion);
    private const string AdapterName = "Nespamfix VPN";
    private const string AssetName = "Xray-windows-64.zip";
    private static readonly string Folder = Path.Combine(ForkIdentity.DataRoot, "Vpn");
    private static readonly string Cores = Path.Combine(Folder, "cores");
    private static readonly string VersionFile = Path.Combine(Cores, "current");
    private static readonly string PreviousFile = Path.Combine(Cores, "previous");
    private static readonly string Guard = Path.Combine(AppContext.BaseDirectory, "Vpn", "NespamfixVpnGuard.exe");
    private static readonly string BundledCore = Path.Combine(AppContext.BaseDirectory, "Vpn", "Xray", "xray.exe");
    private const int WakeGraceMilliseconds = 12_000;
    private const int WakeRecoveryMilliseconds = 90_000;
    private readonly SemaphoreSlim _operation = new(1, 1);
    private readonly CancellationTokenSource _shutdown = new();
    private volatile PowerState _power = new(false, 0, 0);
    private volatile bool _isRecovering;
    private Process? _core;
    private Process? _permit;
    private EngineJob? _coreJob;
    private CancellationTokenSource? _health;
    private long _connectionLatency = -1;
    private CancellationTokenSource? _descendantWatch;
    private ConnectionPolicy? _connection;
    private VpnRoutingUpdate? _routingUpdate;
    private string? _probeUplink;

    private sealed record PowerState(bool Suspended, long ProbeAfter, long RecoverUntil);

    private sealed class ConnectionPolicy(VpnOptions options, string corePath, string[] applications, VpnProcessTree? processTree, string[] paths)
    {
        public VpnOptions Options { get; } = options;
        public string CorePath { get; } = corePath;
        public string[] Applications { get; } = applications;
        public VpnProcessTree? ProcessTree { get; } = processTree;
        public string[] Paths { get; set; } = paths;
        public VpnObservedRoutes Routes { get; } = new();
        public string Mode => Options.AppMode switch
        {
            VpnAppMode.OnlySelected => "only",
            VpnAppMode.ExceptSelected => "except",
            _ => "all",
        };
    }

    public static VpnRuntime Instance { get; } = new();
    internal static bool HasBundledVpn => File.Exists(Guard) && File.Exists(BundledCore) &&
        File.Exists(Path.Combine(Path.GetDirectoryName(BundledCore)!, "wintun.dll"));
    internal static bool HasActiveTun => FindTun() is not null;
    public bool IsConnected => ConnectedServer is not null && _core is { HasExited: false } && _permit is { HasExited: false };
    internal bool IsRecovering => _isRecovering;
    public string? ConnectedServer { get; private set; }
    public VpnAppMode? ConnectedAppMode { get; private set; }
    public long? ConnectionLatencyMs => Interlocked.Read(ref _connectionLatency) is var delay && delay >= 0 ? delay : null;
    public string CoreVersion => ReadVersion(VersionFile) ?? BundledVersion;
    internal string CurrentCorePath => FindCore(ReadVersion(VersionFile));
    internal string ProbeCorePath => _connection?.CorePath ?? CurrentCorePath;
    internal int? ActiveCorePid => IsConnected ? _core?.Id : null;
    internal string? FindConnectedProbeUplink() => VpnRouteConflict.FindProbeUplink(_probeUplink);
    internal Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> ReadObservedRoutes() =>
        _connection?.Routes.Snapshot() ?? [];
    internal bool IsExcludedApplication(string executable, string processName)
    {
        var connection = _connection;
        if (connection?.Options.AppMode != VpnAppMode.ExceptSelected) return false;
        string name = string.IsNullOrEmpty(executable) ? processName + ".exe" : Path.GetFileName(executable);
        return connection.Applications.Contains(name, StringComparer.OrdinalIgnoreCase) ||
               connection.Paths.Contains(executable, StringComparer.OrdinalIgnoreCase);
    }

    internal bool IsTunnelDns(string remote, int port) =>
        port == 53 && _connection is { } connection &&
        VpnProfiles.TunnelDnsAddresses(connection.Options.DnsProvider).Contains(remote, StringComparer.OrdinalIgnoreCase);
    public event Action<string>? StatusChanged;
    public event Action? LatencyChanged;

    public async Task ConnectAsync(VpnOptions options, CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try { await ConnectLockedAsync(options, token); }
        finally { _operation.Release(); }
    }

    private async Task ConnectLockedAsync(VpnOptions options, CancellationToken token)
    {
        token.ThrowIfCancellationRequested();
        string mode = options.AppMode switch
        {
            VpnAppMode.OnlySelected => "только выбранные приложения",
            VpnAppMode.ExceptSelected => "все, кроме выбранных приложений",
            _ => "все приложения",
        };
        ServiceDebugLog.Write("vpn", $"Включение VPN через TUN, режим: {mode}.");
        bool releaseOnFailure = false;
        try
        {
            await StopProcessesAsync();
            if (!File.Exists(Guard))
                throw new InvalidOperationException("В этой папке нет компонента VPN. Запустите Nespamfix.exe из полностью распакованного архива релиза.");
            if (VpnRouteConflict.FindActiveIpv4Vpn(AdapterName) is { } anotherVpn)
            {
                ServiceDebugLog.Write("vpn", "У другого VPN уже есть маршрут IPv4 по умолчанию.");
                throw new InvalidOperationException($"Адаптер «{anotherVpn}» уже занял маршрут VPN. Отключите TUN в другом клиенте и повторите подключение.");
            }

            bool preserveBlock = options.KillSwitchEnabled && await IsKillSwitchArmedAsync(token);
            releaseOnFailure = !preserveBlock;
            var coreVersion = ReadVersion(VersionFile);
            try
            {
                await ConnectWithCoreAsync(FindCore(coreVersion), options, preserveBlock, token);
            }
            catch (Exception ex) when (coreVersion is not null && ex is not OperationCanceledException)
            {
                await StopProcessesAsync();
                var previous = ReadVersion(PreviousFile);
                if (previous is null)
                    File.Delete(VersionFile);
                else
                    WriteTextAtomically(VersionFile, previous);
                File.Delete(PreviousFile);
                StatusChanged?.Invoke("Возвращаю предыдущее ядро Xray");
                await ConnectWithCoreAsync(FindCore(previous), options, preserveBlock, token);
            }
            ConnectedServer = options.ActiveServer;
            ConnectedAppMode = options.AppMode;
            _health = new CancellationTokenSource();
            _ = MonitorAsync(_core!, _permit!, _probePort, options.AppMode == VpnAppMode.All, _health.Token);
            if (_connection is { ProcessTree: not null } connection)
            {
                _descendantWatch = new CancellationTokenSource();
                _ = TrackDescendantsAsync(connection, _descendantWatch.Token);
            }
            ServiceDebugLog.Write("vpn", $"VPN подключён, Xray {CoreVersion}, киллсвитч {(options.KillSwitchEnabled ? "активен" : "выключен")}.");
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("vpn", $"Подключение завершилось ошибкой ({ex.GetType().Name}).");
            try { await StopProcessesAsync(); }
            finally
            {
                if (releaseOnFailure) await ReleaseProtectionAsync();
            }
            throw;
        }
    }

    private int _probePort;

    private async Task ConnectWithCoreAsync(string corePath, VpnOptions options, bool preserveBlock, CancellationToken token)
    {
        if (!File.Exists(corePath) || !File.Exists(Guard))
            throw new InvalidOperationException("В сборке отсутствуют Xray или сетевой фильтр.");
        Directory.CreateDirectory(Folder);
        var configPath = Path.Combine(Folder, $"xray-{Guid.NewGuid():N}.json");
        var stage = Stopwatch.StartNew();
        try
        {
            if (FindTun() is not null)
                throw new InvalidOperationException("Адаптер Nespamfix уже активен. Завершите предыдущий запуск VPN.");
            if (!preserveBlock)
                await RunCheckedAsync(Guard, ["disarm"], "Не удалось снять блокировку перед подключением", token);
            _probeUplink = VpnRouteConflict.FindProbeUplink();
            _probePort = PickLoopbackPort();
            StatusChanged?.Invoke("Подготовка маршрутов…");
            var assets = await VpnGeoAssets.PrepareAsync(VpnProfiles.RoutingFor(options), corePath, token);
            ServiceDebugLog.Write("vpn", $"Подготовка правил маршрутизации заняла {stage.ElapsedMilliseconds} мс.");
            stage.Restart();
            var applications = VpnProfiles.AppNames(options.Applications);
            VpnProcessTree? tracker = options.AppMode == VpnAppMode.All || applications.Length == 0 ? null : new(applications);
            var descendants = tracker is null ? [] : await Task.Run(tracker.ReadDescendantPaths, token);
            var connection = _connection = new ConnectionPolicy(options, corePath, applications, tracker, descendants);
            var document = VpnProfiles.BuildConfig(options, _probePort, useTun: true, descendants);
            if (tracker is not null)
            {
                _routingUpdate = VpnRoutingUpdate.Create(corePath, assets);
                _routingUpdate.Configure(document);
            }
            await File.WriteAllTextAsync(configPath, document.ToJsonString(), token);
            await RunCheckedAsync(corePath, ["run", "-test", "-config", configPath],
                "Xray отклонил конфигурацию", token, assets);
            if (preserveBlock)
                await ArmAsync(connection, descendants, token);
            ServiceDebugLog.Write("vpn", $"Проверка конфигурации и подготовка фильтров заняли {stage.ElapsedMilliseconds} мс.");
            stage.Restart();
            StatusChanged?.Invoke("Запуск туннеля…");

            var startInfo = StartInfo(corePath, ["run", "-config", configPath]);
            _routingUpdate?.ConfigureProcess(startInfo);
            if (assets is not null) startInfo.Environment["XRAY_LOCATION_ASSET"] = assets;
            _coreJob = new EngineJob();
            _core = Process.Start(startInfo) ?? throw new InvalidOperationException("Xray не запустился.");
            _coreJob.Attach(_core);
            string? startupFailure = null;
            void ReadStartupFailure(string? line)
            {
                if (DescribeCoreStartupError(line) is { } message)
                    Interlocked.CompareExchange(ref startupFailure, message, null);
            }
            _core.OutputDataReceived += (_, e) =>
            {
                if (e.Data is { } line) connection.Routes.Record(line);
                ReadStartupFailure(e.Data);
                LogCoreDiagnostic(e.Data);
            };
            _core.ErrorDataReceived += (_, e) =>
            {
                ReadStartupFailure(e.Data);
                LogCoreDiagnostic(e.Data);
            };
            _core.BeginOutputReadLine();
            _core.BeginErrorReadLine();
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
            timeout.CancelAfter(TimeSpan.FromSeconds(25));
            int interfaceIndex;
            try
            {
                while (true)
                {
                    if (_core.HasExited)
                    {
                        await _core.WaitForExitAsync(timeout.Token);
                        var detail = VpnRouteConflict.FindActiveIpv4Vpn(AdapterName) is { } competingAdapter
                            ? $"Маршрут VPN занят адаптером «{competingAdapter}». Отключите TUN в другом клиенте."
                            : Volatile.Read(ref startupFailure) ?? "Xray завершился до запуска туннеля.";
                        string error = $"{detail} Код Xray: {_core.ExitCode}.";
                        ServiceDebugLog.Write("vpn", error);
                        throw new InvalidOperationException(error);
                    }
                    if (FindTun() is int index && !VpnRouteConflict.RoutesBypassAdapter(index))
                    {
                        interfaceIndex = index;
                        break;
                    }
                    await Task.Delay(150, timeout.Token);
                }
            }
            catch (OperationCanceledException) when (!token.IsCancellationRequested && FindTun() is not null)
            { throw new IOException("Windows создала адаптер, но не направила трафик через TUN."); }
            ServiceDebugLog.Write("vpn", $"Адаптер VPN поднялся за {stage.ElapsedMilliseconds} мс.");
            var permitInfo = StartInfo(Guard,
                ["permit", interfaceIndex.ToString(CultureInfo.InvariantCulture), _core.Id.ToString(CultureInfo.InvariantCulture),
                 .. (options.KillSwitchEnabled && connection.Mode == "except" && applications.Length > 0 ? new[] { "except-dns" } : [])]);
            permitInfo.RedirectStandardInput = true;
            _permit = Process.Start(permitInfo) ?? throw new InvalidOperationException("Не удалось открыть интерфейс VPN.");
            if (await _permit.StandardOutput.ReadLineAsync(timeout.Token) != "OK")
                throw new InvalidOperationException("Windows не подтвердила настройку фильтров VPN.");

            stage.Restart();
            StatusChanged?.Invoke("Проверка через VPN…");
            using (var probeTimeout = CancellationTokenSource.CreateLinkedTokenSource(timeout.Token))
            {
                probeTimeout.CancelAfter(TimeSpan.FromSeconds(15));
                var proxy = LogStartupProbeAsync("SOCKS Xray", VpnProxyProbe.CheckAsync(_probePort, null, probeTimeout.Token));
                var windows = options.AppMode == VpnAppMode.All
                    ? LogStartupProbeAsync("HTTPS из Windows", VpnProxyProbe.CheckWindowsTrafficAsync(probeTimeout.Token,
                        (site, error) => ServiceDebugLog.Write("vpn", $"Windows HTTPS ({site}): {error}."))) : null;
                if (windows is not null)
                {
                    var first = await Task.WhenAny(proxy, windows);
                    if (await first is null) await probeTimeout.CancelAsync();
                    await Task.WhenAll(proxy, windows);
                    if (first == windows && await windows is null)
                        throw new IOException("Windows не получила ответ через TUN. Подробности в журнале VPN.");
                }
                var result = await proxy;
                if (result is not { } check)
                    throw new IOException("TUN запустился, но Xray не получил HTTPS-ответ через него. Подробности в журнале VPN.");
                if (windows is not null && await windows is null)
                    throw new IOException("Сервер VPN ответил, но Windows не смогла отправить HTTPS-трафик через TUN.");

                SetConnectionLatency(check.Milliseconds);
                ServiceDebugLog.Write("vpn", $"Проверка через VPN завершилась за {stage.ElapsedMilliseconds} мс ({check.Site}).");
            }

            if (options.KillSwitchEnabled && !preserveBlock)
                await ArmAsync(connection, descendants, timeout.Token);

            async Task<VpnProxyProbe.Result?> LogStartupProbeAsync(string label, Task<VpnProxyProbe.Result?> probe)
            {
                var result = await ReadProbeAsync(probe, token);
                string outcome = result is { } success ? $"ответ от {success.Site}" : "ответа нет";
                ServiceDebugLog.Write("vpn", $"{label}: {outcome}, {stage.ElapsedMilliseconds} мс.");
                return result;
            }
        }
        finally { File.Delete(configPath); }
    }

    public async Task DisconnectAsync(bool release, CancellationToken token = default)
    {
        await _operation.WaitAsync(token);
        try
        {
            bool hadVpnSession = _core is not null;
            try { await StopProcessesAsync(); }
            finally
            {
                if (release) await ReleaseProtectionAsync();
            }
            if (hadVpnSession) ServiceDebugLog.Write("vpn", "VPN выключен.");
            if (release) ServiceDebugLog.Write("vpn", "Текущая блокировка киллсвитча снята.");
        }
        finally { _operation.Release(); }
    }

    public async Task SetKillSwitchPreferenceAsync(bool enabled, CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try
        {
            // While connected the preference belongs to the next connection.
            if (IsConnected || enabled) return;
            try { await StopProcessesAsync(); }
            finally { await ReleaseProtectionAsync(); }
        }
        finally { _operation.Release(); }
    }

    private static Task ReleaseProtectionAsync() =>
        RunCheckedAsync(Guard, ["release"], "Не удалось снять блокировку", CancellationToken.None);

    public bool HasDeferredSettings(VpnOptions options)
    {
        if (!IsConnected || _connection is not { Options: var running } || ReferenceEquals(running, options)) return false;
        if (running.KillSwitchEnabled != options.KillSwitchEnabled || running.ActiveServer != options.ActiveServer) return true;
        try
        {
            return !JsonNode.DeepEquals(VpnProfiles.BuildConfig(running, _probePort, useTun: true),
                VpnProfiles.BuildConfig(options, _probePort, useTun: true));
        }
        catch (InvalidDataException) { return true; }
    }

    private async Task StopProcessesAsync(bool keepDescendantWatch = false)
    {
        ConnectedServer = null;
        ConnectedAppMode = null;
        SetConnectionLatency(-1);
        if (!keepDescendantWatch)
        {
            _descendantWatch?.Cancel();
            _descendantWatch?.Dispose();
            _descendantWatch = null;
            _connection = null;
        }
        _health?.Cancel();
        _health?.Dispose();
        _health = null;
        if (_permit is { } permit)
        {
            _permit = null;
            using (permit)
            {
                if (!permit.HasExited)
                {
                    permit.StandardInput.Close();
                    using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(3));
                    try { await permit.WaitForExitAsync(timeout.Token); }
                    catch (OperationCanceledException)
                    {
                        if (!permit.HasExited) permit.Kill();
                        await permit.WaitForExitAsync();
                    }
                }
            }
        }
        if (_core is not { } core)
        {
            _coreJob?.Dispose();
            _coreJob = null;
            _routingUpdate?.Dispose();
            _routingUpdate = null;
            return;
        }
        _core = null;
        using (core)
        {
            try
            {
                if (!core.HasExited)
                {
                    core.Kill(entireProcessTree: true);
                    await core.WaitForExitAsync();
                }
            }
            finally
            {
                _coreJob?.Dispose();
                _coreJob = null;
                _routingUpdate?.Dispose();
                _routingUpdate = null;
            }
        }
    }

    public void Shutdown()
    {
        _shutdown.Cancel();
        _health?.Cancel();
        _descendantWatch?.Cancel();
        _coreJob?.Dispose();
    }

    internal void OnPowerModeChanged(PowerModes mode)
    {
        if (mode == PowerModes.Suspend)
        {
            _power = new(true, 0, 0);
            if (_health is not null)
                ServiceDebugLog.Write("vpn", "Windows переходит в сон. Проверки VPN приостановлены.");
        }
        else if (mode == PowerModes.Resume)
        {
            long now = Environment.TickCount64;
            // Windows can notify both automatic wake and later user activity.
            if (!_power.Suspended && now < _power.RecoverUntil) return;
            _power = new(false, now + WakeGraceMilliseconds, now + WakeRecoveryMilliseconds);
            if (_health is not null)
                ServiceDebugLog.Write("vpn", "Windows пробудилась. Жду восстановления сети перед проверкой VPN.");
        }
    }

    private static async Task<VpnProxyProbe.Result?> ReadProbeAsync(Task<VpnProxyProbe.Result?> probe, CancellationToken token)
    {
        try { return await probe; }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return null; }
    }

    private async Task MonitorAsync(Process core, Process permit, int port, bool checkWindows, CancellationToken token)
    {
        const int maxFailedProbes = 3;
        int failedProbes = 0;
        int failedWindowsProbes = 0;
        bool windowsUnreachable = false;
        var initialPower = _power;
        var power = initialPower;
        bool CanRestoreAfterWake() =>
            !ReferenceEquals(power, initialPower) && Environment.TickCount64 < power.RecoverUntil;
        while (!token.IsCancellationRequested)
        {
            try
            {
                await Task.Delay(TimeSpan.FromSeconds(5), token);
                var latest = _power;
                if (!ReferenceEquals(power, latest))
                {
                    power = latest;
                    failedProbes = failedWindowsProbes = 0;
                    windowsUnreachable = false;
                }
                if (power.Suspended || Environment.TickCount64 < power.ProbeAfter) continue;
                if (core.HasExited || permit.HasExited)
                    throw new InvalidOperationException("VPN завершил работу");
                using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
                timeout.CancelAfter(TimeSpan.FromSeconds(8));
                if (_connection?.Options.KillSwitchEnabled == true)
                    await RunCheckedAsync(Guard, ["status"], "Фильтры киллсвитча недоступны", timeout.Token);
                var proxy = ReadProbeAsync(VpnProxyProbe.CheckAsync(port, null, timeout.Token), token);
                var windows = checkWindows ? ReadProbeAsync(VpnProxyProbe.CheckWindowsTrafficAsync(timeout.Token), token) : null;
                var check = await proxy;
                bool windowsAnswered = windows is null || await windows is not null;
                if (token.IsCancellationRequested || !ReferenceEquals(_core, core)) return;
                if (!ReferenceEquals(power, _power)) continue;
                if (check is { } success)
                {
                    failedProbes = 0;
                    if (windowsAnswered)
                    {
                        failedWindowsProbes = 0;
                        if (windowsUnreachable)
                        {
                            windowsUnreachable = false;
                            StatusChanged?.Invoke("Доступ через туннель восстановлен.");
                            ServiceDebugLog.Write("vpn", "HTTPS из Windows через туннель восстановился.");
                        }
                        SetConnectionLatency(success.Milliseconds);
                    }
                    else if (!windowsUnreachable && ++failedWindowsProbes == maxFailedProbes)
                    {
                        if (CanRestoreAfterWake())
                            throw new IOException("Маршрут через TUN не восстановился после сна.");
                        windowsUnreachable = true;
                        SetConnectionLatency(-1);
                        StatusChanged?.Invoke("Xray отвечает, но сайты через туннель Windows не открываются.");
                        ServiceDebugLog.Write("vpn", "SOCKS Xray отвечает, HTTPS из Windows через туннель не отвечает три проверки подряд.");
                    }
                }
                else
                {
                    SetConnectionLatency(-1);
                    ServiceDebugLog.Write("vpn", $"Контрольный HTTPS-запрос не прошёл ({++failedProbes} из {maxFailedProbes}).");
                    if (failedProbes >= maxFailedProbes)
                        throw new IOException("VPN перестал отвечать на контрольные запросы.");
                }
            }
            catch (Exception) when (token.IsCancellationRequested) { return; }
            catch (Exception)
            {
                await _operation.WaitAsync();
                try
                {
                    if (token.IsCancellationRequested || !ReferenceEquals(_core, core)) return;
                    if (!ReferenceEquals(power, _power)) continue;
                    if (CanRestoreAfterWake() && _connection is { } connection)
                    {
                        await RestoreAfterWakeLockedAsync(connection.Options);
                        return;
                    }
                    bool armed = _connection?.Options.KillSwitchEnabled == true;
                    await StopProcessesAsync(keepDescendantWatch: armed);
                    StatusChanged?.Invoke("Подключение VPN потеряно.");
                    ServiceDebugLog.Write("vpn", armed ? "Подключение VPN потеряно. Киллсвитч оставлен активным."
                        : "Подключение VPN потеряно. Киллсвитч был выключен.");
                    return;
                }
                finally { _operation.Release(); }
            }
        }
    }

    private async Task RestoreAfterWakeLockedAsync(VpnOptions options)
    {
        const string starting = "Восстанавливаю VPN после сна…";
        string outcome = "VPN восстановлен после сна.";
        _isRecovering = true;
        try
        {
            ServiceDebugLog.Write("vpn", starting);
            StatusChanged?.Invoke(starting);
            await ConnectLockedAsync(options, _shutdown.Token);
        }
        catch (Exception) when (!_shutdown.IsCancellationRequested)
        {
            outcome = "Не удалось восстановить VPN после сна.";
        }
        catch (Exception) when (_shutdown.IsCancellationRequested) { return; }
        finally { _isRecovering = false; }
        ServiceDebugLog.Write("vpn", outcome);
        StatusChanged?.Invoke(outcome);
    }

    private async Task TrackDescendantsAsync(ConnectionPolicy connection, CancellationToken token)
    {
        bool updateFailed = false;
        using var timer = new PeriodicTimer(TimeSpan.FromMilliseconds(750));
        try
        {
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                try
                {
                    var paths = connection.ProcessTree!.ReadDescendantPaths();
                    await _operation.WaitAsync(token).ConfigureAwait(false);
                    try
                    {
                        if (!ReferenceEquals(_connection, connection)) return;
                        if (!updateFailed && connection.Paths.SequenceEqual(paths, StringComparer.OrdinalIgnoreCase)) continue;
                        bool useGuard = connection.Options.KillSwitchEnabled;
                        if (useGuard && _routingUpdate is not null)
                        {
                            // Tighten the Windows policy before changing Xray routing. Relax only after Xray accepted it.
                            var conservative = connection.Mode == "only"
                                ? connection.Paths.Union(paths, StringComparer.OrdinalIgnoreCase)
                                : connection.Paths.Intersect(paths, StringComparer.OrdinalIgnoreCase);
                            await ArmAsync(connection, conservative.ToArray(), token).ConfigureAwait(false);
                        }
                        if (_routingUpdate is not null)
                        {
                            var routing = VpnProfiles.BuildConfig(connection.Options, _probePort, useTun: true, paths)["routing"]!;
                            await _routingUpdate.ReplaceAsync(routing, token).ConfigureAwait(false);
                        }
                        if (useGuard) await ArmAsync(connection, paths, token).ConfigureAwait(false);
                        connection.Paths = paths;
                        updateFailed = false;
                        ServiceDebugLog.Write("vpn", $"Обновлены правила дочерних процессов: {paths.Length}.");
                    }
                    finally { _operation.Release(); }
                }
                catch (Exception ex) when (!token.IsCancellationRequested)
                {
                    if (!updateFailed)
                        ServiceDebugLog.Write("vpn", $"Не удалось обновить правила дочерних процессов ({ex.GetType().Name}). Повторяю проверку.");
                    updateFailed = true;
                }
            }
        }
        catch (Exception) when (token.IsCancellationRequested) { }
    }

    private static Task ArmAsync(ConnectionPolicy connection, string[] paths, CancellationToken token) =>
        RunCheckedAsync(Guard, ["arm", connection.Mode, connection.CorePath, Environment.ProcessPath!,
            .. connection.Applications, .. paths.SelectMany(path => new[] { "--path", path })],
            "Не удалось обновить фильтры киллсвитча", token);

    public async Task<string> UpdateAsync(CancellationToken token)
    {
        await _operation.WaitAsync(token);
        string? download = null;
        string? staging = null;
        try
        {
            if (_core is { HasExited: false })
                throw new InvalidOperationException("Отключите VPN перед установкой нового ядра.");
            using var http = new HttpClient { Timeout = TimeSpan.FromMinutes(2) };
            http.DefaultRequestHeaders.UserAgent.ParseAdd("Nespamfix/1.2.1");
            string json = await http.GetStringAsync("https://api.github.com/repos/XTLS/Xray-core/releases/latest", token);
            using var release = JsonDocument.Parse(json);
            var root = release.RootElement;
            string version = root.GetProperty("tag_name").GetString()?.TrimStart('v') ?? "";
            if (!TryVersion(version, out var latest) || root.GetProperty("prerelease").GetBoolean())
                throw new InvalidDataException("GitHub вернул неподходящую версию Xray.");
            if (TryVersion(CoreVersion, out var current) && latest <= current) return $"Xray {CoreVersion} уже актуален.";

            var asset = root.GetProperty("assets").EnumerateArray()
                .FirstOrDefault(item => item.GetProperty("name").GetString() == AssetName);
            if (asset.ValueKind == JsonValueKind.Undefined ||
                !asset.TryGetProperty("digest", out var checksum) ||
                checksum.GetString() is not { } digest || !Regex.IsMatch(digest, "^sha256:[0-9a-fA-F]{64}$"))
                throw new InvalidDataException("В официальном релизе отсутствует SHA-256 архива Windows.");

            Directory.CreateDirectory(Cores);
            download = Path.Combine(Cores, $"{Guid.NewGuid():N}.zip");
            using (var response = await http.GetAsync(
                $"https://github.com/XTLS/Xray-core/releases/download/v{version}/{AssetName}",
                HttpCompletionOption.ResponseHeadersRead, token))
            {
                response.EnsureSuccessStatusCode();
                await using var input = await response.Content.ReadAsStreamAsync(token);
                await using var destination = File.Create(download);
                int count;
                byte[] buffer = new byte[81920];
                while ((count = await input.ReadAsync(buffer, token)) > 0)
                {
                    if (destination.Length + count > 128 * 1024 * 1024)
                        throw new InvalidDataException("Архив Xray слишком велик.");
                    await destination.WriteAsync(buffer.AsMemory(0, count), token);
                }
            }
            await using (var stream = File.OpenRead(download))
            {
                if (!Convert.ToHexString(await SHA256.HashDataAsync(stream, token))
                    .Equals(digest[7..], StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("SHA-256 архива Xray не совпадает.");
            }

            staging = Path.Combine(Cores, $"{Guid.NewGuid():N}.staging");
            Directory.CreateDirectory(staging);
            using (var archive = ZipFile.OpenRead(download))
            {
                string[] files = ["xray.exe", "wintun.dll", "geosite.dat", "geoip.dat", "LICENSE", "LICENSE-Wintun"];
                foreach (var file in files)
                {
                    var entry = archive.GetEntry(file) ?? throw new InvalidDataException($"В архиве отсутствует {file}.");
                    if (entry.Length > 128 * 1024 * 1024) throw new InvalidDataException($"Слишком большой файл {file}.");
                    entry.ExtractToFile(Path.Combine(staging, file));
                }
            }
            var destinationPath = Path.Combine(Cores, version);
            await RunCheckedAsync(Path.Combine(staging, "xray.exe"), ["version"],
                "Проверка нового Xray не прошла", token);
            if (Directory.Exists(destinationPath))
                throw new IOException("Папка этой версии уже существует.");
            Directory.Move(staging, destinationPath);
            staging = null;
            WriteTextAtomically(PreviousFile, CoreVersion);
            WriteTextAtomically(VersionFile, version);
            return $"Установлен Xray {version}.";
        }
        finally
        {
            _operation.Release();
            if (download is not null) File.Delete(download);
            if (staging is not null && Directory.Exists(staging)) Directory.Delete(staging, recursive: true);
        }
    }

    private void SetConnectionLatency(long milliseconds)
    {
        if (Interlocked.Exchange(ref _connectionLatency, milliseconds) != milliseconds) LatencyChanged?.Invoke();
    }

    private static int? FindTun() => NetworkInterface.GetAllNetworkInterfaces()
        .Where(adapter => adapter.Name == AdapterName && adapter.OperationalStatus == OperationalStatus.Up)
        .Select(adapter => adapter.GetIPProperties().GetIPv4Properties()?.Index)
        .FirstOrDefault(index => index.HasValue);

    internal static int PickLoopbackPort()
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int port = ((IPEndPoint)listener.LocalEndpoint).Port;
        listener.Stop();
        return port;
    }

    private static bool TryVersion(string text, out Version version)
    {
        version = new Version();
        if (!Regex.IsMatch(text, @"^\d{1,4}\.\d{1,2}\.\d{1,2}$") || !Version.TryParse(text, out var parsed))
            return false;
        version = parsed;
        return true;
    }

    private static string? ReadVersion(string path)
    {
        if (!File.Exists(path)) return null;
        string version = File.ReadAllText(path).Trim();
        // The bundled core includes the Windows TCP process-ownership fix.
        // Keep it ahead of stock builds already cached by earlier releases.
        return TryVersion(version, out var cached) && cached > BundledCoreVersion ? version : null;
    }

    private static string FindCore(string? release) =>
        release is null || release == BundledVersion ? BundledCore : Path.Combine(Cores, release, "xray.exe");

    private static void WriteTextAtomically(string path, string value)
    {
        var temporary = path + ".tmp";
        File.WriteAllText(temporary, value);
        File.Move(temporary, path, overwrite: true);
    }

    private static ProcessStartInfo StartInfo(string executable, string[] arguments)
    {
        var start = new ProcessStartInfo(executable)
        {
            WorkingDirectory = Path.GetDirectoryName(executable)!,
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true,
        };
        foreach (var argument in arguments) start.ArgumentList.Add(argument);
        return start;
    }

    private static void LogCoreDiagnostic(string? line)
    {
        // Keep connection destinations, identifiers and subscription tokens out of the journal.
        if (line is null) return;
        if (line.Contains("[Warning] core: Xray ", StringComparison.OrdinalIgnoreCase) &&
            line.EndsWith(" started", StringComparison.Ordinal))
            ServiceDebugLog.Write("vpn", "Ядро Xray запущено.");
        else if (line.Contains("[Error]", StringComparison.OrdinalIgnoreCase) ||
                 line.Contains("[Warning]", StringComparison.OrdinalIgnoreCase))
        {
            string message = line switch
            {
                _ when Has("failed to get process") || Has("find local process") => "Xray не определил приложение для маршрутизации.",
                _ when Has("failed to lookup") || Has("lookup failed") => "Xray не получил ответ DNS.",
                _ when Has("connection reset") || Has("forcibly closed") => "Соединение Xray было сброшено.",
                _ when Has("connection refused") || Has("actively refused") => "Удалённый узел отклонил соединение Xray.",
                _ when Has("no route to host") || Has("network is unreachable") || Has("host is unreachable") =>
                    "Для соединения Xray нет доступного маршрута.",
                _ when Has("failed to set interface") || Has("falied to set interface") =>
                    "Xray не смог привязать исходящее соединение к сетевому интерфейсу.",
                _ when Has("tls handshake") => "Не удалось установить TLS-соединение Xray.",
                _ when Has("i/o timeout") || Has("timed out") => "Истекло время ожидания соединения Xray.",
                _ when Has("[Error]") => "Ошибка Xray во время работы туннеля.",
                _ => "Предупреждение Xray во время работы туннеля.",
            };
            ServiceDebugLog.Write("vpn", message);
        }

        bool Has(string value) => line.Contains(value, StringComparison.OrdinalIgnoreCase);
    }

    private static string? DescribeCoreStartupError(string? line)
    {
        if (line is null || !line.Contains("failed to start:", StringComparison.OrdinalIgnoreCase)) return null;
        if (Has("address already in use") || Has("only one usage of each socket address"))
            return "Локальный порт Xray уже занят.";
        if (Has("access is denied") || Has("access denied") || Has("permission denied"))
            return "Windows отказала Xray в доступе при запуске.";
        if (Has("wintun.dll") || Has("wintun")) return "Xray не смог запустить драйвер Wintun.";
        if (Has("wfp") || Has("filtering platform")) return "Windows не приняла сетевые фильтры Xray.";
        if (Has("route") || Has("tun")) return "Xray не смог настроить TUN или маршруты Windows.";
        return null;

        bool Has(string value) => line.Contains(value, StringComparison.OrdinalIgnoreCase);
    }

    private static async Task RunCheckedAsync(string path, string[] args, string error, CancellationToken token, string? assets = null)
    {
        int exitCode = await RunProcessAsync(path, args, error, token, assets);
        if (exitCode != 0)
            throw new InvalidOperationException($"{error} (код {exitCode}).");
    }

    public async Task<bool> IsKillSwitchArmedAsync(CancellationToken token)
    {
        const string error = "Не удалось проверить состояние киллсвитча";
        return await RunProcessAsync(Guard, ["status"], error, token) switch
        {
            0 => true,
            2 => false,
            var exitCode => throw new InvalidOperationException($"{error} (код {exitCode})."),
        };
    }

    private static async Task<int> RunProcessAsync(string path, string[] args, string error, CancellationToken token, string? assets = null)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(15));
        var startInfo = StartInfo(path, args);
        if (assets is not null) startInfo.Environment["XRAY_LOCATION_ASSET"] = assets;
        using var process = Process.Start(startInfo) ?? throw new InvalidOperationException(error);
        var output = process.StandardOutput.ReadToEndAsync(timeout.Token);
        var stderr = process.StandardError.ReadToEndAsync(timeout.Token);
        try
        {
            await process.WaitForExitAsync(timeout.Token);
            await Task.WhenAll(output, stderr);
        }
        catch
        {
            if (!process.HasExited) process.Kill(entireProcessTree: true);
            throw;
        }
        return process.ExitCode;
    }
}
