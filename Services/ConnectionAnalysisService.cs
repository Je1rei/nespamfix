using System.Collections.Concurrent;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Imaging;
using NetFix.Models;
using NetFix.Services.Vpn;

namespace NetFix.Services;

public static class ConnectionAnalysisService
{
    private static readonly ConcurrentDictionary<string, ImageSource?> ProcessIconCache = new(StringComparer.OrdinalIgnoreCase);
    private static readonly ConcurrentDictionary<string, HostsEntryModel> HostsCache = new(StringComparer.OrdinalIgnoreCase);
    private static DateTime _lastHostsRead = DateTime.MinValue;

    private static readonly string[] VpnKeywords =
    [
        "wireguard", "wintun", "tap-windows", "tap adapter", "openvpn", "tailscale", "cloudflare warp", "warp",
        "zerotier", "vpn", "pptp", "l2tp", "sstp", "softether", "ipsec", "amnezia", "outline", "sing-box", "v2ray", "xray", "clash", "hiddify"
    ];

    private static readonly System.Text.RegularExpressions.Regex TunNameRegex =
        new(@"(^|[^a-z])u?tun([^a-z]|\d|$)", System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled);

    private static readonly string[] NotVpnKeywords = ["teredo", "isatap", "6to4", "ip-https", "kernel debug"];

    private static readonly System.Text.RegularExpressions.Regex FilterPseudoAdapterRegex =
        new(@"-(QoS|WFP|Native WiFi|Virtual WiFi)|Packet Scheduler|LightWeight Filter|Filter Driver|-\d{4}$", System.Text.RegularExpressions.RegexOptions.IgnoreCase | System.Text.RegularExpressions.RegexOptions.Compiled);

    private static bool IsFilterPseudoAdapter(string name) => FilterPseudoAdapterRegex.IsMatch(name);

    private static bool LooksLikeVpn(string name, string description)
    {
        if (NotVpnKeywords.Any(k => description.Contains(k, StringComparison.OrdinalIgnoreCase) || name.Contains(k, StringComparison.OrdinalIgnoreCase)))
            return false;
        return VpnKeywords.Any(k => description.Contains(k, StringComparison.OrdinalIgnoreCase) || name.Contains(k, StringComparison.OrdinalIgnoreCase))
            || TunNameRegex.IsMatch(name);
    }

    private static readonly HashSet<string> VirtualKeywords = new(StringComparer.OrdinalIgnoreCase)
    {
        "virtual", "hyper-v", "vethernet", "vmware", "virtualbox", "loopback", "npcap", "winpcap", "docker"
    };

    private static readonly HashSet<string> CommonAppKeys = new(StringComparer.OrdinalIgnoreCase)
    {
        "telegram", "discord", "chrome", "firefox", "msedge", "opera", "brave",
        "steam", "steamwebhelper", "spotify", "epicgameslauncher", "battle.net", "yandex"
    };

    private static readonly HashSet<string> SystemNoiseProcesses = new(StringComparer.OrdinalIgnoreCase)
    {
        "idle", "system", "svchost", "csrss", "wininit", "winlogon", "lsass",
        "services", "smss", "fontdrvhost", "sihost", "dwm", "taskhostw", "dllhost",
        "runtimebroker", "searchhost", "startmenuexperiencehost", "conhost",
        "textinputhost", "ctfmon", "securityhealthservice", "systemsettings",
        "applicationframehost", "shellexperiencehost", "spoolsv", "wudfhost",
        "smartscreen", "searchindexer", "audiodg", "dasHost", "standardcollector.service"
    };

    private static readonly string[] HelperKeywords =
    [
        "webhelper", "helper", "service", "updater", "crashhandler", "broadcast", "overlay", "daemon", "agent"
    ];

    private static readonly ConcurrentDictionary<int, (string ExePath, string FriendlyName)> ProcessInfoCache = new();

    #region Process Listing & Grouping

    public static List<ProcessItemModel> GetRunningProcesses() => ReadProcessGroups(includeBackground: false);

    internal static List<ProcessItemModel> GetRoutingProcessGroups() => ReadProcessGroups(includeBackground: true);

    private static List<ProcessItemModel> ReadProcessGroups(bool includeBackground)
    {
        var pidSocketCounts = includeBackground ? new Dictionary<int, int>()
            : GetRawSocketsForPid(0).GroupBy(s => s.ProcessId).ToDictionary(g => g.Key, g => g.Count());

        var running = Process.GetProcesses();
        var groupedApps = new Dictionary<string, ProcessGroupingInfo>(StringComparer.OrdinalIgnoreCase);

        foreach (var p in running)
        {
            try
            {
                if (p.Id <= 4) continue;
                string rawName = p.ProcessName;

                string windowTitle = "";
                bool hasWindow = false;
                try
                {
                    windowTitle = p.MainWindowTitle?.Trim() ?? "";
                    hasWindow = p.MainWindowHandle != IntPtr.Zero && !string.IsNullOrWhiteSpace(windowTitle);
                }
                catch { }

                if (SystemNoiseProcesses.Contains(rawName) && !hasWindow)
                {
                    continue;
                }

                string exePath;
                string friendlyName;

                if (!includeBackground && ProcessInfoCache.TryGetValue(p.Id, out var cachedInfo))
                {
                    exePath = cachedInfo.ExePath;
                    friendlyName = cachedInfo.FriendlyName;
                }
                else
                {
                    exePath = "";
                    try
                    {
                        exePath = p.MainModule?.FileName ?? "";
                    }
                    catch { }

                    if (string.IsNullOrEmpty(exePath))
                    {
                        exePath = rawName + ".exe";
                    }

                    friendlyName = GetFriendlyAppName(rawName, exePath, windowTitle);
                    if (!includeBackground) ProcessInfoCache[p.Id] = (exePath, friendlyName);
                }

                string appKey = NormalizeAppKey(rawName);

                bool isCommon = CommonAppKeys.Contains(rawName) || CommonAppKeys.Contains(appKey);
                int socketCount = pidSocketCounts.TryGetValue(p.Id, out int cnt) ? cnt : 0;

                if (!groupedApps.TryGetValue(appKey, out var group))
                {
                    group = new ProcessGroupingInfo
                    {
                        AppKey = appKey,
                        FriendlyName = friendlyName,
                        ExePath = exePath,
                        IsCommon = isCommon,
                        HasWindow = hasWindow,
                        WindowTitle = windowTitle
                    };
                    groupedApps[appKey] = group;
                }

                group.ProcessIds.Add(p.Id);
                group.ExecutableNames.Add(Path.GetFileName(exePath));
                if (Path.IsPathFullyQualified(exePath)) group.ExecutablePaths.Add(exePath);
                group.TotalSocketCount += socketCount;

                if (!group.HasWindow && hasWindow)
                {
                    group.HasWindow = true;
                    group.WindowTitle = windowTitle;
                }

                if ((rawName.Equals(appKey, StringComparison.OrdinalIgnoreCase) || string.IsNullOrEmpty(group.ExePath)) &&
                    Path.IsPathFullyQualified(exePath))
                {
                    group.ExePath = exePath;
                }
            }
            catch
            {
            }
            finally { p.Dispose(); }
        }

        var result = new List<ProcessItemModel>();

        foreach (var group in groupedApps.Values)
        {
            if (!includeBackground && !group.HasWindow && !group.IsCommon && group.TotalSocketCount == 0)
            {
                continue;
            }

            var icon = GetIconForProcess(group.ExePath);

            result.Add(new ProcessItemModel
            {
                AppName = group.FriendlyName,
                DisplayName = group.FriendlyName,
                ExePath = group.ExePath,
                AppKey = group.AppKey,
                Icon = icon,
                ProcessIds = group.ProcessIds,
                ExecutableNames = group.ExecutableNames.Order(StringComparer.OrdinalIgnoreCase).ToArray(),
                ExecutablePaths = group.ExecutablePaths.Order(StringComparer.OrdinalIgnoreCase).ToArray(),
                WindowTitle = group.WindowTitle,
                ConnectionCount = group.TotalSocketCount,
                IsCommonApp = group.IsCommon,
                HasWindow = group.HasWindow
            });
        }

        return result
            .OrderByDescending(p => p.IsCommonApp)
            .ThenByDescending(p => p.HasWindow)
            .ThenByDescending(p => p.ConnectionCount)
            .ThenBy(p => p.AppName)
            .ToList();
    }

    private class ProcessGroupingInfo
    {
        public string AppKey { get; set; } = "";
        public string FriendlyName { get; set; } = "";
        public string ExePath { get; set; } = "";
        public List<int> ProcessIds { get; } = [];
        public HashSet<string> ExecutableNames { get; } = new(StringComparer.OrdinalIgnoreCase);
        public HashSet<string> ExecutablePaths { get; } = new(StringComparer.OrdinalIgnoreCase);
        public bool IsCommon { get; set; }
        public bool HasWindow { get; set; }
        public string WindowTitle { get; set; } = "";
        public int TotalSocketCount { get; set; }
    }

    internal static string NormalizeAppKey(string procName)
    {
        string name = procName.ToLowerInvariant();
        if (CodexFamily.IsMember(name)) return "codex";
        if (name.StartsWith("discord")) return "discord";
        if (name.StartsWith("telegram")) return "telegram";
        if (name.StartsWith("steam")) return "steam";
        if (name.StartsWith("chrome")) return "chrome";
        if (name.StartsWith("msedge")) return "msedge";
        if (name.StartsWith("firefox")) return "firefox";
        if (name.StartsWith("opera")) return "opera";
        if (name.StartsWith("brave")) return "brave";
        if (name.StartsWith("spotify")) return "spotify";
        if (name.StartsWith("yandex")) return "yandex";
        return name;
    }

    private static string GetFriendlyAppName(string procName, string exePath, string windowTitle)
    {
        string nameLower = procName.ToLowerInvariant();
        if (CodexFamily.IsMember(nameLower)) return "Codex";
        if (nameLower.StartsWith("discord")) return "Discord";
        if (nameLower.StartsWith("telegram")) return "Telegram";
        if (nameLower.StartsWith("chrome")) return "Google Chrome";
        if (nameLower.StartsWith("msedge")) return "Microsoft Edge";
        if (nameLower.StartsWith("firefox")) return "Mozilla Firefox";
        if (nameLower.StartsWith("opera")) return "Opera";
        if (nameLower.StartsWith("brave")) return "Brave Browser";
        if (nameLower.StartsWith("steam")) return "Steam";
        if (nameLower.StartsWith("spotify")) return "Spotify";
        if (nameLower.StartsWith("yandex")) return "Яндекс Браузер";
        if (nameLower.StartsWith("epicgames")) return "Epic Games";

        if (!string.IsNullOrEmpty(exePath) && File.Exists(exePath))
        {
            try
            {
                var vi = FileVersionInfo.GetVersionInfo(exePath);
                if (!string.IsNullOrWhiteSpace(vi.FileDescription))
                {
                    return vi.FileDescription.Trim();
                }
            }
            catch { }
        }

        return procName;
    }

    internal static ImageSource? GetIconForProcess(string path)
    {
        if (string.IsNullOrEmpty(path)) return null;

        if (ProcessIconCache.TryGetValue(path, out var cached))
        {
            return cached;
        }

        try
        {
            if (File.Exists(path))
            {
                using var icon = Icon.ExtractAssociatedIcon(path);
                if (icon is not null)
                {
                    var bitmap = Imaging.CreateBitmapSourceFromHIcon(
                        icon.Handle,
                        Int32Rect.Empty,
                        BitmapSizeOptions.FromEmptyOptions());
                    bitmap.Freeze();
                    ProcessIconCache[path] = bitmap;
                    return bitmap;
                }
            }
        }
        catch { }

        // A missing file or temporary access failure must not poison future refreshes.
        return null;
    }

    #endregion

    #region Hosts File Management

    public static Dictionary<string, HostsEntryModel> GetHostsEntries()
    {
        if (DateTime.UtcNow - _lastHostsRead < TimeSpan.FromSeconds(5) && !HostsCache.IsEmpty)
        {
            return new Dictionary<string, HostsEntryModel>(HostsCache, StringComparer.OrdinalIgnoreCase);
        }

        var result = new Dictionary<string, HostsEntryModel>(StringComparer.OrdinalIgnoreCase);
        HostsCache.Clear();

        try
        {
            string hostsPath = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.System), @"drivers\etc\hosts");
            if (File.Exists(hostsPath))
            {
                var lines = File.ReadAllLines(hostsPath);
                bool isNetFixSection = false;

                foreach (var rawLine in lines)
                {
                    string line = rawLine.Trim();
                    if (string.IsNullOrWhiteSpace(line)) continue;

                    if (line.Contains("NetFix", StringComparison.OrdinalIgnoreCase))
                    {
                        isNetFixSection = true;
                    }

                    if (line.StartsWith('#')) continue;

                    var parts = line.Split([' ', '\t'], StringSplitOptions.RemoveEmptyEntries);
                    if (parts.Length >= 2)
                    {
                        string ip = parts[0];
                        for (int i = 1; i < parts.Length; i++)
                        {
                            string hostname = parts[i].Trim();
                            if (hostname.StartsWith('#')) break;

                            var entry = new HostsEntryModel
                            {
                                Ip = ip,
                                Hostname = hostname,
                                IsNetFixManaged = isNetFixSection || hostname.Contains("telegram") || hostname.Contains("discord")
                            };
                            result[hostname] = entry;
                            result[ip] = entry;
                            HostsCache[hostname] = entry;
                            HostsCache[ip] = entry;
                        }
                    }
                }
            }
        }
        catch { }

        _lastHostsRead = DateTime.UtcNow;
        return result;
    }

    #endregion

    #region Sockets & Connections Inspection

    private static readonly ConcurrentDictionary<string, (ulong TotalBytes, DateTime Timestamp, double SmoothedSpeed)> SocketTrafficHistory = new();

    public static (List<ConnectionDetailModel> Connections, ConnectionSummaryModel Summary) GetConnectionsForProcess(
        IEnumerable<int> pids,
        DnsEtwMonitor? etwMonitor,
        int tgWsProxyPort,
        bool isTgWsRunning,
        bool isZapretRunning,
        string zapretConfigName,
        string targetAppKey = "") => AnalyzeConnections(pids, etwMonitor, tgWsProxyPort, isTgWsRunning,
            isZapretRunning, zapretConfigName, targetAppKey, ZapretDirectory);

    internal static (List<ConnectionDetailModel> Connections, ConnectionSummaryModel Summary) AnalyzeConnections(
        IEnumerable<int> pids, DnsEtwMonitor? etwMonitor, int tgWsProxyPort, bool isTgWsRunning,
        bool isZapretRunning, string zapretConfigName, string targetAppKey, string zapretDirectory, bool trackTraffic = true,
        bool journalOnly = false)
    {
        var pidSet = new HashSet<int>(pids);
        var rawConnections = GetRawSocketsForPids(pidSet);
        var observed = VpnRuntime.Instance.ReadObservedRoutes();
        AppendObservedUdp(rawConnections, pidSet, observed, DateTime.UtcNow);
        var hosts = GetHostsEntries();
        var adapters = GetAdaptersList();

        var pidProcessInfo = new Dictionary<int, (string Name, string ExePath)>();
        foreach (int pid in pidSet)
        {
            try
            {
                using var p = Process.GetProcessById(pid);
                string exe = "";
                try { exe = p.MainModule?.FileName ?? ""; } catch { }
                pidProcessInfo[pid] = (p.ProcessName, exe);
            }
            catch
            {
                pidProcessInfo[pid] = ("", "");
            }
        }

        string normAppKey = (targetAppKey ?? "").Trim().ToLowerInvariant();
        if (normAppKey.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
        {
            normAppKey = normAppKey[..^4];
        }

        var details = new List<ConnectionDetailModel>();
        int vpnCount = 0;
        int directCount = 0;
        int hostsCount = 0;
        int proxyCount = 0;
        int zapretCount = 0;
        int unconfirmedCount = 0;
        int blockedCount = 0;

        DateTime now = DateTime.UtcNow;

        foreach (var socket in rawConnections)
        {
            if (journalOnly && pidProcessInfo.TryGetValue(socket.ProcessId, out var owner) &&
                ServiceRouteLog.Browser(owner.Name) && ServiceRouteLog.Hint(socket.RemoteAddress) is null) continue;
            string domain = "";
            bool isHosts = false;
            string dnsSource = "DNS / IP";
            string dnsDetails = "";

            if (etwMonitor is not null)
            {
                var etwDomain = etwMonitor.GetDomainForEndpoint(socket.ProcessId, socket.RemoteAddress);
                if (!string.IsNullOrEmpty(etwDomain))
                {
                    domain = etwDomain;
                    dnsSource = "ETW (DNS-Client)";
                }
            }

            if (hosts.TryGetValue(socket.RemoteAddress, out var hostsEntry) ||
                (!string.IsNullOrEmpty(domain) && hosts.TryGetValue(domain, out hostsEntry)))
            {
                isHosts = true;
                domain = string.IsNullOrEmpty(domain) ? hostsEntry.Hostname : domain;
                dnsSource = hostsEntry.IsNetFixManaged ? "hosts (NetFix)" : "hosts-файл";
                dnsDetails = $"Запись в hosts: {hostsEntry.Hostname} ➔ {hostsEntry.Ip}";
                hostsCount++;
            }
            else if (!string.IsNullOrEmpty(domain))
            {
                dnsDetails = $"Резолв через DNS (перехвачено ETW): {domain} ➔ {socket.RemoteAddress}";
            }
            else
            {
                dnsDetails = $"Прямой IP адрес {socket.RemoteAddress}:{socket.RemotePort}";
            }

            bool isProxy = false;
            string proxyName = "Прямое";
            string proxyDetails = "Прямое соединение без локального прокси";

            if ((socket.RemoteAddress == "127.0.0.1" || socket.RemoteAddress == "::1") &&
                socket.RemotePort == tgWsProxyPort && isTgWsRunning)
            {
                isProxy = true;
                proxyName = "TgWsProxy";
                proxyDetails = $"Перенаправлено через TgWsProxy (127.0.0.1:{tgWsProxyPort})";
                proxyCount++;
            }

            string procName = "";
            string procExe = "";
            if (pidProcessInfo.TryGetValue(socket.ProcessId, out var pInfo))
            {
                procName = pInfo.Name;
                procExe = pInfo.ExePath;
            }
            var routingInfo = ResolveSocketRouting(socket, adapters, observed, procExe, procName);
            bool external = !IsLocalAddress(socket.RemoteAddress) && socket.State != "LISTENING";
            if (external)
            {
                if (routingInfo.Egress == VpnEgress.Unknown) unconfirmedCount++;
                else if (routingInfo.Egress == VpnEgress.Block) blockedCount++;
                else if (routingInfo.IsVpn) vpnCount++;
                else directCount++;
            }

            bool zapretActive = false;
            string matchedRule = "Zapret не запущен";
            string packetDetails = "Zapret не запущен";

            if (isZapretRunning && external && routingInfo.Egress is VpnEgress.Proxy or VpnEgress.Unknown or VpnEgress.Block)
            {
                matchedRule = packetDetails = routingInfo.Egress switch
                {
                    VpnEgress.Proxy => "Xray выбрал VPN-сервер для этого соединения.",
                    VpnEgress.Block => "Xray заблокировал соединение.",
                    _ => "Выход Xray не подтверждён.",
                };
            }
            else if (isZapretRunning && external && !isProxy)
            {
                var match = ZapretTrafficMatcher.Match(socket.Protocol, socket.RemoteAddress, socket.RemotePort, domain, zapretDirectory, zapretConfigName);
                zapretActive = match.Handled;
                matchedRule = match.Reason;
                packetDetails = match.Reason;
                if (zapretActive) zapretCount++;
            }
            else if (isZapretRunning)
            {
                matchedRule = "локальное соединение";
                packetDetails = "Локальное соединение, Zapret его не касается";
            }

            string connKey = $"{socket.Protocol}_{socket.LocalAddress}:{socket.LocalPort}->{socket.RemoteAddress}:{socket.RemotePort}";
            ulong currentTotal = socket.BytesIn + socket.BytesOut;
            double delta = 0;
            double bytesPerSec = 0;

            if (trackTraffic && SocketTrafficHistory.TryGetValue(connKey, out var prev))
            {
                double elapsed = (now - prev.Timestamp).TotalSeconds;
                if (elapsed >= 0.2 && currentTotal >= prev.TotalBytes)
                {
                    delta = currentTotal - prev.TotalBytes;
                    double instantSpeed = delta / elapsed;

                    if (instantSpeed > 1_000_000_000) instantSpeed = 0;

                    bytesPerSec = prev.SmoothedSpeed > 0
                        ? (prev.SmoothedSpeed * 0.5) + (instantSpeed * 0.5)
                        : instantSpeed;
                }
                else if (elapsed >= 0.2)
                {
                    bytesPerSec = prev.SmoothedSpeed * 0.4;
                }
                else
                {
                    bytesPerSec = prev.SmoothedSpeed;
                }
            }
            else
            {
                delta = 0;
                bytesPerSec = 0;
            }

            if (bytesPerSec < 80) bytesPerSec = 0;

            if (trackTraffic) SocketTrafficHistory[connKey] = (currentTotal, now, bytesPerSec);

            if (routingInfo.Egress is VpnEgress.Proxy or VpnEgress.Unknown)
            {
                var vpn = VpnRuntime.Instance;
                routingInfo = routingInfo with
                {
                    AppExcluded = vpn.IsExcludedApplication(procExe, procName),
                    VpnDns = routingInfo.Egress == VpnEgress.Proxy && vpn.IsTunnelDns(socket.RemoteAddress, socket.RemotePort),
                };
            }

            string normProcName = procName.ToLowerInvariant();

            bool isMainProc = !string.IsNullOrEmpty(normAppKey) &&
                (normProcName.Equals(normAppKey, StringComparison.OrdinalIgnoreCase) ||
                 normProcName.StartsWith(normAppKey + ".", StringComparison.OrdinalIgnoreCase));

            bool isSecondary = !string.IsNullOrEmpty(normProcName) &&
                HelperKeywords.Any(k => normProcName.Contains(k, StringComparison.OrdinalIgnoreCase));

            var item = new ConnectionDetailModel
            {
                Protocol = socket.Protocol,
                LocalAddress = socket.LocalAddress,
                LocalPort = socket.LocalPort,
                RemoteAddress = socket.RemoteAddress,
                RemotePort = socket.RemotePort,
                State = socket.State,
                ProcessId = socket.ProcessId,
                ProcessName = procName,
                ExecutablePath = string.IsNullOrEmpty(procExe) ? null : procExe,
                IsMainProcessOfGroup = isMainProc,
                IsSecondaryProcess = isSecondary,
                TotalBytesIn = socket.BytesIn,
                TotalBytesOut = socket.BytesOut,
                DeltaBytes = delta,
                BytesPerSec = bytesPerSec,
                Dns = new LayerDnsInfo
                {
                    Domain = domain,
                    Source = dnsSource,
                    IsHosts = isHosts,
                    Details = dnsDetails
                },
                Routing = routingInfo,
                PacketFilter = new LayerPacketFilterInfo
                {
                    IsZapretActive = zapretActive,
                    ServiceStatus = isZapretRunning ? "Запущен" : "Остановлен",
                    ConfigName = zapretConfigName,
                    MatchedRule = matchedRule,
                    Details = packetDetails
                },
                Proxy = new LayerProxyInfo
                {
                    HasProxy = isProxy,
                    ProxyName = proxyName,
                    ProxyPort = isProxy ? tgWsProxyPort : 0,
                    Details = proxyDetails
                }
            };

            details.Add(item);
        }

        if (trackTraffic && SocketTrafficHistory.Count > 1000)
        {
            var cutoff = now.AddMinutes(-5);
            foreach (var kvp in SocketTrafficHistory)
            {
                if (kvp.Value.Timestamp < cutoff)
                {
                    SocketTrafficHistory.TryRemove(kvp.Key, out _);
                }
            }
        }

        RankAndSortConnections(details);

        int internetCount = details.Count(d => d.IsExternal);
        string summaryText = details.Count == 0
            ? "Нет активных соединений"
            : $"В интернет: {internetCount} · {vpnCount} через VPN, {directCount} напрямую";
        if (unconfirmedCount > 0) summaryText += $" · {unconfirmedCount} без подтверждённого выхода";
        if (blockedCount > 0) summaryText += $" · {blockedCount} заблокировано";

        var stateCounts = details
            .Where(d => d.Protocol.StartsWith("TCP", StringComparison.OrdinalIgnoreCase) && d.State != "LISTENING")
            .GroupBy(d => d.State)
            .ToDictionary(g => g.Key, g => g.Count());

        var summary = new ConnectionSummaryModel
        {
            InternetCount = internetCount,
            LocalCount = details.Count - internetCount,
            StateCounts = stateCounts,
            TotalCount = details.Count,
            VpnCount = vpnCount,
            DirectCount = directCount,
            UnconfirmedCount = unconfirmedCount,
            BlockedCount = blockedCount,
            HostsCount = hostsCount,
            ProxyCount = proxyCount,
            ZapretCount = zapretCount,
            SummaryText = summaryText
        };

        return (details, summary);
    }

    private static VpnEgress? TryObservedExit(RawSocketInfo socket,
        Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> observed)
    {
        if (socket.LocalPort <= 0 || socket.RemotePort <= 0 || !IPAddress.TryParse(socket.LocalAddress, out var local) ||
            !IPAddress.TryParse(socket.RemoteAddress, out var remote)) return null;
        var protocol = socket.Protocol.StartsWith("UDP", StringComparison.Ordinal) ? "UDP" : "TCP";
        var key = new VpnObservedRoutes.Socket(protocol, VpnObservedRoutes.Endpoint(local, socket.LocalPort),
            VpnObservedRoutes.Endpoint(remote, socket.RemotePort));
        return observed.TryGetValue(key, out var result) ? result.Egress : null;
    }

    private static void AppendObservedUdp(List<RawSocketInfo> connections, HashSet<int> pids,
        Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> observed, DateTime now)
    {
        var ports = connections.Where(s => s.Protocol.StartsWith("UDP", StringComparison.Ordinal)).Select(s => s.LocalPort).ToHashSet();
        var udp = observed.Where(item => item.Key.Protocol == "UDP" && ports.Contains(item.Key.Local.Port) &&
            now - item.Value.SeenAt <= TimeSpan.FromSeconds(60)).ToArray();
        if (udp.Length == 0) return;

        // Windows only reports bound UDP ports. Attribute a recent TUN observation only if the owner is unambiguous.
        var bindings = new List<RawSocketInfo>();
        GetUdpConnections(AF_INET, null, bindings);
        GetUdpConnections(AF_INET6, null, bindings);
        var byPort = bindings.ToLookup(s => s.LocalPort);
        var processStarts = new Dictionary<int, DateTime>();
        foreach (var (socket, observation) in udp)
        {
            var owners = byPort[socket.Local.Port].Where(binding => IPAddress.TryParse(binding.LocalAddress, out var address) &&
                (address.Equals(IPAddress.Any) && socket.Local.AddressFamily == AddressFamily.InterNetwork ||
                 address.Equals(IPAddress.IPv6Any) || VpnObservedRoutes.Endpoint(address, socket.Local.Port).Equals(socket.Local)))
                .Select(s => s.ProcessId).Distinct().Take(2).ToArray();
            if (owners.Length != 1 || !pids.Contains(owners[0])) continue;
            int pid = owners[0];
            if (!processStarts.TryGetValue(pid, out var started))
            {
                try
                {
                    using var process = Process.GetProcessById(pid);
                    started = process.StartTime.ToUniversalTime();
                }
                catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or System.ComponentModel.Win32Exception)
                {
                    started = DateTime.MaxValue;
                }
                processStarts[pid] = started;
            }
            if (started > observation.SeenAt) continue;
            connections.Add(new RawSocketInfo("UDP", socket.Local.Address.ToString(), socket.Local.Port,
                socket.Remote.Address.ToString(), socket.Remote.Port, "OBSERVED", pid));
        }
    }

    private static void RankAndSortConnections(List<ConnectionDetailModel> list)
    {
        if (list.Count == 0) return;

        foreach (var c in list) c.IsPrimary = false;

        var nonLoopbackNonListening = list.Where(c => c.State != "LISTENING" && !c.IsLoopback).ToList();
        var candidates = nonLoopbackNonListening.Count > 0 ? nonLoopbackNonListening : list;

        var primary = candidates
            .OrderByDescending(c => c.IsMainProcessOfGroup)
            .ThenByDescending(c => !c.IsSecondaryProcess)
            .ThenByDescending(c => GetEstablishedExternalScore(c))
            .ThenByDescending(c => c.BytesPerSec > 0)
            .ThenByDescending(c => c.BytesPerSec)
            .ThenByDescending(c => c.TotalBytes)
            .ThenByDescending(c => GetModifierScore(c))
            .ThenBy(c => c.RemoteAddress)
            .FirstOrDefault();

        if (primary is not null)
        {
            primary.IsPrimary = true;
            list.Remove(primary);
            list.Insert(0, primary);
        }
    }

    private static int GetEstablishedExternalScore(ConnectionDetailModel c)
    {
        int score = 0;
        if (c.State == "ESTABLISHED" && !c.IsLoopback && !c.IsPrivateIp) score = 1000;
        else if (c.State == "ESTABLISHED" && !c.IsLoopback) score = 750;
        else if (c.State == "ESTABLISHED") score = 500;
        else if (c.State is "SYN_SENT" or "SYN_RCVD") score = 400;
        else if (c.State is "TIME_WAIT" or "CLOSE_WAIT") score = 200;
        else if (c.State != "LISTENING") score = 100;

        return score;
    }

    private static int GetModifierScore(ConnectionDetailModel c)
    {
        int score = 0;
        if (c.PacketFilter.IsZapretActive) score += 100;
        if (c.Routing.IsVpn) score += 100;
        if (c.Proxy.HasProxy) score += 100;
        return score;
    }

    public static string ZapretDirectory { get; set; } = @"C:\Nespamfix\Zapret";

    private static bool IsLocalAddress(string ip) =>
        ip is "127.0.0.1" or "::1" or "0.0.0.0" or "::" or "*" or "" || ip.StartsWith("127.", StringComparison.Ordinal);

    private static uint? BestInterfaceFor(IPAddress ip)
    {
        if (ip.IsIPv4MappedToIPv6) ip = ip.MapToIPv4();
        if (ip.AddressFamily == AddressFamily.InterNetwork)
        {
            uint destAddr = BitConverter.ToUInt32(ip.GetAddressBytes(), 0);
            return GetBestInterface(destAddr, out uint index) == 0 ? index : null;
        }
        if (ip.AddressFamily == AddressFamily.InterNetworkV6)
        {
            var sockaddr = new byte[28];
            sockaddr[0] = 23;
            Array.Copy(ip.GetAddressBytes(), 0, sockaddr, 8, 16);
            BitConverter.GetBytes((uint)ip.ScopeId).CopyTo(sockaddr, 24);
            return GetBestInterfaceEx(sockaddr, out uint index) == 0 ? index : null;
        }
        return null;
    }

    private static LayerRoutingInfo ResolveSocketRouting(RawSocketInfo socket, List<NetworkAdapterInfo> adapters,
        Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> observed, string executable, string processName)
    {
        var route = ResolveRoutingForEndpoint(socket.RemoteAddress, adapters, socket.LocalAddress);
        if (TryObservedExit(socket, observed) is { } egress)
            return route with { Egress = egress, IsVpn = egress == VpnEgress.Proxy };
        if (route.AdapterName.Equals("Nespamfix VPN", StringComparison.OrdinalIgnoreCase))
            return route with { Egress = VpnEgress.Unknown, IsVpn = false };
        if (!route.IsVpn && !IsLocalAddress(socket.RemoteAddress) && socket.State != "LISTENING" &&
            VpnRuntime.Instance.ExpectsRelayRoute(executable, processName))
        {
            return route with
            {
                Egress = VpnEgress.Unknown,
                Details = "Для приложения включена маршрутизация VPN. Системный интерфейс не подтверждает выход соединения.",
            };
        }
        return route;
    }

    private static LayerRoutingInfo ResolveRoutingForEndpoint(string remoteIp, List<NetworkAdapterInfo> adapters, string localIp)
    {
        if (IsLocalAddress(remoteIp))
        {
            return new LayerRoutingInfo
            {
                AdapterName = "Loopback",
                AdapterDescription = "Локальный интерфейс",
                AdapterType = "Локальный",
                IsVpn = false,
                InterfaceIndex = 1,
                Gateway = "127.0.0.1",
                Details = "Локальный сокет (трафик не покидает систему)"
            };
        }

        try
        {
            IPAddress.TryParse(localIp, out var local);
            if (local?.IsIPv4MappedToIPv6 == true) local = local.MapToIPv4();
            var matched = adapters.FirstOrDefault(adapter => adapter.Addresses.Contains(local));
            uint? ifIndex = null;
            if (matched is not null)
                ifIndex = local?.AddressFamily == AddressFamily.InterNetworkV6 ? matched.Ipv6Index : matched.Index;
            else if (IPAddress.TryParse(remoteIp, out var ip) && BestInterfaceFor(ip) is uint best && best > 0)
            {
                ifIndex = best;
                matched = adapters.FirstOrDefault(a => a.Index == best || a.Ipv6Index == best);
            }
            if (matched is not null)
            {
                return new LayerRoutingInfo
                {
                    AdapterName = matched.Name,
                    AdapterDescription = matched.Description,
                    AdapterType = matched.Type,
                    IsVpn = matched.IsVpn,
                    InterfaceIndex = ifIndex ?? matched.Index,
                    Gateway = matched.Gateways,
                    Details = $"Интерфейс сокета: {matched.Name} ({matched.Type})"
                };
            }
        }
        catch (Exception ex)
        {
            System.Diagnostics.Debug.WriteLine($"Routing for {remoteIp} failed: {ex.Message}");
        }

        var defaultAdapter = adapters.FirstOrDefault(a => a.IsDefaultGateway) ?? adapters.FirstOrDefault();
        return new LayerRoutingInfo
        {
            AdapterName = defaultAdapter?.Name ?? "Основной адаптер",
            AdapterDescription = defaultAdapter?.Description ?? "",
            AdapterType = defaultAdapter?.Type ?? "Физический",
            IsVpn = defaultAdapter?.IsVpn ?? false,
            InterfaceIndex = defaultAdapter?.Index ?? 0,
            Gateway = defaultAdapter?.Gateways ?? "",
            Details = $"Маршрут по умолчанию через {defaultAdapter?.Name}"
        };
    }

    #endregion

    #region System Overview

    private static readonly ConcurrentDictionary<(int Pid, long StartTicks), (TimeSpan CpuTime, DateTime Timestamp)> ProcessCpuHistory = new();
    private static readonly ConcurrentDictionary<int, (ulong TotalBytes, DateTime Timestamp, double SmoothedSpeed)> ProcessNetworkHistory = new();

    public static void ResetCpuHistory()
    {
        ProcessCpuHistory.Clear();
        ProcessNetworkHistory.Clear();
        ProcessInfoCache.Clear();
    }

    public static SystemOverviewModel GetSystemOverview(int tgWsProxyPort, string zapretConfigName)
    {
        var adapters = GetAdaptersList();
        var defaultAdapter = adapters.FirstOrDefault(a => a.IsDefaultGateway);
        var hosts = GetHostsEntries();

        bool winDivertLoaded = IsWinDivertLoaded();
        string zapretStatus = winDivertLoaded ? "Работает" : "Выключен";

        bool tgWsRunning = Process.GetProcessesByName("TgWsProxy").Length > 0;
        int tgWsConns = CountClientsOfPort(tgWsProxyPort);

        var allDns = adapters
            .SelectMany(a => a.DnsServers.Split(',', StringSplitOptions.RemoveEmptyEntries))
            .Select(d => d.Trim())
            .Distinct()
            .ToList();

        var activeProcesses = GetActiveProcessesActivity(adapters, hosts, ZapretServiceController.IsWinwsRunning(), tgWsProxyPort, zapretConfigName);

        return new SystemOverviewModel
        {
            Adapters = adapters,
            DefaultRouteAdapter = defaultAdapter != null ? $"{defaultAdapter.Name} ({defaultAdapter.Type})" : "Не определён",
            DnsServers = allDns,
            HostsEntries = hosts.Values.DistinctBy(h => h.Hostname).ToList(),
            WinDivertLoaded = winDivertLoaded,
            ZapretStatus = zapretStatus,
            ZapretConfig = string.IsNullOrEmpty(zapretConfigName) ? "general (ALT2).bat" : zapretConfigName,
            TgWsProxyRunning = tgWsRunning,
            TgWsProxyPort = tgWsProxyPort,
            TgWsProxyConnectionsCount = tgWsConns,
            ActiveProcesses = activeProcesses
        };
    }

    private static List<SystemProcessActivityModel> GetActiveProcessesActivity(List<NetworkAdapterInfo> adapters, Dictionary<string, HostsEntryModel> hosts, bool isZapretRunning, int tgWsPort, string zapretConfigName)
    {
        var result = new List<SystemProcessActivityModel>();
        var allSockets = GetRawSocketsForPid(0);
        var socketsByPid = allSockets.GroupBy(s => s.ProcessId).ToDictionary(g => g.Key, g => g.ToList());

        DateTime now = DateTime.UtcNow;
        int cpuCores = Math.Max(1, Environment.ProcessorCount);


        var observed = VpnRuntime.Instance.ReadObservedRoutes();
        var activePidKeys = new HashSet<(int Pid, long StartTicks)>();
        var activePids = new HashSet<int>();

        foreach (var (pid, sockets) in socketsByPid)
        {
            if (pid <= 4 || sockets.Count == 0) continue;
            activePids.Add(pid);

            string procName = "";
            string windowTitle = "";
            string exePath = "";
            long ramBytes = 0;
            double? cpuPercent = null;
            long startTicks = 0;

            try
            {
                using var p = Process.GetProcessById(pid);
                procName = p.ProcessName;

                try
                {
                    windowTitle = p.MainWindowTitle?.Trim() ?? "";
                }
                catch { }

                try
                {
                    exePath = p.MainModule?.FileName ?? "";
                }
                catch { }

                try
                {
                    ramBytes = p.WorkingSet64;
                }
                catch { }

                try
                {
                    startTicks = p.StartTime.Ticks;
                    var cpuTime = p.TotalProcessorTime;
                    var key = (pid, startTicks);
                    activePidKeys.Add(key);

                    if (ProcessCpuHistory.TryGetValue(key, out var prev))
                    {
                        double elapsedMs = (now - prev.Timestamp).TotalMilliseconds;
                        if (elapsedMs >= 400)
                        {
                            double cpuDeltaMs = (cpuTime - prev.CpuTime).TotalMilliseconds;
                            if (cpuDeltaMs >= 0)
                            {
                                double calculated = (cpuDeltaMs / (elapsedMs * cpuCores)) * 100.0;
                                cpuPercent = Math.Clamp(calculated, 0.0, 100.0);
                                ProcessCpuHistory[key] = (cpuTime, now);
                            }
                        }
                    }
                    else
                    {
                        ProcessCpuHistory[key] = (cpuTime, now);
                        cpuPercent = null;
                    }
                }
                catch
                {
                    cpuPercent = null;
                }
            }
            catch
            {
                continue;
            }

            if (string.IsNullOrEmpty(procName)) continue;

            bool hasVpn = false;
            bool hasDirect = false;
            bool hasUnconfirmed = false;
            bool hasBlocked = false;
            bool hasZapret = false;
            bool hasProxy = false;
            bool hasHosts = false;

            ulong procTotalBytes = 0;

            foreach (var s in sockets)
            {
                bool external = !IsLocalAddress(s.RemoteAddress) && s.State != "LISTENING";
                bool direct = false;
                if (external)
                {
                    var route = ResolveSocketRouting(s, adapters, observed, exePath, procName);
                    hasVpn |= route.IsVpn;
                    hasUnconfirmed |= route.Egress == VpnEgress.Unknown;
                    hasBlocked |= route.Egress == VpnEgress.Block;
                    direct = !route.IsVpn && route.Egress is not (VpnEgress.Unknown or VpnEgress.Block);
                    hasDirect |= direct;
                }

                if (IsLocalAddress(s.RemoteAddress) && s.RemotePort == tgWsPort)
                {
                    hasProxy = true;
                }

                if (isZapretRunning && direct && !hasZapret &&
                    ZapretTrafficMatcher.Match(s.Protocol, s.RemoteAddress, s.RemotePort, "", ZapretDirectory, zapretConfigName).Handled)
                {
                    hasZapret = true;
                }

                if (hosts.ContainsKey(s.RemoteAddress))
                {
                    hasHosts = true;
                }

                procTotalBytes += s.BytesIn + s.BytesOut;
            }

            double procBytesPerSec = 0;
            if (ProcessNetworkHistory.TryGetValue(pid, out var prevNet))
            {
                double elapsedSec = (now - prevNet.Timestamp).TotalSeconds;
                if (elapsedSec >= 0.2 && procTotalBytes >= prevNet.TotalBytes)
                {
                    double delta = procTotalBytes - prevNet.TotalBytes;
                    double instantSpeed = delta / elapsedSec;
                    if (instantSpeed < 2_000_000_000)
                    {
                        procBytesPerSec = prevNet.SmoothedSpeed > 0
                            ? (prevNet.SmoothedSpeed * 0.4) + (instantSpeed * 0.6)
                            : instantSpeed;
                    }
                }
                else if (elapsedSec >= 0.2)
                {
                    procBytesPerSec = prevNet.SmoothedSpeed * 0.3;
                }
                else
                {
                    procBytesPerSec = prevNet.SmoothedSpeed;
                }
            }

            if (procBytesPerSec < 50) procBytesPerSec = 0;
            ProcessNetworkHistory[pid] = (procTotalBytes, now, procBytesPerSec);

            var icon = GetIconForProcess(exePath);

            var modifiers = new List<string>();
            if (hasZapret) modifiers.Add("Правило Zapret");
            if (hasProxy) modifiers.Add("TgWsProxy");
            if (hasHosts) modifiers.Add("hosts");
            var routes = new List<string>();
            if (hasVpn) routes.Add("VPN");
            if (hasDirect) routes.Add("Напрямую");
            if (hasUnconfirmed) routes.Add("TUN · выход не подтверждён");
            if (hasBlocked) routes.Add("Заблокировано");

            result.Add(new SystemProcessActivityModel
            {
                ProcessId = pid,
                ProcessName = procName,
                WindowTitle = windowTitle,
                Icon = icon,
                CpuPercent = cpuPercent,
                RamBytes = ramBytes,
                BytesPerSec = procBytesPerSec,
                TotalBytes = procTotalBytes,
                SocketsCount = sockets.Count,
                PrimaryRoute = routes.Count > 0 ? string.Join(" / ", routes) : "Локально",
                RouteModifiers = modifiers
            });
        }

        if (ProcessCpuHistory.Count > 200)
        {
            foreach (var k in ProcessCpuHistory.Keys)
            {
                if (!activePidKeys.Contains(k))
                {
                    ProcessCpuHistory.TryRemove(k, out _);
                }
            }
        }

        if (ProcessNetworkHistory.Count > 200)
        {
            foreach (var k in ProcessNetworkHistory.Keys)
            {
                if (!activePids.Contains(k))
                {
                    ProcessNetworkHistory.TryRemove(k, out _);
                }
            }
        }

        return result;
    }

    private static bool IsWinDivertLoaded()
    {
        try
        {
            if (ZapretServiceController.GetWinwsProcesses().Length > 0) return true;
            if (Process.GetProcessesByName("windivert").Length > 0) return true;
            if (Process.GetProcessesByName("nfqws").Length > 0) return true;
        }
        catch { }

        return false;
    }

    private static int CountClientsOfPort(int port)
    {
        try
        {
            var tcpConnections = GetRawSocketsForPid(0);
            return tcpConnections.Count(c => c.RemotePort == port && IsLocalAddress(c.RemoteAddress) && c.State == "ESTABLISHED");
        }
        catch
        {
            return 0;
        }
    }

    public static List<NetworkAdapterInfo> GetAdaptersList()
    {
        var result = new List<NetworkAdapterInfo>();
        try
        {
            var interfaces = NetworkInterface.GetAllNetworkInterfaces();

            uint defaultIfIndex = 0;
            if (GetBestInterface(0x08080808, out uint bestIdx) == 0)
            {
                defaultIfIndex = bestIdx;
            }

            foreach (var nic in interfaces)
            {
                if (nic.OperationalStatus != OperationalStatus.Up || nic.NetworkInterfaceType == NetworkInterfaceType.Loopback)
                    continue;

                var ipProps = nic.GetIPProperties();
                uint ifIndex = 0;
                uint ipv6Index = 0;
                try { ifIndex = (uint)(ipProps.GetIPv4Properties()?.Index ?? 0); }
                catch (NetworkInformationException) { }
                try { ipv6Index = (uint)(ipProps.GetIPv6Properties()?.Index ?? 0); }
                catch (NetworkInformationException) { }

                string desc = nic.Description;
                string name = nic.Name;
                if (NotVpnKeywords.Any(k => desc.Contains(k, StringComparison.OrdinalIgnoreCase) || name.Contains(k, StringComparison.OrdinalIgnoreCase)))
                    continue;
                if (IsFilterPseudoAdapter(name) || !ipProps.UnicastAddresses.Any())
                    continue;

                bool isVpn = LooksLikeVpn(name, desc);

                bool isVirtual = !isVpn && VirtualKeywords.Any(k => desc.Contains(k, StringComparison.OrdinalIgnoreCase) ||
                                                                   name.Contains(k, StringComparison.OrdinalIgnoreCase));

                string type;
                if (isVpn)
                {
                    type = "VPN";
                }
                else if (isVirtual)
                {
                    type = "Виртуальный";
                }
                else if (nic.NetworkInterfaceType == NetworkInterfaceType.Wireless80211 ||
                         name.Contains("Wi-Fi", StringComparison.OrdinalIgnoreCase))
                {
                    type = "Wi-Fi";
                }
                else
                {
                    type = "Ethernet";
                }

                var unicast = string.Join(", ", ipProps.UnicastAddresses
                    .Where(u => u.Address.AddressFamily == AddressFamily.InterNetwork)
                    .Select(u => u.Address.ToString()));

                var gateways = string.Join(", ", ipProps.GatewayAddresses
                    .Select(g => g.Address.ToString()));

                var dns = string.Join(", ", ipProps.DnsAddresses
                    .Select(d => d.ToString()));

                bool isDefault = defaultIfIndex > 0 && (ifIndex == defaultIfIndex || ipv6Index == defaultIfIndex);

                result.Add(new NetworkAdapterInfo
                {
                    Index = ifIndex,
                    Ipv6Index = ipv6Index,
                    Name = name,
                    Description = desc,
                    Type = type,
                    IsVpn = isVpn,
                    IsDefaultGateway = isDefault,
                    IpAddresses = string.IsNullOrEmpty(unicast) ? "Нет IPv4" : unicast,
                    Addresses = ipProps.UnicastAddresses.Select(u => VpnObservedRoutes.Endpoint(u.Address, 0).Address).ToArray(),
                    Gateways = string.IsNullOrEmpty(gateways) ? "-" : gateways,
                    DnsServers = string.IsNullOrEmpty(dns) ? "-" : dns,
                    Status = nic.OperationalStatus == OperationalStatus.Up ? "Подключено" : "Отключено"
                });
            }
        }
        catch (Exception ex)
        {
            System.Diagnostics.Debug.WriteLine($"Adapters list failed: {ex.Message}");
        }

        return result
            .OrderByDescending(a => a.IsDefaultGateway)
            .ThenByDescending(a => a.IsVpn)
            .ThenBy(a => a.Name)
            .ToList();
    }

    #endregion

    #region Win32 IP Helper P/Invoke

    internal record RawSocketInfo(string Protocol, string LocalAddress, int LocalPort, string RemoteAddress, int RemotePort, string State, int ProcessId, ulong BytesIn = 0, ulong BytesOut = 0)
    { public bool TrafficMeasured { get; init; } }

    internal static ILookup<(string Address, int Port), (string Adapter, string State)> ReadTcpEgress(int pid)
    {
        var adapters = GetAdaptersList();
        return GetRawSocketsForPid(pid).Where(socket => socket.Protocol.StartsWith("TCP", StringComparison.Ordinal) &&
                socket.RemotePort > 0 && !IsLocalAddress(socket.RemoteAddress))
            .Select(socket =>
            {
                IPAddress.TryParse(socket.LocalAddress, out var address);
                if (address?.IsIPv4MappedToIPv6 == true) address = address.MapToIPv4();
                return (socket, adapter: adapters.FirstOrDefault(adapter => adapter.Addresses.Contains(address)));
            })
            .Where(item => item.adapter is not null)
            .ToLookup(item => (item.socket.RemoteAddress, item.socket.RemotePort),
                item => (item.adapter!.Name, item.socket.State));
    }

    internal static List<RawSocketInfo> GetRawSocketsForPid(int targetPid)
    {
        return GetRawSocketsForPids(targetPid == 0 ? null : [targetPid]);
    }

    private static List<RawSocketInfo> GetRawSocketsForPids(HashSet<int>? pids)
    {
        var result = new List<RawSocketInfo>();

        GetTcpConnections(AF_INET, pids, result);
        GetTcpConnections(AF_INET6, pids, result);
        GetUdpConnections(AF_INET, pids, result);
        GetUdpConnections(AF_INET6, pids, result);

        return result;
    }

    internal static VpnEgress HomeSocketEgress(RawSocketInfo socket, List<NetworkAdapterInfo> adapters,
        Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> observed, string executable, string processName)
    {
        if (TryObservedExit(socket, observed) is { } exit) return exit;
        if (!IPAddress.TryParse(socket.LocalAddress, out var address)) return VpnEgress.Unknown;
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        var adapter = adapters.FirstOrDefault(a => a.Addresses.Contains(address));
        if (adapter is null || adapter.IsVpn || VpnRuntime.IsOwnAdapter(adapter.Name))
            return VpnEgress.Unknown;
        if (VpnRuntime.Instance.IsConnected && (string.IsNullOrEmpty(processName) ||
            VpnRuntime.Instance.ExpectsRelayRoute(executable, processName)))
            return VpnEgress.Unknown;
        return VpnEgress.Direct;
    }
    internal static List<RawSocketInfo> HomeTcpConnections(bool measureTraffic = false, int relayPort = 0, int relayPid = 0, int sampleNumber = 0)
    {
        var sockets = new List<RawSocketInfo>();
        GetTcpConnections(AF_INET, null, sockets, passive: true, homeTrafficBudget: measureTraffic ? 256 : 0, relayPort: relayPort, relayPid: relayPid, homeOffset: sampleNumber / 2 * 256);
        if (System.Net.Sockets.Socket.OSSupportsIPv6)
            GetTcpConnections(AF_INET6, null, sockets, passive: true, homeTrafficBudget: measureTraffic ? 256 : 0, relayPort: relayPort, relayPid: relayPid, homeOffset: sampleNumber / 2 * 256);
        return sockets;
    }

    internal static List<RawSocketInfo> GameSockets(HashSet<int> pids)
    {
        var sockets = new List<RawSocketInfo>();
        if (pids.Count == 0) return sockets;
        foreach (var family in new[] { AF_INET, AF_INET6 })
        {
            GetTcpConnections(family, pids, sockets, passive: true);
            if (!GetUdpConnections(family, pids, sockets))
                throw new IOException("Не удалось прочитать UDP-порты.");
        }
        return sockets;
    }

    private static void GetTcpConnections(uint af, HashSet<int>? targetPids, List<RawSocketInfo> result, bool passive = false, int homeTrafficBudget = 0, int relayPort = 0, int relayPid = 0, int homeOffset = 0)
    {
        int size = 0;
        uint status = GetExtendedTcpTable(IntPtr.Zero, ref size, true, af, TCP_TABLE_CLASS.TCP_TABLE_OWNER_PID_ALL, 0);
        if (size == 0 && passive && status != 0) throw new IOException("Нет данных TCP.");
        if (size == 0) return;

        IntPtr buffer = Marshal.AllocHGlobal(size);
        try
        {
            status = GetExtendedTcpTable(buffer, ref size, true, af, TCP_TABLE_CLASS.TCP_TABLE_OWNER_PID_ALL, 0);
            for (int attempt = 0; passive && status == 122 && size > 0 && attempt < 2; attempt++)
            {
                buffer = Marshal.ReAllocHGlobal(buffer, (IntPtr)size);
                status = GetExtendedTcpTable(buffer, ref size, true, af, TCP_TABLE_CLASS.TCP_TABLE_OWNER_PID_ALL, 0);
            }
            if (status != 0 && passive) throw new IOException("Не удалось прочитать TCP-соединения.");
            if (status != 0) return;

            int numEntries = Marshal.ReadInt32(buffer);
            IntPtr rowPtr = IntPtr.Add(buffer, 4);

            if (af == AF_INET)
            {
                int rowSize = Marshal.SizeOf<MIB_TCPROW_OWNER_PID>();
                for (int i = 0; i < numEntries; i++)
                {
                    if (homeOffset > 0) rowPtr = IntPtr.Add(buffer, 4 + ((i + homeOffset) % numEntries) * rowSize);
                    var row = Marshal.PtrToStructure<MIB_TCPROW_OWNER_PID>(rowPtr);
                    int pid = (int)row.dwOwningPid;
                    if (targetPids == null || targetPids.Contains(pid))
                    {
                        var localIp = new IPAddress(row.dwLocalAddr).ToString();
                        var remoteIp = new IPAddress(row.dwRemoteAddr).ToString();
                        int localPort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwLocalPort);
                        int remotePort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwRemotePort);
                        string state = GetTcpStateString(row.dwState);

                        bool measured = false;
                        bool measure = !passive || homeTrafficBudget > 0 && CanReadTcpStats &&
                            state == "ESTABLISHED" && IPAddress.TryParse(remoteIp, out var peer) &&
                            (HomeCountryIndex.Shared.Value.Lookup(peer) != null ||
                            relayPort > 0 && pid == relayPid && localPort == relayPort && IPAddress.IsLoopback(peer));
                        if (measure && passive) homeTrafficBudget--;
                        var (bytesIn, bytesOut) = measure ? QueryTcpStats(ref row, out measured) : (0UL, 0UL);

                        result.Add(new RawSocketInfo("TCP", localIp, localPort, remoteIp, remotePort, state, pid, bytesIn, bytesOut) { TrafficMeasured = measured });
                    }
                    rowPtr = IntPtr.Add(rowPtr, rowSize);
                }
            }
            else if (af == AF_INET6)
            {
                int rowSize = Marshal.SizeOf<MIB_TCP6ROW_OWNER_PID>();
                for (int i = 0; i < numEntries; i++)
                {
                    if (homeOffset > 0) rowPtr = IntPtr.Add(buffer, 4 + ((i + homeOffset) % numEntries) * rowSize);
                    var row = Marshal.PtrToStructure<MIB_TCP6ROW_OWNER_PID>(rowPtr);
                    int pid = (int)row.dwOwningPid;
                    if (targetPids == null || targetPids.Contains(pid))
                    {
                        var localIp = new IPAddress(row.ucLocalAddr).ToString();
                        var remoteIp = new IPAddress(row.ucRemoteAddr).ToString();
                        int localPort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwLocalPort);
                        int remotePort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwRemotePort);
                        string state = GetTcpStateString(row.dwState);

                        bool measured = false;
                        bool measure = !passive || homeTrafficBudget > 0 && CanReadTcpStats &&
                            state == "ESTABLISHED" && IPAddress.TryParse(remoteIp, out var peer) &&
                            (HomeCountryIndex.Shared.Value.Lookup(peer) != null ||
                            relayPort > 0 && pid == relayPid && localPort == relayPort && IPAddress.IsLoopback(peer));
                        if (measure && passive) homeTrafficBudget--;
                        var (bytesIn, bytesOut) = measure ? QueryTcp6Stats(ref row, out measured) : (0UL, 0UL);

                        result.Add(new RawSocketInfo("TCPv6", localIp, localPort, remoteIp, remotePort, state, pid, bytesIn, bytesOut) { TrafficMeasured = measured });
                    }
                    rowPtr = IntPtr.Add(rowPtr, rowSize);
                }
            }
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    private const ulong MaxPlausibleConnectionBytes = 100UL * 1024 * 1024 * 1024;

    private static readonly bool CanReadTcpStats =
        new System.Security.Principal.WindowsPrincipal(System.Security.Principal.WindowsIdentity.GetCurrent())
            .IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator);

    private static (ulong BytesIn, ulong BytesOut) QueryTcpStats(ref MIB_TCPROW_OWNER_PID ownerRow, out bool measured)
    {
        measured = false;
        if (!CanReadTcpStats) return (0, 0);
        var row = new MIB_TCPROW
        {
            dwState = ownerRow.dwState,
            dwLocalAddr = ownerRow.dwLocalAddr,
            dwLocalPort = ownerRow.dwLocalPort,
            dwRemoteAddr = ownerRow.dwRemoteAddr,
            dwRemotePort = ownerRow.dwRemotePort
        };

        int rodSize = Marshal.SizeOf<TCP_ESTATS_DATA_ROD_v0>();
        IntPtr rodPtr = Marshal.AllocHGlobal(rodSize);

        try
        {
            byte[] zeroBuffer = new byte[rodSize];
            Marshal.Copy(zeroBuffer, 0, rodPtr, rodSize);

            uint status = GetPerTcpConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                out var flags, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(),
                IntPtr.Zero, 0, 0,
                rodPtr, 0, (uint)rodSize);

            // A successful read can still have collection disabled. The ROD bytes are then undefined.
            if (status != 0 || !flags.EnableCollection)
            {
                var rw = new TCP_ESTATS_DATA_RW_v0 { EnableCollection = true };
                uint setStatus = SetPerTcpConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                    ref rw, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(), 0);

                if (setStatus == 0)
                {
                    Marshal.Copy(zeroBuffer, 0, rodPtr, rodSize);
                    status = GetPerTcpConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                        out flags, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(),
                        IntPtr.Zero, 0, 0,
                        rodPtr, 0, (uint)rodSize);
                }
            }

            if (status == 0 && flags.EnableCollection)
            {
                var rod = Marshal.PtrToStructure<TCP_ESTATS_DATA_ROD_v0>(rodPtr);
                if (rod.DataBytesIn < MaxPlausibleConnectionBytes && rod.DataBytesOut < MaxPlausibleConnectionBytes)
                {
                    measured = true;
                    return (rod.DataBytesIn, rod.DataBytesOut);
                }
            }
        }
        catch { }
        finally
        {
            Marshal.FreeHGlobal(rodPtr);
        }

        return (0, 0);
    }

    private static (ulong BytesIn, ulong BytesOut) QueryTcp6Stats(ref MIB_TCP6ROW_OWNER_PID ownerRow, out bool measured)
    {
        measured = false;
        if (!CanReadTcpStats) return (0, 0);
        var row = new MIB_TCP6ROW
        {
            LocalAddr = new IN6_ADDR { uc = ownerRow.ucLocalAddr },
            dwLocalScopeId = ownerRow.dwLocalScopeId,
            dwLocalPort = ownerRow.dwLocalPort,
            RemoteAddr = new IN6_ADDR { uc = ownerRow.ucRemoteAddr },
            dwRemoteScopeId = ownerRow.dwRemoteScopeId,
            dwRemotePort = ownerRow.dwRemotePort,
            State = ownerRow.dwState
        };

        int rodSize = Marshal.SizeOf<TCP_ESTATS_DATA_ROD_v0>();
        IntPtr rodPtr = Marshal.AllocHGlobal(rodSize);

        try
        {
            byte[] zeroBuffer = new byte[rodSize];
            Marshal.Copy(zeroBuffer, 0, rodPtr, rodSize);

            uint status = GetPerTcp6ConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                out var flags, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(),
                IntPtr.Zero, 0, 0,
                rodPtr, 0, (uint)rodSize);

            // A successful read can still have collection disabled. The ROD bytes are then undefined.
            if (status != 0 || !flags.EnableCollection)
            {
                var rw = new TCP_ESTATS_DATA_RW_v0 { EnableCollection = true };
                uint setStatus = SetPerTcp6ConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                    ref rw, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(), 0);

                if (setStatus == 0)
                {
                    Marshal.Copy(zeroBuffer, 0, rodPtr, rodSize);
                    status = GetPerTcp6ConnectionEStats(ref row, TCP_ESTATS_TYPE.TcpConnectionEstatsData,
                        out flags, 0, (uint)Marshal.SizeOf<TCP_ESTATS_DATA_RW_v0>(),
                        IntPtr.Zero, 0, 0,
                        rodPtr, 0, (uint)rodSize);
                }
            }

            if (status == 0 && flags.EnableCollection)
            {
                var rod = Marshal.PtrToStructure<TCP_ESTATS_DATA_ROD_v0>(rodPtr);
                if (rod.DataBytesIn < MaxPlausibleConnectionBytes && rod.DataBytesOut < MaxPlausibleConnectionBytes)
                {
                    measured = true;
                    return (rod.DataBytesIn, rod.DataBytesOut);
                }
            }
        }
        catch { }
        finally
        {
            Marshal.FreeHGlobal(rodPtr);
        }

        return (0, 0);
    }

    internal static bool HasNetworkUdpBinding(HashSet<int> targetPids)
    {
        if (targetPids.Count == 0) return false;
        var sockets = new List<RawSocketInfo>();
        if (!GetUdpConnections(AF_INET, targetPids, sockets) || !GetUdpConnections(AF_INET6, targetPids, sockets))
            throw new IOException("Windows не вернула список UDP-сокетов приложений.");
        return sockets.Any(socket => socket.LocalPort != 0 && IPAddress.TryParse(socket.LocalAddress, out var address) &&
            !IPAddress.IsLoopback(address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address));
    }

    private static bool GetUdpConnections(uint af, HashSet<int>? targetPids, List<RawSocketInfo> result)
    {
        int size = 0;
        uint status = GetExtendedUdpTable(IntPtr.Zero, ref size, true, af, UDP_TABLE_CLASS.UDP_TABLE_OWNER_PID, 0);
        if (size == 0) return status == 0;

        IntPtr buffer = Marshal.AllocHGlobal(size);
        try
        {
            status = GetExtendedUdpTable(buffer, ref size, true, af, UDP_TABLE_CLASS.UDP_TABLE_OWNER_PID, 0);
            if (status != 0) return false;

            int numEntries = Marshal.ReadInt32(buffer);
            IntPtr rowPtr = IntPtr.Add(buffer, 4);

            if (af == AF_INET)
            {
                int rowSize = Marshal.SizeOf<MIB_UDPROW_OWNER_PID>();
                for (int i = 0; i < numEntries; i++)
                {
                    var row = Marshal.PtrToStructure<MIB_UDPROW_OWNER_PID>(rowPtr);
                    int pid = (int)row.dwOwningPid;
                    if (targetPids == null || targetPids.Contains(pid))
                    {
                        var localIp = new IPAddress(row.dwLocalAddr).ToString();
                        int localPort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwLocalPort);

                        result.Add(new RawSocketInfo("UDP", localIp, localPort, "*", 0, "LISTENING", pid));
                    }
                    rowPtr = IntPtr.Add(rowPtr, rowSize);
                }
            }
            else if (af == AF_INET6)
            {
                int rowSize = Marshal.SizeOf<MIB_UDP6ROW_OWNER_PID>();
                for (int i = 0; i < numEntries; i++)
                {
                    var row = Marshal.PtrToStructure<MIB_UDP6ROW_OWNER_PID>(rowPtr);
                    int pid = (int)row.dwOwningPid;
                    if (targetPids == null || targetPids.Contains(pid))
                    {
                        var localIp = new IPAddress(row.ucLocalAddr).ToString();
                        int localPort = (ushort)IPAddress.NetworkToHostOrder((short)row.dwLocalPort);

                        result.Add(new RawSocketInfo("UDPv6", localIp, localPort, "*", 0, "LISTENING", pid));
                    }
                    rowPtr = IntPtr.Add(rowPtr, rowSize);
                }
            }
            return true;
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    private static string GetTcpStateString(uint state) => state switch
    {
        1 => "CLOSED",
        2 => "LISTENING",
        3 => "SYN_SENT",
        4 => "SYN_RCVD",
        5 => "ESTABLISHED",
        6 => "FIN_WAIT_1",
        7 => "FIN_WAIT_2",
        8 => "CLOSE_WAIT",
        9 => "CLOSING",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "UNKNOWN"
    };

    private const uint AF_INET = 2;
    private const uint AF_INET6 = 23;

    private enum TCP_TABLE_CLASS
    {
        TCP_TABLE_BASIC_LISTENER,
        TCP_TABLE_BASIC_CONNECTIONS,
        TCP_TABLE_BASIC_ALL,
        TCP_TABLE_OWNER_PID_LISTENER,
        TCP_TABLE_OWNER_PID_CONNECTIONS,
        TCP_TABLE_OWNER_PID_ALL,
        TCP_TABLE_OWNER_MODULE_LISTENER,
        TCP_TABLE_OWNER_MODULE_CONNECTIONS,
        TCP_TABLE_OWNER_MODULE_ALL
    }

    private enum UDP_TABLE_CLASS
    {
        UDP_TABLE_BASIC,
        UDP_TABLE_OWNER_PID,
        UDP_TABLE_OWNER_MODULE
    }

    public enum TCP_ESTATS_TYPE
    {
        TcpConnectionEstatsSynOpts,
        TcpConnectionEstatsData,
        TcpConnectionEstatsSndCong,
        TcpConnectionEstatsPath,
        TcpConnectionEstatsSendBuff,
        TcpConnectionEstatsRecvBuff,
        TcpConnectionEstatsObsRecv,
        TcpConnectionEstatsBandwidth,
        TcpConnectionEstatsFineRtt,
        TcpConnectionEstatsMaximum
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TCP_ESTATS_DATA_ROD_v0
    {
        public ulong DataBytesOut;
        public ulong DataSegsOut;
        public ulong DataBytesIn;
        public ulong DataSegsIn;
        public ulong SegsOut;
        public ulong SegsIn;
        public uint SoftErrors;
        public uint SoftErrorReason;
        public uint SndUna;
        public uint SndNxt;
        public uint SndMax;
        public ulong ThruBytesAcked;
        public uint RcvNxt;
        public ulong ThruBytesReceived;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TCP_ESTATS_DATA_RW_v0
    {
        [MarshalAs(UnmanagedType.U1)]
        public bool EnableCollection;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_TCPROW
    {
        public uint dwState;
        public uint dwLocalAddr;
        public uint dwLocalPort;
        public uint dwRemoteAddr;
        public uint dwRemotePort;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct IN6_ADDR
    {
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public byte[] uc;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_TCP6ROW
    {
        public IN6_ADDR LocalAddr;
        public uint dwLocalScopeId;
        public uint dwLocalPort;
        public IN6_ADDR RemoteAddr;
        public uint dwRemoteScopeId;
        public uint dwRemotePort;
        public uint State;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_TCPROW_OWNER_PID
    {
        public uint dwState;
        public uint dwLocalAddr;
        public uint dwLocalPort;
        public uint dwRemoteAddr;
        public uint dwRemotePort;
        public uint dwOwningPid;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_TCP6ROW_OWNER_PID
    {
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public byte[] ucLocalAddr;
        public uint dwLocalScopeId;
        public uint dwLocalPort;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public byte[] ucRemoteAddr;
        public uint dwRemoteScopeId;
        public uint dwRemotePort;
        public uint dwState;
        public uint dwOwningPid;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_UDPROW_OWNER_PID
    {
        public uint dwLocalAddr;
        public uint dwLocalPort;
        public uint dwOwningPid;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MIB_UDP6ROW_OWNER_PID
    {
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)]
        public byte[] ucLocalAddr;
        public uint dwLocalScopeId;
        public uint dwLocalPort;
        public uint dwOwningPid;
    }

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetExtendedTcpTable(IntPtr pTcpTable, ref int pdwSize, bool bOrder, uint ulAf, TCP_TABLE_CLASS TableClass, uint Reserved);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetExtendedUdpTable(IntPtr pUdpTable, ref int pdwSize, bool bOrder, uint ulAf, UDP_TABLE_CLASS TableClass, uint Reserved);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetBestInterface(uint dwDestAddr, out uint pdwBestIfIndex);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetBestInterfaceEx(byte[] pDestAddr, out uint pdwBestIfIndex);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetPerTcpConnectionEStats(
        ref MIB_TCPROW Row,
        TCP_ESTATS_TYPE EstatsType,
        out TCP_ESTATS_DATA_RW_v0 Rw,
        uint RwVersion,
        uint RwSize,
        IntPtr Ros,
        uint RosVersion,
        uint RosSize,
        IntPtr Rod,
        uint RodVersion,
        uint RodSize);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint SetPerTcpConnectionEStats(
        ref MIB_TCPROW Row,
        TCP_ESTATS_TYPE EstatsType,
        ref TCP_ESTATS_DATA_RW_v0 Rw,
        uint RwVersion,
        uint RwSize,
        uint Offset);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint GetPerTcp6ConnectionEStats(
        ref MIB_TCP6ROW Row,
        TCP_ESTATS_TYPE EstatsType,
        out TCP_ESTATS_DATA_RW_v0 Rw,
        uint RwVersion,
        uint RwSize,
        IntPtr Ros,
        uint RosVersion,
        uint RosSize,
        IntPtr Rod,
        uint RodVersion,
        uint RodSize);

    [DllImport("iphlpapi.dll", SetLastError = true)]
    private static extern uint SetPerTcp6ConnectionEStats(
        ref MIB_TCP6ROW Row,
        TCP_ESTATS_TYPE EstatsType,
        ref TCP_ESTATS_DATA_RW_v0 Rw,
        uint RwVersion,
        uint RwSize,
        uint Offset);

    #endregion
}
