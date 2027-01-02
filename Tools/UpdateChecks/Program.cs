// Offline transfer tests. Never download an update, install it, or write to the user's log.
using System.Net;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text.Json;
using NetFix.Services;

const int cut = 192 * 1024;
var bytes = new byte[9 * 1024 * 1024 + 108];
new Random(35).NextBytes(bytes);
var hash = SHA256.HashData(bytes);
foreach (var test in new[] { "normal", "eof", "stall", "reset", "second-reset", "wrong-start", "wrong-end",
    "wrong-size", "ignored-range", "bad-hash", "cancel", "untrusted", "unavailable" })
{
    string path = Path.Combine(Path.GetTempPath(), $"{Guid.NewGuid():N}.part");
    using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(20));
    var handler = new SimulatedServer(test, bytes, cut);
    using var client = new HttpClient(handler);
    var asset = new UpdateService.ReleaseAsset("test.zip", new Uri("https://example.invalid/archive"),
        bytes.Length, test == "bad-hash" ? new byte[32] : hash);
    bool complete = false;
    bool invalid = test is "wrong-start" or "wrong-end" or "wrong-size" or "bad-hash" or "untrusted";
    try
    {
        await UpdateService.WriteVerifiedArchiveAsync(client, asset, path, null, (received, total) =>
        {
            if (test == "cancel") cts.Cancel();
            complete = received == total;
        }, null, cts.Token, TimeSpan.FromMilliseconds(150));

        if (invalid || test is "cancel" or "unavailable" || !complete ||
            !SHA256.HashData(File.ReadAllBytes(path)).SequenceEqual(hash))
            throw new Exception($"Invalid completion for {test}");
        if (test != "normal" && handler.FirstOffset != cut)
            throw new Exception($"Invalid resume offset for {test}");
    }
    catch (InvalidDataException) when (invalid && !complete) { }
    catch (OperationCanceledException) when (test == "cancel" && !complete && handler.Calls == 1) { }
    catch (IOException) when (test == "unavailable" && handler.Calls == 5 && !complete) { }
    finally { File.Delete(path); }
    Console.WriteLine($"PASS {test} requests={handler.Calls} offset={handler.FirstOffset}");
}

// Reproduce a stalled GitHub asset both before the first byte and after 224 KiB.
await Task.WhenAll(StartupCheck("stall", 0), StartupCheck("stall", 224 * 1024),
    StartupCheck("double-stall", 128 * 1024),
    StartupCheck("steady", bytes.Length));

async Task StartupCheck(string scenario, int offset)
{
    var handler = new SimulatedServer(scenario, bytes, offset);
    using var client = new HttpClient(handler);
    using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(25));
    var asset = new UpdateService.ReleaseAsset("test.zip", new Uri("https://example.invalid/archive"), bytes.Length, hash);
    var path = Path.Combine(Path.GetTempPath(), $"{Guid.NewGuid():N}.part");
    var clock = System.Diagnostics.Stopwatch.StartNew();
    try
    {
        await UpdateService.WriteVerifiedArchiveAsync(client, asset, path, null, null, null,
            timeout.Token, TimeSpan.FromSeconds(12));
        if (!SHA256.HashData(File.ReadAllBytes(path)).SequenceEqual(hash))
            throw new Exception("Corrupt startup retry");
        Console.WriteLine($"Startup {scenario} offset={offset} elapsed={clock.ElapsedMilliseconds}ms calls={handler.Calls}");
        if (scenario == "steady" ? handler.Calls != 1 :
            handler.FirstOffset != offset || clock.Elapsed >= TimeSpan.FromSeconds(scenario == "double-stall" ? 13 : 9))
            throw new Exception("Unexpected startup recovery");
    }
    finally { File.Delete(path); }
}

// Simulate release changes between the startup notification and the user's clicks.
using (var feed = new ReleaseFeed(bytes))
using (var http = new HttpClient(feed))
{
    Task<UpdateService.ReleaseCheck> Check(string installed = "1.2.1.33") =>
        UpdateService.ReadLatestAsync(http, installed, CancellationToken.None);

    var morning = await Check();
    if (morning.Version != "1.2.1.34" || !morning.HasUpdate) throw new Exception("Startup offer");
    feed.Version = "1.2.1.35";
    var changed = await Check();
    if (changed.Matches(morning.Url) || changed.Version != feed.Version) throw new Exception("Stale offer");
    try
    {
        await UpdateService.DownloadVerifiedAsync(changed, morning.Url, cancellationToken: new CancellationToken(true));
        throw new Exception("Accepted stale URL");
    }
    catch (InvalidDataException) { }
    var confirmed = await Check();
    if (!confirmed.Matches(changed.Url) || feed.Requests != 3) throw new Exception("Confirmation");
    var path = Path.Combine(Path.GetTempPath(), $"{Guid.NewGuid():N}.part");
    try
    {
        await UpdateService.WriteVerifiedArchiveAsync(http, confirmed.Asset!, path, null, null, null,
            CancellationToken.None, TimeSpan.FromSeconds(2));
        if (feed.Downloads != 1 || !File.ReadAllBytes(path).SequenceEqual(bytes)) throw new Exception("Wrong archive");
    }
    finally { File.Delete(path); }
    Console.WriteLine("PASS 33 -> offered 34 -> new 35 -> reconfirm 35, three checks, one archive");

    var folder = Directory.CreateTempSubdirectory("update-check-").FullName;
    try
    {
        var asset = confirmed.Asset!;
        Task<UpdateService.VerifiedDownload> Fetch() =>
            UpdateService.GetArchiveAsync(http, asset, folder, CancellationToken.None);
        var first = await Fetch();
        var retry = await Fetch();
        if (retry.Path != first.Path || feed.Downloads != 2) throw new Exception("Repeated download");
        File.WriteAllBytes(first.Path, new byte[bytes.Length]);
        await Fetch();
        if (feed.Downloads != 3) throw new Exception("Accepted wrong hash");
        File.WriteAllBytes(first.Path, bytes[..cut]);
        await Fetch();
        if (feed.Downloads != 4 || !File.ReadAllBytes(first.Path).SequenceEqual(bytes))
            throw new Exception("Accepted truncated file");
        Console.WriteLine("PASS cached retry, wrong hash, truncated archive");
    }
    finally { Directory.Delete(folder, recursive: true); }

    feed.Version = "1.2.1.36";
    if ((await Check()).Matches(changed.Url)) throw new Exception("Second replacement");
    feed.Version = "1.2.1.33";
    if ((await Check()).HasUpdate) throw new Exception("Withdrawn release");
    feed.Version = "1.2.1.35-rc.2";
    if ((await Check()).HasUpdate) throw new Exception("Stable received preview");
    if ((await Check("1.2.1.35-rc.1")).Version != feed.Version) throw new Exception("Preview");
    feed.Version = "1.2.1.35";
    if ((await Check("1.2.1.35-rc.2")).Version != feed.Version) throw new Exception("Stable after RC");
    feed.Version = "1.2.1.38";
    foreach (string installed in new[] { "1.2.1.37", "1.2.1.38-rc.4" })
    {
        var offer = await Check(installed);
        if (!offer.HasUpdate || offer.Version != feed.Version ||
            !offer.Url.EndsWith("/v1.2.1.38/Nespamfix-1.2.1.38-win-x64.zip", StringComparison.Ordinal))
            throw new Exception($"Missing stable upgrade from {installed}");
    }
    if ((await Check(feed.Version)).HasUpdate) throw new Exception("Reoffered installed release");
    Console.WriteLine("PASS 1.2.1.37 and RC4 upgrade to 1.2.1.38, no duplicate offer");
    foreach (string fault in new[] { "draft", "bad-url", "no-digest", "server-error", "invalid-json" })
    {
        feed.Fault = fault;
        var bad = await Check();
        if (bad.Error.Length == 0 || bad.Matches(confirmed.Url) || bad.Asset != null) throw new Exception(fault);
    }
    if (feed.Downloads != 4) throw new Exception("Unexpected archive");
    Console.WriteLine("PASS replacement, withdrawal, release channels, drafts, asset URL, SHA, server error and invalid JSON");

    feed.Version = "1.2.1.404";
    feed.Fault = "rust-latest";
    var classic = await Check("1.2.1.403");
    if (!classic.HasUpdate || classic.Version != feed.Version) throw new Exception("Classic missed because of Rust Latest");
    if ((await Check("1.2.1.404")).HasUpdate) throw new Exception("Rust took over Classic");
    Console.WriteLine("PASS accidental Rust Latest, Classic fallback and equal version");
}

static JsonElement Release(string version, bool preview = false, bool draft = false, bool bridge = true,
    string? archive = null, string? digest = null)
{
    var name = $"Nespamfix-{archive ?? version}-win-x64.zip";
    return JsonSerializer.SerializeToElement(new
    {
        tag_name = "v" + version, draft, prerelease = preview,
        body = bridge ? "<!-- nespamfix:classic-bridge-v1 -->" : "",
        assets = new[] {new {name, state = "uploaded", size = 600, digest = digest ?? "sha256:" + new string('b', 64),
            browser_download_url = $"{ForkIdentity.SourceReleasesUrl}/download/v{version}/{name}" }}
    });
}
static UpdateService.ReleaseCheck Find(params JsonElement[] items) =>
    UpdateService.FindRustRelease(JsonSerializer.SerializeToElement(items));
var rust404 = Release("1.2.1.404rust");
var rust405 = Release("1.2.1.405rust", preview: true);
static UpdateService.ReleaseCheck Automatic(params JsonElement[] items) =>
    UpdateService.FindRustRelease(JsonSerializer.SerializeToElement(items), stableOnly: true);
var stable = Automatic(rust404, rust405);
if (UpdateService.ShouldInvite(Find(rust405), "") ||
    UpdateService.SameOffer(stable, Find(Release("1.2.1.404rust", preview: true))) ||
    stable.Version != "1.2.1.404rust" || Automatic(rust405).HasUpdate ||
    Automatic(Release("1.2.1.407rust", bridge: false)).HasUpdate ||
    Automatic(Release("1.2.1.407rust", draft: true)).HasUpdate ||
    !UpdateService.ShouldInvite(stable, "") || UpdateService.ShouldInvite(stable, stable.Version) ||
    UpdateService.ShouldInvite(stable, "1.2.1.500rust") || !UpdateService.ShouldInvite(stable, "1.2.1.99rust") ||
    UpdateService.ShouldInvite(Automatic(), ""))
    throw new Exception("Unexpected automatic Rust invitation");
Console.WriteLine("PASS stable opt-in invitation, compatibility, dismissal and version ordering");
if (Find(Release("1.2.1.999"), rust405, rust404, Release("1.2.1.406rust", draft: true),
        Release("1.2.1.407rust", bridge: false)).Version != "1.2.1.405rust" ||
    Find(Release("1.2.1.404"), rust404).Version != "1.2.1.404rust" ||
    Find(Release("1.2.1.404"), Release("1.2.1.405rust", bridge: false)).HasUpdate)
    throw new Exception("Rust opt-in, bridge gate or numeric sort failed");
Console.WriteLine("PASS opt-in Rust tags, prereleases, drafts, compatibility and independent versions");
foreach (string tag in new[] {"rust-v1.2.1.404", "v1.2.1.404Rust", "v1.2.1.404-rust", "v1.2.1rust", "v1.2.1.0404rust",
    "v1.2.1.404rust.exe", "v1.2.1.404-rc.3rust", "v1.2.1.404", "v1.2.1.404rust "})
    if (UpdateService.TryRustTag(tag, out _)) throw new Exception("Unexpected Rust tag " + tag);
Console.WriteLine("PASS strict rust suffix, four components, no cross-channel tags");
foreach (var bad in new[] {Release("1.2.1.404rust", archive:"1.2.1.404"), Release("1.2.1.404rust", digest:"")})
{
    try { Find(bad); throw new Exception("Invalid Rust artifact"); }
    catch (InvalidDataException) { }
}
if (UpdateService.SameOffer(Find(rust404), Find(Release("1.2.1.404rust", digest:"sha256:" + new string('c', 64)))) ||
    UpdateService.SameOffer(Find(rust404), Find(rust405)) || !UpdateService.SameOffer(Find(rust404), Find(rust404)))
    throw new Exception("Replaced Rust artifact");
Console.WriteLine("PASS Rust ZIP identity, missing digest and stale confirmation");

sealed class ReleaseFeed(byte[] payload) : HttpMessageHandler
{
    internal string Version = "1.2.1.34";
    internal string Fault = "";
    internal int Requests, Downloads;
    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken token)
    {
        string url = req.RequestUri!.AbsoluteUri;
        const string api = "https://api.github.com/repos/Je1rei/nespamfix/releases";
        if (url == "https://github.com/Je1rei/nespamfix/releases/download/v1.2.1.35/Nespamfix-1.2.1.35-win-x64.zip")
        {
            Downloads++;
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(payload) });
        }
        if ((url != api + "/latest" && url != api + "?per_page=100") ||
            req.Headers.CacheControl?.NoCache != true || req.Headers.CacheControl.MaxAge != TimeSpan.Zero)
            throw new Exception("Expected a fresh channel lookup: " + url);
        Requests++;
        string name = $"Nespamfix-{Version}-win-x64.zip";
        var release = new
        {
            tag_name = "v" + Version, draft = Fault == "draft", prerelease = Version.Contains("-rc."),
            assets = new[] { new
            {
                name, state = "uploaded", size = payload.Length,
                digest = Fault == "no-digest" ? null : "sha256:" + Convert.ToHexString(SHA256.HashData(payload)),
                browser_download_url = Fault == "bad-url" ? "https://example.invalid/" + name :
                    $"{ForkIdentity.SourceReleasesUrl}/download/v{Version}/{name}"
            } }
        };
        string json = System.Text.Json.JsonSerializer.Serialize(release);
        if (url.Contains('?')) json = "[" + json + "]";
        else if (Fault == "rust-latest") json = "{\"tag_name\":\"v1.2.1.405rust\",\"draft\":false,\"prerelease\":false}";
        var status = Fault == "server-error" ? HttpStatusCode.ServiceUnavailable : HttpStatusCode.OK;
        return Task.FromResult(new HttpResponseMessage(status) { Content = new StringContent(Fault == "invalid-json" ? "{" : json) });
    }
}

sealed class SimulatedServer(string test, byte[] bytes, int cut) : HttpMessageHandler
{
    internal int Calls { get; private set; }
    internal long? FirstOffset { get; private set; }

    protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage req, CancellationToken token)
    {
        Calls++;
        if (test == "untrusted")
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.Redirect)
                { Headers = { Location = new Uri("https://example.invalid/untrusted") } });
        if (test == "unavailable")
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.ServiceUnavailable));
        if (Calls == 1)
        {
            int length = test is "normal" or "bad-hash" ? bytes.Length : cut;
            var response = new HttpResponseMessage(HttpStatusCode.OK)
                { Content = new StreamContent(new Interrupted(bytes, length, test == "double-stall" ? "stall" : test)), RequestMessage = req };
            response.Content.Headers.ContentLength = bytes.Length;
            return Task.FromResult(response);
        }
        var range = req.Headers.Range!.Ranges.Single();
        long from = range.From!.Value, to = range.To!.Value;
        FirstOffset ??= from;
        if (test == "double-stall" && Calls == 2)
        {
            var stalled = new StreamContent(new Interrupted(bytes, 207 * 1024, "stall", (int)from));
            stalled.Headers.ContentLength = to - from + 1;
            stalled.Headers.ContentRange = new ContentRangeHeaderValue(from, to, bytes.Length);
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.PartialContent) { Content = stalled, RequestMessage = req });
        }
        if (test == "double-stall" && Calls == 3 && (from != cut + 207 * 1024 || to - from + 1 != 128 * 1024))
            throw new Exception("Wrong recovery range after second stall");
        if (test == "ignored-range")
            return Task.FromResult(new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(bytes) });
        if (test == "second-reset" && Calls == 2) throw new IOException("second reset");
        var body = new ByteArrayContent(bytes, (int)from, (int)(to - from + 1));
        body.Headers.ContentRange = new ContentRangeHeaderValue(test == "wrong-start" ? from - 1 : from,
            test == "wrong-end" ? to - 1 : to, test == "wrong-size" ? bytes.Length + 1 : bytes.Length);
        return Task.FromResult(new HttpResponseMessage(HttpStatusCode.PartialContent) { Content = body, RequestMessage = req });
    }
}

sealed class Interrupted(byte[] bytes, int count, string test, int offset = 0) : MemoryStream(bytes, offset, count, false)
{
    public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken ct = default)
    {
        ct.ThrowIfCancellationRequested();
        if (test == "steady" && Position < 1024 * 1024) await Task.Delay(300, ct);
        if (Position == Length)
        {
            if (test == "stall") await Task.Delay(Timeout.Infinite, ct);
            if (test is "reset" or "second-reset") throw new IOException("reset");
        }
        return await base.ReadAsync(buffer, ct);
    }
}

namespace NetFix.Services
{
    internal static class ServiceDebugLog
    {
        internal static void Write(string category, string message) { }
    }
}
