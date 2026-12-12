// Run against the built Nespamfix.dll. No driver, server profile or live VPN is required.
using System.IO;
using System.Reflection;
using System.Text;
using System.Text.Json.Nodes;

var app = Assembly.LoadFrom(Path.GetFullPath(args.Single()));
Type Service(string name) => app.GetType("NetFix.Services." + name, true)!;
object? Call(string type, string method, params object?[] args) =>
    Service(type).GetMethods(BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public)
        .Single(m => m.Name == method && m.GetParameters().Length == args.Length).Invoke(null, args);
object? Log(string method, params object?[] args) => Call("ServiceRouteLog", method, args);
int passed = 0;
void Check(bool ok, string description)
{
    if (!ok) throw new InvalidOperationException(description);
    Console.WriteLine($"PASS {++passed} {description}");
}

foreach (string name in new[] { "Codex", "codex-sandbox", "Codex-Windows-Sandbox-Service", "codex-command-runner", "codex-code-mode-host", "codex-computer-use-swift" })
    Check((string?)Call("ConnectionAnalysisService", "NormalizeAppKey", name) == "codex", name);
foreach (string name in new[] { "codex-unrelated", "powershell", "node", "pwsh", "sandbox", "ChatGPT" })
    Check((string?)Call("ConnectionAnalysisService", "NormalizeAppKey", name) != "codex", "separate " + name);

Check(Log("Classify","r1.example.googlevideo.com.") is "YouTube (googlevideo.com)", "video CDN");
Check(Log("Classify","CDN.DiscordApp.net") is "Discord (discordapp.net)", "Discord CDN");
Check(Log("Classify","web.telegram.org") is "Telegram (telegram.org)", "web Telegram");
foreach (string host in new[] { "google.com", "notyoutube.com", "discord.com.invalid", "telegram.org/private", "evil\nyoutube.com" })
    Check(Log("Classify", host) is null, "reject unrelated or unsafe host");
var core = Log("DescribeCore", "from 127.0.0.1:1234 accepted udp:private.youtube.com:443 [local-app-relay -> direct]") as string;
Check(core is not null && core.Contains("напрямую") && !core.Contains("private"), "core domain, no subdomain");
var relay = Log("ParseRelay", "chrome.exe", 24u, "media.googlevideo.com (192.0.2.2)", (ushort)443, "Proxy socks5://private (UDP)");
string? description = Log("DescribeRelay", relay) as string;
Check(description is not null && description.Contains("UDP") && description.Contains("не подтверждён") &&
    description.Contains("YouTube") && !description.Contains("private"), "relay decision does not imply final egress");
var other = Log("ParseRelay", "chrome.exe", 25u, "192.0.2.4", (ushort)443, "Direct");
Check(Log("DescribeRelay", other) is null, "unidentified Chrome is not YouTube");

var monitor = Activator.CreateInstance(Service("DnsEtwMonitor"))!;
byte[] payload = [.. Encoding.Unicode.GetBytes("edge.discord.media\0"), 1, .. new byte[15],
    .. Encoding.Unicode.GetBytes("192.0.2.1;2001:db8::1;\0")];
monitor.GetType().GetMethod("ParseDnsClientPayload", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(monitor, [42, payload]);
foreach (string ip in new[] { "192.0.2.1", "2001:db8::1" })
    Check((string?)monitor.GetType().GetMethod("GetDomainForEndpoint")!.Invoke(monitor, [42, ip]) == "edge.discord.media", "ETW " + ip);

string[] roots = ["Codex.exe"];
string[] paths = [@"C:\Test\Codex\resources\codex-sandbox.exe"];
string list = (string)Call("Vpn.VpnAppRelay", "BuildApplicationList", roots, paths)!;
Check(list.Split(';').SequenceEqual(roots.Concat(paths)), "relay exact path");
var options = Service("Vpn.VpnOptions").GetProperty("Empty")!.GetValue(null)!;
void Set(string name, object value) => options.GetType().GetProperty(name)!.SetValue(options, value);
Set("ActiveServer", "vless://00000000-0000-0000-0000-000000000001@example.org:443");
Set("Applications", roots);
foreach (var (mode, tag) in new[] { ("OnlySelected","proxy"), ("ExceptSelected","direct") })
{
    Set("AppMode", Enum.Parse(Service("Vpn.VpnAppMode"), mode));
    var config = (JsonObject)Call("Vpn.VpnProfiles", "BuildConfig", options, 12345, true, paths, null)!;
    Check(config["routing"]!["rules"]!.AsArray().Any(rule => (string?)rule!["outboundTag"] == tag &&
        rule["process"]?.AsArray().Any(path => path!.ToString() == paths[0].Replace('\\','/')) == true), "TUN " + mode);
}
Console.WriteLine($"Passed {passed} checks.");
