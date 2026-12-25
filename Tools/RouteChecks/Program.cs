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
// Process safety uses the saved session policy, not the current checkboxes in the editor.
// A fresh process must be able to show the last known icon and helper names without any live IDs.
var previewType = Service("Vpn.VpnAppPreview");
var pixels = System.Windows.Media.Imaging.BitmapSource.Create(1, 1, 96, 96,
    System.Windows.Media.PixelFormats.Bgra32, null, new byte[] { 70, 120, 255, 255 }, 4);
pixels.Freeze();
var originalPreview = Call("Vpn.VpnAppPreview", "Capture", "Desktop", pixels, new[] { "helper.exe" }, null);
var previewJson = System.Text.Json.JsonSerializer.Serialize(originalPreview, previewType);
var coldPreview = System.Text.Json.JsonSerializer.Deserialize(previewJson, previewType);
var mergedPreview = Call("Vpn.VpnAppPreview", "Capture", "Desktop", null, new[] { "HELPER.exe", "second.exe" }, coldPreview);
var restoreIcon = previewType.GetMethod("RestoreIcon", BindingFlags.Instance | BindingFlags.NonPublic)!;
Check(restoreIcon.Invoke(mergedPreview, null) is System.Windows.Media.Imaging.BitmapSource { IsFrozen: true },
    "VPN icon survives serialization and missing executable");
Check(((string[])previewType.GetProperty("Helpers")!.GetValue(mergedPreview)!).Length == 2 &&
    !previewJson.Contains("Pid", StringComparison.OrdinalIgnoreCase), "VPN idle helpers deduplicated without PID");
var brokenPreview = Activator.CreateInstance(previewType, "Desktop", new byte[] { 1, 2 }, Array.Empty<string>());
Check(restoreIcon.Invoke(brokenPreview, null) == null, "VPN invalid cached icon uses fallback");

var childType = Service("Vpn.VpnProcessTree+ChildProcess");
object Fixture(int pid, int parent, string path, long time)
{
    var child = Activator.CreateInstance(childType, pid, parent, Path.GetFileName(path), path)!;
    childType.GetProperty("Created", BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(child, time);
    return child;
}
var fixtures = new[]
{
    Fixture(30100, 0, @"C:\Apps\Codex\Codex.exe", 100),
    Fixture(30101, 30100, @"C:\Apps\Codex\resources\codex-sandbox.exe", 101),
    Fixture(30102, 30100, @"C:\Apps\Codex\resources\node.exe", 102),
    Fixture(30103, 30100, @"C:\Apps\Other\node.exe", 103),
    Fixture(30104, 0, @"C:\Apps\ChatGPT\ChatGPT.exe", 104),
    Fixture(30105, 30104, @"C:\Apps\ChatGPT\helper.exe", 105),
    Fixture(30106, 0, @"C:\Apps\Claude\claude.exe", 106),
    Fixture(30107, 30106, @"C:\Apps\Claude\worker.exe", 107),
    Fixture(30108, 30106, @"C:\Apps\Claude\unrelated.exe", 99),
    Fixture(30109, 0, @"C:\Apps\Codex\codex-windows-sandbox-service.exe", 109),
    Fixture(30110, 0, @"C:\Apps\Other\Nespamfix.exe", 110),
};
var snapshot = Array.CreateInstance(childType, fixtures.Length);
Array.Copy(fixtures, snapshot, fixtures.Length);
int[] ClassifyApps(string mode, string[] names, int[] network)
{
    var policy = Activator.CreateInstance(Service("Vpn.VpnDisconnectPolicy"), Enum.Parse(Service("Vpn.VpnAppMode"), mode),
        names, Array.Empty<string>(), "")!;
    var result = (Array)Call("Vpn.VpnDisconnectReview", "Classify", policy, snapshot, network.ToHashSet())!;
    return result.Cast<object>().Select(i => (int)childType.GetProperty("Pid")!.GetValue(i.GetType().GetProperty("Process")!.GetValue(i)!)!)
        .Order().ToArray();
}
string[] assistants = ["codex.exe", "ChatGPT.exe", "Claude.exe"];
int[] expectedApps = [30100,30101,30102,30104,30105,30106,30107];
Check(ClassifyApps("OnlySelected", assistants, []).SequenceEqual(expectedApps), "selected families and scoped children");
Check(ClassifyApps("OnlySelected", ["claude.exe"], []).SequenceEqual(new[]{30106,30107}), "ignore reused parent PID");
Check(ClassifyApps("ExceptSelected", assistants, [30103,30104,30109,30110]).SequenceEqual(new[]{30103}), "exceptions and protected services");
Check(ClassifyApps("ExceptSelected", ["other.exe"], []).SequenceEqual(expectedApps), "idle AI clients in except mode");
Check(ClassifyApps("All", [], []).SequenceEqual(expectedApps), "AI clients in global mode");
Check(!Equals(Call("Vpn.VpnDisconnectReview","Key", fixtures[0]),
    Call("Vpn.VpnDisconnectReview","Key", Fixture(30100,0,@"C:\Apps\Codex\Codex.exe", 999))), "PID reuse never inherits selection");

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
    string service = Path.Combine(scratch.FullName, "service.bat");
    File.WriteAllText(service, "");
    string selected = Path.GetFileName(batPath);
    bool RestartNotice(bool running, string? config) =>
        Call("ZapretOptionsService", "CanRestartForExtras", running, service, config) is true;
    Check(!RestartNotice(false, null), "first run saves extras without restart");
    Check(!RestartNotice(false, selected), "stopped Zapret stays stopped after extras");
    Check(!RestartNotice(true, ""), "running worker without selected strategy");
    Check(!RestartNotice(true, "missing.bat"), "missing strategy cannot restart");
    Check(RestartNotice(true, selected), "running Zapret with selection offers restart");
    File.Delete(service);
    Check(!RestartNotice(true, selected), "missing service file cannot restart");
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
foreach (var (name, count, groups, oldCount) in new[] { ("Off",0,0,0), ("Media",18,4,3), ("Cloud",5,1,4), ("All",26,6,10) })
{
    var suiteMode = SteamMode(name);
    Check((int)Call("ExperimentalStrategyScan", "VisibleCount", suiteMode)! == 15 + groups, $"Autogen {name} visible total");
    string[] ids = (string[])Call("SteamScan", "KeysFor", suiteMode)!;
    Check(ids.Contains("SteamCommunityStyles") == (name is "Media" or "All") &&
        ids.Contains("SteamCommunityScript") == (name is "Media" or "All") &&
        ids.Contains("SteamCloudAzureSweden") == (name is "Cloud" or "All"), $"Steam {name} service coverage");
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
var speedStub = new SpeedStub();
using var speedClient = new System.Net.Http.HttpClient(speedStub);
Task RunSpeed(CancellationToken token) => (Task)Call("HomeSpeedTest", "MeasureAsync", speedClient,
    token, (Action<double?>)(_ => { }), (Action<string>)(_ => { }))!;
var failed = RunSpeed(CancellationToken.None);
failed.GetAwaiter().GetResult();
var failedSpeed = failed.GetType().GetProperty("Result")!.GetValue(failed)!;
Check(failedSpeed.GetType().GetProperty("Download")!.GetValue(failedSpeed) == null &&
    failedSpeed.GetType().GetProperty("Upload")!.GetValue(failedSpeed) == null, "speed rejects HTML and HTTP 413");
Check(speedStub.BackupRequests == 2, "speed retries download via backup");
int sent = speedStub.Requests;
try
{
    RunSpeed(new CancellationToken(true)).GetAwaiter().GetResult();
    throw new Exception("cancelled speed session completed");
}
catch (OperationCanceledException) { Check(speedStub.Requests == sent, "cancelled VPN speed test sends nothing"); }
// File exchange is data-only. Exercise the real compiled serializers and local recipe renderer.
var shareRoot = Directory.CreateTempSubdirectory("nespam-share-").FullName;
try
{
    object Share(string method, params object?[] values) => Call("StrategyShare", method, values)!;
    object MakeConfig(string file, bool auto = false)
    {
        var type = app.GetType("NetFix.Models.ZapretConfig", true)!;
        var cfg = Activator.CreateInstance(type)!;
        type.GetProperty("Name")!.SetValue(cfg, file);
        type.GetProperty("IsGenerated")!.SetValue(cfg, auto);
        return cfg;
    }
    void Reject(Action action, string test)
    {
        try { action(); }
        catch (TargetInvocationException e) when (e.InnerException is InvalidDataException or System.Text.Json.JsonException)
        { Check(true, test); return; }
        throw new Exception("accepted " + test);
    }
    const string stock = "general (ALT7).bat";
    File.WriteAllText(Path.Combine(shareRoot, stock), "local fixture only");
    var encoded = (byte[])Share("Encode", Share("Export", shareRoot, 2, MakeConfig(stock)));
    var decoded = Share("Decode", encoded);
    var preview = Share("Resolve", decoded, shareRoot, 2);
    Check(!Encoding.UTF8.GetString(encoded).Contains("local fixture") && preview.GetType().GetProperty("File")!.GetValue(preview) as string == stock, "stock export is a local reference");
    Reject(() => Share("Resolve", decoded, shareRoot, 1), "wrong generation");
    Reject(() => Share("Decode", new byte[8193]), "oversized share");
    Reject(() => Share("Decode", Encoding.UTF8.GetBytes("{\"Game\":0," + Encoding.UTF8.GetString(encoded)[1..])), "duplicate keys");
    foreach (var (field, value) in new (string, JsonNode)[] { ("Name", "../general.bat"), ("Name", "service.bat"), ("Name", "general & bad.bat"), ("Steam", 99), ("Game", -1), ("Format", 2), ("Script", "invalid") })
    {
        var bad = JsonNode.Parse(encoded)!;
        bad[field] = value;
        Reject(() => Share("Resolve", Share("Decode", Encoding.UTF8.GetBytes(bad.ToJsonString())), shareRoot, 2), $"invalid {field} {value}");
    }
    var packageGroup = Array.CreateInstance(decoded.GetType(), 2);
    packageGroup.SetValue(decoded, 0);
    var stock2 = "general (ALT14).bat";
    File.WriteAllText(Path.Combine(shareRoot, stock2), "second fixture");
    packageGroup.SetValue(Share("Export", shareRoot, 2, MakeConfig(stock2)), 1);
    var bundlePath = Path.Combine(shareRoot, "set.nespam");
    var singlePath = Path.Combine(shareRoot, "one.nespam");
    File.WriteAllBytes(bundlePath, (byte[])Share("EncodeMany", packageGroup));
    File.WriteAllBytes(singlePath, encoded);
    var selection = (Array)Share("ReadSelection", new[] { singlePath, bundlePath, singlePath }, shareRoot, 2);
    Check(selection.Length == 2, "bundle and single-file selection deduplicate");
    Reject(() => Share("DecodeMany", "[]"u8.ToArray()), "empty bundle");
    Reject(() => Share("DecodeMany", Encoding.UTF8.GetBytes("[" + string.Join(",", Enumerable.Repeat(Encoding.UTF8.GetString(encoded),65)) + "]")), "batch limit");
    Reject(() => Share("DecodeMany", new byte[262145]), "oversized batch");
    var changed = JsonNode.Parse(encoded)!;
    changed["Game"] = 2;
    File.WriteAllText(singlePath, changed.ToJsonString());
    Reject(() => Share("ReadSelection", new[]{singlePath, bundlePath}, shareRoot, 2), "same strategy with conflicting filters");
    File.WriteAllText(singlePath, "[{},{}]");
    Reject(() => Share("ReadSelection", new[]{bundlePath, singlePath}, shareRoot, 2), "reject malformed item before testing");
    File.WriteAllText(Path.Combine(shareRoot, stock), "changed");
    Reject(() => Share("Resolve", decoded, shareRoot, 2), "changed local contents");

    var candidates = ((System.Collections.IEnumerable)Call("ExperimentalStrategyCandidate", "Generate", 0)!).Cast<object>().ToArray();
    var targets = (string[])Call("ExperimentalStrategyScan", "StrategyHosts")!;
    var share_domains = string.Join(",", targets);
    var ct = candidates[0].GetType();
    var share_split = ct.GetMethod("Combine")!.Invoke(candidates[0], [candidates[1], targets.Skip(1).ToArray(), share_domains])!;
    foreach (var (share_candidate, mode, alternate) in new[] { (candidates[0], 0, 0), (share_split, 3, 1), (candidates[1], 2, 2), (candidates[2], 1, 0) })
    {
        var rendered = ct.GetMethod("WithSteam")!.Invoke(share_candidate, [Enum.ToObject(Service("SteamMode"), mode), Enum.ToObject(Service("SteamMode"), alternate)])!;
        var body = (string)ct.GetMethod("ToStrategyFile")!.Invoke(rendered, [share_domains])!;
        const string fixture = "auto-generated-local-fixture.bat";
        File.WriteAllText(Path.Combine(shareRoot, fixture), "rem Nespamfix Autogen: sender\r\nrem Nespamfix Autogen Metrics: ignored\r\n" + body);
        if (mode == 0)
        {
            var legacy = (string)ct.GetMethod("ToStrategyFile")!.Invoke(rendered, ["www.youtube.com,discord.com"])!;
            File.WriteAllText(Path.Combine(shareRoot, fixture), "rem Nespamfix Autogen: sender\r\nrem Nespamfix Autogen Metrics: ignored\r\n" + legacy);
            var prior = Share("Resolve", Share("Export", shareRoot, 2, MakeConfig(fixture, true)), shareRoot, 2);
            Check(((string)prior.GetType().GetProperty("Body")!.GetValue(prior)!).EndsWith(legacy, StringComparison.Ordinal), "legacy two-host recipe");
            File.WriteAllText(Path.Combine(shareRoot, fixture), "rem Nespamfix Autogen: sender\r\nrem Nespamfix Autogen Metrics: ignored\r\n" + body);
        }
        var bytes = (byte[])Share("Encode", Share("Export", shareRoot, 2, MakeConfig(fixture, true)));
        Check(!Encoding.UTF8.GetString(bytes).Contains("sender") && !Encoding.UTF8.GetString(bytes).Contains("winws"), "no commands or sender data " + mode);
        var item = Share("Resolve", Share("Decode", bytes), shareRoot, 2);
        Share("Install", item, shareRoot);
        Share("Install", item, shareRoot);
        var imported = (string)item.GetType().GetProperty("File")!.GetValue(item)!;
        var local = Path.Combine(shareRoot, imported);
        Check(File.ReadAllText(local).EndsWith(body, StringComparison.Ordinal), "generated roundtrip and duplicate " + mode);
        Check(bytes.SequenceEqual((byte[])Share("Encode", Share("Export", shareRoot, 2, MakeConfig(imported, true)))), "re-export " + mode);
        File.AppendAllText(local, "unexpected");
        Reject(() => Share("Install", item, shareRoot), "never overwrite " + mode);
        Reject(() => Share("Export", shareRoot, 2, MakeConfig(imported, true)), "modified generated body " + mode);
    }
}
finally { Directory.Delete(shareRoot, recursive: true); }

// Autogeneration uses an active-time budget and ranks by the slower of the two measurements.
{
    const BindingFlags members = BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public;
    var sessions = Service("GenerationSession");
    object Session(int minutes) => Activator.CreateInstance(sessions, members, null, [minutes, false], null)!;
    object? Read(object o, string key) => o.GetType().GetField(key, members)?.GetValue(o)
        ?? o.GetType().GetProperty(key, members)?.GetValue(o);
    foreach (var duration in new[] { 1, 5, 15, 0 })
    {
        var budget = (TimeSpan)Read(Session(duration), "Remaining")!;
        Check(budget == (duration == 0 ? Timeout.InfiniteTimeSpan : TimeSpan.FromMinutes(duration)), $"generation budget {duration}");
    }
    try { Session(3); throw new Exception("unknown budget accepted"); }
    catch (TargetInvocationException ex) when (ex.InnerException is ArgumentOutOfRangeException) { Check(true, "reject unsupported budget"); }
    var session = Session(1);
    var watch = (System.Diagnostics.Stopwatch)Read(session, "Active")!;
    watch.Start();
    Thread.Sleep(12);
    watch.Stop();
    var left = (TimeSpan)Read(session, "Remaining")!;
    Thread.Sleep(12);
    Check(left < TimeSpan.FromMinutes(1) && (TimeSpan)Read(session, "Remaining")! == left, "pause freezes active time");
    var off = Enum.ToObject(Service("SteamMode"), 0);
    var trialType = Service("ExperimentalStrategyScan+Attempt");
    var probeType = Service("ExperimentalStrategyScan+Check");
    object Trial(int latency)
    {
        var array = Array.CreateInstance(probeType, 15);
        for (int i = 0; i < 15; i++)
            array.SetValue(Activator.CreateInstance(probeType, ["test", i, true, (double?)latency, "", null]), i);
        return Activator.CreateInstance(trialType, ["winner", array, null, off])!;
    }
    var gen_options = ((System.Collections.IEnumerable)Call("ExperimentalStrategyCandidate", "Generate", 0)!).Cast<object>().ToArray();
    var winners = (System.Collections.IList)Read(session, "Confirmed")!;
    foreach (var pair in new[] { (1, 400), (100, 50), (25, 30), (60, 75) })
        winners.Add(Activator.CreateInstance(Service("GenerationSession+Match"), [gen_options[winners.Count], Trial(pair.Item1), Trial(pair.Item2)]));
    var ranking = ((Array)Read(session, "Best")!).Cast<object>().Select(m => (double)Read(m, "Latency")!).ToArray();
    Check(ranking.SequenceEqual(new double[] {30, 75, 100}), "best three by slower median, not a single lucky measurement");
    var gen_list = (System.Collections.IList)Activator.CreateInstance(typeof(List<>).MakeGenericType(gen_options[0].GetType()))!;
    foreach (int i in new[] {0, 1, 0, 2, 1}) gen_list.Add(gen_options[i]);
    sessions.GetField("Queue", members)!.SetValue(session, gen_list);
    ((System.Collections.IList)Read(session, "Results")!).Add(Trial(12));
    sessions.GetMethod("PrunePending", members)!.Invoke(session, null);
    Check(gen_list.Count == 3 && gen_list[0] == gen_options[0] && gen_list[1] == gen_options[1] && gen_list[2] == gen_options[2], "resume and adaptive candidates keep prior indices without repeats");
    Check((int)Call("ExperimentalStrategyScan", "VisibleCount", off)! == 15 &&
        (int)Call("ExperimentalStrategyScan", "VisibleCount", Enum.ToObject(Service("SteamMode"), 3))! == 21,
        "generation UI groups Steam checks");
}

Check(Call("GameObservation", "Normalize", "DBD") is "DeadByDaylight-Win64-Shipping", "DBD alias");
Check(Call("GameObservation", "Normalize", @"C:\Games\game.exe") is "", "reject paths in game report");
Check(Call("GameObservation", "Matches", "DeadByDaylight-Win64-Shipping.exe","DeadByDaylight-Win64-Shipping") is true, "DBD shipping process");
Check(Call("GameObservation", "Matches", "DeadByDaylight-Helper.exe","DeadByDaylight-Win64-Shipping") is false, "no substring match");
Check(Call("GameObservation", "Matches", "DeadByDaylight.exe","DeadByDaylight-Win64-Shipping") is true, "DBD launcher");
var versionType = app.GetType("NetFix.AppVersion+ReleaseVersion",true)!;
object VersionOf(int? rc) => Activator.CreateInstance(versionType,new Version(1,2,1,38),rc)!;
using (var releaseJson = System.Text.Json.JsonDocument.Parse("""{"draft":false,"prerelease":true,"tag_name":"v1.2.1.38-rc.2"}"""))
{
    Check(Call("UpdateService","FindRelease",releaseJson.RootElement,VersionOf(null),null) == null, "stable ignores preview");
    using var versionsJson = System.Text.Json.JsonDocument.Parse("[" + releaseJson.RootElement.GetRawText() + "]");
    Check(Call("UpdateService","FindRelease",versionsJson.RootElement,VersionOf(1),null) != null, "preview receives newer RC");
}
// TgWsProxy owns its configuration. Use a throwaway file, including keys from a future release.
{
    var tgFile = Path.GetTempFileName();
    try
    {
        const string fixture = """{"port":1443,"host":"127.0.0.1","secret":"0123456789abcdef0123456789abcdef","dc_ip":["1:149.154.175.50","2:149.154.167.220","4:149.154.167.220"],"h2":true,"cfproxy":true,"no_secure":false,"pool_size":8,"future":{"items":[1,true,null]},"unknown":null}""";
        File.WriteAllText(tgFile,fixture);
        object Snapshot() => Call("TgProxyConfig","Read",tgFile)!;
        bool Rejected(Action action)
        {
            try { action(); return false; }
            catch(TargetInvocationException ex) when(ex.InnerException is InvalidDataException) { return true; }
        }
        JsonObject cfg=JsonNode.Parse(fixture)!.AsObject();
        var variants=(System.Collections.IList)Call("TgProxyPreset","Create",cfg,null)!;
        Check(variants.Count==5,"TgWsProxy creates a dedicated alternate for custom DC1");
        object dc2=variants[2]!;
        var next=(JsonObject)dc2.GetType().GetMethod("Apply",BindingFlags.NonPublic|BindingFlags.Instance)!.Invoke(dc2,[cfg])!;
        Check(next["dc_ip"]!.AsArray().Count==2 && !next["dc_ip"]!.ToString().Contains("2:149.") &&
            next["dc_ip"]!.ToString().Contains("1:149.") && !next["h2"]!.GetValue<bool>(),"TgWsProxy DC2 alternative retains custom addresses");
        Check(JsonNode.DeepEquals(next["future"],cfg["future"]) && next.ContainsKey("unknown") &&
            JsonNode.DeepEquals(cfg,JsonNode.Parse(fixture)),"TgWsProxy preserves all unrelated keys and input snapshot");
        var bad=cfg.DeepClone().AsObject();
        bad["dc_ip"]=new JsonArray("2:127.0.0.1","2:149.154.167.220");
        Check(Rejected(()=>Call("TgProxyConfig","Validate",bad)),"TgWsProxy duplicate DC");
        bad=cfg.DeepClone().AsObject();
        bad["port"]=65536;
        Check(Rejected(()=>Call("TgProxyConfig","Validate",bad)),"TgWsProxy invalid port");
        bad["port"]=1443;bad["secret"]="broken";
        Check(Rejected(()=>Call("TgProxyConfig","Validate",bad)) && Call("TgProxyConfig","TelegramUrl",bad)==null,"TgWsProxy invalid secret");
        Check(((string)Call("TgProxyConfig","TelegramUrl",cfg)!).StartsWith("tg://proxy?server=127.0.0.1&port=1443&secret=dd"),"TgWsProxy portable link");
        var future=cfg.DeepClone().AsObject();
        future["h2"]="new enum";
        Check(Call("TgProxyConfig","Unsupported",future)!=null,"TgWsProxy future incompatible scheme disables preset patch");
        Check(Rejected(()=>Call("TgProxyConfig","ParseField","future",cfg["future"],"[]")),"TgWsProxy preserves type of new fields");
        Check(Call("TgProxyTests","PublicV4",System.Net.IPAddress.Loopback) is false &&
            Call("TgProxyTests","PublicV4",System.Net.IPAddress.Parse("192.168.1.1")) is false,"TgWsProxy excludes private addresses from probes");
        var media=(Dictionary<int,int>)Call("TgProxyTests","MediaPorts","[127.0.0.1:4123] DC2 media -> route\n[127.0.0.1:4124] DC2 -> route\n[127.0.0.1:4125] DC4 media -> route\n[127.0.0.1:4125] DC4m WS session closed (normal)")!;
        Check(media.Count==1 && media[4123]==2,"TgWsProxy media test excludes closed and non-media sessions");
        int Best(params int[][] samples)
        {
            var results=Array.CreateInstance(Service("TgProxyScore"),samples.Length);
            for(int i=0;i<samples.Length;i++)results.SetValue(Call("TgProxyTests","Score",new Dictionary<int,int[]> { [2]=samples[i] }),i);
            return (int)Call("TgProxyTests","Winner",results)!;
        }
        Check(Best([1,-1],[40,50],[55,60])==1 && Best([1,-1],[-1,-1])==-1 && Best([1,1],[1,1])==-1,"TgWsProxy recommendation requires a unique reliable winner");
        var initial=Snapshot();
        var save=initial.GetType().GetMethod("Save",BindingFlags.NonPublic|BindingFlags.Instance)!;
        File.WriteAllText(tgFile,fixture+" ");
        Check(Rejected(()=>save.Invoke(initial,[next])) && File.ReadAllText(tgFile)==fixture+" ","TgWsProxy rejects stale writes");
        File.WriteAllText(tgFile,fixture);
        int stops=0,starts=0;
        Func<Task> stop=()=>{ stops++;return Task.CompletedTask; };
        Func<object,Task> start=_=>++starts==1?Task.FromException(new IOException()):Task.CompletedTask;
        try { await (Task)Call("TgProxyApply","Run",initial,next,true,stop,start)!; }
        catch(InvalidDataException) { }
        Check(stops==2 && starts==2 && File.ReadAllText(tgFile)==fixture,"TgWsProxy restores original bytes after a failed startup");
        await (Task)Call("TgProxyApply","Run",initial,next,false,stop,start)!;
        Check(stops==2 && starts==2 && JsonNode.DeepEquals(next,JsonNode.Parse(File.ReadAllText(tgFile))),"TgWsProxy saves without starting a stopped proxy");
    }
    finally { File.Delete(tgFile); }
}
{
    string? ProxyTarget(string command)=>(string?)Call("TgProxyConflicts","CommandPath",command);
    Check(ProxyTarget(@"""C:\Old folder\TgWsProxy.exe"" --portable")==@"C:\Old folder\TgWsProxy.exe" &&
        ProxyTarget(@"D:\Proxy\tg-ws-proxy.exe")==@"D:\Proxy\tg-ws-proxy.exe","TgWsProxy direct startup paths");
    Check(ProxyTarget(@"C:\Other.exe ""C:\old\TgWsProxy.exe""")==null && ProxyTarget(@"C:\OtherTgWsProxy.exe")==null &&
        ProxyTarget(@"C:\TgWsProxy.exe.bak")==null && ProxyTarget(@"TgWsProxy.exe")==null &&
        ProxyTarget(@"""C:\TgWsProxy.exe"".cmd")==null,"TgWsProxy excludes wrappers, partial names and invalid paths");
    var currentSid=System.Security.Principal.WindowsIdentity.GetCurrent().User!.Value;
    string task=$"""
        <Task xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
          <Triggers><LogonTrigger><UserId>{currentSid}</UserId></LogonTrigger></Triggers>
          <Principals><Principal><UserId>{currentSid}</UserId></Principal></Principals>
          <Settings><Enabled>true</Enabled></Settings>
          <Actions><Exec><Command>C:\Old folder\TgWsProxy.exe</Command></Exec></Actions>
        </Task>
        """;
    object? Target(string xml)=>Call("TgProxyConflicts","TaskTarget",xml);
    Check((string?)Target(task)==@"C:\Old folder\TgWsProxy.exe","TgWsProxy current user's logon task");
    Check(Target(task.Replace(currentSid,"S-1-5-18"))==null && Target(task.Replace(">true<",">false<"))==null &&
        Target(task.Replace("</Actions>","<Exec><Command>other.exe</Command></Exec></Actions>"))==null &&
        Target(task.Replace("LogonTrigger","BootTrigger"))==null,"TgWsProxy skips disabled, system and multi-purpose tasks");
}
{
    const long mb = 1 << 20;
    var type = Service("TgProxyMeter");
    var advance = type.GetMethod("Advance",BindingFlags.NonPublic | BindingFlags.Instance)!;
    object Meter() => Activator.CreateInstance(type)!;
    object Step(object meter, double time, long bytes, long other = 0) =>
        advance.Invoke(meter,[time,new Dictionary<int,long> { [2]=bytes, [4]=other }])!;
    bool Invalid(Action run)
    {
        try { run(); return false; }
        catch (TargetInvocationException e) when (e.InnerException is InvalidDataException) { return true; }
    }
    bool Valid(object sample) => (bool)sample.GetType().GetProperty("Valid",BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(sample)!;
    double Seconds(object sample) => (double)sample.GetType().GetProperty("Seconds")!.GetValue(sample)!;
    foreach(int wait in new[]{0,20,40})
    {
        var meter = Meter();
        Step(meter,wait,0);
        Step(meter,wait+1,4*mb);
        for (int n=2; n<=7; n++) Step(meter,wait+n,4*mb);
        Check(!Valid(Step(meter,wait+8,4*mb)),"TgWsProxy rejects incomplete sample at "+wait);
        var sample = Step(meter,wait+9,4*mb);
        Check(Valid(sample) && Seconds(sample)==8 &&
            (long)sample.GetType().GetProperty("Bytes")!.GetValue(sample)! == 32*mb,
            "TgWsProxy 4 MiB/s independent of click delay, warmup and overshoot "+wait);
    }
    foreach (int finalBlock in new[]{2,5,12})
    {
        var meter = Meter();
        Step(meter,1,2*mb);
        Step(meter,2,10*mb);
        Step(meter,4,20*mb);
        var result = Step(meter,4+finalBlock/10d,finalBlock*mb);
        Check(Valid(result) && Math.Abs(Seconds(result)-3.2)<0.0001,
            "TgWsProxy 10 MiB/s independent of the file tail "+finalBlock);
    }
    var stalled = Meter();
    Step(stalled,1,2*mb);
    Step(stalled,2,16*mb);
    Step(stalled,6,0);
    Check(Seconds(Step(stalled,7,16*mb))==6,"TgWsProxy includes gaps during transfer");
    Check(Invalid(()=>Step(Meter(),46,0)),"TgWsProxy stops when no download starts");
    var partial = Meter();
    Step(partial,1,3*mb);
    Check(Invalid(()=>Step(partial,14,0)),"TgWsProxy rejects stalled downloads");
    Check(Invalid(()=>Step(Meter(),1,4*mb,3*mb)),"TgWsProxy does not combine parallel DC downloads");
    Check(Invalid(()=>Step(Meter(),0.1,50*mb)),"TgWsProxy rejects unmeasurably short bursts");
}
{
    var tcp=Service("ConnectionAnalysisService");
    var rw=tcp.GetNestedType("TCP_ESTATS_DATA_RW_v0",BindingFlags.NonPublic)!;
    Check(System.Runtime.InteropServices.Marshal.SizeOf(rw)==1,"ESTATS collection flag uses the Windows BOOLEAN layout");
    foreach(var name in new[]{"GetPerTcpConnectionEStats","GetPerTcp6ConnectionEStats"})
    {
        var flag=tcp.GetMethod(name,BindingFlags.Static|BindingFlags.NonPublic)!.GetParameters()[2];
        Check(flag.IsOut && flag.ParameterType.GetElementType()==rw,name+" requests the collection state before trusting byte counts");
    }
}
{
    var config=JsonNode.Parse("""{"dc_ip":["4:149.154.167.220","2:149.154.167.220"],"h2":false,"cfproxy":true,"pool_size":4,"no_secure":false,"secret":"dummy-secret"}""")!.AsObject();
    string Fingerprint(JsonObject node)=>(string)Call("TgProxyHistory","RouteKey",node)!;
    var copied=config.DeepClone().AsObject();
    copied["dc_ip"]=new JsonArray("2:149.154.167.220","4:149.154.167.220");
    copied["language"]="en"; copied["secret"]="new";
    Check(Fingerprint(config)==Fingerprint(copied),"TgWsProxy history survives DC reordering and UI changes");
    copied["no_secure"]=true;
    Check(Fingerprint(config)!=Fingerprint(copied),"TgWsProxy changed network settings do not reuse old results");
    var cache=Path.GetTempFileName();
    try
    {
        var type=Service("TgProxyHistory");
        var save=type.GetMethod("Save",BindingFlags.NonPublic|BindingFlags.Instance)!;
        var history=Call("TgProxyHistory","Read",cache)!;
        var runs=(System.Collections.IDictionary)type.GetProperty("Runs")!.GetValue(history)!;
        var samples=(System.Collections.IDictionary)type.GetProperty("FileLoads")!.GetValue(history)!;
        var now=DateTimeOffset.UtcNow;
        var key=Fingerprint(config);
        var scores=Array.CreateInstance(Service("TgProxyScore"),1);
        scores.SetValue(Call("TgProxyTests","Score",new Dictionary<int,int[]> { [2]=[131,131] }),0);
        runs.Add(key,Activator.CreateInstance(Service("TgProxyRun"),now,scores));
        var transfer=Activator.CreateInstance(Service("TgProxyTransfer"),33554432L,8d,2);
        samples.Add(key,Activator.CreateInstance(Service("TgProxySample"),now,transfer));
        Check(save.Invoke(history,[cache]) is true && !File.ReadAllText(cache).Contains("dummy-secret") &&
            !File.ReadAllText(cache).Contains("149.154."),"TgWsProxy history excludes secrets and addresses");
        var after=Call("TgProxyHistory","Read",cache)!;
        Check(((System.Collections.IDictionary)type.GetProperty("Runs")!.GetValue(after)!).Contains(key) &&
            ((System.Collections.IDictionary)type.GetProperty("FileLoads")!.GetValue(after)!).Contains(key),"TgWsProxy retains both tests after reopening");
        var legacy=JsonNode.Parse(File.ReadAllText(cache))!.AsObject();
        legacy.Remove("FileLoads");
        legacy["Loads"]=JsonNode.Parse("""{"old":{"Transfer":{"Bytes":2097152,"Seconds":20,"Media":true}}}""");
        File.WriteAllText(cache,legacy.ToJsonString());
        var upgraded=Call("TgProxyHistory","Read",cache)!;
        Check(((System.Collections.IDictionary)type.GetProperty("Runs")!.GetValue(upgraded)!).Contains(key) &&
            ((System.Collections.IDictionary)type.GetProperty("FileLoads")!.GetValue(upgraded)!).Count==0,
            "TgWsProxy preserves connection tests and excludes legacy 20-second samples");
        File.WriteAllText(cache,"not JSON");
        Check(((System.Collections.IDictionary)type.GetProperty("Runs")!.GetValue(Call("TgProxyHistory","Read",cache))!).Count==0,
            "TgWsProxy ignores damaged history");
    }
    finally { File.Delete(cache); }
    var orderType=typeof(SequenceFixture<>).MakeGenericType(Service("TgProxyScore"));
    var order=(Task)orderType.GetMethod("Test")!.Invoke(null,[Service("TgProxyTests"),(Action<bool,string>)Check])!;
    await order;
}
var location = Service("HomeLocation");
var defaultCity = location.GetField("Default", BindingFlags.Static | BindingFlags.NonPublic)!.GetValue(null)!;
Check((string?)defaultCity.GetType().GetProperty("City")!.GetValue(defaultCity) == "Москва", "Moscow default location");
var cities = (Array)location.GetField("Cities", BindingFlags.Static | BindingFlags.NonPublic)!.GetValue(null)!;
Check(cities.Length >= 50 && cities.Cast<object>().All(city =>
    (bool)city.GetType().GetProperty("Valid")!.GetValue(city)!), "local city list contains valid coordinates");
var observationsType = Service("Vpn.VpnObservedRoutes");
var observations = Activator.CreateInstance(observationsType, nonPublic: true)!;
void RecordRoute(string line) => observationsType.GetMethod("Record", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(observations, [line]);
RecordRoute("from tcp:127.0.0.1:53101 accepted tcp:1.1.1.1:443 [local-app-relay -> proxy]");
RecordRoute("from tcp:127.0.0.1:53102 accepted tcp:1.1.1.1:443 [local-app-relay -> direct]");
RecordRoute("from tcp:127.0.0.1:53103 accepted tcp:example.org:443 [local-app-relay -> proxy]");
var observed = observationsType.GetMethod("Snapshot", BindingFlags.Instance | BindingFlags.NonPublic)!.Invoke(observations, null)!;
Check(((System.Collections.IDictionary)observed).Count == 2, "relay observations require numeric remote and retain separate client ports");
var rawType = Service("ConnectionAnalysisService+RawSocketInfo");
object SocketRow(int port, int pid) => Activator.CreateInstance(rawType,
    ["TCP", "127.0.0.1", 10801, "127.0.0.1", port, "ESTABLISHED", pid, 0UL, 0UL])!;
var rows = Array.CreateInstance(rawType, 3);
rows.SetValue(SocketRow(53101, 123), 0);
rows.SetValue(SocketRow(53102, 123), 1);
rows.SetValue(SocketRow(53103, 999), 2);
var relayTracker = Activator.CreateInstance(Service("HomeRelayTracker"), nonPublic: true)!;
var readRelay = relayTracker.GetType().GetMethod("Read", BindingFlags.Instance | BindingFlags.NonPublic)!;
var relayRoutes = (Array)readRelay.Invoke(relayTracker, [rows, observed, 123, 10801, 1])!;
Check(relayRoutes.Length == 2, "only exact established Xray SOCKS rows accepted");
var exits = relayRoutes.Cast<object>().Select(r => r.GetType().GetProperty("Exit")!.GetValue(r)!.ToString()).ToHashSet();
Check(exits.SetEquals(["Direct", "Proxy"]), "same destination preserves different relay exit tags");
Check(((Array)readRelay.Invoke(relayTracker, [rows, observed, 124, 10801, 2])!).Length == 0, "new core PID cannot inherit relay routes");
Console.WriteLine($"Passed {passed} checks.");

sealed class SequenceFixture<T>
{
    public static async Task Test(Type proxy,Action<bool,string> check)
    {
        var run=proxy.GetMethod("InOrder",BindingFlags.Static|BindingFlags.NonPublic)!;
        List<int> starts=[];
        int running=0, maximum=0;
        Func<int,Task<T>> next=async index=>{
            starts.Add(index);
            maximum=Math.Max(maximum,++running);
            await Task.Delay(5);
            running--;
            return default!;
        };
        Action<int,T> report=(_,_)=>{};
        await (Task)run.Invoke(null,[4,next,report,CancellationToken.None])!;
        check(maximum==1 && starts.SequenceEqual([0,1,2,3]),"TgWsProxy probes each strategy in order without overlap");
        starts.Clear();
        using var cts=new CancellationTokenSource();
        Func<int,Task<T>> stop=async index=>{var t=await next(index);cts.Cancel();return t;};
        try { await (Task)run.Invoke(null,[4,stop,report,cts.Token])!; }
        catch(OperationCanceledException) { }
        check(starts.SequenceEqual([0]),"TgWsProxy cancellation stops the queue");
    }
}

sealed class SpeedStub : System.Net.Http.HttpMessageHandler
{
    public int Requests;
    public int BackupRequests;
    protected override Task<System.Net.Http.HttpResponseMessage> SendAsync(
        System.Net.Http.HttpRequestMessage request, CancellationToken token)
    {
        Interlocked.Increment(ref Requests);
        if (request.RequestUri!.Host == "speedtest.selectel.ru") Interlocked.Increment(ref BackupRequests);
        var status = request.Method == System.Net.Http.HttpMethod.Post ? System.Net.HttpStatusCode.RequestEntityTooLarge
            : System.Net.HttpStatusCode.OK;
        return Task.FromResult(new System.Net.Http.HttpResponseMessage(status)
        {
            Content = new System.Net.Http.StringContent("unavailable", Encoding.UTF8, "text/html")
        });
    }
}
