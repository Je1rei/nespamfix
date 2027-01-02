using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace NetFix.Services.Vpn;

internal static class VpnProxyProbe
{
    internal readonly record struct Result(long Milliseconds, string Site);

    private static readonly Uri GoogleCheck = new("https://www.gstatic.com/generate_204");
    private static readonly Uri CloudflareCheck = new("https://www.cloudflare.com/cdn-cgi/trace");

    public static async Task<long?> MeasureAsync(string corePath, string link, VpnDnsProvider? guardedDns, string? uplink, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(8));

        try
        {
            int port = VpnRuntime.PickLoopbackPort();
            var credentials = new NetworkCredential("probe", Guid.NewGuid().ToString("N"));
            var configuration = BuildProbeConfig(link, port, credentials, guardedDns, uplink);
            using var job = new EngineJob();
            using var process = new Process
            {
                StartInfo = new ProcessStartInfo(corePath)
                {
                    WorkingDirectory = Path.GetDirectoryName(corePath)!,
                    CreateNoWindow = true,
                    UseShellExecute = false,
                    RedirectStandardInput = true,
                    StandardInputEncoding = new UTF8Encoding(false),
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    ArgumentList = { "run", "-format", "json", "-config", "stdin:" },
                },
            };
            if (!process.Start()) return null;

            try
            {
                job.Attach(process);
                process.OutputDataReceived += (_, _) => { };
                process.ErrorDataReceived += (_, _) => { };
                process.BeginOutputReadLine();
                process.BeginErrorReadLine();
                await process.StandardInput.WriteAsync(configuration.ToJsonString().AsMemory(), timeout.Token);
                process.StandardInput.Close();
                await WaitForListenerAsync(process, port, timeout.Token);

                return (await CheckAsync(port, credentials, timeout.Token).ConfigureAwait(false))?.Milliseconds;
            }
            finally
            {
                Stop(process);
                using var stopTimeout = new CancellationTokenSource(TimeSpan.FromSeconds(2));
                try { await process.WaitForExitAsync(stopTimeout.Token).ConfigureAwait(false); }
                catch (OperationCanceledException) when (stopTimeout.IsCancellationRequested) { }
            }
        }
        catch (Exception ex) when (!token.IsCancellationRequested &&
            ex is HttpRequestException or SocketException or IOException or InvalidDataException or
                OperationCanceledException or Win32Exception or InvalidOperationException)
        {
            return null;
        }
    }

    internal static JsonObject BuildProbeConfig(string link, int port, NetworkCredential credentials, VpnDnsProvider? guardedDns, string? uplink)
    {
        var proxy = VpnProfiles.ParseServer(link);
        var configuration = BuildConfig(proxy, port, credentials);
        const string bootstrap = "relay-dns";
        if (guardedDns.HasValue || uplink is not null)
            VpnProfiles.ConfigureServerDns(configuration, proxy, guardedDns ?? VpnDnsProvider.Cloudflare,
                uplink is null ? null : bootstrap);
        if (uplink is null) return configuration;

        // Bind both the relay connection and its bootstrap DNS. Only numeric DoH endpoints enter the DNS outbound.
        var streamSettings = proxy["streamSettings"]!.AsObject();
        if (streamSettings["sockopt"] is not JsonObject socket)
        {
            socket = new JsonObject();
            streamSettings["sockopt"] = socket;
        }
        socket["interface"] = uplink;

        if (configuration["dns"] is not JsonObject)
        {
            string relay = proxy["settings"]!["vnext"]![0]!["address"]!.GetValue<string>();
            if (!IPAddress.TryParse(relay.Trim('[', ']'), out _))
                throw new InvalidDataException("Для этого локального адреса нельзя проверить пинг в обход VPN.");
            return configuration;
        }
        const string direct = "direct-dns";
        configuration["outbounds"]!.AsArray().Add(new JsonObject
        {
            ["tag"] = direct, ["protocol"] = "freedom",
            ["streamSettings"] = new JsonObject { ["sockopt"] = new JsonObject { ["interface"] = uplink } },
        });
        configuration["routing"] = new JsonObject
        {
            ["rules"] = new JsonArray(new JsonObject
            {
                ["type"] = "field", ["inboundTag"] = new JsonArray(bootstrap), ["outboundTag"] = direct,
            }),
        };
        return configuration;
    }

    internal static Task<Result?> CheckAsync(int port, NetworkCredential? credentials, CancellationToken token) =>
        CheckAsync(port, credentials, token, null);

    internal static async Task<Result?> CheckAsync(int port, NetworkCredential? credentials, CancellationToken token,
        Action? onSuccess, Action<string>? onFailure = null)
    {
        using var http = new HttpClient(new HttpClientHandler
        {
            Proxy = new WebProxy($"socks5://127.0.0.1:{port}") { Credentials = credentials },
            UseProxy = true,
            AllowAutoRedirect = false,
        }) { Timeout = Timeout.InfiniteTimeSpan };
        var result = await CheckSitesAsync(http, token, onFailure: onFailure).ConfigureAwait(false);
        if (result is not null) onSuccess?.Invoke();
        return result;
    }

    // Exception messages can carry the full URL or a proxy credential.
    internal static string DescribeFailure(HttpRequestException ex)
    {
        string code = ex.HttpRequestError.ToString();
        for (Exception? cause = ex; cause is not null; cause = cause.InnerException)
        {
            if (cause.HResult == unchecked((int)0x80092013))
                return $"{code} · проверка отзыва сертификата недоступна (0x80092013)";
            if (cause is SocketException socket)
                return $"{code} · {socket.SocketErrorCode} ({socket.NativeErrorCode})";
            if (cause is Win32Exception native)
                return $"{code} · Windows 0x{native.NativeErrorCode:X8}";
        }
        return code;
    }

    internal static async Task<Result?> CheckSitesAsync(HttpClient http, CancellationToken token,
        Action<string, HttpRequestError>? onRequestError = null, Action<string>? onFailure = null)
    {
        using var race = CancellationTokenSource.CreateLinkedTokenSource(token);
        Task<Result?> google = TryGetAsync(GoogleCheck, HttpStatusCode.NoContent, "Google", 0);
        Task<Result?> cloudflare = TryGetAsync(CloudflareCheck, HttpStatusCode.OK, "Cloudflare", 350);
        try
        {
            var first = await Task.WhenAny(google, cloudflare).ConfigureAwait(false);
            var result = await first.ConfigureAwait(false)
                ?? await (first == google ? cloudflare : google).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
            return result;
        }
        finally
        {
            await race.CancelAsync().ConfigureAwait(false);
            await Task.WhenAll(google, cloudflare).ConfigureAwait(false);
        }

        async Task<Result?> TryGetAsync(Uri address, HttpStatusCode expected, string site, int delay)
        {
            var elapsed = new Stopwatch();
            void Failed(string why) => onFailure?.Invoke($"{site} · {why} · {elapsed.ElapsedMilliseconds} мс");
            try
            {
                await Task.Delay(delay, race.Token).ConfigureAwait(false);
                elapsed.Start();
                using var response = await http.GetAsync(address, HttpCompletionOption.ResponseHeadersRead, race.Token).ConfigureAwait(false);
                if (response.StatusCode == expected) return new Result(elapsed.ElapsedMilliseconds, site);
                if (!race.IsCancellationRequested) Failed($"HTTP {(int)response.StatusCode}, ожидался {(int)expected}");
                return null;
            }
            catch (HttpRequestException ex)
            {
                if (!race.IsCancellationRequested)
                {
                    onRequestError?.Invoke(site, ex.HttpRequestError);
                    Failed(DescribeFailure(ex));
                }
                return null;
            }
            catch (OperationCanceledException)
            {
                if (token.IsCancellationRequested && elapsed.IsRunning) Failed("ожидание прервано");
                return null;
            }
        }
    }

    internal static async Task<Result?> CheckWindowsTrafficAsync(CancellationToken token,
        Action<string, HttpRequestError>? onRequestError = null)
    {
        using var http = new HttpClient(new HttpClientHandler { UseProxy = false, AllowAutoRedirect = false })
        {
            Timeout = Timeout.InfiniteTimeSpan,
        };
        return await CheckSitesAsync(http, token, onRequestError).ConfigureAwait(false);
    }

    private static JsonObject BuildConfig(JsonObject proxy, int port, NetworkCredential credentials) =>
        new()
        {
            ["log"] = new JsonObject { ["loglevel"] = "none" },
            ["inbounds"] = new JsonArray(JsonSerializer.SerializeToNode(new
            {
                listen = "127.0.0.1",
                port,
                protocol = "socks",
                settings = new
                {
                    auth = "password",
                    users = new[] { new { user = credentials.UserName, pass = credentials.Password } },
                    udp = false,
                },
            })),
            ["outbounds"] = new JsonArray(proxy),
        };

    private static async Task WaitForListenerAsync(Process process, int port, CancellationToken token)
    {
        while (!process.HasExited)
        {
            using var socket = new TcpClient(AddressFamily.InterNetwork);
            try
            {
                await socket.ConnectAsync(IPAddress.Loopback, port, token);
                return;
            }
            catch (SocketException ex) when (ex.SocketErrorCode == SocketError.ConnectionRefused)
            {
                await Task.Delay(TimeSpan.FromMilliseconds(35), token).ConfigureAwait(false);
            }
        }
        throw new IOException("Xray не открыл прокси для проверки.");
    }

    private static void Stop(Process process)
    {
        try { if (!process.HasExited) process.Kill(); }
        catch (Exception ex) when (ex is InvalidOperationException or Win32Exception) { }
    }
}
