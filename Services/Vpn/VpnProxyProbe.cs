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
    private const string ProbeUrl = "https://www.gstatic.com/generate_204";

    public static async Task<long?> MeasureAsync(string corePath, string link, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(8));

        try
        {
            int port = VpnRuntime.PickLoopbackPort();
            var credentials = new NetworkCredential("probe", Guid.NewGuid().ToString("N"));
            var configuration = BuildConfig(link, port, credentials);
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

                using var http = new HttpClient(new HttpClientHandler
                {
                    Proxy = new WebProxy($"socks5://127.0.0.1:{port}") { Credentials = credentials },
                    UseProxy = true,
                    AllowAutoRedirect = false,
                });
                var watch = Stopwatch.StartNew();
                using var response = await http.GetAsync(ProbeUrl, HttpCompletionOption.ResponseHeadersRead, timeout.Token);
                return response.StatusCode == HttpStatusCode.NoContent ? watch.ElapsedMilliseconds : null;
            }
            finally { Stop(process); }
        }
        catch (Exception ex) when (!token.IsCancellationRequested &&
            ex is HttpRequestException or SocketException or IOException or InvalidDataException or
                OperationCanceledException or Win32Exception or InvalidOperationException)
        {
            return null;
        }
    }

    private static JsonObject BuildConfig(string link, int port, NetworkCredential credentials) =>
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
            ["outbounds"] = new JsonArray(VpnProfiles.ParseServer(link)),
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
                await Task.Delay(TimeSpan.FromMilliseconds(90), token);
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
