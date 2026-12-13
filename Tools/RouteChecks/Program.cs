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
// The same host list must reach service startup, scanning, and generated strategies.
object SteamMode(string value) => Enum.Parse(Service("SteamMode"), value);
const string oldImages = "steamstatic.com,steamusercontent.com";
const string images = oldImages + ",media.steampowered.com,steamcdn-a.akamaihd.net,steamuserimages-a.akamaihd.net";
const string sampleArgs = "--wf-tcp-out=443 --lua-init=@zapret-antidpi.lua --filter-tcp=443 --hostlist-domains=example.org";
foreach (string mode in new[] { "Off", "Media", "Cloud", "All" })
{
    bool media = mode is "Media" or "All";
    bool cloud = mode is "Cloud" or "All";
    foreach (bool test in new[] { false, true })
    {
        var cmd = (string)Call("SteamRules", "Apply", sampleArgs, SteamMode(mode), test, SteamMode("Off"))!;
        Check(cmd.Contains("--hostlist-domains=" + images + " ") == media &&
              cmd.Split("--name=SteamImages ").Length == (media ? 2 : 1) &&
              cmd.Contains("--name=SteamCloudDUB ") == cloud &&
              cmd.Contains("amazon-ssm-") == (test && cloud), $"Steam {mode} scan={test}");
    }
    if (!media) continue;
    foreach (string alternate in new[] { "Off", mode })
    {
        var profile = (string)Call("SteamRules", "Profiles", SteamMode(mode), false, SteamMode(alternate), "", "")!;
        string Strip(string value) => (string)Call("SteamRules", "RemoveGeneratedProfiles",
            value + sampleArgs, SteamMode(mode), SteamMode(alternate))!;
        Check(Strip(profile) == sampleArgs && Strip(profile.Replace(images, oldImages)) == sampleArgs,
            $"Steam generated BAT {mode}, alternate={alternate}, current and legacy");
        foreach (var invalid in new[] { profile.Replace(images, oldImages + ",example.org"), profile + profile })
        {
            try { Strip(invalid); throw new Exception("Accepted a modified or duplicate Steam profile"); }
            catch (TargetInvocationException ex) when (ex.InnerException is InvalidDataException) { }
        }
    }
}
var domains = (HashSet<string>)Service("ZapretTrafficMatcher")
    .GetField("SteamImageDomains", BindingFlags.Static | BindingFlags.NonPublic)!.GetValue(null)!;
Check(domains.SetEquals(images.Split(',')) && !(bool)Call("ZapretTrafficMatcher", "MatchesDomain", domains, "unrelated.akamaihd.net")! &&
      !(bool)Call("ZapretTrafficMatcher", "MatchesDomain", domains, "store.steampowered.com")!, "Steam media host boundaries");
// Parse a standalone strategy as written by 1.2.1.34. Switching modes must never rewrite it.
var candidateType = Service("ExperimentalStrategyCandidate");
var candidate = Activator.CreateInstance(candidateType, "test", "test", new[] { "multisplit:pos=2" })!;
var withSteam = candidateType.GetMethod("WithSteam")!.Invoke(candidate, [SteamMode("All"), SteamMode("Media")])!;
var script = (string)candidateType.GetMethod("ToStrategyFile")!.Invoke(withSteam, ["example.org"])!;
Check(script.Contains(images), "generated BAT includes new Steam media hosts");
var second = Activator.CreateInstance(candidateType, "second", "second", new[] { "multisplit:pos=3" })!;
var split = candidateType.GetMethod("Combine")!.Invoke(withSteam, [second, new[]{"a.example"}, "a.example,b.example"])!;
var splitBat = (string)candidateType.GetMethod("ToStrategyFile")!.Invoke(split, ["a.example,b.example"])!;
Check(splitBat.Contains("--hostlist-domains=a.example --payload=tls_client_hello --lua-desync=multisplit:pos=3 --new") &&
    splitBat.Contains("--hostlist-domains=b.example --payload=tls_client_hello --lua-desync=multisplit:pos=2") &&
    splitBat.Contains(images), "combined strategy keeps disjoint hosts and Steam");
var previous = script.Replace(images, oldImages);
var scratch = Directory.CreateTempSubdirectory("Nespamfix-Steam-");
string batPath = Path.Combine(scratch.FullName, "auto-generated-test.bat");
try
{
    File.WriteAllText(batPath, previous);
    foreach (string target in new[] { "Off", "Media", "Cloud", "All" })
    {
        var parsed = ((Task<string>)Call("ZapretConfigService", "ParseConfigArgsV2Async",
            batPath, scratch.FullName, CancellationToken.None, false, SteamMode(target))!).GetAwaiter().GetResult();
        Check(parsed.Contains("example.org") && parsed.Contains(images) == (target is "Media" or "All") &&
            parsed.Contains("--name=SteamCloudDUB ") == (target is "Cloud" or "All") &&
            parsed.Contains("multisplit:pos=sniext+1") == (target is "Media" or "All") &&
            File.ReadAllText(batPath) == previous, "legacy Steam BAT parsed without editing: " + target);
    }
}
finally
{
    File.Delete(batPath);
    scratch.Delete();
}
// Grouping changes the presentation only. Every probe has its own ID, result and log line.
foreach (var (name, count, groups, oldCount) in new[] { ("Off",0,0,0), ("Media",16,4,3), ("Cloud",4,1,4), ("All",23,6,10) })
{
    var suiteMode = SteamMode(name);
    Check((int)Call("ExperimentalStrategyScan", "VisibleCount", suiteMode)! == 15 + groups, $"Autogen {name} visible total");
    string[] ids = (string[])Call("SteamScan", "KeysFor", suiteMode)!;
    string[] old = (string[])Call("SteamScan", "LegacyKeys", suiteMode)!;
    Check(ids.Distinct().Count() == count && old.Length == oldCount && old.All(ids.Contains), $"Steam suite {name} and historical coverage");
    var config = Activator.CreateInstance(app.GetType("NetFix.Models.ZapretConfig", true)!)!;
    foreach (var id in ids)
        Call("SteamScan", "ParseResult", $"[STEAM] {id[5..]} OK 200 22222 0.5 0 1 http", config);
    var lines = ((IEnumerable<string>)Call("SteamScan", "GroupResults", config, suiteMode)!).ToArray();
    Check(lines.Length == groups && lines.All(s => !s.Contains('/')) &&
        (int)Call("SteamScan", "Score", config, suiteMode)! == (count == 0 ? -1 : groups), $"Steam {name} group totals");
    var display = ((int Passed, int Total))Call("SteamScan", "DisplayCounts", config)!;
    Check(display == (groups, groups), $"Steam {name} visible counts");
    if (count > 0)
    {
        var mixed = Activator.CreateInstance(config.GetType())!;
        foreach (var id in ids)
            Call("SteamScan", "ParseResult", $"[STEAM] {id[5..]} {(id == ids[0] ? "FAIL" : "OK")} 200 22222 0.5 0 1 http", mixed);
        var partial = ((int Passed, int Total))Call("SteamScan", "DisplayCounts", mixed)!;
        Check(partial == (groups - 1, groups), $"Steam {name} one failed probe loses one group");
    }
    config.GetType().GetProperty("ConfirmedSteamKeys", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(config, old);
    ((System.Collections.IDictionary)config.GetType().GetProperty("Tests")!.GetValue(config)!).Clear();
    if (count > oldCount) Check((int)Call("SteamScan", "Score", config, suiteMode)! == -1, "legacy BAT cannot confirm new probes");
}
Console.WriteLine($"Passed {passed} checks.");
