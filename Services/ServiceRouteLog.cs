using System.Collections.Concurrent;
using System.IO;
using System.Net;
using System.Text.RegularExpressions;
using System.Threading.Channels;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static class ServiceRouteLog
{
    internal const string YouTube = "YouTube";
    internal const string Discord = "Discord";
    internal const string Telegram = "Telegram";
    private static readonly (string Service, string[] Domains)[] Domains =
    [
        (YouTube, ["youtube.com", "youtube-nocookie.com", "youtu.be", "googlevideo.com", "ytimg.com",
            "youtubei.googleapis.com", "youtube.googleapis.com", "yt3.ggpht.com"]),
        (Discord, ["discord.com", "discord.gg", "discordapp.com", "discordapp.net", "discord.media", "discordcdn.com", "discordstatus.com"]),
        (Telegram, ["telegram.org", "telegram.me", "t.me", "telegram-cdn.org", "telesco.pe", "telegra.ph"]),
    ];
    private static readonly ConcurrentDictionary<string, (string Label, long Until)> Hints = new();
    private static readonly Regex Access = new(
        @"\baccepted (?<proto>tcp|udp):(?<host>\[[0-9A-Fa-f:]+\]|[A-Za-z0-9.-]+):(?<port>\d{1,5}) \[(?<input>windows-tun|local-app-relay) (?:->|>>|==>) (?<tag>direct|proxy|block|app-dns|tun-dns-tcp)\]",
        RegexOptions.NonBacktracking | RegexOptions.CultureInvariant);

    internal static string? Classify(string host)
    {
        host = host.TrimEnd('.');
        if (host.Length is 0 or > 253 || host.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not ('.' or '-'))) return null;
        foreach (var (service, domains) in Domains)
            foreach (var domain in domains)
                if (host.Equals(domain, StringComparison.OrdinalIgnoreCase) || host.EndsWith("." + domain, StringComparison.OrdinalIgnoreCase))
                    return $"{service} ({domain})";
        return null;
    }

    internal static string? ProcessService(string name) => name.ToLowerInvariant() switch
    {
        "discord" or "discordcanary" or "discordptb" or "discorddevelopment" => Discord,
        "telegram" or "telegramdesktop" or "telegrambeta" or "tgwsproxy" or "ayugram" => Telegram,
        "youtube" => YouTube,
        _ => null,
    };

    internal static bool Browser(string name) => name.ToLowerInvariant() is
        "chrome" or "firefox" or "msedge" or "brave" or "browser" or "opera" or "vivaldi" or "msedgewebview2";

    internal static void RecordDns(string ip, string host)
    {
        if (Classify(host) is not { } label)
        {
            Hints.TryRemove(ip, out _);
            return;
        }
        if (Hints.Count >= 1024) Hints.Clear();
        if (Hint(ip) != label) Enqueue($"{label} · DNS Windows · ответ {ip} · маршрут не определён");
        Hints[ip] = (label, Environment.TickCount64 + 60000);
    }

    internal static string? Hint(string ip) =>
        Hints.TryGetValue(ip, out var item) && item.Until > Environment.TickCount64 ? item.Label : null;
    internal static void ClearHints() => Hints.Clear();

    internal static string? DescribeCore(string line)
    {
        if (!line.Contains(" accepted ", StringComparison.Ordinal)) return null;
        var match = Access.Match(line);
        if (!match.Success) return null;
        string host = match.Groups["host"].Value.Trim('[', ']');
        bool numeric = IPAddress.TryParse(host, out var address);
        string? label = numeric ? Hint(address!.ToString()) : Classify(host);
        if (label is null && !numeric) return null;
        string decision = match.Groups["tag"].Value switch
        {
            "proxy" => "через VPN", "direct" => "напрямую", "app-dns" or "tun-dns-tcp" => "DNS через VPN", _ => "блокировка",
        };
        string evidence = numeric ? $"по DNS-кэшу {address}" : "домен Xray";
        string details = $" · {evidence} · Xray {match.Groups["input"].Value} {match.Groups["proto"].Value} " +
            $"порт {match.Groups["port"].Value} · выход {decision} · PID приложения неизвестен";
        if (label is not null) return label + details;
        AwaitDns(address!.ToString(), details);
        return null;
    }

    internal sealed record RelayEvent(string Name, uint Pid, string Address, ushort Port, string? Label, string Action, bool Udp);

    internal static RelayEvent? ParseRelay(string file, uint pid, string destination, ushort port, string info)
    {
        string name = Path.GetFileNameWithoutExtension(file);
        int split = destination.IndexOf(" (", StringComparison.Ordinal);
        string? label = split > 0 ? Classify(destination[..split]) : null;
        if (label is null && ProcessService(name) is null && !Browser(name) && !CodexFamily.IsMember(name)) return null;
        if (!IPAddress.TryParse(split > 0 ? destination[(split + 2)..].TrimEnd(')') : destination, out var address)) return null;
        if (name.Length > 80 || name.Any(c => !char.IsAsciiLetterOrDigit(c) && c is not ('-' or '_' or '.'))) name = "app";
        string action = info.Split(' ', 2)[0] switch
        {
            "Proxy" => "передано Xray, выход не подтверждён",
            "Direct" => "напрямую", "Blocked" => "блокировка", _ => "решение неизвестно",
        };
        return new(name, pid, address.ToString(), port, label, action, info.EndsWith("(UDP)", StringComparison.Ordinal));
    }

    internal static string? DescribeRelay(RelayEvent item)
    {
        string? service = ProcessService(item.Name) ?? (CodexFamily.IsMember(item.Name) ? "Codex" : null);
        string? hint = item.Label ?? Hint(item.Address);
        string protocol = item.Udp ? "UDP" : "TCP";
        string details = $" · ProxyBridge · {item.Name}.exe PID {item.Pid} · {protocol} {item.Address} порт {item.Port} · {item.Action}";
        if (service is null && hint is null)
        {
            AwaitDns(item.Address, " по DNS-кэшу" + details);
            return null;
        }
        string label = service is null ? $"{hint} по DNS-кэшу" :
            hint is null ? service : $"{service} · DNS-кэш: {hint}";
        return label + details;
    }

    // DNS-Client delivers batches. A short browser connection may be gone before its DNS hint arrives.
    private static readonly Channel<(string Ip, string Details, long At)> Pending =
        Channel.CreateBounded<(string, string, long)>(512);

    private static void AwaitDns(string ip, string details) =>
        Pending.Writer.TryWrite((ip, details, Environment.TickCount64));

    private static void ResolvePending()
    {
        long now = Environment.TickCount64;
        for (int i = Pending.Reader.Count; i > 0 && Pending.Reader.TryRead(out var entry); i--)
        {
            if (now - entry.At > 4000) continue;
            if (Hint(entry.Ip) is { } label) Enqueue(label + entry.Details + $" · совпадение DNS через {now - entry.At} мс");
            else Pending.Writer.TryWrite(entry);
        }
    }

    // Never block a core output reader on file I/O. Bound bursts independently per service.
    private static readonly Channel<string> Messages = Channel.CreateBounded<string>(256);
    private static int _dropped;
    internal static void Enqueue(string? message)
    {
        if (message is not null && !Messages.Writer.TryWrite(message)) Interlocked.Increment(ref _dropped);
    }

    internal static async Task DrainAsync(CancellationToken token)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(1));
        try
        {
            while (await timer.WaitForNextTickAsync(token))
            {
                ResolvePending();
                var counts = new Dictionary<string, int>();
                int skipped = Interlocked.Exchange(ref _dropped, 0);
                for (int i = 0; i < 256 && Messages.Reader.TryRead(out string? message); i++)
                {
                    string key = message.Split(' ', 2)[0];
                    int n = counts[key] = counts.GetValueOrDefault(key) + 1;
                    if (n <= 5) ServiceDebugLog.Write("routes", message);
                    else skipped++;
                }
                if (skipped > 0) ServiceDebugLog.Write("routes", $"Пропущено при высокой нагрузке: {skipped}.");
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
    }
}
