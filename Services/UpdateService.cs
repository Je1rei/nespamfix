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

    private sealed record ReleaseAsset(string Name, Uri DownloadUri, long Size, byte[] Sha256);

    public static async Task<(bool hasUpdate, string newVersion, string downloadUrl, string error)> CheckAsync()
    {
        if (!ReleaseVersion.TryParse(AppVersion.Current, out var current))
            return (false, "", "", "У этой сборки Nespamfix нет канала обновлений.");

        try
        {
            using var client = CreateClient();
            var endpoint = current.Candidate.HasValue ? "?per_page=100" : "/latest";
            using var releaseDocument = await GetReleaseDocumentAsync(client, ReleasesApiUrl + endpoint);
            var release = FindRelease(releaseDocument.RootElement, current, out var latest);
            if (current.Candidate.HasValue
                ? releaseDocument.RootElement.ValueKind != JsonValueKind.Array
                : release is null)
                return (false, "", "", "GitHub вернул неподдерживаемые данные о релизах Nespamfix.");

            if (release is not { } latestRelease || latest.CompareTo(current) <= 0)
                return (false, AppVersion.Current, "", "");

            var asset = ReadVerifiedAsset(latestRelease, latest);
            return (true, latest.ToString(), asset.DownloadUri.AbsoluteUri, "");
        }
        catch (Exception ex) when (ex is HttpRequestException or JsonException or IOException or
            InvalidDataException or OperationCanceledException)
        {
            return (false, "", "", ex.Message);
        }
    }

    internal sealed record VerifiedDownload(string Path, byte[] Sha256);

    public static async Task<string> DownloadAsync(string downloadUrl, Action<int>? onProgress = null,
        CancellationToken cancellationToken = default, Action<long, long>? onBytes = null) =>
        (await DownloadVerifiedAsync(downloadUrl, onProgress, cancellationToken, onBytes)).Path;

    internal static async Task<VerifiedDownload> DownloadVerifiedAsync(string downloadUrl, Action<int>? onProgress = null,
        CancellationToken cancellationToken = default, Action<long, long>? onBytes = null)
    {
        if (!TryReadDownloadVersion(downloadUrl, out var version) ||
            !ReleaseVersion.TryParse(AppVersion.Current, out var current) ||
            version.CompareTo(current) <= 0 ||
            (!current.Candidate.HasValue && version.Candidate.HasValue))
            throw new InvalidDataException("Ссылка не относится к доступному обновлению Nespamfix.");

        using var client = CreateClient();
        using var release = await GetReleaseDocumentAsync(client, $"{ReleasesApiUrl}/tags/v{version}", cancellationToken);
        if (!TryReadReleaseVersion(release.RootElement, out var publishedVersion) || version != publishedVersion)
            throw new InvalidDataException("Релиз Nespamfix недоступен.");

        var asset = ReadVerifiedAsset(release.RootElement, version);
        using var downloadTimeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        downloadTimeout.CancelAfter(TimeSpan.FromMinutes(10));
        using var downloadClient = CreateClient(TimeSpan.FromMinutes(10));
        using var response = await OpenArchiveAsync(downloadClient, asset.DownloadUri, downloadTimeout.Token);
        if (response.Content.Headers.ContentLength is long length && length != asset.Size)
            throw new InvalidDataException("Размер архива не совпадает с опубликованным релизом.");

        var directory = Directory.CreateDirectory(Path.Combine(ForkIdentity.DataRoot, "Updates"));
        var archivePath = Path.Combine(directory.FullName, asset.Name);
        var stagingPath = Path.Combine(directory.FullName, $"{Guid.NewGuid():N}.part");
        try
        {
            await WriteVerifiedArchiveAsync(response, asset, stagingPath, onProgress, onBytes, downloadTimeout.Token);
            downloadTimeout.Token.ThrowIfCancellationRequested();
            File.Move(stagingPath, archivePath, overwrite: true);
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

    private static ReleaseAsset ReadVerifiedAsset(JsonElement release, ReleaseVersion version)
    {
        var name = ArchiveName(version);
        var uri = ArchiveUri(version);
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

    private static bool TryReadDownloadVersion(string downloadUrl, out ReleaseVersion version)
    {
        const string prefix = ForkIdentity.SourceReleasesUrl + "/download/v";
        version = default;
        if (!downloadUrl.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) return false;

        int separator = downloadUrl.IndexOf('/', prefix.Length);
        return separator >= 0 &&
            ReleaseVersion.TryParse(downloadUrl[prefix.Length..separator], out version) &&
            string.Equals(downloadUrl, ArchiveUri(version).AbsoluteUri, StringComparison.OrdinalIgnoreCase);
    }

    private static string ArchiveName(ReleaseVersion version) => $"Nespamfix-{version}-win-x64.zip";

    private static Uri ArchiveUri(ReleaseVersion version) =>
        new($"{ForkIdentity.SourceReleasesUrl}/download/v{version}/{ArchiveName(version)}");

    private static string? ReadString(JsonElement element, string property) =>
        element.TryGetProperty(property, out var value) && value.ValueKind == JsonValueKind.String
            ? value.GetString()
            : null;

    private static async Task<HttpResponseMessage> OpenArchiveAsync(HttpClient client, Uri uri,
        CancellationToken cancellationToken)
    {
        for (int attempt = 0; attempt < 4; attempt++)
        {
            var response = await client.GetAsync(uri, HttpCompletionOption.ResponseHeadersRead, cancellationToken);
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
                    throw new HttpRequestException("GitHub перенаправил загрузку на неизвестный адрес.");

                uri = location;
            }
        }
        throw new HttpRequestException("GitHub не вернул архив обновления.");
    }

    private static async Task WriteVerifiedArchiveAsync(HttpResponseMessage response, ReleaseAsset asset,
        string path, Action<int>? onProgress, Action<long, long>? onBytes, CancellationToken cancellationToken)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        await using var source = await response.Content.ReadAsStreamAsync(cancellationToken);
        await using var destination = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None,
            bufferSize: 64 * 1024, FileOptions.Asynchronous | FileOptions.SequentialScan);
        var buffer = new byte[64 * 1024];
        long downloaded = 0;
        var clock = Stopwatch.StartNew();
        int read;
        while ((read = await source.ReadAsync(buffer, cancellationToken)) != 0)
        {
            downloaded += read;
            if (downloaded > asset.Size)
                throw new InvalidDataException("Архив больше размера, указанного в релизе.");

            hash.AppendData(buffer, 0, read);
            await destination.WriteAsync(buffer.AsMemory(0, read), cancellationToken);
            if (clock.ElapsedMilliseconds < 200) continue;
            onProgress?.Invoke((int)(downloaded * 100 / asset.Size));
            onBytes?.Invoke(downloaded, asset.Size);
            clock.Restart();
        }

        if (downloaded != asset.Size || !CryptographicOperations.FixedTimeEquals(hash.GetHashAndReset(), asset.Sha256))
            throw new InvalidDataException("Контрольная сумма SHA-256 архива не совпадает с опубликованным релизом.");
        onProgress?.Invoke(100);
        onBytes?.Invoke(downloaded, asset.Size);
    }
}
