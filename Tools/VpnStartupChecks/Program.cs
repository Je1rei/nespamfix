// dotnet run --project Tools/VpnStartupChecks -- <Nespamfix.dll> <xray.exe>
// Only run Xray in configuration test mode. No system adapter or user profile is needed.
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Text.Json.Nodes;

var app = Assembly.LoadFrom(Path.GetFullPath(args[0]));
var xray = Path.GetFullPath(args[1]);
Type Vpn(string name) => app.GetType("NetFix.Services.Vpn." + name, true)!;
object? Call(string type, string name, params object?[] values) =>
    Vpn(type).GetMethods(BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic)
        .Single(m => m.Name == name && m.GetParameters().Length == values.Length).Invoke(null, values);
int passed = 0;
void Check(bool ok, string description)
{
    if (!ok) throw new InvalidOperationException(description);
    Console.WriteLine($"PASS {++passed} {description}");
}

bool Tun(int code, bool retried, string? detail, long ms) =>
    (bool)Call("VpnRuntime", "IsTunSetupFailure", code, retried, detail, ms)!;
foreach (long elapsed in new long[] { 15542, 15391, 15429, 15640, 15396, 15441, 15465, 15518 })
    Check(Tun(-1, false, null, elapsed), $"cold TUN startup {elapsed}ms");
Check(Tun(-1, true, null, 3000), "explicit interface retry");
Check(!Tun(-1, false, null, 13999) && !Tun(1, false, null, 15100) &&
      !Tun(-1, false, "access denied", 15100), "ignore unrelated exits and explicit failures");

var recovery = Vpn("VpnRuntime+StartupRecovery");
foreach (bool preferredTcp in new[] { false, true })
{
    var session = Activator.CreateInstance(recovery, [preferredTcp])!;
    const BindingFlags flags = BindingFlags.Instance | BindingFlags.NonPublic;
    bool Retry(string method) => (bool)recovery.GetMethod(method, flags)!.Invoke(session, null)!;
    bool Tcp() => (bool)recovery.GetProperty("TcpDns", flags)!.GetValue(session)!;
    Check(Tcp() == preferredTcp && Retry("TryRestartTun") && Tcp() == preferredTcp &&
        Retry("TrySwitchDns") && Tcp() != preferredTcp && Retry("TryRestartTun"),
        $"replay TUN exit, Windows DNS failure, TUN exit, then success (initial TCP={preferredTcp})");
    Check(!Retry("TryRestartTun") && !Retry("TrySwitchDns") && Tcp() != preferredTcp,
        "exhausted recovery cannot loop or change transport again");
}

bool Ready(int index, uint first, uint second, uint? dns) =>
    (bool)Call("VpnRouteConflict", "RoutesReady", index, first, second, dns)!;
Check(Ready(9, 9, 9, 9) && Ready(9, 7, 9, 9), "valid TUN routes with a specific route for one destination");
Check(!Ready(9, 0, 9, 9) && !Ready(9, 9, 0, 9) && !Ready(9, 7, 7, 9),
    "failed lookups and old physical routes are not readiness");
Check(!Ready(9, 9, 9, 0) && !Ready(9, 9, 9, 7) && Ready(9, 9, 9, null),
    "full tunnel requires a confirmed DNS route, split policy stays independent");

Task Release(Func<int?> sample, CancellationToken token) =>
    (Task)Call("VpnRuntime", "WaitForTunnelReleaseAsync", sample, token)!;
var samples = new Queue<int?>([null, 17, null, 0]);
await Release(samples.Dequeue, CancellationToken.None);
Check(samples.Count == 0, "wait through failed reads and an old active interface until Windows confirms release");
using (var cancel = new CancellationTokenSource())
{
    int calls = 0;
    try
    {
        await Release(() => { calls++; cancel.Cancel(); return 17; }, cancel.Token);
        throw new InvalidOperationException("old adapter wait ignored cancellation");
    }
    catch (OperationCanceledException) { Check(calls == 1, "cancellation stops retry"); }
}

object Mode(string mode) => Enum.Parse(Vpn("VpnAppMode"), mode);
bool Dns(string mode, bool relay, bool proxyOk, int count) =>
    (bool)Call("VpnRuntime", "IsTunnelDnsFailure", Mode(mode), relay, proxyOk, count)!;
Check(Dns("All", false, true, 2), "working proxy and two Windows name failures");
Check(!Dns("All", false, false, 2) && !Dns("All", false, true, 1) && !Dns("All", false, true, 0),
    "ignore server failure, mixed errors and timeouts");
Check(Dns("ExceptSelected", true, true, 2) && !Dns("ExceptSelected", true, false, 2),
    "relay retry requires working proxy");
Check(!Dns("OnlySelected", false, true, 2) && !Dns("OnlySelected", true, true, 2) &&
    !Dns("ExceptSelected", false, true, 2) && !Dns("All", true, true, 2), "no retry outside Windows probe modes");

var options = Vpn("VpnOptions").GetProperty("Empty")!.GetValue(null)!;
void Set(string property, object value) => options.GetType().GetProperty(property)!.SetValue(options, value);
Set("ActiveServer", "vless://00000000-0000-0000-0000-000000000001@example.org:443?security=tls&sni=example.org");
var configure = app.GetType("NetFix.Services.TgProxyConflicts", true)!.GetMethod("Configure",
    BindingFlags.Static | BindingFlags.NonPublic)!;
foreach (var (file, expected) in new[] {
    (@"C:\Nespamfix\Zapret\TgWsProxy.exe", "C:/Nespamfix/Zapret/TgWsProxy.exe"),
    (@"C:\Nespamfix\Zapret\alt\tg-ws-proxy.exe", "C:/Nespamfix/Zapret/alt/tg-ws-proxy.exe"),
    (@"C:\Other\TgWsProxy.exe", "C:/Nespamfix/Zapret/TgWsProxy.exe") })
{
    configure.Invoke(null, [file]);
    var config = (JsonObject)Call("VpnProfiles", "BuildConfig", options, 12345, true)!;
    var paths = config["routing"]!["rules"]![2]!["process"]!.AsArray().Select(p => p!.ToString()).ToArray();
    Check(paths.Contains(expected) && !paths.Any(p => p.StartsWith("C:/Other/") || p == "Telegram.exe"),
        "only managed TgWsProxy path " + expected);
}
foreach (var (provider, address) in new[] { ("Cloudflare", "1.1.1.1"), ("Google", "8.8.8.8") })
{
    Set("DnsProvider", Enum.Parse(Vpn("VpnDnsProvider"), provider));
    var before = (JsonObject)Call("VpnProfiles", "BuildConfig", options, 12345, true)!;
    var after = (JsonObject)Call("VpnProfiles", "BuildConfig", options, 12345, true, Array.Empty<string>(), null, true)!;
    Check(JsonNode.DeepEquals(before["inbounds"], after["inbounds"]) &&
          JsonNode.DeepEquals(before["dns"], after["dns"]) &&
          (string?)before["routing"]!["rules"]![1]!["outboundTag"] == "proxy", provider + " preserve TUN, leak filters and bootstrap");
    var rule = after["routing"]!["rules"]![1]!;
    Check((string?)rule["inboundTag"]![0] == "windows-tun" && (string?)rule["port"] == "53" &&
        JsonNode.DeepEquals(rule["ip"], after["inbounds"]![1]!["settings"]!["dns"]) &&
        (string?)rule["outboundTag"] == "tun-dns-tcp", provider + " scope DNS to configured tunnel addresses");
    var dns = after["outbounds"]!.AsArray().Single(o => (string?)o!["tag"] == "tun-dns-tcp")!;
    Check((string?)dns["streamSettings"]!["sockopt"]!["dialerProxy"] == "proxy" &&
          (string?)dns["settings"]!["rewriteNetwork"] == "tcp" &&
          (string?)dns["settings"]!["rewriteAddress"] == address &&
          (string?)dns["settings"]!["rules"]![0]!["action"] == "direct", provider + " forward all DNS types over VPN TCP");
    Set("Applications", new[] { "Telegram.exe", "TgWsProxy.exe" });
    Set("AppMode", Mode("ExceptSelected"));
    JsonObject Relay(bool tcp) => (JsonObject)Call("VpnProfiles", "BuildConfig", options, 12345, false,
        Array.Empty<string>(), 12346, tcp)!;
    var normalRelay = Relay(false);
    var tcpRelay = Relay(true);
    var relayDns = tcpRelay["outbounds"]!.AsArray().Single(o => (string?)o!["tag"] == "app-dns")!;
    Check(JsonNode.DeepEquals(normalRelay["routing"], tcpRelay["routing"]) &&
        JsonNode.DeepEquals(dns["settings"], relayDns["settings"]) &&
        (string?)relayDns["streamSettings"]!["sockopt"]!["dialerProxy"] == "proxy",
        provider + " application DNS retry keeps resolver and proxy route");
    Set("AppMode", Mode("OnlySelected"));
    Check(JsonNode.DeepEquals(Relay(false), Relay(true)), "only selected applications unaffected");
    Set("AppMode", Mode("All"));
    foreach (var config in new[] { before, after, normalRelay, tcpRelay })
    {
        using var core = Process.Start(new ProcessStartInfo(xray)
        {
            ArgumentList = { "run", "-test", "-format", "json", "-config", "stdin:" },
            RedirectStandardInput = true, UseShellExecute = false, CreateNoWindow = true,
        })!;
        core.StandardInput.Write(config.ToJsonString());
        core.StandardInput.Close();
        if (!core.WaitForExit(5000)) { core.Kill(); throw new TimeoutException(); }
        Check(core.ExitCode == 0, provider + " core validates " +
            (config == before ? "TUN" : config == after ? "TUN TCP" : config == normalRelay ? "relay" : "relay TCP"));
    }
}
