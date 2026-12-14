using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;

namespace NetFix.Services;

internal static class HomeSpeedTest
{
    internal sealed record Result(double? Download, double? Upload);
    private const int MiB = 1024 * 1024;

    internal static async Task<Result> RunAsync(int? vpnPort, CancellationToken token, Action<double?> downloaded, Action<string> log)
    {
        token.ThrowIfCancellationRequested();
        using var handler = new HttpClientHandler { AllowAutoRedirect = false };
        if (vpnPort is int port)
        {
            // local-probe is pinned to the proxy outbound, even with split tunnelling.
            handler.Proxy = new WebProxy($"socks5://127.0.0.1:{port}");
            handler.UseProxy = true;
        }
        using var client = new HttpClient(handler) { Timeout = Timeout.InfiniteTimeSpan };
        client.DefaultRequestHeaders.UserAgent.ParseAdd("Nespamfix/1.0");
        return await MeasureAsync(client, token, downloaded, log);
    }

    internal static async Task<Result> MeasureAsync(HttpClient client, CancellationToken token, Action<double?> downloaded, Action<string> log)
    {
        // Cap traffic per run. Never count error documents, redirects or unacknowledged uploads.
        var down = await Phase(false, false);
        if (down is null) down = await Phase(false, true);
        downloaded(down);
        var up = await Phase(true, false);
        return new(down, up);

        async Task<double?> Phase(bool upload, bool backup)
        {
            token.ThrowIfCancellationRequested();
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
            timeout.CancelAfter(TimeSpan.FromSeconds(backup ? 4 : 9));
            var ct = timeout.Token;
            string source = backup ? "Selectel" : "Cloudflare";
            string direction = upload ? "отдача" : "загрузка";
            var data = upload ? new byte[MiB] : [];
            if (upload) Random.Shared.NextBytes(data);
            long bytes = 0;
            long started = 0, finished = 0;
            async Task Transfer()
            {
                try
                {
                    if (upload)
                    {
                        foreach (var size in new[] { MiB / 4, MiB, MiB })
                        {
                            using var content = new ByteArrayContent(data, 0, size);
                            using var response = await client.PostAsync("https://speed.cloudflare.com/__up", content, ct);
                            response.EnsureSuccessStatusCode();
                            if (response.Content.Headers.ContentType?.MediaType == "text/html")
                                throw new InvalidDataException("Вместо подтверждения получен HTML");
                            Interlocked.Add(ref bytes, size);
                            Interlocked.Exchange(ref finished, Stopwatch.GetTimestamp());
                        }
                        return;
                    }

                    const int limit = 8 * MiB;
                    string url = backup ? "https://speedtest.selectel.ru/100MB?nocache=" :
                        $"https://speed.cloudflare.com/__down?bytes={limit}&cache=";
                    using var resp = await client.GetAsync(url + Guid.NewGuid(), HttpCompletionOption.ResponseHeadersRead, ct);
                    resp.EnsureSuccessStatusCode();
                    if (resp.Content.Headers.ContentType?.MediaType != "application/octet-stream" ||
                        resp.Content.Headers.ContentLength is long length && length < limit)
                        throw new InvalidDataException("Неожиданный ответ сервера замера");
                    using var stream = await resp.Content.ReadAsStreamAsync(ct);
                    byte[] buf = new byte[65536];
                    int remaining = limit;
                    while (remaining > 0)
                    {
                        int n = await stream.ReadAsync(buf.AsMemory(0, Math.Min(remaining, buf.Length)), ct);
                        if (n == 0) break;
                        Interlocked.CompareExchange(ref started, Stopwatch.GetTimestamp(), 0);
                        remaining -= n;
                        Interlocked.Add(ref bytes, n);
                        Interlocked.Exchange(ref finished, Stopwatch.GetTimestamp());
                    }
                }
                catch (OperationCanceledException) when (!token.IsCancellationRequested)
                {
                    log($"{source}, {direction} — истекло время ожидания");
                }
                catch (Exception ex) when (ex is HttpRequestException or IOException or InvalidDataException)
                {
                    var error = ex is HttpRequestException http ? $"{http.HttpRequestError} {http.StatusCode}" : ex.GetType().Name;
                    log($"{source}, {direction} — {error}");
                }
            }

            if (upload) started = Stopwatch.GetTimestamp();
            await Task.WhenAll(Transfer(), Transfer());
            token.ThrowIfCancellationRequested();
            double elapsed = (finished - started) / (double)Stopwatch.Frequency;
            if (bytes < 128 * 1024 || elapsed <= 0) return null;
            double mbps = bytes * 8d / elapsed / 1_000_000;
            log($"{source}, {direction} — {bytes} байт за {elapsed:0.000} с, {mbps:0.0} Мбит/с");
            return mbps;
        }
    }
}
