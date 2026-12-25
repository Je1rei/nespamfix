using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text.Json;

namespace NetFix.Services;

// A null result marks the start of a probe. Retries keep the same key.
internal readonly record struct ProbeUpdate(string Key, ServerResult? Result)
{
    internal bool Rechecking { get; init; }
}

internal sealed record ServerResult(string Key, string Group, string Label, string Host, bool Ok, string Detail)
{
    internal bool Measured { get; init; } = true;
    internal bool Unstable { get; init; }
    internal bool? FirstOk { get; init; }
    // Transport failures can be transient even on routes without a strategy to tune.
    internal bool Transient { get; init; }

    internal ServerResult Confirm(ServerResult next)
    {
        if (Key != next.Key) throw new ArgumentException("Повторная проверка другого адреса.");
        if (!Measured || !next.Measured)
            return next with { Measured = false, Ok = false, Retryable = false, FirstOk = Ok };
        bool mixed = Ok != next.Ok;
        return next with
        {
            FirstOk = Ok, Ok = Ok && next.Ok, Unstable = mixed,
            Retryable = !mixed && Retryable && next.Retryable,
            Detail = $"1-я попытка · {Detail}\n2-я попытка · {next.Detail}"
        };
    }
    internal static bool IsOptional(string host) => host is "web.whatsapp.com" or "www.instagram.com" or "www.facebook.com" or "x.com";
    internal bool Optional => IsOptional(Host);
    internal bool Retryable { get; init; } = true;
    internal bool Advisory => Key == "S3Transfer" || Group is "Голос и RTC" or "Telegram" || Key.StartsWith("ping:", StringComparison.Ordinal);
    internal bool Steam => Group is ServerDiagnostics.SteamPages or "Загрузка игр и клиента" or "Облако и сохранения" || SteamScan.Includes(SteamMode.All, "Steam" + Key);
}
internal sealed record ServerReport(ServerResult[] Results, string Context, DateTimeOffset Time)
{
    internal int Scored => Results.Count(r => !r.Optional);
    internal int Passed => Results.Count(r => !r.Optional && r.Ok && r.Measured);
    internal bool Quick { get; init; }
    internal bool Complete => Results.Length == (Quick ? DiagnosticTargets.Quick.Count : ServerDiagnostics.Count) &&
        Results.All(r => r.Measured) && (Quick ? DiagnosticTargets.Quick : ServerDiagnostics.Expected).SetEquals(Results.Select(r => r.Key));
    internal bool CanCompareCloud => !Quick && Complete && Results.Any(r => r.Key == "S3Transfer" && !r.Ok && !r.Unstable) &&
        Results.Any(r => r.Key is "CloudS3" or "CloudAzure" or "CloudGoogle" && r.Ok);
    internal bool CanRunTrials => CanOptimize || CanCompareCloud;
    internal bool CanOptimize => Complete && Results.Any(r=>r.Ok && !r.Advisory && !r.Optional) && Results.Any(r => !r.Ok && r.Retryable && SteamPreference.Tunable(r.Key));

    internal bool Improves(ServerReport baseline)
    {
        if (Quick != baseline.Quick || !Complete || !baseline.Complete || baseline.Context != Context) return false;
        var passed = Results.Where(r => r.Ok).Select(r => r.Key).ToHashSet();
        return baseline.Results.Where(r => r.Ok && !r.Advisory && !r.Optional).All(r => passed.Contains(r.Key)) &&
            baseline.Results.Any(r => !r.Ok && r.Retryable && SteamPreference.Tunable(r.Key) && passed.Contains(r.Key));
    }
}

internal static class ServerDiagnostics
{
    // Public probes only. Never open the Steam profile, chat, workshop account or saves.
    internal const string Games = "Epic Games";
    internal const string SteamPages = "Вход, чат и площадки";
    internal static readonly SiteTarget[] Sites = [
        new("Steam · Страница входа", "https://store.steampowered.com/login/"),
        new("Steam · Веб-чат", "https://steamcommunity.com/chat/"),
        new("Steam · Сервер чата", "https://steam-chat.com/"),
        new("Steam · Торговая площадка", "https://steamcommunity.com/market/"),
        new("Steam · Каталог мастерской", "https://steamcommunity.com/workshop/"),
        new("Steam · Облако во Франкфурте", "https://steamcloudfrankfurt.blob.core.windows.net/"),
        new("Epic Games · Онлайн-сервисы", "https://api.epicgames.dev/"),
        new("Epic Games · Оверлей", "https://epic-social-game-overlay-prod.ol.epicgames.com/"),
        .. DiagnosticTargets.Extra,
        .. SiteProbe.All.Where(t => t != SiteProbe.Telegram),
        new("Discord · шлюз", "https://gateway.discord.gg"),
        new("Discord · CDN", "https://cdn.discordapp.com"),
        new("Discord · обновления", "https://updates.discord.com"),
        new("YouTube · ссылки", "https://youtu.be"),
        new("YouTube · изображения", "https://i.ytimg.com"),
        new("YouTube · перенаправление к видео", "https://redirector.googlevideo.com"),
        new("Google", "https://www.google.com"),
        new("Google · ресурсы", "https://www.gstatic.com"),
        new("Cloudflare", "https://www.cloudflare.com"),
        new("Cloudflare · CDN", "https://cdnjs.cloudflare.com"),
        new("Контрольный сайт", "https://example.com/"),
        new("YouTube · соединение", "https://www.youtube.com/generate_204"),
        new("Discord · API", "https://discord.com/api/v10/gateway"),
        new("YouTube · миниатюры", "https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg"),
        new("Discord · аватары", "https://cdn.discordapp.com/embed/avatars/0.png")
    ];
    internal static readonly string[] Dns = ["1.1.1.1","1.0.0.1","8.8.8.8","8.8.4.4"];
    internal static readonly HashSet<string> Expected = Sites.Select(s => "site:" + s.Url)
        .Concat(Dns.Select(ip => "ping:" + ip)).Concat(SteamScan.CatalogRows().Select(r => r.Key))
        .ToHashSet(StringComparer.Ordinal);

    internal static int Count => Sites.Length + Dns.Length + SteamScan.CountFor(SteamMode.All);
    internal static ServerResult[] Catalog(bool quick) => SteamScan.CatalogRows()
        .Concat(Sites.Select(s => new ServerResult("site:" + s.Url, Group(s.Name), s.Name,
            s.Url.StartsWith("tgws:", StringComparison.Ordinal) ? "TGWS" : new Uri(s.Url).Host, false, "")))
        .Concat(Dns.Select(ip => new ServerResult("ping:" + ip, "Отклик DNS", ip, "ICMP", false, "")))
        .Where(r => !quick || DiagnosticTargets.Quick.Contains(r.Key))
        .Select(r => r with { Ok = false, Measured = false }).ToArray();

    internal static string Group(string name) => name == "Steam · Облако во Франкфурте" ? "Облако и сохранения" : name.Split(" · ")[0] switch
    {
        "Epic Games" => Games, "Steam" => name.Contains("загрузки") || name.Contains("Обновления") ? "Загрузка игр и клиента" : SteamPages,
        "GitHub" => "GitHub", "Telegram" => "Telegram", "Twitch" => "Twitch", "Голос и RTC" => "Голос и RTC",
        "Discord" => "Discord", "YouTube" => "YouTube",
        "Google" or "Cloudflare" or "Контрольный сайт" => "Сетевые сервисы",
        _ => "Мессенджеры и соцсети"
    };

    // Do not spend the entire connection budget on a single unreachable CDN address.
    // Keep the original URL, SNI and certificate validation. Only try DNS answers for this host.
    private static async ValueTask<Stream> ConnectSiteAsync(SocketsHttpConnectionContext context, CancellationToken token)
    {
        var endpoint = context.DnsEndPoint;
        var addresses = DiagnosticTargets.OrderAddresses(await System.Net.Dns.GetHostAddressesAsync(endpoint.Host, token));
        if (addresses.Length == 0) throw new SocketException((int)SocketError.NoData);
        int count = Math.Min(4, addresses.Length);
        for (int i = 0; i < count; i++)
        {
            using var attempt = CancellationTokenSource.CreateLinkedTokenSource(token);
            if (i + 1 < count) attempt.CancelAfter(1100);
            var socket = new Socket(addresses[i].AddressFamily, SocketType.Stream, ProtocolType.Tcp) { NoDelay = true };
            try
            {
                await socket.ConnectAsync(addresses[i], endpoint.Port, attempt.Token);
                return new NetworkStream(socket, ownsSocket: true);
            }
            catch (Exception ex) when (i + 1 < count && !token.IsCancellationRequested &&
                ex is SocketException or OperationCanceledException) { socket.Dispose(); }
            catch { socket.Dispose(); throw; }
        }
        throw new SocketException((int)SocketError.HostUnreachable);
    }

    internal static async Task<ServerReport> CheckAsync(string context, Action<ProbeUpdate>? progress, CancellationToken token, ServerReport? baseline = null, bool quick = false, IReadOnlySet<string>? focus = null)
    {
        var keys = quick ? DiagnosticTargets.Quick : focus ?? Expected;
        if (focus != null && baseline == null) throw new ArgumentException("Нет исходной проверки.");
        using var limit = new SemaphoreSlim(6);
        using var client = new HttpClient(new SocketsHttpHandler
        {
            UseProxy = false, AllowAutoRedirect = false, UseCookies = false,
            ConnectCallback = ConnectSiteAsync,
            ConnectTimeout = TimeSpan.FromSeconds(5), PooledConnectionLifetime = TimeSpan.Zero
        }) { Timeout = TimeSpan.FromSeconds(8) };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("Mozilla/5.0 Nespamfix");
        async Task<ServerResult> Request(SiteTarget target, bool repeat = false)
        {
            await limit.WaitAsync(token);
            if (!repeat) progress?.Invoke(new("site:" + target.Url, null));
            var timer = Stopwatch.StartNew();
            bool ok = false, retryable = true, transient = false;
            var uri = new Uri(target.Url);
            string detail = "";
            ServerResult Row() => new("site:" + target.Url, Group(target.Name), target.Name, uri.Host, ok, detail)
                { Retryable = retryable, Transient = transient };
            try
            {
                if (uri.Scheme == "tgws") return await TgRouteProbe.CheckAsync(target, token);
                if (target.Url is DiagnosticTargets.DiscordSocket or DiagnosticTargets.TwitchSocket || uri.Scheme == "stun")
                {
                    using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
                    timeout.CancelAfter(TimeSpan.FromSeconds(6));
                    if (uri.Scheme == "stun")
                    {
                        retryable = false;
                        (ok, detail) = await DiagnosticTargets.UdpAsync(uri, timeout.Token);
                        transient = !ok;
                        if (ok) detail += $" · {timer.ElapsedMilliseconds} мс";
                    }
                    else
                    {
                        ok = await DiagnosticTargets.SocketAsync(target.Url, timeout.Token);
                        detail = "WebSocket" + (ok ? $" · {timer.ElapsedMilliseconds} мс" : " · неверный ответ");
                    }
                    return Row();
                }
                using var response = await client.GetAsync(target.Url, HttpCompletionOption.ResponseHeadersRead, token);
                int code = (int)response.StatusCode;
                transient = code is 408 or 502 or 503 or 504;
                if (uri.Host == "i.ytimg.com" && uri.AbsolutePath.EndsWith(".jpg", StringComparison.Ordinal) ||
                    DiagnosticTargets.ExtraUrls.Contains(target.Url) && (DiagnosticTargets.IsFile(target.Url) || DiagnosticTargets.IsJson(target.Url)))
                {
                    (ok, detail) = await DiagnosticTargets.Body(response,target.Url,token);
                    retryable = ok || uri.Host == "i.ytimg.com" && code == 200;
                    return Row();
                }
                ok = await PublicProbeValidation.AcceptAsync(target, response, token);
                retryable = ok;
                detail = $"HTTP {code} · {timer.ElapsedMilliseconds} мс";
                if (PublicProbeValidation.TransportOnly(target))
                    detail = ok ? $"HTTPS доступен · {timer.ElapsedMilliseconds} мс" : detail + " · сбой сервиса";
                else if (!ok && code is >= 200 and < 400) detail += " · неожиданный ответ";
            }
            catch (OperationCanceledException) when (!token.IsCancellationRequested)
            { transient = true; detail = uri.Scheme == "stun" ? "STUN не ответил за 6 с после повторов UDP" : "Время ожидания истекло"; }
            catch (System.Net.WebSockets.WebSocketException) { transient = true; detail = "Ошибка WebSocket"; }
            catch (JsonException) { detail = "Неверный ответ шлюза"; retryable = false; }
            catch (SocketException ex)
            {
                transient = ex.SocketErrorCode is not (SocketError.HostNotFound or SocketError.NoData);
                detail = ex.SocketErrorCode is SocketError.HostNotFound or SocketError.NoData
                    ? "DNS не вернул адрес сервера" : "Ошибка подключения";
                retryable = false;
            }
            catch (IOException) { transient = true; detail = "Передача прервалась"; }
            catch (HttpRequestException e) when (e.GetBaseException() is SocketException { SocketErrorCode: SocketError.HostNotFound or SocketError.NoData } ||
                e.HttpRequestError == HttpRequestError.NameResolutionError)
            {
                retryable = false;
                detail = target.Name == "Epic Games · Оверлей"
                    ? "У оверлея нет IP-адреса в DNS. Подбор правил HTTPS здесь не поможет. Сервисы лаунчера проверены отдельно."
                    : "DNS не вернул адрес сервера";
            }
            catch (HttpRequestException e) { transient = true; detail = e.HttpRequestError switch {
                HttpRequestError.ConnectionError when e.GetBaseException() is SocketException { SocketErrorCode: SocketError.ConnectionReset } => "Соединение сброшено",
                HttpRequestError.SecureConnectionError => "Ошибка TLS", _ => "Нет соединения" }; }
            finally { limit.Release(); }
            return Row();
        }
        async Task<ServerResult> Website(SiteTarget target)
        {
            var result = await Request(target);
            // The redirector rotates CDN addresses. A single lucky connection is not a stable result.
            // A failed focused trial cannot win. Retry failures only during baseline/final scans.
            bool thumbnail = result.Host == "i.ytimg.com" && target.Url.EndsWith(".jpg", StringComparison.Ordinal);
            if (((result.Key == SteamPreference.VideoKey || thumbnail) && result.Ok) ||
                (focus == null && !result.Ok && (result.Transient || result.Retryable && SteamPreference.Tunable(result.Key))))
            {
                progress?.Invoke(new(result.Key, null) { Rechecking = true });
                if (!result.Ok) await Task.Delay(350, token);
                result = result.Confirm(await Request(target, repeat:true));
                if (!result.Ok && result.Retryable && SteamPreference.Tunable(result.Key) && target.Url.StartsWith("https://", StringComparison.Ordinal))
                {
                    // A TLS rule cannot repair a host that never completes the TCP handshake.
                    // Confirm on a separate socket before excluding the endpoint from the plan.
                    using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
                    deadline.CancelAfter(TimeSpan.FromSeconds(5));
                    using var tcp = new TcpClient();
                    try { await tcp.ConnectAsync(result.Host, 443, deadline.Token); }
                    catch (OperationCanceledException) when (!token.IsCancellationRequested)
                    {
                        result = result with { Retryable = false, Detail = result.Detail + "\nНет ответа TCP до начала TLS" };
                    }
                    catch (SocketException e)
                    {
                        result = result with { Retryable = false, Detail = result.Detail + (e.SocketErrorCode is SocketError.HostNotFound or SocketError.NoData
                            ? "\nDNS не вернул адрес сервера" : "\nНе удалось подключиться по TCP") };
                    }
                }
            }
            progress?.Invoke(new(result.Key, result));
            return result;
        }
        async Task<ServerResult> PingOnce(string ip)
        {
            using var ping = new Ping();
            PingReply? reply = null;
            try { reply = await ping.SendPingAsync(ip, 2500).WaitAsync(token); }
            catch (PingException) { }
            bool ok = reply?.Status == IPStatus.Success;
            return new("ping:" + ip, "Отклик DNS", ip, "ICMP", ok, ok ? $"{reply!.RoundtripTime} мс" : "Нет ответа на ping");
        }
        async Task<ServerResult> Echo(string ip)
        {
            progress?.Invoke(new("ping:" + ip, null));
            var result = await PingOnce(ip);
            if (!result.Ok && focus == null)
            {
                progress?.Invoke(new(result.Key, null) { Rechecking = true });
                await Task.Delay(350, token);
                result = result.Confirm(await PingOnce(ip));
            }
            progress?.Invoke(new(result.Key, result));
            return result;
        }
        var sites = Task.WhenAll(Sites.Where(s => keys.Contains("site:" + s.Url)).Select(Website)
            .Concat(Dns.Where(ip => keys.Contains("ping:" + ip)).Select(Echo)));
        var steam = SteamScan.ProbeAsync(SteamMode.All, "Связь с серверами", token, _ => { }, keys, progress);
        await Task.WhenAll(sites, steam);
        token.ThrowIfCancellationRequested();
        var rows = (await steam).Select(c => SteamScan.DescribeResult(c)).Concat(await sites)
            .Concat(baseline?.Results.Where(r => !keys.Contains(r.Key)) ?? []).ToArray();
        return new(rows, context, DateTimeOffset.Now) { Quick = quick };
    }
}

// The selected service mode stays in steam.enabled. Only the local, tested recipe is saved here.
internal sealed record SteamPreference(SteamMode Alternate = SteamMode.Off, int Community = 0)
{
    public int Video { get; init; }
    public string Sites { get; init; } = "";
    // Absent in older profiles. Only variant 1 can carry the verified transfer route.
    public bool CloudTransfer { get; init; }
    internal bool UsesCloudTransfer(SteamMode mode) =>
        CloudTransfer && mode.HasFlag(SteamMode.Cloud) && !Alternate.HasFlag(SteamMode.Cloud);
    internal const string VideoKey = "site:https://redirector.googlevideo.com";
    internal static bool Tunable(string key) => DiagnosticProfiles.Targets.ContainsKey(key) || Affected(key) != SteamMode.Off;

    internal static SteamMode Affected(string id) => id switch
    {
        "CloudS3" or "CloudAzureSweden" => SteamMode.Cloud,
        _ when SteamScan.IsMedia(id) => SteamMode.Media,
        _ => SteamMode.Off
    };

    internal static IEnumerable<(SteamMode Mode, SteamPreference Choice)> Options(ServerReport report,
        SteamMode mode, SteamPreference current)
    {
        var failed = report.Results.Where(r => !r.Ok && !r.Unstable).Select(r => r.Key).ToArray();
        bool community = failed.Any(k => k is "CommunityStyles" or "CommunityScript");
        bool media = failed.Any(k => k is not ("CommunityStyles" or "CommunityScript") && SteamScan.IsMedia(k));
        bool cloud = failed.Contains("CloudS3");
        var target = failed.Aggregate(mode, (value, key) => value | Affected(key));
        if (target != mode) yield return (target, current);
        var toggles = (media ? SteamMode.Media : 0) | (cloud ? SteamMode.Cloud : 0);
        if (toggles != 0) yield return (target, current with { Alternate = current.Alternate ^ toggles });
        if (toggles == SteamMode.All)
            foreach (var single in new[] { SteamMode.Media, SteamMode.Cloud })
                yield return (target, current with { Alternate = current.Alternate ^ single });
        if (community)
            for (int i = 1; i < SteamRules.CommunityCount; i++)
                yield return (target, current with { Community = (current.Community + i) % SteamRules.CommunityCount });
    }

    internal static IEnumerable<(SteamMode Mode, SteamPreference Choice)> SiteOptions(ServerReport report,
        SteamMode mode, SteamPreference current)
    {
        foreach (var candidate in DiagnosticProfiles.Candidates(report,current)) yield return (mode,candidate);
        if (!report.Results.Any(r => r.Key == VideoKey && !r.Ok && r.Retryable)) yield break;
        for (int i = 1; i <= SteamRules.CommunityCount; ++i)
        {
            int next = (current.Video + i) % (SteamRules.CommunityCount + 1);
            yield return (mode, current with { Video = next });
        }
    }

    internal static string Key(string file)
    {
        string digest = Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(file)));
        string identity = Path.GetFileName(file).ToUpperInvariant() + "|" + digest;
        return Convert.ToHexString(SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(identity)));
    }
    internal static string Location(string key) => DiagnosticProfiles.Location(key, DiagnosticProfiles.Network());
    internal static SteamPreference? Legacy(string key) => Read(Path.Combine(ForkIdentity.DataRoot,"steam-profiles",key+".json"));
    internal static string ApplyStock(string args, SteamMode mode, bool testing, string? path, SteamPreference? trial)
    {
        var preference = trial ?? (path == null ? null : Read(path)) ?? new SteamPreference();
        args = SteamRules.ApplyForLaunch(args, mode, testing || preference.UsesCloudTransfer(mode),
            preference.Alternate & mode, preference.Community);
        return SteamRules.InsertSiteRules(args, preference.Video, preference.Sites);
    }

    internal static SteamPreference? Read(string path)
    {
        try
        {
            if (!File.Exists(path)) return null;
            var value = JsonSerializer.Deserialize<SteamPreference>(File.ReadAllText(path));
            if (value?.Sites == null) return null;
            _ = DiagnosticProfiles.Decode(value.Sites);
            return (uint)value.Video <= SteamRules.CommunityCount &&
                Enum.IsDefined(value.Alternate) && SteamRules.ValidCommunity(SteamMode.All, value.Community)
                ? value : null;
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or JsonException or InvalidDataException) { return null; }
    }

    internal static void Write(string path, SteamPreference? value)
    {
        if (value == null) { if (Directory.Exists(Path.GetDirectoryName(path))) File.Delete(path); return; }
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string temporary = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllText(temporary, JsonSerializer.Serialize(value));
            File.Move(temporary, path, true);
        }
        finally { File.Delete(temporary); }
    }
}

// The plan has no access to services or files. The same comparison governs trial and final verification.
internal sealed class SteamTrialPlan
{
    internal ServerReport Initial { get; }
    internal ServerReport Best { get; private set; }
    internal SteamMode Mode { get; private set; }
    internal SteamPreference? Winner { get; private set; }
    private readonly SteamPreference original;
    private readonly List<(SteamMode Mode, SteamPreference Choice)> queue;
    internal int Count => queue.Count;
    internal (SteamMode Mode, SteamPreference Choice) At(int index) => queue[index];

    internal SteamTrialPlan(ServerReport initial, SteamMode mode, SteamPreference current)
    {
        Best = Initial = initial;
        Mode = mode;
        original = current;
        queue = initial.CanOptimize ? SteamPreference.Options(initial, mode, current)
            .Concat(SteamPreference.SiteOptions(initial, mode, current)).Distinct().ToList() : [];
    }

    private SteamPreference? remembered;

    internal void Prefer(SteamPreference? preference)
    {
        remembered = preference;
        RankRemaining(0);
    }

    private void RankRemaining(int start)
    {
        if (start >= queue.Count) return;
        var current = Winner ?? original;
        var known = DiagnosticProfiles.Decode(current.Sites);
        var past = remembered == null ? null : DiagnosticProfiles.Decode(remembered.Sites);
        int Rank((SteamMode Mode, SteamPreference Choice) item)
        {
            var candidate = item.Choice;
            var host = DiagnosticProfiles.ChangedHosts(current, candidate).SingleOrDefault();
            if (host != null)
            {
                var method = DiagnosticProfiles.Decode(candidate.Sites).GetValueOrDefault(host);
                if (past != null && past.TryGetValue(host, out var saved) && saved == method) return 0;
                var group = Best.Results.FirstOrDefault(r => r.Host == host)?.Group;
                if (method > 0 && Best.Results.Any(r => r.Group == group && r.Ok &&
                    (known.GetValueOrDefault(r.Host) == method || past?.GetValueOrDefault(r.Host) == method))) return 1;
            }
            else if (remembered != null && (candidate.Video != current.Video ? candidate.Video == remembered.Video :
                candidate.Community != current.Community ? candidate.Community == remembered.Community :
                candidate.Alternate == remembered.Alternate)) return 0;
            return 2;
        }
        var remaining = queue.Skip(start).OrderBy(Rank).ToArray();
        queue.RemoveRange(start, remaining.Length);
        queue.AddRange(remaining);
    }

    internal string[] Improvements(int index, ServerReport? trial)
    {
        if (trial == null || !trial.Improves(Best)) return [];
        var (mode, selected) = queue[index];
        var prior = Winner ?? original;
        var recovered = Best.Results.Where(r => !r.Ok && r.Retryable &&
            trial.Results.Any(t => t.Ok && t.Key == r.Key)).ToArray();
        if (selected.Sites != prior.Sites)
        {
            var host = DiagnosticProfiles.ChangedHosts(prior,selected).Single();
            return recovered.Where(r => r.Host == host).Select(r => r.Key).ToArray();
        }
        if (selected.Video != prior.Video)
            return recovered.Where(r => r.Key == SteamPreference.VideoKey).Select(r => r.Key).ToArray();
        var community = recovered.Where(r => r.Key is "CommunityStyles" or "CommunityScript").Select(r => r.Key).ToArray();
        if (community.Length > 0 && trial.Results.Any(r => !r.Ok && r.Key is "CommunityStyles" or "CommunityScript")) return [];
        if (selected.Community != prior.Community) return community;
        if (community.Length > 0 && (mode != Mode || selected.Alternate == prior.Alternate)) return community;
        var changed = (mode ^ Mode) | (selected.Alternate ^ prior.Alternate);
        return recovered.Where(r => (SteamPreference.Affected(r.Key) & changed) != 0).Select(r => r.Key).ToArray();
    }

    internal void Record(int index, ServerReport? trial)
    {
        if (trial == null || Improvements(index, trial).Length == 0) return;
        Best = trial;
        (Mode, Winner) = queue[index];
        // Keep earlier successful fixes when another Steam group also needs adjustment.
        queue.RemoveRange(index + 1, queue.Count - index - 1);
        foreach (var next in SteamPreference.Options(Best, Mode, Winner).Concat(SteamPreference.SiteOptions(Best, Mode, Winner)))
            if (!queue.Contains(next)) queue.Add(next);
        RankRemaining(index + 1);
    }

    internal bool AddingCloudTransfer { get; private set; }
    private bool requireRegularGain;

    internal bool ConsiderCloud(TrialRounds first)
    {
        if (!Initial.CanCompareCloud || first is not { Confirmed: true, Count: 2 } || AddingCloudTransfer) return false;
        var choice = Winner ?? original;
        // Keep a different Cloud method that restored an actual Steam endpoint.
        if (choice.UsesCloudTransfer(Mode)) return false;
        if (Winner != null && choice.Alternate.HasFlag(SteamMode.Cloud) && !original.Alternate.HasFlag(SteamMode.Cloud))
            return false;
        requireRegularGain = Winner != null;
        Winner = choice with { CloudTransfer = true, Alternate = choice.Alternate & ~SteamMode.Cloud };
        Mode |= SteamMode.Cloud;
        AddingCloudTransfer = true;
        return true;
    }

    private static bool CloudReady(ServerReport verification) =>
        new[] { "S3Transfer", "CloudS3", "CloudAzureSweden" }.All(key => verification.Results.Any(r => r.Key == key && r.Ok));

    internal bool CanRecheckCloud(ServerReport verification, int attempt)
    {
        if (!AddingCloudTransfer || attempt >= TrialRounds.Limit || !verification.Complete || verification.Quick ||
            verification.Context != Initial.Context || !CloudReady(verification)) return false;
        var lost = verification.Results.Where(r => !r.Ok && !r.Optional && !r.Advisory &&
            Best.Results.Any(b => b.Ok && b.Key == r.Key)).ToArray();
        return lost.Length > 0 && lost.All(r => !r.Steam && r.Retryable);
    }

    internal bool CanSave(ServerReport verification)
    {
        if (Winner == null || !verification.Complete || verification.Quick || verification.Context != Initial.Context)
            return false;
        bool Passed(string key) => verification.Results.Any(r => r.Key == key && r.Ok);
        if (AddingCloudTransfer && !CloudReady(verification)) return false;
        if ((!AddingCloudTransfer || requireRegularGain) && !verification.Improves(Initial)) return false;
        return Best.Results.Where(r => r.Ok && !r.Advisory && !r.Optional).All(r => Passed(r.Key));
    }
}
