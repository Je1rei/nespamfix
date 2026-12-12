using System.Diagnostics;
using System.Net;
using NetFix.Models;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static class ServiceRouteJournal
{
    private const long ComparisonWindowMilliseconds = 3 * 60 * 1000;

    internal static async Task RunAsync(CancellationToken token)
    {
        string? lastContext = null;
        var previous = new Dictionary<string, string>(StringComparer.Ordinal);
        bool sampleFailed = false;
        long comparisonUntil = long.MinValue;
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(2));
        using var dns = new DnsEtwMonitor(ServiceRouteLog.RecordDns);
        try
        {
            while (await timer.WaitForNextTickAsync(token))
            {
                try
                {
                    var vpn = VpnRuntime.Instance;
                    int? corePid = vpn.ActiveCorePid;
                    bool zapret = ZapretServiceController.IsWinwsRunning();
                    long now = Environment.TickCount64;
                    if (corePid is not null || zapret) comparisonUntil = now + ComparisonWindowMilliseconds;
                    if (now >= comparisonUntil)
                    {
                        if (lastContext is not null)
                        {
                            dns.Stop();
                            ServiceRouteLog.ClearHints();
                            ServiceDebugLog.Write("routes", "Сбор маршрутов остановлен.");
                        }
                        lastContext = null;
                        previous.Clear();
                        continue;
                    }
                    if (lastContext is null) dns.Start();
                    var strategy = zapret ? ZapretConfigService.LastAppliedStrategy : null;
                    string config = zapret ? strategy?.Name ?? ZapretConfigService.LoadCache()?.CurrentConfig ?? "не определена" : "—";
                    string mode = corePid is not null ? vpn.ConnectedAppMode?.ToString() ?? "неизвестен" : "выключен";
                    var pids = new List<int>();
                    int browsers = 0, discord = 0, telegram = 0;
                    bool tgProxy = false;
                    foreach (var process in Process.GetProcesses())
                    {
                        using (process)
                        {
                            string name;
                            try { name = process.ProcessName; }
                            catch (InvalidOperationException) { continue; }
                            string? service = ServiceRouteLog.ProcessService(name);
                            if (service == ServiceRouteLog.Discord) discord++;
                            else if (service == ServiceRouteLog.Telegram)
                            {
                                telegram++;
                                tgProxy |= name.Equals("TgWsProxy", StringComparison.OrdinalIgnoreCase);
                            }
                            else if (ServiceRouteLog.Browser(name)) browsers++;
                            else if (service is null && !CodexFamily.IsMember(name)) continue;
                            pids.Add(process.Id);
                        }
                    }
                    string context = $"Zapret={(zapret ? "включён" : "выключен")}; стратегия={config}; VPN={mode}; Xray PID={corePid}; " +
                        $"DNS ETW={(dns.IsRunning ? "включён" : "недоступен")}; Discord={discord > 0}; Telegram={telegram > 0}; " +
                        $"TgWsProxy={tgProxy}; браузер={browsers > 0}. YouTube определяется по домену, кэш DNS даёт лишь предположение.";
                    if (context != lastContext)
                    {
                        ServiceDebugLog.Write("routes", context);
                        lastContext = context;
                        previous.Clear();
                    }
                    if (pids.Count == 0) { previous.Clear(); continue; }

                    var (connections, _) = ConnectionAnalysisService.AnalyzeConnections(pids, null,
                        tgProxy ? TgWsProxySettingsService.GetPort() : 0, tgProxy, zapret, config, "",
                        strategy?.Directory ?? ZapretPaths.ActiveRoot, trackTraffic: false, journalOnly: true);
                    token.ThrowIfCancellationRequested();
                    var outer = corePid is int pid && connections.Any(connection => connection.Routing.Egress == VpnEgress.Direct &&
                            connection.Protocol.StartsWith("TCP", StringComparison.Ordinal))
                        ? ConnectionAnalysisService.ReadTcpEgress(pid) : null;
                    var next = new Dictionary<string, string>(StringComparer.Ordinal);
                    foreach (var connection in connections.Where(c => c.IsExternal || c.Proxy.HasProxy))
                    {
                        string? service = ServiceRouteLog.ProcessService(connection.ProcessName);
                        if (CodexFamily.IsMember(connection.ProcessName)) service = "Codex";
                        string? hint = ServiceRouteLog.Hint(connection.RemoteAddress);
                        if (service is null && hint is null) continue;
                        string label = service ?? $"{hint} по DNS-кэшу";
                        string peer = IPAddress.TryParse(connection.RemoteAddress, out var address)
                            ? new IPEndPoint(address, connection.RemotePort).ToString() : $"{connection.RemoteAddress}:{connection.RemotePort}";
                        string key = $"{label} · {connection.ProcessName}.exe PID {connection.ProcessId} · {connection.Protocol} {peer} порт {connection.LocalPort}";
                        string state = connection.Proxy.HasProxy ? "локальный TgWsProxy, внешний выход не подтверждён" :
                            DescribeRoute(vpn, connection, outer);
                        if (service is not null && hint is not null) state += $" · DNS-кэш: {hint}";
                        next[key] = state;
                        if (!previous.TryGetValue(key, out string? old) || old != state)
                            ServiceRouteLog.Enqueue($"{key} · снимок Windows · {state}");
                    }
                    foreach (var group in previous.Keys.Where(key => !next.ContainsKey(key)).GroupBy(key => key.Split(' ', 2)[0]))
                        ServiceRouteLog.Enqueue($"{group.Key} · исчезло из снимка: {group.Count()} · {group.First()}");
                    previous = next;
                    sampleFailed = false;
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                {
                    if (!sampleFailed) ServiceDebugLog.Write("routes", $"Не удалось прочитать снимок соединений ({ex.GetType().Name}).");
                    sampleFailed = true;
                }
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    }

    private static string DescribeRoute(VpnRuntime vpn, ConnectionDetailModel connection,
        ILookup<(string Address, int Port), (string Adapter, string State)>? outer)
    {
        string exit = connection.Routing.Egress switch
        {
            VpnEgress.Direct => "Xray напрямую",
            VpnEgress.Proxy when connection.Routing.VpnDns => "DNS через VPN",
            VpnEgress.Proxy => "Xray через VPN-сервер",
            VpnEgress.Block => "Xray заблокировал",
            VpnEgress.Unknown => "выход Xray неизвестен",
            _ => connection.Routing.IsVpn ? "другой VPN-адаптер" : "без TUN Nespamfix",
        };
        string outerSockets = outer is not null && connection.Routing.Egress == VpnEgress.Direct &&
            connection.Protocol.StartsWith("TCP", StringComparison.Ordinal)
            ? string.Join(", ", outer[(connection.RemoteAddress, connection.RemotePort)].Distinct()
                .Select(socket => $"{socket.Adapter} ({socket.State})")) : "";
        var route = $"{connection.State} · интерфейс {connection.Routing.AdapterName} · {exit}";
        if (outerSockets.Length > 0) route += $" · сокеты Xray к адресу: {outerSockets}";
        if (vpn.IsExcludedApplication(connection.ExecutablePath ?? "", connection.ProcessName)) route += " · правило приложения «Напрямую»";
        else if (vpn.HasSelectedApplicationRule(connection.ExecutablePath ?? "", connection.ProcessName))
            route += " · приложение в списке VPN";
        if (connection.PacketFilter.IsZapretActive || connection.Routing.Egress is VpnEgress.None or VpnEgress.Direct)
            route += $" · правила Zapret по IP/порту: {ServiceDebugLog.Compact(connection.PacketFilter.MatchedRule, 110)}";
        return route;
    }
}
