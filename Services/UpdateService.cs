using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text.Json;
using ReleaseVersion = NetFix.AppVersion.ReleaseVersion;

namespace NetFix.Services;

public static class UpdateService
{
    private const string ReleasesApiUrl = "https://api.github.com/repos/" + ForkIdentity.SourceRepositorySlug + "/releases";
    private const long MaxArchiveSize = 2L * 1024 * 1024 * 1024;
    private const string MissingPackage = "В релизе нет ZIP-архива Nespamfix с проверяемой контрольной суммой SHA-256.";

    internal sealed record ReleaseAsset(string Name, Uri DownloadUri, long Size, byte[] Sha256);

    internal sealed record ReleaseCheck(string Version, ReleaseAsset? Asset, string Error)
    {
        internal bool IsPreview { get; init; }
        internal string Url => Asset?.DownloadUri.AbsoluteUri ?? "";
        internal bool HasUpdate => Asset != null && Error.Length == 0;
        internal bool Matches(string? confirmedUrl) =>
            HasUpdate && string.Equals(Url, confirmedUrl, StringComparison.Ordinal);
    }

    public static async Task<(bool hasUpdate, string newVersion, string downloadUrl, string error)> CheckAsync()
    {
        var result = await CheckLatestAsync();
        return (result.HasUpdate, result.Version, result.Url, result.Error);
    }

    internal static async Task<ReleaseCheck> CheckLatestAsync(CancellationToken token = default)
    {
        using var client = CreateClient();
        return await ReadLatestAsync(client, AppVersion.Current, token).ConfigureAwait(false);
    }

    internal static async Task<ReleaseCheck> ReadLatestAsync(HttpClient client, string installed, CancellationToken token)
    {
        if (!ReleaseVersion.TryParse(installed, out var current))
            return new("", null, "У этой сборки Nespamfix нет канала обновлений.");

        try
        {
            var endpoint = current.Candidate.HasValue ? "?per_page=100" : "/latest";
            using var document = await GetReleaseDocumentAsync(client, ReleasesApiUrl + endpoint, token).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            // Older stable clients use /latest. Keep Classic there, but tolerate a
            // Rust release accidentally marked Latest in the shared repository.
            if (!current.Candidate.HasValue && document.RootElement.ValueKind == JsonValueKind.Object &&
                TryRustTag(ReadString(document.RootElement, "tag_name"), out _))
            {
                using var list = await GetReleaseDocumentAsync(client, ReleasesApiUrl + "?per_page=100", token).ConfigureAwait(false);
                if (list.RootElement.ValueKind != JsonValueKind.Array) throw new InvalidDataException("Нет списка релизов.");
                var best = current;
                JsonElement? classic = null;
                foreach (var item in list.RootElement.EnumerateArray())
                    if (TryReadReleaseVersion(item, out var found) && !found.Candidate.HasValue && found.CompareTo(best) > 0)
                        (classic, best) = (item, found);
                return classic is { } entry ? new(best.ToString(), ReadVerifiedAsset(entry, best), "") : new(installed, null, "");
            }
            var release = FindRelease(document.RootElement, current, out var latest);
            if (current.Candidate.HasValue ? document.RootElement.ValueKind != JsonValueKind.Array : release is null)
                return new("", null, "GitHub вернул неподдерживаемые данные о релизах Nespamfix.");

            if (release is not { } latestRelease || latest.CompareTo(current) <= 0)
                return new(installed, null, "");

            return new(latest.ToString(), ReadVerifiedAsset(latestRelease, latest), "");
        }
        catch (Exception ex) when (ex is HttpRequestException or JsonException or IOException or
            InvalidDataException or OperationCanceledException)
        {
            token.ThrowIfCancellationRequested();
            return new("", null, ex.Message);
        }
    }

    internal sealed record VerifiedDownload(string Path, byte[] Sha256);

    public static async Task<string> DownloadAsync(string downloadUrl, Action<int>? onProgress = null,
        CancellationToken cancellationToken = default, Action<long, long>? onBytes = null)
    {
        var fresh = await CheckLatestAsync(cancellationToken).ConfigureAwait(false);
        return (await DownloadVerifiedAsync(fresh, downloadUrl, onProgress, cancellationToken, onBytes)
            .ConfigureAwait(false)).Path;
    }

    internal static async Task<VerifiedDownload> DownloadVerifiedAsync(ReleaseCheck fresh, string confirmedUrl,
        Action<int>? onProgress = null, CancellationToken cancellationToken = default,
        Action<long, long>? onBytes = null, Action<string>? onStatus = null)
    {
        // Use the very same metadata that the confirmation was checked against.
        if (!fresh.Matches(confirmedUrl) || fresh.Asset is not { } asset)
            throw new InvalidDataException(fresh.Error.Length > 0 ? fresh.Error : "Релиз изменился. Проверьте обновления ещё раз.");
        try
        {
            return await DownloadCoreAsync(asset, onProgress, cancellationToken, onBytes, onStatus).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("update", $"Загрузка не завершена: {ex.GetType().Name}, отмена={cancellationToken.IsCancellationRequested}, HTTP={(int?)((ex as HttpRequestException)?.StatusCode)}.");
            throw;
        }
    }

    private static async Task<VerifiedDownload> DownloadCoreAsync(ReleaseAsset asset, Action<int>? onProgress,
        CancellationToken cancellationToken, Action<long, long>? onBytes, Action<string>? onStatus)
    {
        cancellationToken.ThrowIfCancellationRequested();
        using var downloadTimeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        downloadTimeout.CancelAfter(TimeSpan.FromMinutes(10));
        using var downloadClient = CreateClient(TimeSpan.FromMinutes(10));
        return await GetArchiveAsync(downloadClient, asset, Path.Combine(ForkIdentity.DataRoot, "Updates"),
            downloadTimeout.Token, onProgress, onBytes, onStatus).ConfigureAwait(false);
    }

    internal static async Task<VerifiedDownload> GetArchiveAsync(HttpClient downloadClient, ReleaseAsset asset,
        string folder, CancellationToken token, Action<int>? onProgress = null,
        Action<long, long>? onBytes = null, Action<string>? onStatus = null)
    {
        token.ThrowIfCancellationRequested();
        var directory = Directory.CreateDirectory(folder);
        var archivePath = Path.Combine(directory.FullName, asset.Name);
        if (File.Exists(archivePath))
        {
            onStatus?.Invoke("Проверяю скачанный архив…");
            await using var cached = new FileStream(archivePath, FileMode.Open, FileAccess.Read, FileShare.Read,
                bufferSize: 65536, useAsync: true);
            if (cached.Length == asset.Size && CryptographicOperations.FixedTimeEquals(
                await SHA256.HashDataAsync(cached, token).ConfigureAwait(false), asset.Sha256))
            {
                token.ThrowIfCancellationRequested();
                ServiceDebugLog.Write("update", $"{asset.Name}: SHA-256 совпадает, использован сохранённый архив.");
                onBytes?.Invoke(asset.Size, asset.Size);
                onProgress?.Invoke(100);
                return new VerifiedDownload(archivePath, asset.Sha256);
            }
            ServiceDebugLog.Write("update", $"{asset.Name}: размер или SHA-256 не совпадает, скачиваем заново.");
        }
        onStatus?.Invoke("Подключаюсь к GitHub…");
        var stagingPath = Path.Combine(directory.FullName, $"{Guid.NewGuid():N}.part");
        try
        {
            await WriteVerifiedArchiveAsync(downloadClient, asset, stagingPath, onProgress, onBytes, onStatus,
                token, TimeSpan.FromSeconds(12)).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            File.Move(stagingPath, archivePath, overwrite: true);
            ServiceDebugLog.Write("update", $"{asset.Name}: загрузка завершена, SHA-256 совпадает.");
            return new VerifiedDownload(archivePath, asset.Sha256);
        }
        finally
        {
            if (File.Exists(stagingPath)) File.Delete(stagingPath);
        }
    }

    private static HttpClient CreateClient(TimeSpan? timeout = null)
    {
        var client = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false })
        {
            Timeout = timeout ?? TimeSpan.FromSeconds(15)
        };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("Nespamfix-Updater");
        return client;
    }

    private static async Task<JsonDocument> GetReleaseDocumentAsync(HttpClient client, string url,
        CancellationToken cancellationToken = default)
    {
        using var request = new HttpRequestMessage(HttpMethod.Get, url);
        request.Headers.Accept.ParseAdd("application/vnd.github+json");
        request.Headers.CacheControl = new() { NoCache = true, MaxAge = TimeSpan.Zero };
        using var response = await client.SendAsync(request, cancellationToken);
        if (response.StatusCode == HttpStatusCode.NotFound)
            throw new HttpRequestException("GitHub не нашёл опубликованный релиз Nespamfix.");
        response.EnsureSuccessStatusCode();
        await using var stream = await response.Content.ReadAsStreamAsync(cancellationToken);
        return await JsonDocument.ParseAsync(stream, cancellationToken: cancellationToken);
    }

    private static JsonElement? FindRelease(JsonElement root, ReleaseVersion current, out ReleaseVersion latest)
    {
        latest = current;
        JsonElement? selected = null;
        if (current.Candidate.HasValue && root.ValueKind == JsonValueKind.Array)
        {
            foreach (var release in root.EnumerateArray())
            {
                if (!TryReadReleaseVersion(release, out var version) || version.CompareTo(latest) <= 0) continue;
                latest = version;
                selected = release;
            }
        }
        else if (!current.Candidate.HasValue &&
            TryReadReleaseVersion(root, out var version) && !version.Candidate.HasValue)
        {
            latest = version;
            selected = root;
        }

        return selected;
    }

    private static bool TryReadReleaseVersion(JsonElement release, out ReleaseVersion version)
    {
        version = default;
        if (release.ValueKind != JsonValueKind.Object ||
            !release.TryGetProperty("draft", out var draft) || draft.ValueKind != JsonValueKind.False ||
            !release.TryGetProperty("prerelease", out var prerelease) ||
            prerelease.ValueKind is not (JsonValueKind.True or JsonValueKind.False) ||
            ReadString(release, "tag_name") is not { } tag || !tag.StartsWith('v') ||
            !ReleaseVersion.TryParse(tag[1..], out version))
            return false;

        return (prerelease.ValueKind == JsonValueKind.True) == version.Candidate.HasValue;
    }

    internal static bool TryRustTag(string? tag, out Version version)
    {
        version = new Version();
        if (tag is not { Length: >= 12 and <= 48 } || tag[0] != 'v' || !tag.EndsWith("rust", StringComparison.Ordinal) ||
            !ReleaseVersion.TryParse(tag[1..^4], out var parsed) || parsed.Candidate.HasValue ||
            parsed.Number.Revision < 0 || tag != $"v{parsed.Number}rust") return false;
        version = parsed.Number;
        return true;
    }

    // Rust is an explicit edition choice. Its number is never compared to
    // Classic's. A portable build without the v1 handoff is not an offer.
    internal static async Task<ReleaseCheck> CheckRustAsync(CancellationToken token, bool stableOnly = false)
    {
        using var client = CreateClient();
        using var list = await GetReleaseDocumentAsync(client, ReleasesApiUrl + "?per_page=100", token).ConfigureAwait(false);
        return FindRustRelease(list.RootElement, stableOnly);
    }

    internal static ReleaseCheck FindRustRelease(JsonElement list, bool stableOnly = false)
    {
        if (list.ValueKind != JsonValueKind.Array) throw new InvalidDataException("Нет списка релизов.");
        Version? best = null;
        JsonElement selected = default;
        foreach (var release in list.EnumerateArray())
        {
            if (release.ValueKind != JsonValueKind.Object ||
                !release.TryGetProperty("draft", out var draft) || draft.ValueKind != JsonValueKind.False ||
                !release.TryGetProperty("prerelease", out var preview) || preview.ValueKind is not (JsonValueKind.True or JsonValueKind.False) ||
                (stableOnly && preview.GetBoolean()) ||
                !TryRustTag(ReadString(release, "tag_name"), out var version) ||
                ReadString(release, "body")?.Split('\n').Any(line => line.Trim() == "<!-- nespamfix:classic-bridge-v1 -->") != true ||
                best is not null && version <= best) continue;
            (selected, best) = (release, version);
        }
        if (best is null) return new("", null, "");
        var id = $"{best}rust";
        string name = $"Nespamfix-{id}-win-x64.zip";
        var uri = new Uri($"{ForkIdentity.SourceReleasesUrl}/download/v{id}/{name}");
        return new(id, ReadAsset(selected, name, uri), "") { IsPreview = selected.GetProperty("prerelease").GetBoolean() };
    }

    internal static bool ShouldInvite(ReleaseCheck offer, string? seen) =>
        offer.HasUpdate && !offer.IsPreview && TryRustTag("v" + offer.Version, out var candidate) &&
        (!TryRustTag("v" + seen, out var previous) || candidate > previous);

    internal static bool SameOffer(ReleaseCheck confirmed, ReleaseCheck fresh) =>
        confirmed.Asset is { } a && fresh.Asset is { } b && fresh.Matches(confirmed.Url) &&
        confirmed.IsPreview == fresh.IsPreview && confirmed.Version == fresh.Version && a.Size == b.Size && CryptographicOperations.FixedTimeEquals(a.Sha256, b.Sha256);

    private static ReleaseAsset ReadVerifiedAsset(JsonElement release, ReleaseVersion version) =>
        ReadAsset(release, ArchiveName(version), ArchiveUri(version));

    private static ReleaseAsset ReadAsset(JsonElement release, string name, Uri uri)
    {
        if (release.TryGetProperty("assets", out var assets) && assets.ValueKind == JsonValueKind.Array)
        {
            foreach (var asset in assets.EnumerateArray())
            {
                if (asset.ValueKind != JsonValueKind.Object ||
                    !string.Equals(ReadString(asset, "name"), name, StringComparison.Ordinal) ||
                    !string.Equals(ReadString(asset, "state"), "uploaded", StringComparison.Ordinal) ||
                    !string.Equals(ReadString(asset, "browser_download_url"), uri.AbsoluteUri, StringComparison.OrdinalIgnoreCase) ||
                    !asset.TryGetProperty("size", out var sizeField) || sizeField.ValueKind != JsonValueKind.Number ||
                    !sizeField.TryGetInt64(out long size) || size <= 0 || size > MaxArchiveSize ||
                    ReadString(asset, "digest") is not { Length: 71 } digest ||
                    !digest.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase) ||
                    !digest[7..].All(Uri.IsHexDigit))
                    continue;

                return new ReleaseAsset(name, uri, size, Convert.FromHexString(digest[7..]));
            }
        }
        throw new InvalidDataException(MissingPackage);
    }

    private static string ArchiveName(ReleaseVersion version) => $"Nespamfix-{version}-win-x64.zip";

    private static Uri ArchiveUri(ReleaseVersion version) =>
        new($"{ForkIdentity.SourceReleasesUrl}/download/v{version}/{ArchiveName(version)}");

    private static string? ReadString(JsonElement element, string property) =>
        element.TryGetProperty(property, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString()
            : null;

    private static async Task<HttpResponseMessage> OpenArchiveAsync(HttpClient client, Uri uri,
        long? from, long to, CancellationToken token)
    {
        for (int attempt = 0; attempt < 4; attempt++)
        {
            using var request = new HttpRequestMessage(HttpMethod.Get, uri);
            if (from.HasValue) request.Headers.Range = new(from, to);
            using var headers = CancellationTokenSource.CreateLinkedTokenSource(token);
            headers.CancelAfter(TimeSpan.FromSeconds(20));
            var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, headers.Token)
                .ConfigureAwait(false);
            if (response.IsSuccessStatusCode) return response;

            using (response)
            {
                var location = response.Headers.Location;
                if ((int)response.StatusCode is < 300 or >= 400 || location is null)
                    response.EnsureSuccessStatusCode();

                if (location is not { IsAbsoluteUri: true, IsDefaultPort: true, UserInfo.Length: 0 } ||
                    location.Scheme != Uri.UriSchemeHttps ||
                    location.Host is not ("release-assets.githubusercontent.com" or
                        "objects.githubusercontent.com" or "github-releases.githubusercontent.com"))
                    throw new InvalidDataException("GitHub перенаправил загрузку на неизвестный адрес.");
                uri = location;
            }
        }
        throw new InvalidDataException("GitHub не вернул архив обновления.");
    }

    private static bool Retryable(Exception error, bool writing) => !writing && error switch
    {
        HttpRequestException http => http.StatusCode is null or HttpStatusCode.RequestTimeout or
            HttpStatusCode.TooManyRequests or >= HttpStatusCode.InternalServerError,
        IOException or OperationCanceledException => true,
        _ => false
    };

    internal static async Task WriteVerifiedArchiveAsync(HttpClient client, ReleaseAsset asset,
        string path, Action<int>? onProgress, Action<long, long>? onBytes, Action<string>? onStatus,
        CancellationToken token, TimeSpan idleLimit)
    {
        const int maxBlock = 8 * 1024 * 1024;
        int block = maxBlock;
        const int maxRetries = 4;
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        await using var destination = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None,
            bufferSize: 64 * 1024, FileOptions.Asynchronous | FileOptions.SequentialScan);
        var buffer = new byte[64 * 1024];
        var clock = Stopwatch.StartNew();
        var uri = asset.DownloadUri;
        long downloaded = 0, lastReport = -1;
        bool ranges = false, restarted = false;
        // A second socket can stall too. Keep fast recovery bounded and require progress.
        const int startupBytes = 1024 * 1024;
        var startupIdle = idleLimit < TimeSpan.FromSeconds(4) ? idleLimit : TimeSpan.FromSeconds(4);
        int fastRetries = 0;
        long lastStall = -1;
        bool CanRetryEarly() => fastRetries < 2 && downloaded > lastStall && downloaded < startupBytes;
        TimeSpan ReadTimeout() => CanRetryEarly() ? startupIdle : idleLimit;
        int retries = 0;
        while (downloaded < asset.Size)
        {
            token.ThrowIfCancellationRequested();
            long start = downloaded;
            long end = ranges ? Math.Min(start + block, asset.Size) - 1 : asset.Size - 1;
            bool writing = false;
            bool readingBody = false;
            try
            {
                using var response = await OpenArchiveAsync(client, uri, ranges ? start : null, end, token)
                    .ConfigureAwait(false);
                // Only reuse the signed URL validated by OpenArchiveAsync. Never log its query string.
                uri = response.RequestMessage?.RequestUri ?? asset.DownloadUri;
                var content = response.Content.Headers;
                if (ranges && response.StatusCode == HttpStatusCode.OK)
                {
                    if (restarted || content.ContentRange != null)
                        throw new InvalidDataException("Сервер не поддерживает докачку архива.");
                    restarted = true;
                    ranges = false;
                    writing = true;
                    destination.SetLength(0);
                    destination.Position = 0;
                    hash.GetHashAndReset();
                    downloaded = start = 0;
                    lastReport = -1;
                    end = asset.Size - 1;
                    onStatus?.Invoke("Сервер не поддерживает докачку. Начинаю заново…");
                    writing = false;
                }
                if (ranges)
                {
                    var part = content.ContentRange;
                    if (response.StatusCode != HttpStatusCode.PartialContent || part is null ||
                        !string.Equals(part.Unit, "bytes", StringComparison.OrdinalIgnoreCase) ||
                        part.From != start || part.To != end || part.Length != asset.Size)
                        throw new InvalidDataException("Сервер вернул неверный диапазон архива.");
                }
                else if (response.StatusCode != HttpStatusCode.OK || content.ContentRange != null)
                    throw new InvalidDataException("GitHub не вернул полный архив.");
                if (content.ContentLength is long length && length != end - start + 1)
                    throw new InvalidDataException("Размер ответа не совпадает с запрошенной частью архива.");

                if (start == 0 || retries > 0) onStatus?.Invoke(ranges ? "Докачиваю обновление…" : "Скачиваю обновление…");
                using var idle = CancellationTokenSource.CreateLinkedTokenSource(token);
                readingBody = true;
                idle.CancelAfter(ReadTimeout());
                await using var source = await response.Content.ReadAsStreamAsync(idle.Token).ConfigureAwait(false);
                while (true)
                {
                    idle.CancelAfter(ReadTimeout());
                    int read = await source.ReadAsync(buffer.AsMemory(), idle.Token).ConfigureAwait(false);
                    idle.CancelAfter(Timeout.InfiniteTimeSpan);
                    if (read == 0) break;
                    if (read > end + 1 - downloaded)
                        throw new InvalidDataException("Сервер прислал больше данных, чем запрошено.");
                    writing = true;
                    await destination.WriteAsync(buffer.AsMemory(0, read), token).ConfigureAwait(false);
                    hash.AppendData(buffer, 0, read);
                    if (downloaded == 0)
                        ServiceDebugLog.Write("update", $"{asset.Name}: первые данные через {clock.ElapsedMilliseconds} мс.");
                    downloaded += read;
                    if (downloaded < asset.Size && (lastReport < 0 || clock.ElapsedMilliseconds - lastReport >= 200))
                    {
                        onProgress?.Invoke((int)Math.Min(99, downloaded * 100 / asset.Size));
                        onBytes?.Invoke(downloaded, asset.Size);
                        lastReport = clock.ElapsedMilliseconds;
                    }
                    writing = false;
                }
                if (downloaded != end + 1) throw new EndOfStreamException("Загрузка оборвалась.");
                // Recover normal request sizes after a transient short read.
                if (ranges) block = Math.Min(block * 2, maxBlock);
                retries = 0;
            }
            catch (Exception ex) when (!token.IsCancellationRequested && (Retryable(ex, writing) ||
                (!writing && uri != asset.DownloadUri && ex is HttpRequestException { StatusCode: HttpStatusCode.Forbidden or HttpStatusCode.Unauthorized })))
            {
                if (downloaded == asset.Size) throw;
                if (downloaded > start) retries = 0;
                if (++retries > maxRetries)
                    throw new IOException("Сервер перестал передавать обновление. Повторите загрузку позже.", ex);
                onBytes?.Invoke(downloaded, asset.Size);
                ServiceDebugLog.Write("update", $"{asset.Name}: {downloaded}/{asset.Size} Б, {ex.GetType().Name}, повтор {retries}/{maxRetries}.");
                bool earlyStall = readingBody && CanRetryEarly() && ex is OperationCanceledException;
                onStatus?.Invoke($"Нет данных. Повтор {retries} из {maxRetries}…");
                if (ranges && downloaded - start < 256 * 1024) block = 128 * 1024;
                ranges = true;
                if (earlyStall)
                {
                    // Reuse the validated asset URL. Repeated failures at the same offset
                    // use the normal backoff and refresh the signed URL.
                    lastStall = downloaded;
                    block = ++fastRetries == 1 ? 512 * 1024 : 128 * 1024;
                    continue;
                }
                uri = asset.DownloadUri;
                await Task.Delay(TimeSpan.FromMilliseconds(500 * retries), token).ConfigureAwait(false);
            }
        }

        token.ThrowIfCancellationRequested();
        if (downloaded != asset.Size || !CryptographicOperations.FixedTimeEquals(hash.GetHashAndReset(), asset.Sha256))
            throw new InvalidDataException("Контрольная сумма SHA-256 архива не совпадает с опубликованным релизом.");
        onProgress?.Invoke(100);
        onBytes?.Invoke(downloaded, asset.Size);
    }
}
