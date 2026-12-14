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

Console.WriteLine($"Passed {passed} checks.");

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
