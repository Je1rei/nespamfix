using System.IO;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text;

namespace NetFix.Services.Vpn;

internal static class VpnGeoAssets
{
    private const int MaxAssetBytes = 64 * 1024 * 1024;
    private static readonly HttpClient Http = new() { Timeout = TimeSpan.FromSeconds(45) };

    public static async Task<string?> PrepareAsync(VpnRoutingProfile? routing, string corePath, CancellationToken token)
    {
        if (routing is null || routing.GeoIp is null && routing.GeoSite is null) return null;
        var coreDirectory = Path.GetDirectoryName(corePath)!;
        var key = Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(
            $"{coreDirectory}\n{routing.GeoIp}\n{routing.GeoSite}")));
        var folder = Path.Combine(ForkIdentity.DataRoot, "Vpn", "geo", key);
        Directory.CreateDirectory(folder);
        await PrepareFileAsync("geoip.dat", routing.GeoIp);
        await PrepareFileAsync("geosite.dat", routing.GeoSite);
        return folder;

        async Task PrepareFileAsync(string name, string? url)
        {
            var destination = Path.Combine(folder, name);
            if (url is null)
            {
                var bundled = Path.Combine(coreDirectory, name);
                if (File.Exists(bundled)) File.Copy(bundled, destination, overwrite: true);
                return;
            }
            if (File.Exists(destination) && DateTime.UtcNow - File.GetLastWriteTimeUtc(destination) < TimeSpan.FromDays(7))
                return;
            var temporary = destination + ".download";
            try
            {
                using var requestTimeout = CancellationTokenSource.CreateLinkedTokenSource(token);
                requestTimeout.CancelAfter(TimeSpan.FromSeconds(45));
                using var response = await Http.GetAsync(url, HttpCompletionOption.ResponseHeadersRead, requestTimeout.Token);
                response.EnsureSuccessStatusCode();
                if (response.RequestMessage?.RequestUri?.Scheme != Uri.UriSchemeHttps)
                    throw new InvalidDataException();
                await using var input = await response.Content.ReadAsStreamAsync(requestTimeout.Token);
                await using (var output = File.Create(temporary))
                {
                    var buffer = new byte[65536];
                    int count;
                    while ((count = await input.ReadAsync(buffer, requestTimeout.Token)) != 0)
                    {
                        if (output.Length + count > MaxAssetBytes) throw new InvalidDataException();
                        await output.WriteAsync(buffer.AsMemory(0, count), requestTimeout.Token);
                    }
                    if (output.Length == 0) throw new InvalidDataException();
                }
                File.Move(temporary, destination, overwrite: true);
                ServiceDebugLog.Write("vpn", $"Обновлена база маршрутизации {name}.");
            }
            catch (Exception ex) when (!token.IsCancellationRequested && ex is HttpRequestException or IOException or OperationCanceledException)
            {
                if (!File.Exists(destination))
                    throw new InvalidDataException($"Не удалось загрузить {name} для профиля маршрутизации.");
                ServiceDebugLog.Write("vpn", $"Не удалось обновить {name}; использую сохранённую базу.");
            }
            finally { File.Delete(temporary); }
        }
    }
}
