// VM-only integration check. Run from a disposable copy of the complete VPN bundle.
// The loopback VLESS server makes TEST-NET marker responses possible only via Xray.
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Security;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Security.Principal;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;

const string marker = "198.51.100.91";
const string notAllowed = "198.51.100.94";
const string udpAddress = "198.51.100.96";
const string httpsMarker = "198.51.100.98";
const int tlsPort = 48149;
const string reply = "SELECTED_VPN_OK";
const int markerPort = 48147;
const int relayPort = 48148;
var root = AppContext.BaseDirectory;
string labDir = args is ["probe", _, _] ? Directory.GetParent(Path.TrimEndingDirectorySeparator(root))!.FullName : root;
if (Environment.MachineName != "DESKTOP-BEKIN16" ||
    !labDir.StartsWith(Path.GetTempPath(), StringComparison.OrdinalIgnoreCase) ||
    !Path.GetFileName(Path.TrimEndingDirectorySeparator(labDir)).StartsWith("NfKs403-", StringComparison.Ordinal))
    return 23;
if (args is ["probe", var action, var delay])
    return await Probe(action, int.Parse(delay));
if (args is not (["baseline" or "fixed"] or ["fixed", "compare-https"]) ||
    !new WindowsPrincipal(WindowsIdentity.GetCurrent()).IsInRole(WindowsBuiltInRole.Administrator)) return 24;
bool baseline = args[0] == "baseline";
var subject = Assembly.LoadFrom(Path.Combine(root, baseline ? "Original403.dll" : "Nespamfix.dll"));
Type Vpn(string name) => subject.GetType("NetFix.Services.Vpn." + name, true)!;
var runtimeType = Vpn("VpnRuntime");
var runtime = runtimeType.GetProperty("Instance")!.GetValue(null)!;
const BindingFlags instance = BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.Instance;
Task Call(string name, params object[] values) => (Task)runtimeType.GetMethod(name, instance)!.Invoke(runtime, values)!;
bool IsConnected() => (bool)runtimeType.GetProperty("IsConnected")!.GetValue(runtime)!;
string Warning() => runtimeType.GetProperty("ProtectionWarning", instance)?.GetValue(runtime) as string ?? "";
Task<bool> Armed() => (Task<bool>)Call("IsKillSwitchArmedAsync", CancellationToken.None);
using var mutex = new Semaphore(1, 1, @"Global\Nespamfix-Ks403-Test");
if (!mutex.WaitOne(0)) return 25;
foreach (string name in new[] { "xray", "NespamfixBypass", "NespamfixVpnGuard", "Rust402Guard", "Rust402Binding",
    "Ks403Known", "Ks403Late", "Ks403Control" })
    if (Process.GetProcessesByName(name).Length != 0) throw new InvalidOperationException("Already running: " + name);
foreach (var n in NetworkInterface.GetAllNetworkInterfaces().Where(n => n.Name.StartsWith("Nespamfix", StringComparison.OrdinalIgnoreCase)))
{
    Console.WriteLine($"Existing interface {n.Name} ({n.OperationalStatus})");
    if (n.OperationalStatus != OperationalStatus.Down && n.OperationalStatus != OperationalStatus.NotPresent)
        throw new InvalidOperationException("Another TUN is present");
}
if (await Armed()) throw new InvalidOperationException("Another policy is armed");

var xray = Path.Combine(root, "Vpn", "Xray", "xray.exe");
var known = CopyProbe("one", "Ks403Known.exe");
var late = CopyProbe("late version", "Ks403Late.exe");
var second = CopyProbe("two", "Ks403Known.exe");
var direct = CopyProbe("control", "Ks403Control.exe");
var failed = 0;
void Check(bool ok, string description)
{
    Console.WriteLine($"{(ok ? "PASS" : "FAIL")} {description}");
    if (!ok) failed++;
}

using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(110));
var ct = timeout.Token;
var id = Guid.NewGuid();
object Options(bool allMissing)
{
    string[] selected = allMissing ? ["Ks403Absent.exe"] : ["Ks403Known.exe", "Ks403Late.exe"];
    var config = Activator.CreateInstance(Vpn("VpnOptions"), $"vless://{id}@127.0.0.1:{relayPort}?security=none&type=tcp",
        Array.CreateInstance(Vpn("VpnSubscription"), 0), Enum.Parse(Vpn("VpnAppMode"), "OnlySelected"),
        selected, Array.Empty<string>(), Array.Empty<string>(), new[] { notAllowed + "/32" })!;
    if (!allMissing)
        Vpn("VpnOptions").GetProperty("ApplicationFiles")!.SetValue(config,
            new Dictionary<string, string> { ["Ks403Known.exe"] = known,
                ["Ks403Late.exe"] = Path.Combine(root, "removed version", "Ks403Late.exe") });
    return config;
}

using var tcp = new TcpListener(IPAddress.Loopback, markerPort);
using var tls = new TcpListener(IPAddress.Loopback, tlsPort);
using var key = RSA.Create(2048);
var certRequest = new CertificateRequest("CN=Edition check", key, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
var names = new SubjectAlternativeNameBuilder();
names.AddIpAddress(IPAddress.Parse(httpsMarker));
certRequest.CertificateExtensions.Add(names.Build());
using var generated = certRequest.CreateSelfSigned(DateTimeOffset.Now.AddMinutes(-1),DateTimeOffset.Now.AddMinutes(10));
// Schannel requires an associated private key. No installation in any certificate store.
using var cert = X509CertificateLoader.LoadPkcs12(generated.Export(X509ContentType.Pfx), null);
File.WriteAllBytes(Path.Combine(root,"tls-test.cer"), cert.RawData);
using var udp = new UdpClient(new IPEndPoint(IPAddress.Loopback, markerPort));
tcp.Start();
tls.Start();
_ = ServeHttps();
_ = ServeTcp();
_ = ServeUdp();
var profile = Path.Combine(root, "relay.json");
File.WriteAllText(profile, JsonSerializer.Serialize(new
{
    log = new { loglevel = "warning", access = Path.Combine(root, args[0] + "-relay.log") },
    inbounds = new[] { new { listen = "127.0.0.1", port = relayPort, protocol = "vless",
        settings = new { decryption = "none", clients = new[] { new { id } } } } },
    outbounds = new object[]
    {
        new { tag = "web", protocol = "freedom" },
        new { tag = "tls", protocol = "freedom", settings = new
        {
            redirect = $"127.0.0.1:{tlsPort}",
            finalRules = new[] { new { action = "allow", ip = new[] { "127.0.0.1/32" }, port = tlsPort.ToString(), network = "tcp" } }
        } },
        new { tag = "marker", protocol = "freedom", settings = new
        {
            redirect = $"127.0.0.1:{markerPort}",
            finalRules = new[] { new { action = "allow", ip = new[] { "127.0.0.1/32" }, port = markerPort.ToString(), network = "tcp,udp" } }
        } }
    },
    routing = new { rules = new[] {
        new { type = "field", ip = new[] { marker, notAllowed, udpAddress }, outboundTag = "marker" },
        new { type = "field", ip = new[] { httpsMarker }, outboundTag = "tls" }
    } }
}));
using var relay = Process.Start(Start(xray, "run", "-config", profile))!;
bool started = false;
try
{
    Console.WriteLine($"Testing {args[0]} on {Environment.MachineName}");
    await Task.Delay(600, ct);
    if (relay.HasExited) throw new IOException("Lab relay failed: " + await relay.StandardOutput.ReadToEndAsync(ct));
    var initial = Network();
    uint best = PreferredInterface();
    Check(await Run(known, "web"), "selected EXE can reach HTTPS before protection");
    Check(!await Run(direct, "tcp"), "marker unavailable directly");
    started = true;
    await Call("ConnectAsync", Options(false), ct);
    Check(IsConnected() && await Armed(), "connected and guard armed");
    Check(Network() == initial && PreferredInterface() == best, "preferred interface and physical DNS unchanged");
    if (!baseline)
    {
        Check(Warning().Contains("Ks403Late.exe") && !Warning().Contains("Ks403Known.exe"), "missing EXE identified");
        Check(RenderWarning(), "VPN panel displays the actual missing EXE");
        // Simulate an update that temporarily removes the last available image,
        // then restores it at the exact same path before the next launch.
        File.Move(known, known + ".updating");
        try
        {
            for (int i = 0; i < 20 && !Warning().Contains("Ks403Known.exe"); i++) await Task.Delay(150, ct);
            Check(Warning().Contains("Ks403Known.exe") && await Armed(), "last EXE disappearance is reported with guard active");
        }
        finally { File.Move(known + ".updating", known); }
        for (int i = 0; i < 20 && Warning().Contains("Ks403Known.exe"); i++) await Task.Delay(150, ct);
        Check(Warning().Contains("Ks403Late.exe") && !Warning().Contains("Ks403Known.exe") && IsConnected(),
            "same-path update restores the EXE without a stale warning");
    }
    Check(await Run(known, "tcp"), "selected TCP marker via VPN");
    Check(await Run(known, "udp"), "selected UDP marker via VPN");
    Check(await Run(known, "udp-dual"), "dual-mode UDP socket to IPv4 marker");
    Check(await Run(known, "dual"), "dual-mode TCP socket to IPv4 marker");
    Check(await Run(known, "bound"), "mapped source explicitly bound to TUN");
    Check(await Run(known, "any"), "dual-stack wildcard bind");
    if (!baseline)
    {
        for (int i = 1; i <= 5; i++)
            Check(await Run(known, "tls"), $"private HTTPS through selected tunnel {i}");
        Check(!await Run(direct, "tls"), "private HTTPS unavailable to unselected control");
    }
    Check(await Run(known, "web4"), "selected IPv4 HTTPS");
    Check(await Run(known, "web"), "selected HTTPS response");
    if (args is ["fixed", "compare-https"])
    {
        // Keep the 2700 ms deadline and compare independent apphosts at the same time.
        for (int i = 1; i <= 5; i++)
        {
            var pair = await Task.WhenAll(Run(known, "web"), Run(direct, "web"));
            Check(pair[0], $"selected HTTPS sample {i}");
            Check(pair[1], $"control HTTPS sample {i}");
            await Task.Delay(350, ct);
        }
    }
    Check(!await Run(known, "block"), "selected block policy");
    Check(await Run(direct, "web") && !await Run(direct, "tcp"), "unselected control has direct connectivity");
    bool appeared = await Run(late, "tcp", 2400);
    Check(baseline ? !appeared : appeared, baseline ? "reproduced late launch failure" : "late launch restored without reconnect");
    if (!baseline) Check(Warning() == "", "warning cleared after driver acknowledgement");
    bool alternate = await Run(second, "tcp", 2200);
    Check(baseline ? !alternate : alternate, baseline ? "reproduced second path failure" : "two paths sharing the same name");
    Check(await Run(known, "tcp"), "original path still protected");
    if (!baseline)
    {
        Check(await Run(late, "tcp"), "restart remembers newly seen path");
        var core = (Process)runtimeType.GetField("_core", instance)!.GetValue(runtime)!;
        if (!string.Equals(core.StartInfo.FileName, xray, StringComparison.OrdinalIgnoreCase))
            throw new InvalidOperationException("Not the disposable Xray");
        core.Kill();
        await core.WaitForExitAsync(ct);
        Check(await Armed() && !await Run(known, "web") && !await Run(late, "web") && !await Run(known, "web4"),
            "no direct HTTPS after private Xray loss");
        Check(await Run(direct, "web"), "unselected control online during outage");
        for (int attempt = 0; attempt < 36 && !IsConnected(); ++attempt) await Task.Delay(600, ct);
        Check(IsConnected() && await Run(known, "tcp"), "tunnel recovers after failure");
        Check(await Run(late, "tcp", 1800), "late EXE works after recovery");
        Check(await Run(late, "web"), "recovered EXE receives HTTPS response");
        var binding = runtimeType.GetField("_selectedBinding", instance)!.GetValue(runtime)!;
        binding.GetType().GetMethod("RequestStop", instance)!.Invoke(binding, null);
        await Task.Delay(600, ct);
        Check(await Armed() && !await Run(known, "web4") && !await Run(late, "web"), "fail closed when binding controller stops");
        for (int attempt = 0; attempt < 36 && !IsConnected(); ++attempt) await Task.Delay(600, ct);
        Check(IsConnected() && await Run(known, "dual"), "binding controller recovers");
        await Call("DisconnectAsync", true, ct);
        Check(!await Armed() && await Run(known, "web") && PreferredInterface() == best && Network() == initial,
            "release restores direct access and network state");
        bool rejected = false;
        try { await Call("ConnectAsync", Options(true), ct); }
        catch (IOException ex) { rejected = ex.Message.Contains("Ks403Absent.exe"); }
        Check(rejected && !IsConnected() && await Armed() && Warning().Contains("Ks403Absent.exe"), "no false success with all EXEs absent");
    }
}
finally
{
    try
    {
        if (started) await Call("DisconnectAsync", true, CancellationToken.None);
        Check(!await Armed() && !IsConnected() && Warning() == "", "clean disconnect");
    }
    finally
    {
        timeout.Cancel();
        if (!relay.HasExited) relay.Kill();
        await relay.WaitForExitAsync();
        File.Delete(profile);
    }
}
return failed == 0 ? 0 : 1;

bool RenderWarning()
{
    bool visible = false;
    var demoSettings = Options(false);
    // Load only WPF resources and the service page with synthetic settings.
    // Never run App.OnStartup or read an installed profile.
    var thread = new Thread(() =>
    {
        try
        {
            var app = Activator.CreateInstance(subject.GetType("NetFix.App", true)!)!;
            app.GetType().GetMethod("InitializeComponent")!.Invoke(app, null);
            var type = subject.GetType("NetFix.Views.VpnServicePage", true)!;
            var page = (System.Windows.FrameworkElement)Activator.CreateInstance(type, instance, null, [demoSettings], null)!;
            page.Measure(new System.Windows.Size(368, 600));
            page.Arrange(new System.Windows.Rect(0, 0, 368, 600));
            page.UpdateLayout();
            var banner = (System.Windows.Controls.Border)page.FindName("ProtectionBanner");
            var label = (System.Windows.Controls.TextBlock)page.FindName("ProtectionMessage");
            visible = banner.Visibility == System.Windows.Visibility.Visible && label.Text == Warning() &&
                label.ActualHeight > 0 && label.ActualHeight <= banner.ActualHeight;
            if (!visible) return;
            var bitmap = new System.Windows.Media.Imaging.RenderTargetBitmap(736, 1200, 192, 192,
                System.Windows.Media.PixelFormats.Pbgra32);
            bitmap.Render(page);
            var encoder = new System.Windows.Media.Imaging.PngBitmapEncoder();
            encoder.Frames.Add(System.Windows.Media.Imaging.BitmapFrame.Create(bitmap));
            using var image = File.Create(Path.Combine(root, "protection.png"));
            encoder.Save(image);
        }
        catch (Exception ex) { visible = false; Console.WriteLine("UI " + ex.GetBaseException().Message); }
    });
    thread.SetApartmentState(ApartmentState.STA);
    thread.Start();
    thread.Join();
    return visible;
}

uint PreferredInterface()
{
    object[] query = [0x01010101u, 0u];
    var method = Vpn("VpnRouteConflict").GetMethod("GetBestInterface", BindingFlags.NonPublic | BindingFlags.Static)!;
    if ((uint)method.Invoke(null, query)! != 0 || (uint)query[1] == 0) throw new IOException("No preferred interface");
    return (uint)query[1];
}

static string Network() => string.Join(";", NetworkInterface.GetAllNetworkInterfaces()
    .Where(n => n.OperationalStatus == OperationalStatus.Up && n.GetIPProperties().GatewayAddresses.Count > 0 &&
        !n.Name.StartsWith("Nespamfix", StringComparison.OrdinalIgnoreCase))
    .Select(n => n.Id + ":" + string.Join(",", n.GetIPProperties().DnsAddresses)).Order());

string CopyProbe(string subdir, string name)
{
    var dir = Directory.CreateDirectory(Path.Combine(root, subdir)).FullName;
    foreach (string ext in new[] { ".dll", ".runtimeconfig.json", ".deps.json" })
        File.Copy(Path.Combine(root, "SelectedVpnChecks" + ext), Path.Combine(dir, "SelectedVpnChecks" + ext), true);
    var exe = Path.Combine(dir, name);
    File.Copy(Environment.ProcessPath!, exe, true);
    return exe;
}

static ProcessStartInfo Start(string file, params string[] arguments)
{
    var start = new ProcessStartInfo(file) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true };
    foreach (var argument in arguments) start.ArgumentList.Add(argument);
    return start;
}

async Task<bool> Run(string exe, string action, int delay = 0)
{
    using var p = Process.Start(Start(exe, "probe", action, delay.ToString()))!;
    try { await p.WaitForExitAsync(ct); }
    finally { if (!p.HasExited) p.Kill(); }
    Console.WriteLine($"  {Path.GetFileName(exe)} {action} {(await p.StandardOutput.ReadToEndAsync(ct)).Trim()}");
    if (p.ExitCode is not (0 or 2)) throw new IOException($"Probe exited {p.ExitCode}");
    return p.ExitCode == 0;
}

static async Task<int> Probe(string action, int delay)
{
    await Task.Delay(delay);
    using var limit = new CancellationTokenSource(2700);
    var token = limit.Token;
    try
    {
        if (action is "web" or "web4" or "tls")
        {
            using var handler = new SocketsHttpHandler { UseProxy = false };
            if (action == "tls")
            {
                var testFolder = Directory.GetParent(Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory))!.FullName;
                using var expected = X509CertificateLoader.LoadCertificateFromFile(Path.Combine(testFolder, "tls-test.cer"));
                handler.SslOptions.CertificateChainPolicy = new X509ChainPolicy
                {
                    TrustMode = X509ChainTrustMode.CustomRootTrust, CustomTrustStore = { expected },
                    RevocationMode = X509RevocationMode.NoCheck, DisableCertificateDownloads = true
                };
                using var local = new HttpClient(handler);
                var result = await local.GetStringAsync($"https://{httpsMarker}/check", token);
                return result == reply ? 0 : 2;
            }
            if (action == "web4") handler.ConnectCallback = async (context, cancellation) =>
            {
                var socket = new Socket(AddressFamily.InterNetwork, SocketType.Stream, ProtocolType.Tcp);
                try
                {
                    var list = await Dns.GetHostAddressesAsync(context.DnsEndPoint.Host, AddressFamily.InterNetwork, cancellation);
                    await socket.ConnectAsync(list.First(), context.DnsEndPoint.Port, cancellation);
                    return new NetworkStream(socket, ownsSocket: true);
                }
                catch { socket.Dispose(); throw; }
            };
            using var client = new HttpClient(handler);
            using var response = await client.GetAsync("https://www.gstatic.com/generate_204", token);
            Console.WriteLine("HTTP " + (int)response.StatusCode);
            return response.StatusCode == HttpStatusCode.NoContent ? 0 : 2;
        }
        if (action is "udp" or "udp-dual")
        {
            using var socket = new UdpClient(action == "udp" ? AddressFamily.InterNetwork : AddressFamily.InterNetworkV6);
            if (action == "udp-dual") socket.Client.DualMode = true;
            var peer = IPAddress.Parse(udpAddress);
            socket.Connect(action == "udp" ? peer : peer.MapToIPv6(), markerPort);
            await socket.SendAsync("test"u8.ToArray(), token);
            return Encoding.ASCII.GetString((await socket.ReceiveAsync(token)).Buffer) == reply ? 0 : 2;
        }
        using var tcpClient = action is "dual" or "bound" or "any" ? new TcpClient() : new TcpClient(AddressFamily.InterNetwork);
        if (action is "bound" or "any")
        {
            tcpClient.Client.Bind(new IPEndPoint(action == "bound" ? IPAddress.Parse("198.18.96.1").MapToIPv6() : IPAddress.IPv6Any, 0));
            Console.Write("bound ");
        }
        await tcpClient.ConnectAsync(IPAddress.Parse(action == "block" ? notAllowed : marker), markerPort, token);
        var stream = tcpClient.GetStream();
        await stream.WriteAsync("test"u8.ToArray(), token);
        var bytes = new byte[reply.Length];
        await stream.ReadExactlyAsync(bytes, token);
        return Encoding.ASCII.GetString(bytes) == reply ? 0 : 2;
    }
    catch (Exception ex) when (ex is IOException or SocketException or HttpRequestException or OperationCanceledException)
    {
        Console.WriteLine(ex.GetBaseException() is SocketException socket ? socket.SocketErrorCode : ex.GetBaseException().GetType().Name);
        return 2;
    }
}

async Task ServeHttps()
{
    while (!ct.IsCancellationRequested)
    {
        using var client = await tls.AcceptTcpClientAsync(ct);
        using var secure = new SslStream(client.GetStream());
        try
        {
            await secure.AuthenticateAsServerAsync(new SslServerAuthenticationOptions { ServerCertificate = cert }, ct);
            using var reader = new StreamReader(secure, Encoding.ASCII, leaveOpen:true);
            while (await reader.ReadLineAsync(ct) is { Length: > 0 }) { }
            await secure.WriteAsync(Encoding.ASCII.GetBytes($"HTTP/1.1 200 OK\r\nContent-Length: {reply.Length}\r\nConnection: close\r\n\r\n{reply}"), ct);
        }
        catch (Exception ex) when (ex is IOException or System.Security.Authentication.AuthenticationException)
        { Console.WriteLine($"Local TLS server: {ex.GetType().Name}"); }
    }
}

async Task ServeTcp()
{
    while (!ct.IsCancellationRequested)
    {
        using var client = await tcp.AcceptTcpClientAsync(ct);
        try { await client.GetStream().WriteAsync(Encoding.ASCII.GetBytes(reply), ct); }
        catch (IOException) { }
    }
}

async Task ServeUdp()
{
    while (!ct.IsCancellationRequested)
    {
        var input = await udp.ReceiveAsync(ct);
        await udp.SendAsync(Encoding.ASCII.GetBytes(reply), input.RemoteEndPoint, ct);
    }
}
