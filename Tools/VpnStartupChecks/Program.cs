// dotnet run --project Tools/VpnStartupChecks -- <Nespamfix.dll> <xray.exe> [RoscomVPN geo directory]
// Only run Xray in configuration test mode. No system adapter or user profile is needed.
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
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

var diagnostics = new System.Collections.Concurrent.ConcurrentQueue<string>();
async Task Probe(bool success)
{
    using var client = new HttpClient(new ProbeHandler(success));
    await (Task)Call("VpnProxyProbe", "CheckSitesAsync", client, CancellationToken.None,
        null, (Action<string>)diagnostics.Enqueue)!;
}
await Probe(true);
Check(diagnostics.IsEmpty, "successful race does not report cancelled checks");
await Probe(false);
Check(diagnostics.Count == 2 && diagnostics.Any(s => s.Contains("Google") && s.Contains("ConnectionReset")) &&
    diagnostics.Any(s => s.Contains("Cloudflare") && s.Contains("HTTP 403")) &&
    diagnostics.All(s => !s.Contains("sensitive")), "safe SOCKS error and wrong status per site");
var revoked = new HttpRequestException(HttpRequestError.SecureConnectionError, "sensitive",
    new System.ComponentModel.Win32Exception(unchecked((int)0x80092013)));
Check(Call("VpnProxyProbe", "DescribeFailure", revoked) is string detailText &&
    detailText.Contains("0x80092013") && !detailText.Contains("sensitive"), "revocation offline diagnostic");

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
string Missing(string[] names, string[] paths) => (string)Call("VpnRuntime", "DescribeMissingApplications", names, paths)!;
string[] Merge(string[] known, string[] running) => (string[])Call("VpnNativeBypass", "MergeProtectedRoots", known, running)!;
var scratch = Directory.CreateTempSubdirectory("Nespamfix-KsPaths-");
try
{
    var launcher = Path.Combine(scratch.FullName, "Codex.exe");
    var client = Path.Combine(scratch.CreateSubdirectory("resources").FullName, "codex.exe");
    var current = Path.Combine(scratch.FullName, "ChatGPT.exe");
    var stale = Path.Combine(scratch.FullName, "old", "ChatGPT.exe");
    File.WriteAllText(launcher, "");
    File.WriteAllText(client, "");
    var paths = Merge([stale, launcher], []);
    Check(paths.Length == 2 && paths.Contains(client) && paths.Contains(launcher), "launcher and same-name client are separate roots");
    var message = Missing(["Codex.exe", "ChatGPT.exe"], paths);
    Check(message.Contains("ChatGPT.exe") && !message.Contains("Codex.exe") && !message.Contains(scratch.Name),
        "partial warning lists only missing EXEs without private file paths");
    Check(Missing(["First.exe", "Second.exe"], []).Contains("First.exe, Second.exe"), "all missing names are visible");
    File.WriteAllText(current, "");
    paths = Merge(paths, [current, current.ToLowerInvariant()]);
    Check(paths.Length == 3 && Missing(["CODEX.exe", "chatgpt.exe"], paths) == "", "late root clears warning; paths are case insensitive");
    Check(Merge(paths, []).SequenceEqual(paths), "idle root retained after exit");
    File.Delete(current);
    Check(Merge(paths, []).Length == 2, "stale image removed on update");
    foreach (string invalid in new[] { @"C:\foo\ChatGPT.exe", @"C:\Program Files\WindowsApps\invalid\app.exe",
                 @"C:\Program Files\WindowsApps\invalid\..\app.exe" })
        Check(!((IEnumerable<string>)Call("VpnPackagePaths", "CurrentImages", invalid)!).Any(), "invalid package path is not widened");
}
finally { scratch.Delete(recursive: true); }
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
    var backup = provider == "Google" ? "8.8.4.4" : "1.0.0.1";
    var bootstrap = before["dns"]!["servers"]!.AsArray();
    Check(bootstrap.Count == 3 && (string?)bootstrap[2] == "localhost" &&
        (bool)before["dns"]!["disableFallbackIfMatch"]! &&
        (string?)bootstrap[0]!["address"] == $"https+local://{address}/dns-query" &&
        (string?)bootstrap[1]!["address"] == $"https+local://{backup}/dns-query" &&
        bootstrap.Take(2).All(r => (bool)r!["skipFallback"]! && (string?)r["domains"]![0] == "full:example.org") &&
        bootstrap.Take(2).Sum(r => (int)r!["timeoutMs"]!) < 6000, provider + " private endpoint DNS retry");
    var ping = (JsonObject)Call("VpnProxyProbe", "BuildProbeConfig",
        options.GetType().GetProperty("ActiveServer")!.GetValue(options), 12345, new NetworkCredential("test","test"),
        Enum.Parse(Vpn("VpnDnsProvider"), provider), "Ethernet0")!;
    var resolvers = ping["dns"]!["servers"]!.AsArray();
    Check(resolvers.Count == 2 && resolvers.All(r => (string?)r!["tag"] == "relay-dns") &&
        (string?)resolvers[1]!["address"] == $"https://{backup}/dns-query" &&
        (string?)ping["outbounds"]!.AsArray().Last()!["streamSettings"]!["sockopt"]!["interface"] == "Ethernet0",
        provider + " both probe DNS servers use the selected uplink");
    Validate(ping, provider + " protected ping");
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
    Set("KillSwitchEnabled", false);
    Set("AppMode", Mode("OnlySelected"));
    Check(JsonNode.DeepEquals(Relay(false), Relay(true)), "only selected applications unaffected");
    Set("AppMode", Mode("All"));
    foreach (var config in new[] { before, after, normalRelay, tcpRelay })
        Validate(config, provider + " " +
            (config == before ? "TUN" : config == after ? "TUN TCP" : config == normalRelay ? "relay" : "relay TCP"));
}

void Validate(JsonObject config, string label)
{
    var start = new ProcessStartInfo(xray)
    {
        ArgumentList = { "run", "-test", "-format", "json", "-config", "stdin:" },
        RedirectStandardInput = true, UseShellExecute = false, CreateNoWindow = true,
    };
    if (args.Length > 2) start.Environment["XRAY_LOCATION_ASSET"] = Path.GetFullPath(args[2]);
    using var core = Process.Start(start)!;
    core.StandardInput.Write(config.ToJsonString());
    core.StandardInput.Close();
    if (!core.WaitForExit(5000)) { core.Kill(); throw new TimeoutException(); }
    Check(core.ExitCode == 0, "core validates " + label);
}

Set("AppMode", Mode("OnlySelected"));
Set("Applications", new[] { "chrome.exe" });
Set("Block", new[] { "local-block.test" });
Set("Direct", new[] { "local-direct.test" });
var category = args.Length > 2 ? "geosite:category-ru" : "domain:ru";
var profile = $$"""
    {"RouteOrder":"block-proxy-direct","GlobalProxy":true,"BlockSites":["blocked.ru"],
     "ProxySites":["via-vpn.ru"],"DirectSites":["{{category}}"],"DirectIp":["192.0.2.0/24"]}
    """;
var link = "happ://routing/onadd/" + Convert.ToBase64String(System.Text.Encoding.UTF8.GetBytes(profile));
var server = options.GetType().GetProperty("ActiveServer")!.GetValue(options);
var subscription = Call("VpnProfiles", "ParseSubscription", "https://example.org/sub", link + "\n" + server, null);
var subscriptions = Array.CreateInstance(Vpn("VpnSubscription"), 1);
subscriptions.SetValue(subscription, 0);
Set("Subscriptions", subscriptions);
foreach (bool relay in new[] { true, false })
{
    var label = relay ? "relay" : "TUN with kill switch";
    Set("KillSwitchEnabled", !relay);
    Set("UseSubscriptionRules", true);
    Set("ImportedRouting", null!);
    JsonObject Build() => (JsonObject)Call("VpnProfiles", "BuildConfig", options, 12345, !relay,
        new[] { @"C:\Browser\helper.exe" }, relay ? 12346 : null, false)!;
    var config = Build();
    var rules = config["routing"]!["rules"]!.AsArray();
    string Tag(int index) => rules[index]!["outboundTag"]!.ToString();
    Check(Tag(0) == "proxy" && (string?)rules[0]!["inboundTag"]![0] == "local-probe" &&
        Tag(1) == (relay ? "app-dns" : "proxy") && (string?)rules[1]!["port"] == "53", label + " probe and DNS first");
    Check(Tag(2) == "block" && rules[2]!["domain"]!.AsArray().Count == 2 &&
        Tag(3) == "proxy" && (string?)rules[3]!["domain"]![0] == "domain:via-vpn.ru" &&
        (relay ? Tag(4) == "direct" && (string?)rules[4]!["domain"]![0] == category &&
        Tag(5) == "direct" && (string?)rules[5]!["ip"]![0] == "192.0.2.0/24" && Tag(6) == "proxy"
        : Tag(4) == "proxy" && Tag(5) == "block"), label + " subscription order and default");
    Check(rules.Skip(relay ? 2 : 1).Take(relay ? 5 : 4).All(rule => relay
        ? (string?)rule!["inboundTag"]![0] == "local-app-relay"
        : rule!["process"]!.AsArray().Select(p => p!.ToString()).ToHashSet(StringComparer.OrdinalIgnoreCase)
            .SetEquals(["chrome.exe", "C:/Browser/helper.exe"])), label + " only selected traffic");
    if (!relay)
    {
        var tun = config["inbounds"]![1]!["settings"]!;
        Check(new[] { "autoSystemRoutingTable", "autoSystemWfpBlockLeak", "dns" }
            .All(key => tun[key]!.AsArray().Count == 0), "no Xray global routes, filters or adapter DNS");
        Check(rules.Count == 6 && rules.All(rule => (string?)rule!["outboundTag"] != "direct"),
            "protected traffic has no direct exit");
        bool rejected = false;
        try { Call("VpnProfiles", "BuildConfig", options, 12345, false, Array.Empty<string>(), 12346, false); }
        catch (TargetInvocationException e) when (e.InnerException is InvalidOperationException) { rejected = true; }
        Check(rejected, "reject unprotected relay with kill switch");
    }
    Validate(config, label);
    Set("ImportedRouting", Call("VpnProfiles", "ParseRouting",
        """{"RouteOrder":"direct-block-proxy","GlobalProxy":false,"DirectSites":["override.test"]}""")!);
    rules = Build()["routing"]!["rules"]!.AsArray();
    Check(relay ? Tag(2) == "direct" && Tag(3) == "block" && Tag(4) == "direct"
        : Tag(2) == "block" && Tag(3) == "proxy" && Tag(4) == "block", label + " imported direct default policy");
    Set("UseSubscriptionRules", false);
    rules = Build()["routing"]!["rules"]!.AsArray();
    Check(Tag(2) == "block" && (string?)rules[2]!["domain"]![0] == "domain:local-block.test" &&
        Tag(3) == "proxy" && rules.Count == (relay ? 4 : 5), label + " disabled retains local block and VPN default");
}

sealed class ProbeHandler(bool success) : HttpMessageHandler
{
    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken token)
    {
        if (success) return Task.FromResult(new HttpResponseMessage(HttpStatusCode.NoContent));
        if (request.RequestUri!.Host == "www.gstatic.com")
            throw new HttpRequestException(HttpRequestError.ConnectionError, "sensitive",
                new SocketException((int)SocketError.ConnectionReset));
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.Forbidden));
    }
}
