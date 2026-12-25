using System.Buffers.Binary;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text.Json;

namespace NetFix.Services;

internal static class DiagnosticTargets
{
    internal const string DiscordSocket = "https://gateway.discord.gg/?v=10&encoding=json";
    internal const string TwitchSocket = "https://irc-ws.chat.twitch.tv:443/";
    internal const string Speed = "https://speed.cloudflare.com/__down?bytes=262144";
    internal const string Stun = "stun://stun.cloudflare.com:3478";
    internal const string StunGoogle = "stun://stun.l.google.com:19302";

    // Each address has its own probe. Public service roots only confirm HTTPS reachability.
    internal static readonly SiteTarget[] Extra = [
        new("Steam · Серверы загрузки", "https://api.steampowered.com/IContentServerDirectoryService/GetServersForSteamPipe/v1/?cell_id=0&max_servers=3"),
        new("Steam · Серверы подключения клиента", "https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/?cellid=0&cmtype=websockets"),
        new("Steam · Обновления клиента", "https://client-update.akamai.steamstatic.com/steam_client_win32"),
        new("Steam · Каталог игр", "https://store.steampowered.com/api/appdetails?appids=730&filters=basic"),
        new("Steam · Вход в список друзей", "https://steamcommunity.com/my/friends/"),
        new("Steam · Трансляции", "https://steamcommunity.com/?subsection=broadcasts"),
        new("Steam · Галерея скриншотов", "https://steamcommunity.com/?subsection=images"),
        new("Steam · Поддержка", "https://help.steampowered.com/"),
        new("Discord · События чата", DiscordSocket),
        new("Discord · Загрузка медиа", "https://media.discordapp.net/stickers/1228092333061443654.png"),
        new("Discord · Сервер GIF и стикеров", "https://media.discordapp.net/"),
        new("Discord · Веб-клиент", "https://discord.com/app"),
        new("Discord · Статус сервисов", "https://discordstatus.com/api/v2/status.json"),
        new("Discord · Приглашения", "https://discord.gg/"),
        new("YouTube · Shorts", "https://www.youtube.com/shorts/"),
        new("YouTube · Трансляции", "https://www.youtube.com/live"),
        new("YouTube · API и комментарии", "https://youtubei.googleapis.com/"),
        new("YouTube · Встроенный плеер", "https://www.youtube-nocookie.com/"),
        new("YouTube · Аватары", "https://yt3.ggpht.com/"),
        new("YouTube · Превью видео", "https://i.ytimg.com/vi/jNQXAC9IVRw/mqdefault.jpg"),
        new("YouTube · Страница просмотра", "https://www.youtube.com/watch?v=jNQXAC9IVRw"),
        new("Telegram · DC1", "tgws://localhost/1"),
        new("Telegram · DC2", "tgws://localhost/2"),
        new("Telegram · DC3", "tgws://localhost/3"),
        new("Telegram · DC4", "tgws://localhost/4"),
        new("Telegram · DC5", "tgws://localhost/5"),
        new("Telegram · Медиа · DC2", "tgws://localhost/-2"),
        new("Telegram · Медиа · DC4", "tgws://localhost/-4"),
        new("Twitch · Главная", "https://www.twitch.tv/"),
        new("Twitch · Чат", TwitchSocket),
        new("Twitch · Видеоплеер", "https://player.twitch.tv/"),
        new("Twitch · Трансляции", "https://usher.ttvnw.net/"),
        new("Twitch · Каталог", "https://gql.twitch.tv/"),
        new("Twitch · Изображения", "https://static-cdn.jtvnw.net/"),
        new("GitHub · Сайт", "https://github.com/"),
        new("GitHub · Обновления Nespamfix", "https://api.github.com/repos/Je1rei/nespamfix/releases/latest"),
        new("GitHub · Файлы релизов", "https://release-assets.githubusercontent.com/"),
        new("GitHub · Содержимое файлов", "https://raw.githubusercontent.com/"),
        new("GitHub · Архивы", "https://codeload.github.com/"),
        new("GitHub · Ресурсы", "https://github.githubassets.com/"),
        new("Epic Games · Магазин", "https://store.epicgames.com/"),
        new("Epic Games · Вход", "https://www.epicgames.com/id/login"),
        new("Epic Games · Лаунчер", "https://launcher-public-service-prod06.ol.epicgames.com/"),
        new("Epic Games · Аккаунт", "https://account-public-service-prod.ol.epicgames.com/"),
        new("Epic Games · Друзья и приглашения", "https://friends-public-service-prod.ol.epicgames.com/"),
        new("Epic Games · Каталог", "https://catalog-public-service-prod06.ol.epicgames.com/"),
        new("Epic Games · Библиотека", "https://library-service.live.use1a.on.epicgames.com/"),
        new("Epic Games · Лицензии", "https://entitlement-public-service-prod08.ol.epicgames.com/"),
        new("Epic Games · Загрузки", "https://download.epicgames.com/"),
        new("Cloudflare · Контрольная загрузка", Speed),
        new("Cloudflare · Проверка браузера", "https://challenges.cloudflare.com/"),
        new("Cloudflare · Определение маршрута", "https://www.cloudflare.com/cdn-cgi/trace"),
        new("Голос и RTC · Cloudflare UDP", Stun),
        new("Голос и RTC · Google UDP", StunGoogle)
    ];
    internal static readonly HashSet<string> ExtraUrls = Extra.Select(x => x.Url).ToHashSet();
    internal static readonly HashSet<string> Quick = new(StringComparer.Ordinal)
    {
        "Store","Community","CommunityStyles","CommunityScript","Avatars","CloudS3","CloudAzureSweden","WorkshopImages",
        "site:https://discord.com/api/v10/gateway","site:" + DiscordSocket,"site:https://cdn.discordapp.com/embed/avatars/0.png",
        "site:https://www.youtube.com/generate_204", "site:https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg",
        "site:https://redirector.googlevideo.com","site:tgws://localhost/2","site:https://api.epicgames.dev/",
        "site:https://store.epicgames.com/","site:https://www.twitch.tv/","site:https://github.com/",
        "site:https://example.com/","site:" + Stun,"site:" + Speed,"site:https://steamcommunity.com/chat/",
        "site:https://steamcloudfrankfurt.blob.core.windows.net/"
    };
    internal static bool IsFile(string url) => url == Speed || url.EndsWith(".png") || url.EndsWith(".jpg") ||
        url.EndsWith("/steam_client_win32") || url.Contains("/cdn-cgi/trace");
    internal static bool IsJson(string url) => url.Contains("api.steampowered.com/") || url.Contains("/api/appdetails") ||
        url.Contains("discordstatus.com/") || url.Contains("api.github.com/");
    internal static bool Transport(string url) => ExtraUrls.Contains(url) && !IsFile(url) && !IsJson(url)
        && url is not (DiscordSocket or TwitchSocket or Stun or StunGoogle) && !url.Contains("steamcommunity.com/");
    internal static async Task<(bool Ok,string Detail)> Body(HttpResponseMessage response,string url,CancellationToken token)
    {
        if (response.StatusCode != HttpStatusCode.OK) return (false,$"HTTP {(int)response.StatusCode}");
        int cap = url == Speed ? 262144 : url.StartsWith("https://media.discordapp.net/stickers/",StringComparison.Ordinal) ? 4096 : 131072;
        byte[] bytes = new byte[cap];
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(TimeSpan.FromSeconds(7));
        await using var stream = await response.Content.ReadAsStreamAsync(limit.Token);
        var watch = Stopwatch.StartNew();
        int n = await stream.ReadAtLeastAsync(bytes,cap,false,limit.Token);
        if (url == Speed)
        {
            if (n != cap || response.Content.Headers.ContentType?.MediaType == "text/html") return (false,"Передача прервалась");
            double rate = n * 8d / Math.Max(1,watch.Elapsed.TotalMilliseconds) / 1000;
            return (true,$"{rate:F1} Мбит/с · 256 КБ" + (rate < 1 ? " · медленно" : ""));
        }
        if (url.EndsWith(".jpg", StringComparison.Ordinal) &&
            (n == cap || response.Content.Headers.ContentLength is long length && n != length ||
             !string.Equals(response.Content.Headers.ContentType?.MediaType, "image/jpeg", StringComparison.OrdinalIgnoreCase)))
            return (false,"Превью не получено полностью");
        bool ok = Validate(url,bytes,n);
        return (ok,ok ? $"Получено {n:N0} Б" : "Неожиданное содержимое");
    }

    internal static bool Validate(string url,byte[] data,int n)
    {
        if (url.EndsWith(".jpg")) return n >= 512 && data[0]==255 && data[1]==216 && data[2]==255 && data[n-2]==255 && data[n-1]==217;
        if (url.EndsWith(".png")) return n >= 128 && data.AsSpan(0,8).SequenceEqual(new byte[]{137,80,78,71,13,10,26,10});
        if (!IsJson(url))
        {
            string body = System.Text.Encoding.UTF8.GetString(data,0,n);
            return url.Contains("/cdn-cgi/trace") ? body.Contains("h=www.cloudflare.com") && body.Contains("tls=")
                : body.Contains("win32",StringComparison.OrdinalIgnoreCase) && body.Contains("version",StringComparison.OrdinalIgnoreCase);
        }
        try
        {
            using var doc=JsonDocument.Parse(data.AsMemory(0,n));
            var root=doc.RootElement;
            if (root.ValueKind!=JsonValueKind.Object) return false;
            if (url.Contains("api.github.com/")) return root.TryGetProperty("tag_name",out var tag) && tag.ValueKind==JsonValueKind.String &&
                root.TryGetProperty("assets",out var assets) && assets.ValueKind==JsonValueKind.Array;
            if (url.Contains("discordstatus.com/")) return root.TryGetProperty("status",out var status) && status.ValueKind==JsonValueKind.Object;
            if (url.Contains("appdetails")) return root.TryGetProperty("730",out var game) && game.ValueKind==JsonValueKind.Object && game.TryGetProperty("success",out var success) && success.ValueKind==JsonValueKind.True;
            return root.TryGetProperty("response",out var res) && res.ValueKind==JsonValueKind.Object &&
                res.TryGetProperty(url.Contains("GetCMList") ? "serverlist" : "servers",out var list) &&
                list.ValueKind==JsonValueKind.Array && list.GetArrayLength()>0;
        }
        catch(JsonException){ return false; }
    }

    internal static async Task<bool> SocketAsync(string url,CancellationToken token)
    {
        using var ws=new ClientWebSocket();
        ws.Options.Proxy = null;
        await ws.ConnectAsync(new UriBuilder(url){Scheme="wss",Port=443}.Uri,token);
        if (url==TwitchSocket) return ws.State==WebSocketState.Open;
        var bytes=new byte[8192];
        int n=0;
        while(n<bytes.Length)
        {
            var result=await ws.ReceiveAsync(bytes.AsMemory(n),token);
            if(result.MessageType!=WebSocketMessageType.Text) return false;
            n+=result.Count;
            if (!result.EndOfMessage) continue;
            using var hello=JsonDocument.Parse(bytes.AsMemory(0,n));
            return hello.RootElement.ValueKind==JsonValueKind.Object && hello.RootElement.TryGetProperty("op",out var op)
                && op.ValueKind==JsonValueKind.Number && op.TryGetInt32(out int value) && value==10;
        }
        return false;
    }

    private const uint StunCookie = 0x2112A442;
    internal static bool BindingResponse(byte[] request, byte[] reply)
    {
        if (request.Length != 20 || reply.Length < 32 || reply.Length % 4 != 0 ||
            reply[0] != 1 || reply[1] != 1 || BinaryPrimitives.ReadUInt16BigEndian(reply.AsSpan(2)) != reply.Length - 20 ||
            BinaryPrimitives.ReadUInt32BigEndian(reply.AsSpan(4)) != StunCookie ||
            !reply.AsSpan(4,16).SequenceEqual(request.AsSpan(4,16))) return false;
        bool mapped = false;
        for (int at = 20; at < reply.Length;)
        {
            int kind = BinaryPrimitives.ReadUInt16BigEndian(reply.AsSpan(at));
            int size = BinaryPrimitives.ReadUInt16BigEndian(reply.AsSpan(at + 2));
            at += 4;
            if (size > reply.Length - at) return false;
            if (kind is 0x0001 or 0x0020)
            {
                if (size is not (8 or 20) || reply[at + 1] != (size == 8 ? 1 : 2)) return false;
                int port = BinaryPrimitives.ReadUInt16BigEndian(reply.AsSpan(at + 2));
                if (kind == 0x0020) port ^= (int)(StunCookie >> 16);
                if (port == 0) return false;
                mapped = true;
            }
            at += (size + 3) & ~3;
        }
        return mapped;
    }

    // Keep the OS preference, then try the other address family before another address of the first.
    internal static IPAddress[] OrderAddresses(IPAddress[] addresses) =>
        addresses.GroupBy(a => a.AddressFamily).Select(g => g.First()).Concat(addresses).Distinct().ToArray();

    internal static async Task<(bool Ok, string Detail)> UdpAsync(Uri target, CancellationToken token)
    {
        var addresses = OrderAddresses(await Dns.GetHostAddressesAsync(target.Host, token));
        if (addresses.Length == 0) return (false, "DNS не вернул адрес сервера STUN");
        // Keep the transaction ID for retransmissions. A new endpoint or NAT mapping gets a fresh ID.
        var endpoints = addresses.Take(3).Append(addresses[0]).ToArray();
        int sent = 0;
        bool invalid = false;
        foreach (var address in endpoints)
        {
            token.ThrowIfCancellationRequested();
            if (address.AddressFamily == AddressFamily.InterNetworkV6 && !Socket.OSSupportsIPv6) continue;
            try
            {
                using var udp = new UdpClient(address.AddressFamily);
                udp.Connect(address, target.Port);
                byte[] request = new byte[20];
                request[1] = 1;
                BinaryPrimitives.WriteUInt32BigEndian(request.AsSpan(4), StunCookie);
                RandomNumberGenerator.Fill(request.AsSpan(8));
                // Reserve part of the six-second budget for another IP or fresh local port.
                foreach (int wait in new[] { 500, 1000 })
                {
                    await udp.SendAsync(request.AsMemory(), token);
                    sent++;
                    using var attempt = CancellationTokenSource.CreateLinkedTokenSource(token);
                    attempt.CancelAfter(wait);
                    try
                    {
                        while (true)
                        {
                            var reply = await udp.ReceiveAsync(attempt.Token);
                            if (BindingResponse(request, reply.Buffer))
                                return (true, $"UDP · STUN · {(address.AddressFamily == AddressFamily.InterNetwork ? "IPv4" : "IPv6")} · попытка {sent}");
                            invalid = true;
                        }
                    }
                    catch (OperationCanceledException) when (!token.IsCancellationRequested) { }
                }
            }
            catch (SocketException) { /* Another address or local port may still work. */ }
        }
        token.ThrowIfCancellationRequested();
        return (false, invalid ? "Неверный ответ STUN" : "Нет ответа STUN по UDP");
    }
}
