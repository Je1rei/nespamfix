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
    private readonly Stopwatch _connectedTime = new();
    private volatile PowerState _power = new(false, 0, 0);
    private volatile CancellationTokenSource? _recovery;
    private Process? _core;
    private bool _coreUsesTun;
    private Process? _permit;
    private EngineJob? _coreJob;
    private CancellationTokenSource? _health;
    private long _connectionLatency = -1;
    private CancellationTokenSource? _descendantWatch;
    private ConnectionPolicy? _connection;
    private ConnectionPolicy? _lastConnectedPolicy;
    private VpnRoutingUpdate? _routingUpdate;
    private VpnNativeBypass? _nativeBypass;
    // Unlike direct exclusions this binding must never be prepared in standby.
    private VpnNativeBypass? _selectedBinding;
    private VpnAppRelay? _appRelay;
    private string? _probeUplink;
    private (string Server, VpnDnsProvider Provider, bool Relay, string Uplink)? _verifiedTcpDns;
    private volatile VerifiedPeer? _lastVerifiedPeer;
    private sealed record VerifiedPeer(string Server, IPAddress Address, long ExpiresAt);

    private sealed record PowerState(bool Suspended, long ProbeAfter, long RecoverUntil);

    private sealed class ConnectionPolicy(VpnOptions options, string corePath, string[] applications,
        VpnProcessTree? processTree, string[] paths, VpnNativeBypass? nativeBypass)
    {
        public VpnOptions Options { get; } = options;
        public string CorePath { get; } = corePath;
        public string[] Applications { get; } = applications;
        public VpnProcessTree? ProcessTree { get; } = processTree;
        public string[] Paths { get; set; } = paths;
        public VpnNativeBypass? NativeBypass { get; } = nativeBypass;
        public VpnObservedRoutes Routes { get; } = new();
        public Action? ObserveServerPeer { get; set; }
        public Task<IPAddress[]>? MapPeerCandidates { get; set; }
        public int MapRelayPort { get; set; }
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
    internal static bool HasActiveTun => ReadTunIndex() is > 0;
    internal static bool IsOwnAdapter(string name) => string.Equals(name, AdapterName, StringComparison.OrdinalIgnoreCase);
    internal static string? FindExternalVpn() => VpnRouteConflict.FindActiveVpn(AdapterName);
    public bool IsConnected => ConnectedServer is not null && _core is { HasExited: false } &&
        (_appRelay?.Process ?? _permit) is { HasExited: false } &&
        (_connection?.Options.UsesKillSwitch != true || _selectedBinding is { IsRunning: true });
    internal bool IsRecovering => _recovery is not null;
    public string? ConnectedServer { get; private set; }
    public VpnAppMode? ConnectedAppMode { get; private set; }
    public long? ConnectionLatencyMs => Interlocked.Read(ref _connectionLatency) is var delay && delay >= 0 ? delay : null;
    internal TimeSpan ConnectedTime
    {
        get { lock (_connectedTime) return _connectedTime.Elapsed; }
    }
    public string CoreVersion => ReadVersion(VersionFile) ?? BundledVersion;
    internal string CurrentCorePath => FindCore(ReadVersion(VersionFile));
    internal string ProbeCorePath => _connection?.CorePath ?? CurrentCorePath;
    internal sealed record SpeedSession(int Port, CancellationToken Lifetime);
    private volatile SpeedSession? _speedSession;
    internal SpeedSession? CurrentSpeedSession => IsConnected ? _speedSession : null;
    internal int? ActiveCorePid => IsConnected ? _core?.Id : null;
    internal IPAddress? FindMapServer(IReadOnlyList<ConnectionAnalysisService.RawSocketInfo> sockets)
    {
        if (!IsConnected || _connection is not { } connection || ActiveCorePid is not int pid ||
            !Uri.TryCreate(connection.Options.ActiveServer, UriKind.Absolute, out var endpoint)) return null;
        static IPAddress Normalize(IPAddress address) => address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;
        IPAddress[] candidates;
        if (IPAddress.TryParse(endpoint.Host.Trim('[', ']'), out var literal)) candidates = [literal];
        else if (connection.MapPeerCandidates is { IsCompletedSuccessfully: true } lookup) candidates = lookup.Result;
        else if (_lastVerifiedPeer is { } peer && peer.Server == ConnectedServer && peer.ExpiresAt > Environment.TickCount64)
            candidates = [peer.Address];
        else return null;
        var expected = candidates.Select(Normalize).ToHashSet();
        var matches = sockets.Where(socket => socket.ProcessId == pid && socket.RemotePort == endpoint.Port && socket.State == "ESTABLISHED")
            .Select(socket => IPAddress.TryParse(socket.RemoteAddress, out var address) ? Normalize(address) : null)
            .OfType<IPAddress>().Where(expected.Contains).Distinct().Take(2).ToArray();
        return matches.Length == 1 && ReferenceEquals(connection, _connection) && ActiveCorePid == pid ? matches[0] : null;
    }
    internal int MapRelayPort => IsConnected ? _connection?.MapRelayPort ?? 0 : 0;
    internal string? FindConnectedProbeUplink() => VpnRouteConflict.FindProbeUplink(_probeUplink);
    internal Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> ReadObservedRoutes() =>
        _connection?.Routes.Snapshot() ?? [];
    internal bool IsExcludedApplication(string executable, string processName) =>
        _connection is { Options.AppMode: VpnAppMode.ExceptSelected } connection &&
        MatchesApplication(connection, executable, processName);

    internal bool HasSelectedApplicationRule(string executable, string processName) =>
        _connection is { Options.AppMode: VpnAppMode.OnlySelected } connection &&
        MatchesApplication(connection, executable, processName);

    internal bool ExpectsRelayRoute(string executable, string processName)
    {
        if (_appRelay is null || _connection is not { } connection ||
            (string.IsNullOrEmpty(executable) && string.IsNullOrEmpty(processName))) return false;
        bool matched = MatchesApplication(connection, executable, processName);
        return connection.Options.AppMode == VpnAppMode.OnlySelected ? matched : !matched;
    }

    private static bool MatchesApplication(ConnectionPolicy connection, string executable, string processName)
    {
        string name = string.IsNullOrEmpty(executable) ? processName + ".exe" : Path.GetFileName(executable);
        return connection.Applications.Contains(name, StringComparer.OrdinalIgnoreCase) ||
               connection.Paths.Contains(executable, StringComparer.OrdinalIgnoreCase);
    }

    internal bool IsTunnelDns(string remote, int port) =>
        port == 53 && _connection is { } connection &&
        VpnProfiles.TunnelDnsAddresses(connection.Options.DnsProvider).Contains(remote, StringComparer.OrdinalIgnoreCase);
    public event Action<string>? StatusChanged;
    public event Action? LatencyChanged;
    internal event Action? ProtectionWarningChanged;
    private volatile string _protectionWarning = "";
    internal string ProtectionWarning => _protectionWarning;

    internal static string DescribeMissingApplications(string[] selected, string[] paths)
    {
        var missing = selected.Except(paths.Select(path => Path.GetFileName(path)), StringComparer.OrdinalIgnoreCase)
            .Order(StringComparer.OrdinalIgnoreCase).ToArray();
        if (missing.Length == 0) return "";
        var action = paths.Length == 0
            ? "Укажите нужный EXE в разделе «Приложения» и подключитесь снова."
            : "При запуске приложения Nespamfix проверит путь снова.";
        return $"Nespamfix не нашёл {string.Join(", ", missing)}. Киллсвитч блокирует прямой выход в сеть. {action}";
    }

    private void SetProtectionWarning(string message)
    {
        if (_protectionWarning == message) return;
        _protectionWarning = message;
        if (message.Length != 0) ServiceDebugLog.Write("vpn", message);
        ProtectionWarningChanged?.Invoke();
    }

    public async Task ConnectAsync(VpnOptions options, CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try
        {
            CancelRecoveryLocked();
            lock (_connectedTime) _connectedTime.Reset();
            await ConnectLockedAsync(options, token);
        }
        finally { _operation.Release(); }
    }

    private async Task ConnectLockedAsync(VpnOptions options, CancellationToken token, bool requireArmed = false)
    {
        token.ThrowIfCancellationRequested();
        string mode = options.AppMode switch
        {
            VpnAppMode.OnlySelected => "только выбранные приложения",
            VpnAppMode.ExceptSelected => "все, кроме выбранных приложений",
            _ => "все приложения",
        };
        ServiceDebugLog.Write("vpn", $"Включение VPN, режим: {mode}. TgWsProxy Nespamfix: " +
            (ForkIdentity.IsOwnedRunning("TgWsProxy") ? "запущен." : "не обнаружен."));
        bool releaseOnFailure = false;
        var previousPolicy = _connection;
        try
        {
            await StopProcessesAsync(keepDescendantWatch: requireArmed);
            if (!File.Exists(Guard))
                throw new InvalidOperationException("В этой папке нет компонента VPN. Запустите Nespamfix.exe из полностью распакованного архива релиза.");
            if (FindExternalVpn() is { } anotherVpn)
            {
                await ReleaseStandbyNativeBypassLockedAsync($"обнаружен другой VPN «{anotherVpn}»");
                throw new VpnConflictException(anotherVpn);
            }
            bool useApplicationRelay = await PrepareNativeBypassLockedAsync(options, token) ||
                options.AppMode == VpnAppMode.OnlySelected && !options.UsesKillSwitch;
            bool verifySystemRoute = options.AppMode == VpnAppMode.All ||
                useApplicationRelay && options.AppMode == VpnAppMode.ExceptSelected;
            if (useApplicationRelay && !VpnAppRelay.IsAvailable)
                throw new IOException("Открытые UDP-соединения требуют компонента маршрутизации приложений. Распакуйте полный архив Nespamfix.");

            bool preserveBlock = options.UsesKillSwitch && await IsKillSwitchArmedAsync(token);
            if (requireArmed && !preserveBlock)
                throw new IOException("Windows не подтвердила активную блокировку киллсвитча.");
            releaseOnFailure = !preserveBlock;
            var coreVersion = ReadVersion(VersionFile);
            var uplink = verifySystemRoute ? VpnRouteConflict.FindProbeUplink() : null;
            var recovery = new StartupRecovery(uplink is not null &&
                _verifiedTcpDns == (options.ActiveServer, options.DnsProvider, useApplicationRelay, uplink));
            if (recovery.TcpDns)
                ServiceDebugLog.Write("vpn", "Использую DNS по TCP через VPN, проверенный при предыдущем подключении.");
            bool keepBlock = preserveBlock;
            async Task StartCoreAsync(string executable, IPAddress? previousAddress = null)
            {
                while (true)
                {
                    try
                    {
                        await ConnectWithCoreAsync(executable, options, keepBlock, useApplicationRelay, token,
                            previousAddress, recovery.TcpDns);
                        return;
                    }
                    catch (TunStartupException) when (!token.IsCancellationRequested)
                    {
                        if (!recovery.TryRestartTun()) throw;
                        ServiceDebugLog.Write("vpn", "Повторяю запуск того же ядра после сбоя Windows при настройке TUN.");
                        StatusChanged?.Invoke("Повторный запуск туннеля…");
                    }
                    catch (TunnelDnsException) when (!token.IsCancellationRequested)
                    {
                        _verifiedTcpDns = null;
                        if (!recovery.TrySwitchDns()) throw;
                        string transport = recovery.TcpDns ? "по TCP" : "в обычном режиме";
                        ServiceDebugLog.Write("vpn", $"SOCKS работает, обе проверки Windows не разрешили имена. Повторяю с DNS {options.DnsProvider} {transport} через VPN.");
                        StatusChanged?.Invoke($"Проверяю DNS {transport} через VPN…");
                    }
                    await StopProcessesAsync(keepDescendantWatch: requireArmed);
                    keepBlock |= options.UsesKillSwitch;
                    token.ThrowIfCancellationRequested();
                    if (FindExternalVpn() is { } competingVpn) throw new VpnConflictException(competingVpn);
                }
            }
            try
            {
                var previousPeer = _lastVerifiedPeer;
                var address = preserveBlock && previousPeer?.Server == options.ActiveServer &&
                    previousPeer.ExpiresAt > Environment.TickCount64 ? previousPeer.Address : null;
                try
                {
                    await StartCoreAsync(FindCore(coreVersion), address);
                }
                catch (Exception ex) when (address is not null && ex is not (OperationCanceledException or VpnConflictException or TunnelDnsException) && !token.IsCancellationRequested)
                {
                    await StopProcessesAsync(keepDescendantWatch: requireArmed);
                    _lastVerifiedPeer = null;
                    ServiceDebugLog.Write("vpn", "Последний подтверждённый адрес VPN не ответил. Повторяю через настроенный DNS.");
                    await StartCoreAsync(FindCore(coreVersion));
                }
            }
            catch (Exception ex) when (coreVersion is not null && !useApplicationRelay && !options.UsesKillSwitch && !token.IsCancellationRequested &&
                ex is not (OperationCanceledException or VpnConflictException or TunnelDnsException))
            {
                await StopProcessesAsync(keepDescendantWatch: requireArmed);
                var previous = ReadVersion(PreviousFile);
                if (previous is null)
                    File.Delete(VersionFile);
                else
                    WriteTextAtomically(VersionFile, previous);
                File.Delete(PreviousFile);
                StatusChanged?.Invoke("Возвращаю предыдущее ядро Xray");
                await StartCoreAsync(FindCore(previous));
            }
            // Only reuse a transport that passed both independent checks. Do not persist it to disk.
            if (verifySystemRoute)
                _verifiedTcpDns = recovery.TcpDns && _probeUplink is { } verifiedUplink
                    ? (options.ActiveServer, options.DnsProvider, useApplicationRelay, verifiedUplink) : null;
            ConnectedServer = options.ActiveServer;
            ConnectedAppMode = options.AppMode;
            ResumeConnectedTime();
            _health = new CancellationTokenSource();
            _speedSession = new SpeedSession(_probePort, _health.Token);
            _ = MonitorAsync(_core!, _appRelay?.Process ?? _permit!, _probePort, verifySystemRoute, _health.Token);
            if (_connection is { ProcessTree: not null } connection)
            {
                _descendantWatch?.Cancel();
                _descendantWatch?.Dispose();
                _descendantWatch = new CancellationTokenSource();
                _ = TrackDescendantsAsync(connection, _descendantWatch.Token);
            }
            _lastConnectedPolicy = _connection;
            ServiceDebugLog.Write("vpn", $"VPN подключён, Xray {CoreVersion}, киллсвитч {(options.UsesKillSwitch ? "активен" : "выключен")}.");
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("vpn", $"Подключение завершилось ошибкой ({ex.GetType().Name}).");
            if (requireArmed) _connection = previousPolicy;
            try { await StopProcessesAsync(keepDescendantWatch: requireArmed); }
            finally
            {
                if (releaseOnFailure && !options.UsesKillSwitch) await ReleaseProtectionAsync();
            }
            throw;
        }
    }

    private int _probePort;
    private long? _lastTunStop;
    private const int TunRestartGraceMs = 3000;
    private sealed class TunStartupException(string message) : IOException(message);
    private sealed class TunnelDnsException() : IOException("Сервер VPN ответил, но Windows не смогла разрешить имена сайтов через VPN. Проверьте «DNS через VPN».");

    // One restart per DNS transport, one transport change per connection. A Windows
    // DNS failure means the previous TUN was up, so the next start has its own retry.
    internal sealed class StartupRecovery(bool tcpDns)
    {
        internal bool TcpDns { get; private set; } = tcpDns;
        private bool _restarted;
        private bool _switched;

        internal bool TryRestartTun()
        {
            if (_restarted) return false;
            _restarted = true;
            return true;
        }

        internal bool TrySwitchDns()
        {
            if (_switched) return false;
            _switched = true;
            _restarted = false;
            TcpDns = !TcpDns;
            return true;
        }
    }

    internal static bool IsTunSetupFailure(int exitCode, bool interfaceRetried, string? failure, long elapsedMs) =>
        exitCode == -1 && failure is null && (interfaceRetried || elapsedMs >= 14_000);

    internal static bool IsTunnelDnsFailure(VpnAppMode mode, bool useApplicationRelay, bool proxyOk, int dnsFailures) =>
        proxyOk && dnsFailures == 2 &&
        (useApplicationRelay ? mode == VpnAppMode.ExceptSelected : mode == VpnAppMode.All);

    private async Task ConnectWithCoreAsync(string corePath, VpnOptions options, bool preserveBlock,
        bool useApplicationRelay, CancellationToken token, IPAddress? previousPeer, bool tunnelDnsOverTcp)
    {
        if (!File.Exists(corePath) || !File.Exists(Guard))
            throw new InvalidOperationException("В сборке отсутствуют Xray или сетевой фильтр.");
        await WaitForPreviousTunnelAsync(useApplicationRelay, token);
        if (FindExternalVpn() is { } competingVpn) throw new VpnConflictException(competingVpn);

        Directory.CreateDirectory(Folder);
        var configPath = Path.Combine(Folder, $"xray-{Guid.NewGuid():N}.json");
        var stage = Stopwatch.StartNew();
        try
        {
            if (!preserveBlock && !options.UsesKillSwitch)
                await RunCheckedAsync(Guard, ["disarm"], "Не удалось снять блокировку перед подключением", token);
            _probeUplink = VpnRouteConflict.FindProbeUplink();
            var endpoint = options.UsesKillSwitch && Uri.TryCreate(options.ActiveServer, UriKind.Absolute, out var server) &&
                server.Port > 0 && server.HostNameType == UriHostNameType.Dns && server.IdnHost.Contains('.')
                    ? server : null;
            var resolved = endpoint is not null && !preserveBlock ? ResolvePeerCandidatesAsync(endpoint.IdnHost, token) : null;
            _probePort = PickLoopbackPort();
            int relayPort = 0;
            if (useApplicationRelay)
                do { relayPort = PickLoopbackPort(); } while (relayPort == _probePort);
            StatusChanged?.Invoke("Подготовка маршрутов…");
            var assets = await VpnGeoAssets.PrepareAsync(VpnProfiles.RoutingFor(options), corePath, token);
            ServiceDebugLog.Write("vpn", $"Подготовка правил маршрутизации заняла {stage.ElapsedMilliseconds} мс.");
            stage.Restart();
            var applications = VpnProfiles.AppNames(options.Applications);
            VpnProcessTree? tracker = options.AppMode == VpnAppMode.All || applications.Length == 0 ? null : new(applications, options.ApplicationFiles.Values);
            var descendants = tracker is null ? [] : await Task.Run(tracker.ReadDescendantPaths, token);
            if (options.AppMode != VpnAppMode.All)
            {
                string names = applications.Length == 0 ? "нет" : string.Join(", ", applications.Take(12));
                string route = options.UsesKillSwitch ? "TUN выбранных приложений" : useApplicationRelay ? "маршрутизация приложений" : "TUN";
                string fallback = !options.UsesKillSwitch && VpnProfiles.RoutingFor(options)?.GlobalProxy == false ? "напрямую" : "VPN";
                ServiceDebugLog.Write("vpn", $"Правила приложений: {route}; имён {applications.Length} ({names}); " +
                    $"дочерние пути {DescribeHelpers(descendants)}; маршрут подписки по умолчанию: {fallback}.");
            }
            var connection = _connection = new ConnectionPolicy(options, corePath, applications, tracker, descendants, _nativeBypass) { MapRelayPort = relayPort };
            // Resolve the configured server once during the existing connection attempt,
            // before the tunnel starts. Do not query DNS under an armed kill switch.
            if (previousPeer is not null) connection.MapPeerCandidates = Task.FromResult<IPAddress[]>([previousPeer]);
            else if (resolved is not null) connection.MapPeerCandidates = resolved;
            else if (!preserveBlock && Uri.TryCreate(options.ActiveServer, UriKind.Absolute, out var mapEndpoint)
                && mapEndpoint.HostNameType == UriHostNameType.Dns)
                connection.MapPeerCandidates = ResolvePeerCandidatesAsync(mapEndpoint.IdnHost, token);
            var document = VpnProfiles.BuildConfig(options, _probePort, useTun: !useApplicationRelay, descendants,
                useApplicationRelay ? relayPort : null, tunnelDnsOverTcp);
            if (previousPeer is not null && endpoint is not null && document["dns"] is JsonObject dns)
            {
                dns["hosts"] = new JsonObject { [$"full:{endpoint.IdnHost.TrimEnd('.')}"] = previousPeer.ToString() };
                ServiceDebugLog.Write("vpn", "При активной блокировке использую последний подтверждённый адрес VPN-сервера.");
            }
            if (tracker is not null && !useApplicationRelay)
            {
                _routingUpdate = VpnRoutingUpdate.Create(corePath, assets);
                _routingUpdate.Configure(document);
            }
            await File.WriteAllTextAsync(configPath, document.ToJsonString(), token);
            await RunCheckedAsync(corePath, ["run", "-test", "-config", configPath],
                "Xray отклонил конфигурацию", token, assets);
            string[] bindingPaths = [];
            (string Adapter, IPAddress IPv4, IPAddress? IPv6) physical = default;
            if (options.UsesKillSwitch)
            {
                await ArmAsync(connection, descendants, token);
                physical = VpnNativeBypass.ReadUplink(null);
                bindingPaths = await Task.Run(() => VpnNativeBypass.ResolveProtectedRoots(options, tracker!.LiveRootPaths), token);
                SetProtectionWarning(DescribeMissingApplications(applications, bindingPaths));
                if (bindingPaths.Length == 0) throw new IOException(ProtectionWarning);
            }
            else SetProtectionWarning("");
            ServiceDebugLog.Write("vpn", $"Проверка конфигурации и подготовка фильтров заняли {stage.ElapsedMilliseconds} мс.");
            stage.Restart();
            StatusChanged?.Invoke(useApplicationRelay ? "Запуск маршрутизации приложений…" : "Запуск туннеля…");

            var startInfo = StartInfo(corePath, ["run", "-config", configPath]);
            _routingUpdate?.ConfigureProcess(startInfo);
            if (assets is not null) startInfo.Environment["XRAY_LOCATION_ASSET"] = assets;
            _coreJob = new EngineJob();
            _core = Process.Start(startInfo) ?? throw new InvalidOperationException("Xray не запустился.");
            _coreUsesTun = !useApplicationRelay;
            _coreJob.Attach(_core);
            int corePid = _core.Id;
            if (endpoint is not null && (resolved is not null || previousPeer is not null))
                connection.ObserveServerPeer = () => VerifyServerPeer(options.ActiveServer, endpoint.Port, corePid,
                    previousPeer is not null ? [previousPeer] : resolved is { IsCompletedSuccessfully: true } ? resolved.Result : []);
            string? startupFailure = null;
            int relayDnsTransportsLogged = 0;
            int relayOutboundsLogged = 0;
            int interfaceSetupRetried = 0;
            void ReadStartupFailure(string? line)
            {
                if (line?.Contains("Interface configuration failed, retrying attempt", StringComparison.OrdinalIgnoreCase) == true
                    && Interlocked.Exchange(ref interfaceSetupRetried, 1) == 0)
                    ServiceDebugLog.Write("vpn", "Xray повторяет настройку интерфейса TUN в Windows.");
                if (DescribeCoreStartupError(line) is { } message)
                    Interlocked.CompareExchange(ref startupFailure, message, null);
            }
            _core.OutputDataReceived += (_, e) =>
            {
                if (e.Data is { } line)
                {
                    connection.Routes.Record(line);
                    ServiceRouteLog.Enqueue(ServiceRouteLog.DescribeCore(line));
                    if (useApplicationRelay && line.Contains("[local-app-relay ", StringComparison.Ordinal))
                    {
                        int outbound = line.EndsWith(" proxy]", StringComparison.Ordinal) ? 1 :
                            line.EndsWith(" direct]", StringComparison.Ordinal) ? 2 :
                            line.EndsWith(" block]", StringComparison.Ordinal) ? 4 : 0;
                        if (outbound != 0 && (Interlocked.Or(ref relayOutboundsLogged, outbound) & outbound) == 0)
                        {
                            string decision = outbound == 1 ? "через VPN" : outbound == 2 ? "напрямую" : "заблокировать";
                            ServiceDebugLog.Write("vpn", $"Xray принял трафик маршрутизации приложений и выбрал выход «{decision}».");
                        }
                    }
                    if (useApplicationRelay && line.Contains("[local-app-relay ", StringComparison.Ordinal) &&
                        line.EndsWith(" app-dns]", StringComparison.Ordinal))
                    {
                        int transport = line.Contains(" accepted udp:", StringComparison.Ordinal) ? 1 : 2;
                        if ((Interlocked.Or(ref relayDnsTransportsLogged, transport) & transport) == 0)
                            ServiceDebugLog.Write("vpn", $"DNS через VPN: Xray принял запрос по {(transport == 1 ? "UDP" : "TCP")}.");
                    }
                }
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
            if (useApplicationRelay)
            {
                await WaitForRelaySocketAsync(_core, relayPort, timeout.Token);
                _appRelay = await VpnAppRelay.StartAsync(relayPort, options.AppMode, applications, descendants,
                    [corePath, .. VpnProfiles.DirectComponentPaths], timeout.Token);
                ServiceDebugLog.Write("vpn", "Маршрутизация приложений запущена без смены системного маршрута.");
            }
            else
            {
                int interfaceIndex;
                int? previousReadyIndex = null;
                string? resolver = options.AppMode == VpnAppMode.All
                    ? VpnProfiles.TunnelDnsAddresses(options.DnsProvider)[0] : null;
                try
                {
                    while (true)
                    {
                        if (_core.HasExited)
                        {
                            await _core.WaitForExitAsync(timeout.Token);
                            if (FindExternalVpn() is { } competingAdapter)
                                throw new VpnConflictException(competingAdapter);
                            var failure = Volatile.Read(ref startupFailure);
                            bool interfaceFailure = Volatile.Read(ref interfaceSetupRetried) != 0;
                            var detail = failure ?? (interfaceFailure
                                ? "Xray исчерпал попытки настройки интерфейса TUN в Windows."
                                : "Xray завершился до запуска туннеля.");
                            int exitCode = _core.ExitCode;
                            string error = $"{detail} Код Xray: {exitCode}. Запуск занял {stage.ElapsedMilliseconds} мс.";
                            ServiceDebugLog.Write("vpn", error);
                            // Older cores can return only -1 after their 15-second Windows interface retry loop.
                            if (IsTunSetupFailure(exitCode, interfaceFailure, failure, stage.ElapsedMilliseconds))
                                throw new TunStartupException(error);
                            throw new InvalidOperationException(error);
                        }
                        int? candidate = ReadTunIndex();
                        if (candidate is > 0 && (options.UsesKillSwitch
                            ? SelectedAdapterReady(candidate.Value, physical.IPv6 is not null)
                            : VpnRouteConflict.TunnelRoutesReady(candidate.Value, resolver)))
                        {
                            if (previousReadyIndex == candidate)
                            {
                                interfaceIndex = candidate.Value;
                                break;
                            }
                            previousReadyIndex = candidate;
                        }
                        else previousReadyIndex = null;
                        await Task.Delay(150, timeout.Token);
                    }
                }
                catch (OperationCanceledException) when (!token.IsCancellationRequested)
                {
                    string error = ReadTunIndex() is > 0
                        ? "Windows не подтвердила маршруты туннеля за 25 секунд."
                        : "Windows не подготовила адаптер VPN за 25 секунд.";
                    ServiceDebugLog.Write("vpn", error);
                    throw new TunStartupException(error);
                }
                ServiceDebugLog.Write("vpn", $"Адаптер VPN поднялся за {stage.ElapsedMilliseconds} мс.");
                string index = interfaceIndex.ToString(CultureInfo.InvariantCulture);
                string pid = _core.Id.ToString(CultureInfo.InvariantCulture);
                if (options.UsesKillSwitch)
                {
                    timeout.CancelAfter(TimeSpan.FromSeconds(45));
                    try
                    {
                        _selectedBinding = await VpnNativeBypass.StartAsync(bindingPaths, physical!, timeout.Token, protectedChildren: descendants);
                    }
                    catch (VpnNativeBypass.UnconfirmedStopException ex)
                    {
                        _selectedBinding = ex.Session;
                        throw;
                    }
                }
                var permitInfo = StartInfo(Guard, options.UsesKillSwitch
                    ? ["permit-selected", index, pid, physical.IPv6 is null ? "4" : "46"]
                    : ["permit", index, pid]);
                permitInfo.RedirectStandardInput = true;
                _permit = Process.Start(permitInfo) ?? throw new InvalidOperationException("Не удалось открыть интерфейс VPN.");
                if (await _permit.StandardOutput.ReadLineAsync(timeout.Token) != "OK")
                    throw new InvalidOperationException("Windows не подтвердила настройку фильтров VPN.");
                if (options.AppMode == VpnAppMode.All)
                    await WaitForTunnelDnsAsync(interfaceIndex, options.DnsProvider, timeout.Token);
            }

            stage.Restart();
            StatusChanged?.Invoke("Проверка через VPN…");
            // Interface setup and reachability have independent budgets. Both follow user cancellation.
            using (var probeTimeout = CancellationTokenSource.CreateLinkedTokenSource(token))
            {
                probeTimeout.CancelAfter(TimeSpan.FromSeconds(15));
                var proxy = LogStartupProbeAsync("SOCKS Xray", VpnProxyProbe.CheckAsync(_probePort, null,
                    probeTimeout.Token, connection.ObserveServerPeer,
                    detail => ServiceDebugLog.Write("vpn", $"SOCKS Xray · HTTPS · {detail}")));
                int dnsFailures = 0;
                var windows = options.AppMode == VpnAppMode.All ||
                    useApplicationRelay && options.AppMode == VpnAppMode.ExceptSelected
                    ? LogStartupProbeAsync("HTTPS из Windows", VpnProxyProbe.CheckWindowsTrafficAsync(probeTimeout.Token,
                        (site, error) =>
                        {
                            if (error == HttpRequestError.NameResolutionError) Interlocked.Increment(ref dnsFailures);
                            ServiceDebugLog.Write("vpn", $"Windows HTTPS ({site}): {error}.");
                        })) : null;
                if (windows is not null)
                {
                    var first = await Task.WhenAny(proxy, windows);
                    // When Windows DNS fails first, give the independent SOCKS check its remaining budget.
                    if (await first is null && (first == proxy || dnsFailures != 2)) await probeTimeout.CancelAsync();
                    await Task.WhenAll(proxy, windows);
                    token.ThrowIfCancellationRequested();
                    if (await windows is null && IsTunnelDnsFailure(options.AppMode, useApplicationRelay,
                        await proxy is not null, dnsFailures))
                    {
                        var resolvers = VpnProfiles.TunnelDnsAddresses(options.DnsProvider).Select(IPAddress.Parse).ToArray();
                        bool observed = useApplicationRelay ? Volatile.Read(ref relayDnsTransportsLogged) != 0 :
                            connection.Routes.Snapshot().Keys.Any(s =>
                            s.Remote.Port == 53 && resolvers.Contains(s.Remote.Address));
                        ServiceDebugLog.Write("vpn", $"DNS {(useApplicationRelay ? "приложений" : "TUN")} {options.DnsProvider}, режим {(tunnelDnsOverTcp ? "TCP" : "обычный")}: " +
                            (observed ? "Xray зарегистрировал запрос." : "В журнале Xray нет запроса к DNS туннеля."));
                        throw new TunnelDnsException();
                    }
                    if (first == windows && await windows is null)
                        throw new IOException("Windows не получила ответ через VPN. Подробности в журнале VPN.");
                }
                var result = await proxy;
                token.ThrowIfCancellationRequested();
                if (result is not { } check)
                    throw new IOException("Xray не получил HTTPS-ответ через VPN. Подробности в журнале VPN.");
                if (windows is not null && await windows is null)
                    throw new IOException("Сервер VPN ответил, но HTTPS из Windows не работает.");

                if (options.UsesKillSwitch && (_selectedBinding is not { IsRunning: true } || _permit is not { HasExited: false }))
                    throw new IOException("Привязка выбранных приложений к VPN потеряна.");
                SetConnectionLatency(check.Milliseconds);
                ServiceDebugLog.Write("vpn", $"Проверка через VPN завершилась за {stage.ElapsedMilliseconds} мс ({check.Site}).");
            }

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

    private static async Task<IPAddress[]> ResolvePeerCandidatesAsync(string host, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(2));
        try { return await Dns.GetHostAddressesAsync(host, timeout.Token).ConfigureAwait(false); }
        catch (Exception ex) when (ex is SocketException or OperationCanceledException) { return []; }
    }

    private void VerifyServerPeer(string server, int port, int pid, IPAddress[] candidates)
    {
        if (candidates.Length == 0) return;
        var expected = candidates.Select(Normalize).ToHashSet();
        var matches = ConnectionAnalysisService.GetRawSocketsForPid(pid)
            .Where(socket => socket.RemotePort == port && socket.State == "ESTABLISHED")
            .Select(socket => IPAddress.TryParse(socket.RemoteAddress, out var address) ? Normalize(address) : null)
            .OfType<IPAddress>().Where(expected.Contains).Distinct().Take(2).ToArray();
        if (matches.Length == 1)
            _lastVerifiedPeer = new(server, matches[0], Environment.TickCount64 + (long)TimeSpan.FromMinutes(10).TotalMilliseconds);

        static IPAddress Normalize(IPAddress address) => address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address;
    }

    private static async Task WaitForRelaySocketAsync(Process core, int port, CancellationToken token)
    {
        while (!core.HasExited)
        {
            using var socket = new TcpClient(AddressFamily.InterNetwork);
            try
            {
                await socket.ConnectAsync(IPAddress.Loopback, port, token);
                return;
            }
            catch (SocketException error) when (error.SocketErrorCode == SocketError.ConnectionRefused)
            {
                await Task.Delay(50, token);
            }
        }
        throw new IOException("Xray завершился до открытия прокси приложений.");
    }

    private VpnDisconnectPolicy? DisconnectPolicy()
    {
        var session = _connection ?? _lastConnectedPolicy;
        return session == null ? null : new(session.Options.AppMode, session.Applications, session.Paths, session.CorePath);
    }

    internal async Task<bool> DisconnectReviewedAsync(
        Func<VpnDisconnectPolicy, VpnDisconnectReview.Item[], HashSet<VpnDisconnectReview.Identity>?> confirm,
        CancellationToken token)
    {
        var session = _connection ?? _lastConnectedPolicy;
        var policy = DisconnectPolicy();
        HashSet<VpnDisconnectReview.Identity> allowed = [];
        if (policy != null)
        {
            var items = await Task.Run(() => VpnDisconnectReview.Read(policy), token);
            if (items.Length > 0)
            {
                var decision = confirm(policy, items);
                if (decision == null) return false;
                allowed = decision;
            }
        }
        await _operation.WaitAsync(token);
        try
        {
            if (!ReferenceEquals(session, _connection ?? _lastConnectedPolicy))
                throw new InvalidOperationException("Сеанс VPN изменился. Проверьте приложения ещё раз.");
            if (DisconnectPolicy() is { } current)
            {
                var remaining = await Task.Run(() => VpnDisconnectReview.Read(current), token);
                if (remaining.Any(i => i.Required || !allowed.Contains(VpnDisconnectReview.Key(i.Process))))
                    throw new InvalidOperationException("Список приложений изменился. VPN оставлен включённым. Повторите проверку.");
            }
            token.ThrowIfCancellationRequested();
            await DisconnectLockedAsync(true);
            return true;
        }
        finally { _operation.Release(); }
    }

    public async Task DisconnectAsync(bool release, CancellationToken token = default)
    {
        await _operation.WaitAsync(token);
        try { await DisconnectLockedAsync(release); }
        finally { _operation.Release(); }
    }

    private async Task DisconnectLockedAsync(bool release)
    {
            CancelRecoveryLocked();
            lock (_connectedTime) _connectedTime.Reset();
            bool hadVpnSession = _core is not null;
            try { await StopProcessesAsync(); }
            finally
            {
                if (release) await ReleaseProtectionAsync();
            }
            if (hadVpnSession) ServiceDebugLog.Write("vpn", "VPN выключен.");
            if (release)
            {
                _lastConnectedPolicy = null;
                ServiceDebugLog.Write("vpn", "Текущая блокировка киллсвитча снята.");
            }
    }

    public async Task SetKillSwitchPreferenceAsync(bool enabled, CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try
        {
            // While connected the preference belongs to the next connection.
            if (IsConnected || IsRecovering || enabled) return;
            try { await StopProcessesAsync(); }
            finally { await ReleaseProtectionAsync(); }
        }
        finally { _operation.Release(); }
    }

    private async Task ReleaseProtectionAsync()
    {
        await RunCheckedAsync(Guard, ["release"], "Не удалось снять блокировку", CancellationToken.None);
        SetProtectionWarning("");
    }

    public bool HasDeferredSettings(VpnOptions options)
    {
        if (!IsConnected || _connection is not { Options: var running } || ReferenceEquals(running, options)) return false;
        if (running.UsesKillSwitch != options.UsesKillSwitch || running.ActiveServer != options.ActiveServer) return true;
        try
        {
            return !JsonNode.DeepEquals(VpnProfiles.BuildConfig(running, _probePort, useTun: true),
                VpnProfiles.BuildConfig(options, _probePort, useTun: true));
        }
        catch (InvalidDataException) { return true; }
    }

    private async Task StopProcessesAsync(bool keepDescendantWatch = false)
    {
        _speedSession = null;
        lock (_connectedTime)
        {
            ConnectedServer = null;
            _connectedTime.Stop();
        }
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
        if (Interlocked.Exchange(ref _appRelay, null) is { } relay)
        {
            try { await relay.StopAsync(); }
            catch (Exception e) { ServiceDebugLog.Write("vpn", $"Ошибка завершения маршрутизации приложений ({e.GetType().Name})."); }
            finally { relay.Dispose(); }
        }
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
        if (Interlocked.Exchange(ref _selectedBinding, null) is { } binding)
        {
            try { await binding.StopAsync(); }
            catch (Exception ex) { ServiceDebugLog.Write("vpn", $"Ошибка остановки привязки приложений: {ex.Message}"); }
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
                // Xray may already have created a Wintun device when setup fails before permit.
                if (_coreUsesTun) _lastTunStop = Environment.TickCount64;
                _coreUsesTun = false;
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
        if (Interlocked.Exchange(ref _appRelay, null) is { } relay)
        {
            try { relay.StopAsync().GetAwaiter().GetResult(); }
            catch (Exception e) { ServiceDebugLog.Write("vpn", $"Ошибка завершения маршрутизации приложений ({e.GetType().Name})."); }
            finally { relay.Dispose(); }
        }
        _coreJob?.Dispose();
        Interlocked.Exchange(ref _selectedBinding, null)?.RequestStop();
        Interlocked.Exchange(ref _nativeBypass, null)?.RequestStop();
    }

    internal async Task PrepareNativeBypassAsync(VpnOptions options, CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try
        {
            if (_connection is not null) return;
            if (NeedsNativeBypass(options) && FindExternalVpn() is { } competingVpn)
            {
                await ReleaseStandbyNativeBypassLockedAsync($"обнаружен другой VPN «{competingVpn}»");
                return;
            }
            await PrepareNativeBypassLockedAsync(options, token);
        }
        finally { _operation.Release(); }
    }

    internal async Task ReleaseNativeBypassAsync(CancellationToken token)
    {
        await _operation.WaitAsync(token);
        try
        {
            if (IsConnected) throw new InvalidOperationException("Сначала отключите VPN.");
            await ReleaseNativeBypassLockedAsync();
        }
        finally { _operation.Release(); }
    }

    private async Task ReleaseNativeBypassLockedAsync()
    {
        if (_nativeBypass is not { } bypass) return;
        await bypass.StopAsync();
        _nativeBypass = null;
        ServiceDebugLog.Write("vpn", "Прямой маршрут до TUN освобождён.");
    }

    private async Task ReleaseStandbyNativeBypassLockedAsync(string reason)
    {
        if (_nativeBypass is null) return;
        ServiceDebugLog.Write("vpn", $"Освобождаю подготовленный прямой маршрут: {reason}.");
        await ReleaseNativeBypassLockedAsync();
    }

    private async Task MonitorNativeBypassStandbyAsync(VpnNativeBypass session, CancellationToken token)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(2));
        try
        {
            while (await timer.WaitForNextTickAsync(token).ConfigureAwait(false))
            {
                await _operation.WaitAsync(token).ConfigureAwait(false);
                try
                {
                    if (!ReferenceEquals(_nativeBypass, session)) return;
                    if (_connection is not null || _core is not null) continue;

                    string? reason = FindExternalVpn() is { } competingVpn
                        ? $"обнаружен другой VPN «{competingVpn}»" : null;
                    if (reason is null && !session.IsRunning)
                        reason = "контроллер прямого маршрута завершил работу";
                    if (reason is null)
                    {
                        try
                        {
                            if (!session.MatchesUplink(VpnNativeBypass.ReadUplink(null)))
                                reason = "основное сетевое подключение изменилось";
                        }
                        catch (Exception ex) when (ex is IOException or NetworkInformationException)
                        {
                            reason = "основное сетевое подключение недоступно";
                        }
                    }
                    if (reason is null) continue;
                    await ReleaseStandbyNativeBypassLockedAsync(reason).ConfigureAwait(false);
                    return;
                }
                finally { _operation.Release(); }
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("vpn", $"Не удалось проверить или освободить подготовленный прямой маршрут: {ServiceDebugLog.Compact(ex.Message)}");
        }
    }

    private static bool NeedsNativeBypass(VpnOptions options) =>
        options.AppMode == VpnAppMode.ExceptSelected &&
        VpnProfiles.AppNames(options.Applications).Length != 0;

    private async Task<bool> PrepareNativeBypassLockedAsync(VpnOptions options, CancellationToken token)
    {
        if (!NeedsNativeBypass(options))
        {
            await ReleaseNativeBypassLockedAsync();
            return false;
        }
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(token, _shutdown.Token);
        const string fallback = "Использую маршрутизацию приложений без TUN";
        string[] paths;
        (string Adapter, IPAddress IPv4, IPAddress? IPv6) uplink;
        try
        {
            paths = await Task.Run(() => VpnNativeBypass.ResolvePaths(options), lifetime.Token);
            if (paths.Length == 0) throw new IOException("Не найдены пути приложений для правила «Напрямую».");
            uplink = VpnNativeBypass.ReadUplink(_nativeBypass?.Adapter);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or NetworkInformationException)
        {
            await ReleaseNativeBypassLockedAsync();
            ServiceDebugLog.Write("vpn", $"{fallback}: {ServiceDebugLog.Compact(ex.Message)}");
            return true;
        }

        var previous = _nativeBypass;
        if (previous is not null && previous.IsRunning && previous.MatchesUplink(uplink) &&
            previous.Paths.SequenceEqual(paths, StringComparer.OrdinalIgnoreCase)) return false;
        await ReleaseNativeBypassLockedAsync();

        try
        {
            bool hasExistingUdp = await Task.Run(() =>
                ConnectionAnalysisService.HasNetworkUdpBinding(VpnProcessTree.FindLiveApplicationTree(paths)), lifetime.Token);
            if (hasExistingUdp)
            {
                ServiceDebugLog.Write("vpn", "У приложения «Напрямую» уже есть UDP-сокет. Подключаю VPN без смены системного маршрута.");
                return true;
            }
        }
        catch (Exception ex) when (ex is IOException or System.ComponentModel.Win32Exception)
        {
            ServiceDebugLog.Write("vpn", $"Не удалось проверить открытые UDP-сокеты. Использую маршрутизацию приложений без TUN: {ServiceDebugLog.Compact(ex.Message)}");
            return true;
        }

        VpnNativeBypass session;
        try { _nativeBypass = session = await VpnNativeBypass.StartAsync(paths, uplink, lifetime.Token); }
        catch (VpnNativeBypass.UnavailableException ex)
        {
            ServiceDebugLog.Write("vpn", $"{fallback}: {ServiceDebugLog.Compact(ex.Message)}");
            return true;
        }
        catch (VpnNativeBypass.UnconfirmedStopException ex)
        {
            _nativeBypass = ex.Session;
            throw;
        }
        if (_shutdown.IsCancellationRequested)
        {
            Interlocked.Exchange(ref _nativeBypass, null)?.RequestStop();
            lifetime.Token.ThrowIfCancellationRequested();
        }
        _ = MonitorNativeBypassStandbyAsync(session, _shutdown.Token);
        ServiceDebugLog.Write("vpn", $"Прямой маршрут до TUN готов на интерфейсе «{uplink.Adapter}». Уже открытые соединения могут идти напрямую через Xray.");
        return false;
    }

    internal void OnPowerModeChanged(PowerModes mode)
    {
        if (mode == PowerModes.Suspend)
        {
            lock (_connectedTime)
            {
                _power = new(true, 0, 0);
                _connectedTime.Stop();
            }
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

    private void ResumeConnectedTime()
    {
        lock (_connectedTime)
        {
            var power = _power;
            if (ConnectedServer is not null && !power.Suspended && Environment.TickCount64 >= power.ProbeAfter)
                _connectedTime.Start();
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
                if (_connection?.Options.UsesKillSwitch == true &&
                    (_selectedBinding is not { IsRunning: true } binding ||
                     !binding.MatchesUplink(VpnNativeBypass.ReadUplink(binding.Adapter))))
                    throw new IOException("Изменился сетевой интерфейс или остановилась привязка приложений.");
                if (_connection?.NativeBypass is { IsRunning: false })
                    throw new InvalidOperationException("Драйвер прямого маршрута остановился.");
                using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
                timeout.CancelAfter(TimeSpan.FromSeconds(8));
                if (_connection?.Options.UsesKillSwitch == true)
                    await RunCheckedAsync(Guard, ["status"], "Фильтры киллсвитча недоступны", timeout.Token);
                var failures = new System.Collections.Concurrent.ConcurrentQueue<string>();
                var proxy = ReadProbeAsync(VpnProxyProbe.CheckAsync(port, null, timeout.Token,
                    _connection?.ObserveServerPeer, failures.Enqueue), token);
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
                        ResumeConnectedTime();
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
                    foreach (var detail in failures)
                        ServiceDebugLog.Write("vpn", $"SOCKS Xray · HTTPS · {detail}");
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
                    if (_connection is not { } connection) return;
                    var recovery = _recovery = CancellationTokenSource.CreateLinkedTokenSource(_shutdown.Token);
                    await StopProcessesAsync(keepDescendantWatch: connection.Options.UsesKillSwitch);
                    string status = CanRestoreAfterWake() ? "Восстанавливаю VPN после сна…" : "Восстанавливаю VPN после обрыва…";
                    ServiceDebugLog.Write("vpn", status);
                    StatusChanged?.Invoke(status);
                    _ = RecoverConnectionAsync(connection, recovery);
                    return;
                }
                finally { _operation.Release(); }
            }
        }
    }

    private void CancelRecoveryLocked()
    {
        var recovery = _recovery;
        _recovery = null;
        recovery?.Cancel();
    }

    private async Task RecoverConnectionAsync(ConnectionPolicy connection, CancellationTokenSource recovery)
    {
        var token = recovery.Token;
        int retrySeconds = 5;
        try
        {
            while (true)
            {
                await _operation.WaitAsync(token);
                try
                {
                    if (!ReferenceEquals(_recovery, recovery)) return;
                    var power = _power;
                    if (!power.Suspended && Environment.TickCount64 >= power.ProbeAfter)
                    {
                        try
                        {
                            bool guarded = connection.Options.UsesKillSwitch;
                            if (guarded && !await IsKillSwitchArmedAsync(token))
                                await ArmAsync(connection, connection.Paths, token);
                            await ConnectLockedAsync(connection.Options, token, requireArmed: guarded);
                        }
                        catch (Exception ex) when (!token.IsCancellationRequested)
                        {
                            string status = $"Связь с VPN не восстановилась. Повтор через {retrySeconds} с.";
                            ServiceDebugLog.Write("vpn", $"{status} ({ex.GetType().Name})");
                            StatusChanged?.Invoke(status);
                        }
                        if (IsConnected)
                        {
                            _recovery = null;
                            const string restored = "VPN восстановлен.";
                            ServiceDebugLog.Write("vpn", restored);
                            StatusChanged?.Invoke(restored);
                            return;
                        }
                    }
                }
                finally { _operation.Release(); }
                await Task.Delay(TimeSpan.FromSeconds(retrySeconds), token);
                retrySeconds = Math.Min(60, retrySeconds * 2);
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        finally
        {
            await _operation.WaitAsync();
            try
            {
                if (ReferenceEquals(_recovery, recovery)) _recovery = null;
                recovery.Dispose();
            }
            finally { _operation.Release(); }
        }
    }

    private static string DescribeHelpers(string[] paths) => paths.Length == 0 ? "0" :
        $"{paths.Length} ({ServiceDebugLog.Compact(string.Join(", ", paths.Select(Path.GetFileName).Distinct(StringComparer.OrdinalIgnoreCase)), 400)})";

    private async Task TrackDescendantsAsync(ConnectionPolicy connection, CancellationToken token)
    {
        bool updateFailed = false;
        bool waitingForImages = false;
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
                        bool useGuard = connection.Options.UsesKillSwitch;
                        var binding = useGuard ? _selectedBinding : null;
                        var roots = binding is null ? [] :
                            VpnNativeBypass.MergeProtectedRoots(binding.Paths, connection.ProcessTree.LiveRootPaths);
                        // The controller rejects an empty selection. Keep the last confirmed
                        // paths while all images are absent. When an updater restores the same
                        // file, send it again before clearing the warning.
                        bool rootsChanged = binding is not null && (waitingForImages
                            ? roots.Length != 0 : !binding.Paths.SequenceEqual(roots, StringComparer.OrdinalIgnoreCase));
                        bool childrenChanged = updateFailed || !connection.Paths.SequenceEqual(paths, StringComparer.OrdinalIgnoreCase);
                        if (!rootsChanged && !childrenChanged) continue;
                        if (useGuard && childrenChanged && _routingUpdate is not null)
                        {
                            // Tighten the Windows policy before changing Xray routing. Relax only after Xray accepted it.
                            var conservative = connection.Mode == "only"
                                ? connection.Paths.Union(paths, StringComparer.OrdinalIgnoreCase)
                                : connection.Paths.Intersect(paths, StringComparer.OrdinalIgnoreCase);
                            await ArmAsync(connection, conservative.ToArray(), token).ConfigureAwait(false);
                        }
                        if (childrenChanged && _routingUpdate is not null)
                        {
                            var routing = VpnProfiles.BuildConfig(connection.Options, _probePort, useTun: true, paths)["routing"]!;
                            await _routingUpdate.ReplaceAsync(routing, token).ConfigureAwait(false);
                        }
                        if (binding is not null)
                        {
                            // The persistent WFP rules already cover the selected names.
                            // A root-only change needs only a driver update, not a tunnel restart.
                            waitingForImages = roots.Length == 0 && paths.Length == 0;
                            if (!waitingForImages)
                                await binding.UpdateProtectedPathsAsync(roots, paths, token).ConfigureAwait(false);
                            SetProtectionWarning(DescribeMissingApplications(connection.Applications, roots));
                            if (rootsChanged && roots.Length != 0)
                                ServiceDebugLog.Write("vpn", $"Обновлены пути выбранных приложений: {DescribeHelpers(roots)}.");
                        }
                        if (_appRelay is { } relay)
                            await relay.UpdateApplicationsAsync(connection.Applications, paths, token).ConfigureAwait(false);
                        if (useGuard && childrenChanged) await ArmAsync(connection, paths, token).ConfigureAwait(false);
                        connection.Paths = paths;
                        updateFailed = false;
                        if (childrenChanged) ServiceDebugLog.Write("vpn", $"Обновлены правила дочерних процессов: {DescribeHelpers(paths)}.");
                    }
                    finally { _operation.Release(); }
                }
                catch (Exception ex) when (!token.IsCancellationRequested)
                {
                    if (!updateFailed)
                    {
                        ServiceDebugLog.Write("vpn", $"Не удалось обновить правила приложений ({ex.GetType().Name}). Повторяю проверку.");
                        if (connection.Options.UsesKillSwitch && ReferenceEquals(_connection, connection))
                            SetProtectionWarning("Не удалось обновить маршруты приложений. Киллсвитч активен. Повторяю проверку.");
                    }
                    updateFailed = true;
                }
            }
        }
        catch (Exception) when (token.IsCancellationRequested) { }
    }

    private static Task ArmAsync(ConnectionPolicy connection, string[] paths, CancellationToken token) =>
        RunCheckedAsync(Guard, ["arm", connection.Mode, connection.CorePath, Environment.ProcessPath!,
            .. connection.Applications,
            .. paths.SelectMany(path => new[] { "--path", path })],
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

    // Windows can publish routes before Dnscache sees the resolver on the new interface.
    // Keep this wait bounded. The actual HTTPS checks still decide whether the VPN works.
    private static async Task WaitForTunnelDnsAsync(int index, VpnDnsProvider provider, CancellationToken token)
    {
        var target = IPAddress.Parse(VpnProfiles.TunnelDnsAddresses(provider)[0]);
        var timer = Stopwatch.StartNew();
        while (timer.ElapsedMilliseconds < 2000)
        {
            token.ThrowIfCancellationRequested();
            try
            {
                var adapter = NetworkInterface.GetAllNetworkInterfaces()
                    .FirstOrDefault(n => IsOwnAdapter(n.Name) && n.OperationalStatus == OperationalStatus.Up);
                var properties = adapter?.GetIPProperties();
                if (properties?.GetIPv4Properties()?.Index == index && properties.DnsAddresses.Contains(target))
                {
                    ServiceDebugLog.Write("vpn", $"Windows видит DNS {provider} на TUN за {timer.ElapsedMilliseconds} мс.");
                    return;
                }
            }
            catch (NetworkInformationException) { } // Adapter changed during the snapshot.
            await Task.Delay(150, token);
        }
        ServiceDebugLog.Write("vpn", $"Windows пока не показала DNS {provider} на TUN. Проверяю HTTPS.");
    }

    // null = snapshot unavailable, zero = no active adapter, positive = interface index.
    private static bool SelectedAdapterReady(int index, bool ipv6)
    {
        var adapter = NetworkInterface.GetAllNetworkInterfaces().FirstOrDefault(n => IsOwnAdapter(n.Name));
        var properties = adapter?.GetIPProperties();
        if (properties?.GetIPv4Properties()?.Index != index) return false;
        var addresses = properties.UnicastAddresses.Where(item =>
            item.DuplicateAddressDetectionState == DuplicateAddressDetectionState.Preferred)
            .Select(item => item.Address).ToHashSet();
        return addresses.Contains(IPAddress.Parse("198.18.96.1")) &&
            (!ipv6 || addresses.Contains(IPAddress.Parse("fd73:796e:1::1")));
    }

    private static int? ReadTunIndex()
    {
        try
        {
            var adapter = NetworkInterface.GetAllNetworkInterfaces()
                .FirstOrDefault(n => IsOwnAdapter(n.Name) && n.OperationalStatus == OperationalStatus.Up);
            if (adapter is null) return 0;
            var index = adapter.GetIPProperties().GetIPv4Properties()?.Index;
            return index is > 0 ? index : null;
        }
        catch (NetworkInformationException) { return null; }
    }

    private async Task WaitForPreviousTunnelAsync(bool useApplicationRelay, CancellationToken token)
    {
        var elapsed = _lastTunStop is long last ? Environment.TickCount64 - last : long.MaxValue;
        var grace = useApplicationRelay ? 0 : Math.Max(0, TunRestartGraceMs - elapsed);
        if (grace == 0 && ReadTunIndex() == 0) return;
        StatusChanged?.Invoke("Жду завершения предыдущего туннеля…");
        ServiceDebugLog.Write("vpn", "Жду освобождения предыдущего TUN в Windows.");
        if (grace > 0) await Task.Delay(TimeSpan.FromMilliseconds(grace), token);
        await WaitForTunnelReleaseAsync(ReadTunIndex, token);
    }

    internal static async Task WaitForTunnelReleaseAsync(Func<int?> readIndex, CancellationToken token)
    {
        int? index = null;
        for (int i = 0; i < 25; i++)
        {
            token.ThrowIfCancellationRequested();
            index = readIndex();
            if (index == 0) return;
            await Task.Delay(200, token);
        }
        throw new IOException(index is null
            ? "Windows не подтвердила состояние предыдущего адаптера VPN."
            : "Адаптер Nespamfix всё ещё активен. Завершите предыдущий запуск VPN.");
    }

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
                _ when Has("failed to retrieve response for") && Has("context deadline exceeded") =>
                    "Xray не дождался ответа DNS по HTTPS (DoH).",
                _ when Has("failed to retrieve response for") || Has("failed to handle DOH response") =>
                    "Xray не получил корректный ответ DNS по HTTPS (DoH).",
                _ when Has("failed to lookup") || Has("lookup failed") || Has("no such host") ||
                    Has("failed to resolve") || Has("empty response from dns") => "Xray не получил ответ DNS.",
                _ when Has("failed to set interface") || Has("falied to set interface") || Has("failed to bind") ||
                    Has("cannot assign requested address") => "Xray не смог привязать исходящее соединение к сетевому интерфейсу.",
                _ when Has("access permissions") || Has("permission denied") => "Windows запретила Xray открыть сокет.",
                _ when Has("x509:") || Has("failed to verify certificate") => "Xray не смог проверить сертификат.",
                _ when Has("reality") && Has("invalid connection") => "Xray отклонил соединение REALITY.",
                _ when Has("connection reset") || Has("forcibly closed") => "Соединение Xray было сброшено.",
                _ when Has("connection refused") || Has("actively refused") => "Удалённый узел отклонил соединение Xray.",
                _ when Has("no route to host") || Has("network is unreachable") || Has("host is unreachable") =>
                    "Для соединения Xray нет доступного маршрута.",
                _ when Has("tls handshake") || Has("tls:") => "Не удалось установить TLS-соединение Xray.",
                _ when Has("i/o timeout") || Has("timed out") || Has("context deadline exceeded") => "Истекло время ожидания соединения Xray.",
                _ when Has("unexpected eof") => "Соединение Xray закрыто до получения полного ответа.",
                _ when Has("failed to dial") || Has("failed to find an available destination") =>
                    "Xray не смог установить исходящее соединение.",
                _ when Has("failed to process outbound") => "Xray не смог обработать исходящее соединение.",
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
