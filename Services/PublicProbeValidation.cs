using System.Net.Http;
using System.Text;
using System.Text.Json;

namespace NetFix.Services;

internal static class PublicProbeValidation
{
    // A public root can legitimately reject anonymous requests. It only measures HTTPS connectivity.
    internal static bool TransportOnly(SiteTarget target) => DiagnosticTargets.Transport(target.Url) || ServerDiagnostics.Group(target.Name) == ServerDiagnostics.Games ||
        target.Name is "Steam · Сервер чата" or "Discord · CDN" or "Discord · шлюз" or "Discord · обновления" or
        "YouTube · изображения" or "YouTube · перенаправление к видео" or "Google · ресурсы" or "Cloudflare · CDN";

    internal static async Task<bool> AcceptAsync(SiteTarget target, HttpResponseMessage response, CancellationToken token)
    {
        int status = (int)response.StatusCode;
        var origin = new Uri(target.Url);
        if (target.Url.EndsWith("generate_204", StringComparison.Ordinal)) return status == 204;
        if (origin.Host == "steamcloudfrankfurt.blob.core.windows.net")
            return status is 400 or 403 && response.Headers.Contains("x-ms-request-id");
        if (origin.Host == "i.ytimg.com" && origin.AbsolutePath.EndsWith(".jpg", StringComparison.Ordinal))
            return (await DiagnosticTargets.Body(response, target.Url, token)).Ok;
        if (TransportOnly(target)) return status is >= 200 and < 400 or 400 or 401 or 403 or 404 or 405;
        if (status is 301 or 302 or 303 or 307 or 308)
        {
            if (response.Headers.Location is not { } location || !Uri.TryCreate(origin, location, out var next) ||
                next.Scheme != "https" || !next.IsDefaultPort || next.UserInfo.Length != 0) return false;
            if (origin.AbsolutePath is "/chat/" or "/my/friends/")
                return next.Host == "steamcommunity.com" && next.AbsolutePath.StartsWith("/login/", StringComparison.Ordinal);
            if (origin.Host == "www.facebook.com")
                return next.Host is "www.facebook.com" or "facebook.com" or "m.facebook.com" or "consent.facebook.com";
            if (origin.Host is "steamcommunity.com" or "store.steampowered.com" ||
                target.Name is "Discord · API" or "Discord · аватары" or "YouTube · миниатюры") return false;
            return next.Host == origin.Host || next.Host == "www." + origin.Host ||
                (origin.Host == "youtu.be" && next.Host is "youtube.com" or "www.youtube.com") ||
                (origin.Host == "www.youtube.com" && next.Host == "consent.youtube.com") ||
                (origin.Host == "www.google.com" && next.Host == "consent.google.com");
        }
        if (status != 200) return false;
        string type = response.Content.Headers.ContentType?.MediaType?.ToLowerInvariant() ?? "";
        bool gateway = target.Name == "Discord · API";
        bool image = target.Name == "Discord · аватары";
        bool steam = origin.Host is "steamcommunity.com" or "store.steampowered.com";
        bool facebook = origin.Host == "www.facebook.com";
        if (!gateway && !image && !steam && !facebook) return type is "text/html" or "application/xhtml+xml";
        int limit = image ? 1024 : gateway ? 4096 : 16384;
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(5));
        await using var stream = await response.Content.ReadAsStreamAsync(deadline.Token);
        byte[] data = new byte[limit];
        int length = await stream.ReadAtLeastAsync(data, limit, throwOnEndOfStream: false, deadline.Token);
        if (image)
        {
            if (length < 512) return false;
            return type == "image/jpeg" && data[0] == 255 && data[1] == 216 && data[2] == 255 ||
                type == "image/png" && data.AsSpan(0,8).SequenceEqual(new byte[] {137,80,78,71,13,10,26,10});
        }
        if (gateway)
        {
            if (type != "application/json" || length == limit) return false;
            try
            {
                using var doc = JsonDocument.Parse(data.AsMemory(0, length));
                return doc.RootElement.ValueKind == JsonValueKind.Object &&
                    doc.RootElement.TryGetProperty("url", out var url) && url.ValueKind == JsonValueKind.String &&
                    Uri.TryCreate(url.GetString(), UriKind.Absolute, out var ws) && ws.Scheme == "wss" && ws.Host == "gateway.discord.gg";
            }
            catch (JsonException) { return false; }
        }
        string html = Encoding.UTF8.GetString(data, 0, length);
        return type == "text/html" && length >= 1024 && (facebook
            ? html.Contains("fbcdn.net/", StringComparison.OrdinalIgnoreCase) || html.Contains("facebook.com/", StringComparison.OrdinalIgnoreCase)
            : html.Contains("steamstatic.com/", StringComparison.OrdinalIgnoreCase));
    }
}
