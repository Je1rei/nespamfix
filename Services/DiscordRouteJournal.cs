using System.Diagnostics;
using System.Net;
using NetFix.Models;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static class DiscordRouteJournal
{
    private static readonly string[] ProcessNames = ["Discord", "DiscordPTB", "DiscordCanary", "DiscordDevelopment"];
    private const int MaxNewRoutesPerSample = 12;
    private const long ComparisonWindowMilliseconds = 3 * 60 * 1000;

    internal static async Task RunAsync(CancellationToken token)
    {
        string? lastContext = null;
        var previous = new Dictionary<string, string>(StringComparer.Ordinal);
        bool sampleFailed = false;
        long comparisonUntil = long.MinValue;
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(2));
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
                    var pids = now < comparisonUntil ? ReadDiscordPids() : [];
                    if (pids.Length == 0)
                    {
                        if (lastContext is not null) ServiceDebugLog.Write("vpn", "Discord: сбор маршрутов остановлен.");
                        lastContext = null;
                        previous.Clear();
                        continue;
                    }

                    var strategy = zapret ? ZapretConfigService.LastAppliedStrategy : null;
                    string config = zapret ? strategy?.Name ?? ZapretConfigService.LoadCache()?.CurrentConfig ?? "не определена" : "—";
                    var (connections, summary) = ConnectionAnalysisService.AnalyzeConnections(pids, null, 0,
                        false, zapret, config, "discord", strategy?.Directory ?? ZapretPaths.ActiveRoot, trackTraffic: false);
                    token.ThrowIfCancellationRequested();
                    string mode = corePid is not null ? vpn.ConnectedAppMode?.ToString() ?? "неизвестен" : "выключен";
                    string context = $"Zapret={(zapret ? "включён" : "выключен")}; стратегия={config}; VPN={mode}; процессов={pids.Length}";
                    if (context != lastContext)
                    {
                        ServiceDebugLog.Write("vpn", $"Discord: {context}.");
                        lastContext = context;
                        previous.Clear();
                    }

                    var external = connections.Where(connection => connection.IsExternal).Take(120).ToArray();
                    var outer = corePid is int pid && external.Any(connection => connection.Routing.Egress == VpnEgress.Direct &&
                            connection.Protocol.StartsWith("TCP", StringComparison.Ordinal))
                        ? ConnectionAnalysisService.ReadTcpEgress(pid) : null;
                    var next = new Dictionary<string, string>(StringComparer.Ordinal);
                    foreach (var connection in external)
                    {
                        string peer = IPAddress.TryParse(connection.RemoteAddress, out var address)
                            ? new IPEndPoint(address, connection.RemotePort).ToString() : $"{connection.RemoteAddress}:{connection.RemotePort}";
                        string key = $"{connection.Protocol} {peer} PID {connection.ProcessId} порт {connection.LocalPort}";
                        next[key] = DescribeRoute(vpn, connection, outer);
                    }

                    var changed = next.Where(pair => !previous.TryGetValue(pair.Key, out string? state) || state != pair.Value).ToArray();
                    var ended = previous.Keys.Where(key => !next.ContainsKey(key)).ToArray();
                    foreach (var (socket, state) in changed.Take(MaxNewRoutesPerSample))
                        ServiceDebugLog.Write("vpn", $"Discord: {socket} · {state}");
                    if (changed.Length > 0 || ended.Length > 0)
                        ServiceDebugLog.Write("vpn", $"Discord: соединений {summary.InternetCount}, напрямую {summary.DirectCount}, " +
                            $"через VPN {summary.VpnCount}, без подтверждённого выхода {summary.UnconfirmedCount}, " +
                            $"заблокировано {summary.BlockedCount}. Закрылись или исчезли из снимка: {ended.Length}" +
                            (ended.Length == 0 ? "." : $" ({string.Join(", ", ended.Take(3))})."));
                    previous = next;
                    sampleFailed = false;
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                {
                    if (!sampleFailed) ServiceDebugLog.Write("vpn", $"Discord: не удалось прочитать снимок соединений ({ex.GetType().Name}).");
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

    private static int[] ReadDiscordPids() => ProcessNames.SelectMany(Process.GetProcessesByName)
        .Select(process =>
        {
            using (process) return process.Id;
        }).ToArray();
}
