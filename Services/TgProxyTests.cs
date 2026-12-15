using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using static NetFix.Services.TgProxyConfig;

namespace NetFix.Services;

internal sealed record TgProxyScore(int Passed, int Total, int Milliseconds, string Missing)
{
    internal string Summary => $"{Passed}/{Total}" +
        (Passed == 0 ? " · нет связи" : $" · {Milliseconds} мс");
}

internal static class TgProxyTests
{
    static readonly Dictionary<int, string> Destinations = new()
    {
        [1] = "149.154.175.50",
        [2] = "149.154.167.51",
        [3] = "149.154.175.100",
        [4] = "149.154.167.91",
        [5] = "149.154.171.5",
        [203] = "91.105.192.100"
    };

    // Match the domain list published by TgWsProxy. No scripts, config or Telegram data are sent.
    internal static string DecodeDomain(string s)
    {
        if (!s.EndsWith(".com", StringComparison.Ordinal)) return s;
        var body = s[..^4].ToLowerInvariant();
        var shift = body.Count(char.IsAsciiLetter) % 26;
        return new string(body.Select(c => char.IsAsciiLetter(c) ? (char)('a' + (c - 'a' + 26 - shift) % 26) : c).ToArray()) + ".co.uk";
    }

    private static async Task<string[]> Domains(JsonObject o, CancellationToken token)
    {
        if (Flag(o, "cfproxy_user_domain_enabled"))
            return List(o["cfproxy_user_domain"]).Where(Domain).Distinct().ToArray();
        using var client = new HttpClient { Timeout = TimeSpan.FromSeconds(7), MaxResponseContentBufferSize = 32768 };
        try
        {
            var body = await client.GetStringAsync("https://raw.githubusercontent.com/Flowseal/tg-ws-proxy/main/.github/cfproxy-domains.txt", token);
            return body.Split('\n', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries)
                .Where(s => !s.StartsWith('#')).Select(DecodeDomain).Where(Domain).Distinct().ToArray();
        }
        catch (Exception ex) when (ex is HttpRequestException or TaskCanceledException)
        {
            token.ThrowIfCancellationRequested();
            return [];
        }
    }

    internal static bool PublicV4(IPAddress ip)
    {
        if (ip.AddressFamily != AddressFamily.InterNetwork) return false;
        var b = ip.GetAddressBytes();
        return b[0] is not (0 or 10 or 127 or >= 224)
            && !(b[0] == 100 && b[1] is >= 64 and <= 127)
            && !(b[0] == 169 && b[1] == 254) && !(b[0] == 172 && b[1] is >= 16 and <= 31)
            && !(b[0] == 192 && b[1] is 0 or 168) && !(b[0] == 198 && b[1] is 18 or 19);
    }

    // Pin the destination like TgWsProxy while leaving certificate validation and SNI intact.
    static async Task<int> Probe(string host, string path, bool tls, string? ip, CancellationToken token)
    {
        if (!Domain(host)) return -1;
        using var stop = CancellationTokenSource.CreateLinkedTokenSource(token);
        stop.CancelAfter(TimeSpan.FromSeconds(4));
        using var handler = new SocketsHttpHandler
        {
            UseProxy = false,
            AllowAutoRedirect = false,
            UseCookies = false,
            ConnectCallback = async (ctx, ct) =>
            {
                var addresses = ip == null ? await Dns.GetHostAddressesAsync(ctx.DnsEndPoint.Host, ct) : [IPAddress.Parse(ip)];
                var address = addresses.FirstOrDefault(PublicV4) ?? throw new IOException();
                var sock = new Socket(SocketType.Stream, ProtocolType.Tcp);
                try { await sock.ConnectAsync(address, ctx.DnsEndPoint.Port, ct); return new NetworkStream(sock, true); }
                catch { sock.Dispose(); throw; }
            }
        };
        using var invoker = new HttpMessageInvoker(handler, false);
        using var ws = new ClientWebSocket();
        ws.Options.AddSubProtocol("binary");
        var watch = Stopwatch.StartNew();
        try
        {
            await ws.ConnectAsync(new Uri($"{(tls ? "wss" : "ws")}://{host}{path}"), invoker, stop.Token);
            var elapsed = (int)watch.ElapsedMilliseconds;
            ws.Abort();
            return elapsed;
        }
        catch (Exception ex) when (ex is WebSocketException or HttpRequestException or OperationCanceledException or IOException or SocketException)
        {
            token.ThrowIfCancellationRequested();
            return -1;
        }
    }

    static Task<int> Cloud(int dc, string domain, bool worker, bool tls, CancellationToken ct) =>
        worker ? Probe(domain, $"/apiws?dst={Destinations[dc]}&dc={dc}&media=0", tls, null, ct)
               : Probe($"kws{dc}.{domain}", "/apiws", tls, null, ct);

    internal static async Task<string> CheckDomains(string[] domains, bool worker, bool tls, CancellationToken ct)
    {
        if (domains.Length == 0 || !domains.All(Domain)) throw Invalid("Домен без https:// и пути");
        List<string> results = [];
        foreach (var domain in domains.Distinct())
        {
            var checks = await Task.WhenAll(Destinations.Keys.Select(async dc => (dc, ms: await Cloud(dc, domain, worker, tls, ct))));
            results.Add(domain + "  " + string.Join(" · ", checks.Select(c => $"DC{c.dc} {(c.ms < 0 ? "×" : "✓")}")));
        }
        return string.Join(Environment.NewLine, results);
    }

    internal static TgProxyScore Score(Dictionary<int, int[]> samples)
    {
        var times = samples.Values.SelectMany(s => s).ToArray();
        var ok = times.Where(t => t >= 0).ToArray();
        return new(ok.Length, times.Length, ok.Length == 0 ? 0 : (int)Math.Round(ok.Average()),
            string.Join(", ", samples.Where(e => e.Value.Any(t => t < 0)).Select(e => $"DC{e.Key}")));
    }

    internal static int Winner(TgProxyScore[] scores)
    {
        var eligible = scores.Select((s, i) => (s, i)).Where(x => x.s.Total > 0 && x.s.Total == x.s.Passed)
            .OrderBy(x => x.s.Milliseconds).ToArray();
        return eligible.Length == 0 || eligible.Length > 1 && eligible[0].s.Milliseconds == eligible[1].s.Milliseconds ? -1 : eligible[0].i;
    }

    // Each preset gets a fresh pair of attempts. Only DCs inside one attempt run together.
    internal static async Task<TgProxyScore[]> InOrder(int count, Func<int, Task<TgProxyScore>> test,
        Action<int, TgProxyScore?> report, CancellationToken ct)
    {
        var scores = new TgProxyScore[count];
        for (int i = 0; i < count; i++)
        {
            ct.ThrowIfCancellationRequested();
            report(i, null);
            scores[i] = await test(i);
            ct.ThrowIfCancellationRequested();
            report(i, scores[i]);
        }
        return scores;
    }

    private static async Task<string[]> AvailableDomains(JsonObject config, int[] ids, bool tls, CancellationToken ct)
    {
        var domains = await Domains(config, ct);
        if (domains.Length == 0)
            throw new InvalidDataException("Не удалось получить список доменов Cloudflare. Повторите проверку позже.");
        var available = new List<string>();
        int offset = 0;
        foreach (var batch in domains.Take(32).Chunk(5))
        {
            var sample = await Task.WhenAll(batch.Select(async (d, i) =>
                (d, ms: await Cloud(ids[(offset + i) % ids.Length], d, false, tls, ct))));
            offset += batch.Length;
            available.AddRange(sample.Where(x => x.ms >= 0).OrderBy(x => x.ms).Select(x => x.d));
            if (available.Count >= 3) break;
        }
        return available.Count > 0 ? available.ToArray() : domains.Take(1).ToArray();
    }

    internal static Task<TgProxyScore[]> Compare(JsonObject config, List<TgProxyPreset> presets,
        Action<int, TgProxyScore?> report, CancellationToken ct)
    {
        int[] ids = presets[0].Direct.Keys.Order().ToArray();
        bool tls = !Flag(config, "no_secure");
        string[] domains = [];
        return InOrder(presets.Count, async index =>
        {
            var direct = presets[index].Direct;
            if (direct.Count < ids.Length && domains.Length == 0)
                domains = await AvailableDomains(config, ids, tls, ct);
            var results = ids.ToDictionary(dc => dc, _ => new int[2]);
            for (int round = 0; round < 2; round++)
            {
                await Parallel.ForEachAsync(ids, new ParallelOptions { MaxDegreeOfParallelism = 5, CancellationToken = ct },
                    async (dc, cancel) =>
                    {
                        var elapsed = Stopwatch.StartNew();
                        int ms = -1;
                        if (direct.TryGetValue(dc, out var address))
                        {
                            int id = dc == 203 ? 2 : dc;
                            foreach (var suffix in new[] { "-1", "" })
                            {
                                ms = await Probe($"kws{id}{suffix}.web.telegram.org", "/apiws", true, address, cancel);
                                if (ms >= 0) break;
                            }
                        }
                        else
                        {
                            for (int i = 0; i < Math.Min(3, domains.Length); i++)
                            {
                                ms = await Cloud(dc, domains[(round + i) % domains.Length], false, tls, cancel);
                                if (ms >= 0) break;
                            }
                        }
                        results[dc][round] = ms < 0 ? -1 : (int)elapsed.ElapsedMilliseconds;
                    });
            }
            return Score(results);
        }, report, ct);
    }

    // Match only the proxy's local Telegram sockets marked as media in its own log.
    // Avoid counting updates, other programs, or bytes transferred before the test.
    internal static Dictionary<int, int> MediaPorts(string log)
    {
        Dictionary<int, int> ports = [];
        foreach (Match m in Regex.Matches(log, @"\[(?:127\.0\.0\.1|::1):(\d{1,5})\]\s+(?:ROUTE )?DC(\d{1,3})(m?\b[^\r\n]*)", RegexOptions.CultureInvariant))
        {
            int port = int.Parse(m.Groups[1].Value);
            int dc = int.Parse(m.Groups[2].Value);
            string tail = m.Groups[3].Value;
            if (tail.Contains("session closed", StringComparison.Ordinal) || tail.Contains("->") && !tail.Contains(" media ->")) ports.Remove(port);
            else if (dc > 0 && tail.Contains(" media ->")) ports[port] = dc;
        }
        return ports;
    }

    private static string Tail(string file)
    {
        using var raw = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
        raw.Seek(Math.Max(0, raw.Length - 256 * 1024), SeekOrigin.Begin);
        using var reader = new StreamReader(raw, Encoding.UTF8);
        return reader.ReadToEnd();
    }

    internal static async Task<TgProxyTransfer> Measure(TgProxyConfig config, IProgress<TgProxyTransfer> progress, CancellationToken ct)
    {
        int port = Number(config.Values, "port");
        var log = Path.Combine(Path.GetDirectoryName(config.FileName)!, "proxy.log");
        var meter = new TgProxyMeter();
        var processes = ForkIdentity.OwnedProcesses("TgWsProxy");
        try
        {
            var proxy = processes.FirstOrDefault(p =>
                string.Equals(p.MainModule?.FileName, TgProxyConflicts.Expected, StringComparison.OrdinalIgnoreCase) &&
                ConnectionAnalysisService.GetRawSocketsForPid(p.Id).Any(s => s.LocalPort == port && s.State == "LISTENING"));
            if (proxy == null) throw new InvalidDataException("Включите TgWsProxy в «Сервисах» и повторите замер.");

            Dictionary<int, int> ports = [];
            Dictionary<(int client, int dc), ulong> previous = [];
            var watch = Stopwatch.StartNew();
            long size = -1;
            while (true)
            {
                ct.ThrowIfCancellationRequested();
                if (proxy.HasExited || !config.IsCurrent())
                    throw new InvalidDataException("Прокси остановлен или настройки изменились. Повторите замер.");
                var info = new FileInfo(log);
                if (info.Exists && info.Length != size)
                {
                    ports = MediaPorts(Tail(log));
                    size = info.Length;
                }
                else if (!info.Exists)
                {
                    size = -1;
                    ports.Clear();
                }

                Dictionary<(int client, int dc), ulong> current = [];
                Dictionary<int, long> received = [];
                foreach (var s in ConnectionAnalysisService.GetRawSocketsForPid(proxy.Id))
                {
                    if (s.LocalPort != port || !s.Protocol.StartsWith("TCP", StringComparison.Ordinal) ||
                        s.RemoteAddress is not ("127.0.0.1" or "::1") || !ports.TryGetValue(s.RemotePort, out int dc)) continue;
                    var key = (s.RemotePort, dc);
                    // Establish a fresh baseline on new sockets. A zero after a positive
                    // counter can be a failed ESTATS read, never count the next total twice.
                    if (previous.TryGetValue(key, out ulong old))
                    {
                        if (s.BytesOut < old)
                            throw new InvalidDataException("Счётчик загрузки сбросился. Повторите замер.");
                        received[dc] = received.GetValueOrDefault(dc) + (long)(s.BytesOut - old);
                    }
                    current[key] = s.BytesOut;
                }
                previous = current;
                var sample = meter.Advance(watch.Elapsed.TotalSeconds, received);
                if (sample.Valid) return sample;
                progress.Report(sample);
                await Task.Delay(100, ct);
            }
        }
        finally { foreach (var p in processes) p.Dispose(); }
    }
}
