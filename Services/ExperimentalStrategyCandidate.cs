using System.Diagnostics;
using System.IO;

namespace NetFix.Services;

internal sealed class ExperimentalStrategyCandidate(string name, string fileSlug, params string[] profiles)
{
    private string[]? PreferredHosts { get; init; }
    private string[]? PreferredProfiles { get; init; }
    private string[] Profiles => profiles;
    public bool Combined => PreferredHosts != null;

    public ExperimentalStrategyCandidate Combine(ExperimentalStrategyCandidate other, string[] hosts, string domains)
    {
        if (Combined || other.Combined || hosts.Length == 0 || !domains.Split(',').Except(hosts).Any() ||
            hosts.Except(domains.Split(',')).Any()) throw new ArgumentException("Invalid domain split.");
        var key = string.Join("|", domains, string.Join(",", hosts), string.Join(" ", profiles), string.Join(" ", other.Profiles));
        var id = Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(key)))[..12].ToLowerInvariant();
        return new ExperimentalStrategyCandidate($"Раздельные правила · {id}", $"split-{id}", profiles)
        {
            PreferredHosts = hosts.ToArray(), PreferredProfiles = other.Profiles, Mode = Mode
        };
    }

    public SteamMode Mode { get; private init; }
    public int Community { get; private init; }
    public bool Adaptive => Community != 0 || Alternate != SteamMode.Off;
    public SteamMode Alternate { get; private init; }
    public string Name => name + (Mode == SteamMode.Off ? "" : $" · Steam ({SteamRules.Label(Mode)})") +
        (Alternate == SteamMode.Off ? "" : $" · вариант 2 ({SteamRules.Label(Alternate)})") +
        (Community == 0 ? "" : $" · сообщество {Community + 1}");
    public string FileSlug => fileSlug + (Mode == SteamMode.Off ? "" : $"-steam-{Mode.ToString().ToLowerInvariant()}") +
        (Alternate == SteamMode.Off ? "" : $"-alt-{Alternate.ToString().ToLowerInvariant()}") +
        (Community == 0 ? "" : $"-c{Community + 1}");
    public ExperimentalStrategyCandidate WithSteam(SteamMode mode, SteamMode alternate = SteamMode.Off) =>
        WithVariants(mode, alternate, 0);

    public ExperimentalStrategyCandidate WithVariants(SteamMode mode, SteamMode alternate, int community)
    {
        if (!SteamRules.ValidCommunity(mode, community)) throw new InvalidDataException("Неверный вариант сообщества Steam.");
        return new(name, fileSlug, profiles) { Mode = mode, Alternate = alternate & mode, Community = community,
            PreferredHosts = PreferredHosts, PreferredProfiles = PreferredProfiles };
    }

    // A compact selection from bol-van/zapret2 blockcheck2.d/standard (20, 30, 35, 50).
    private static readonly ExperimentalStrategyCandidate[][] Batches =
    [
        [
            new("multisplit · SNI", "multisplit-sni", "multisplit:pos=sniext+1"),
            new("multidisorder · домен", "multidisorder-domen", "multidisorder:pos=1,midsld"),
            new("fake + multisplit · домен", "fake-multisplit-domen", "fake:blob=fake_default_tls:tcp_md5:tls_mod=rnd,dupsid", "multisplit:pos=1,midsld"),
            new("hostfakesplit · домен", "hostfakesplit-domen", "hostfakesplit:midhost=midsld:nofake2:tcp_md5"),
            new("fakedsplit · начало TLS", "fakedsplit-start-tls", "fakedsplit:pos=2:badsum"),
            new("fakeddisorder · домен", "fakeddisorder-domen", "fakeddisorder:pos=midsld:tcp_md5"),
            new("multisplit · 64 байта", "multisplit-64", "multisplit:pos=64"),
        ],
        [
            new("multisplit · имя хоста", "multisplit-host", "multisplit:pos=host+1"),
            new("multidisorder · SNI", "multidisorder-sni", "multidisorder:pos=sniext+4"),
            new("fake + multidisorder · имя хоста", "fake-multidisorder-host", "fake:blob=fake_default_tls:tcp_seq=-3000:tls_mod=rnd,dupsid", "multidisorder:pos=host+1"),
            new("hostfakesplit · обратный порядок", "hostfakesplit-reverse", "hostfakesplit:disorder_after:nofake1:midhost=midsld:badsum"),
            new("fakedsplit · SNI", "fakedsplit-sni", "fakedsplit:pos=sniext+1:tcp_md5"),
            new("fakeddisorder · начало TLS", "fakeddisorder-start-tls", "fakeddisorder:pos=2:badsum"),
            new("multisplit · 128 байт", "multisplit-128", "multisplit:pos=128"),
        ],
        [
            new("multisplit · три точки", "multisplit-three-points", "multisplit:pos=1,midsld,1220"),
            new("multidisorder · начало TLS", "multidisorder-start-tls", "multidisorder:pos=2"),
            new("fake + multisplit · SNI", "fake-multisplit-sni", "fake:blob=fake_default_tls:badsum:tls_mod=rnd,dupsid", "multisplit:pos=sniext+4"),
            new("hostfakesplit · один ложный сегмент", "hostfakesplit-one-fake-segment", "hostfakesplit:nofake2:tcp_seq=-3000"),
            new("multisplit · 256 байт", "multisplit-256", "multisplit:pos=256"),
            new("multisplit · 512 байт", "multisplit-512", "multisplit:pos=512"),
            new("multisplit · 64 / 128 байт", "multisplit-64-128", "multisplit:pos=64,128"),
            new("multisplit · 128 / 256 байт", "multisplit-128-256", "multisplit:pos=128,256"),
            new("multisplit · 256 / 512 байт", "multisplit-256-512", "multisplit:pos=256,512"),
        ],
    ];

    public static int BatchCount => Batches.Length;

    public static IReadOnlyList<ExperimentalStrategyCandidate> Generate(int batch = 0) => Batches[batch];

    private static string[] Rule(string domains, string[] methods) =>
    [
        "--filter-tcp=443", "--filter-l7=tls", $"--hostlist-domains={domains}", "--payload=tls_client_hello",
        .. methods.Select(profile => $"--lua-desync={profile}"),
    ];

    private string[] Arguments(string domains) =>
    [
        "--wf-tcp-out=443", @"--lua-init=@..\lua\zapret-lib.lua", @"--lua-init=@..\lua\zapret-antidpi.lua",
        .. (PreferredHosts == null ? Rule(domains, profiles) : Rule(string.Join(",", PreferredHosts), PreferredProfiles!)
            .Append("--new").Concat(Rule(string.Join(",", domains.Split(',').Except(PreferredHosts)), profiles))),
    ];

    public ProcessStartInfo CreateStart(string root, string domains, bool dryRun = false)
    {
        var bin = Path.Combine(root, "bin");
        var executable = Path.Combine(bin, ZapretPaths.BinaryNameFor(ZapretPaths.GenerationV2));
        var lua = Path.Combine(root, "lua");
        foreach (var path in new[] { Path.GetDirectoryName(root)!, root, bin, executable, lua,
            Path.Combine(lua, "zapret-lib.lua"), Path.Combine(lua, "zapret-antidpi.lua") })
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("Файл или папка Zapret 2 перенаправлены в другое место.");
        }

        var start = new ProcessStartInfo(executable)
        {
            WorkingDirectory = bin,
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true,
        };
        var args = SteamRules.ApplyForLaunch(string.Join(' ', Arguments(domains)), Mode, true, Alternate, Community);
        args = ZapretYoutubeWs.ApplyGenerated(args, root);
        start.Arguments = (dryRun ? "--dry-run " : "") + ZapretVpnCaptureFilter.Restrict(args, bin, Mode);
        return start;
    }

    private string StandaloneArguments(string domains)
    {
        string args = SteamRules.Apply(string.Join(' ', Arguments(domains)), Mode, false, Alternate);
        // Keep default BATs byte-identical to preserve shared hashes and saved metrics.
        return Community == 0 ? args : SteamRules.InsertCommunity(args, Community);
    }

    public string ToStrategyFile(string domains) =>
        (Mode == SteamMode.Off ? "" : $"{SteamRules.GeneratedMarker}{Mode} {Alternate}\r\n") +
        "@echo off\r\nsetlocal\r\nset \"BIN=%~dp0bin\\\"\r\ncd /d \"%BIN%\" || exit /b 1\r\n" +
        $"start \"\" /min \"%BIN%winws2.exe\" {StandaloneArguments(domains)}\r\n";
}
