using System.IO;
using System.Text;
using System.Text.RegularExpressions;

namespace NetFix.Services;

public sealed record YoutubeWsMode(string Name, string Actions, string Extra);

public static class ZapretYoutubeWs
{
    public const string Disabled = "disabled";
    public const string DefaultMode = "ws-disorder";
    public const string FourK = "nf-fake-4k";
    private const string FourKFlag = "nespamfix-window=native";
    private const string FixedWindow = "--lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 ";
    private const string NativeWindow = "--in-range=x --lua-desync=wssize:wsize=1 ";
    private const string ActionsPlaceholder = "%YoutubeWSActions%";

    private const string BuiltInOptions =
        @"--wf-tcp-empty=1 --ipcache-hostname=1 --lua-init=@..\lua\wssize-compensate.lua --lua-init=@..\lua\wssize-retry.lua";

    private const string BuiltInProfile =
        "--name=GooglevideoWS --filter-tcp=443 --hostlist-domains=googlevideo.com --payload=all --in-range=-s1 --lua-desync=wssize_first_retry --lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 --payload=tls_client_hello "
        + ActionsPlaceholder + " --new";

    private static readonly YoutubeWsMode[] BuiltInModes =
    [
        new(Disabled, "", ""),
        new("ws-fake", "--lua-desync=fake:blob=gz:tcp_seq=-10000:tcp_ack=-66000:ip_id=zero:repeats=5 --lua-desync=multidisorder:pos=1,midsld:ip_id=zero", "--blob=gz:0x00000000"),
        new(DefaultMode, "--lua-desync=multidisorder:pos=1,midsld-1:ip_id=zero", ""),
        new("ws-disorder2", "--lua-desync=multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero", "")
    ];

    private static readonly Regex ModeRegex = new(
        @"^\s*call :youtube_ws_mode ([a-z][a-z0-9-]*)(?:\s+""([^""]*)"")?(?:\s+""([^""]*)"")?\s*$",
        RegexOptions.Compiled | RegexOptions.Multiline);

    private static readonly Regex OptionsRegex = new(
        @"^\s*set ""YoutubeWSOptions=(--.*)""\s*$", RegexOptions.Compiled | RegexOptions.Multiline);

    private static readonly Regex ProfileRegex = new(
        @"^\s*set ""YoutubeWSProfile=(--.*)""\s*$", RegexOptions.Compiled | RegexOptions.Multiline);

    public static bool IsSupported(string zapretDir) =>
        ReadServiceScript(zapretDir).Contains(":youtube_ws_status", StringComparison.Ordinal);

    public static IReadOnlyList<YoutubeWsMode> GetModes(string zapretDir) =>
        ParseModes(ReadServiceScript(zapretDir));

    public static string GetMode(string zapretDir)
    {
        var requested = DefaultMode;
        bool nativeWindow = false;
        try
        {
            var file = FlagFile(zapretDir);
            if (File.Exists(file))
            {
                requested = "";
                foreach (var line in File.ReadAllLines(file))
                {
                    var trimmed = line.Trim();
                    if (trimmed.Equals(FourKFlag, StringComparison.OrdinalIgnoreCase)) nativeWindow = true;
                    if (trimmed.StartsWith("mode=", StringComparison.OrdinalIgnoreCase))
                        requested = trimmed[5..].Trim().ToLowerInvariant();
                }
            }
        }
        catch (IOException ex)
        {
            ServiceDebugLog.Write("apply", $"YouTube WS: настройка не прочитана: {ex.Message}");
        }

        var modes = GetModes(zapretDir);
        if (nativeWindow && requested == "ws-fake" && modes.Any(m => m.Name == FourK)) return FourK;
        return modes.Any(m => m.Name == requested) ? requested : Disabled;
    }

    public static bool SetMode(string zapretDir, string mode)
    {
        try
        {
            var file = FlagFile(zapretDir);
            Directory.CreateDirectory(Path.GetDirectoryName(file)!);
            // The upstream BAT and older clients still see a valid Fake selection.
            var value = mode == FourK ? $"mode=ws-fake\r\n{FourKFlag}\r\n" : $"mode={mode}\r\n";
            File.WriteAllText(file, value, Encoding.ASCII);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ServiceDebugLog.Write("apply", $"YouTube WS: настройка не сохранена: {ex.Message}");
            return false;
        }
    }

    public static bool IsActive(string zapretDir) =>
        IsSupported(zapretDir) && GetMode(zapretDir) != Disabled;

    public static (string Options, string Profile) BuildArguments(string zapretDir)
    {
        var script = ReadServiceScript(zapretDir);
        var name = GetMode(zapretDir);
        var mode = ParseModes(script).FirstOrDefault(m => m.Name == name);
        if (mode is null || mode.Name == Disabled) return ("", "");

        var optionsMatch = OptionsRegex.Match(script);
        var options = optionsMatch.Success ? optionsMatch.Groups[1].Value.Replace("\"", "") : BuiltInOptions;
        if (mode.Extra.Length > 0) options += " " + mode.Extra;

        var profile = ReadProfile(script);
        // Keep Windows' negotiated window scale. The bundled compensation function
        // assumes scale=1, so it must be removed together with the override.
        if (name == FourK) profile = profile.Replace(FixedWindow, NativeWindow, StringComparison.Ordinal);
        // The small redirect response and the CDN media stream require different
        // handling. Leave the redirector to the stock TLS rule or its saved override.
        const string cdn = "--hostlist-domains=googlevideo.com ";
        const string exclude = "--hostlist-exclude-domains=redirector.googlevideo.com ";
        if (!profile.Contains(exclude, StringComparison.Ordinal))
            profile = profile.Replace(cdn, cdn + exclude, StringComparison.Ordinal);
        return (options, profile.Replace(ActionsPlaceholder, mode.Actions));
    }

    // Generated BAT files have no WS placeholders. Expand only at test/launch so
    // old file hashes, history, sharing and the user's WS switch remain intact.
    internal static string ApplyGenerated(string args, string root)
    {
        // Legacy two-host BATs predate the thumbnail probe. Extend only their exact
        // TLS host list in memory, even with WS off. Preserve explicit split rules.
        const string legacy = "--filter-l7=tls --hostlist-domains=www.youtube.com,discord.com --payload=tls_client_hello ";
        if (args.Contains(legacy, StringComparison.Ordinal) &&
            !args.Contains("ytimg.com", StringComparison.OrdinalIgnoreCase))
            args = args.Replace(legacy, "--filter-l7=tls --hostlist-domains=www.youtube.com,discord.com,i.ytimg.com --payload=tls_client_hello ",
                StringComparison.Ordinal);
        if (args.Contains("--name=GooglevideoWS ", StringComparison.Ordinal) ||
            !Regex.IsMatch(args, @"(?:^|\s)--hostlist-domains=(?:[^,\s]+,)*(?:(?:www\.)?youtube\.com|googlevideo\.com)(?=,|\s|$)",
                RegexOptions.IgnoreCase | RegexOptions.CultureInvariant) || !IsSupported(root)) return args;
        var (options, profile) = BuildArguments(root);
        int at = args.IndexOf("--filter-tcp=", StringComparison.Ordinal);
        if (at < 0) return args;
        int named = args.IndexOf("--name=", StringComparison.Ordinal);
        if (named >= 0 && named < at) at = named;
        // Stock strategies have a normal TLS rule for googlevideo.com even with WS
        // switched off. Generated strategies otherwise cover the watch page only.
        const string tls = "--payload=tls_client_hello --lua-desync=multidisorder:pos=1,midsld --new ";
        if (profile.Length == 0)
        {
            if (args.Contains("googlevideo.com", StringComparison.OrdinalIgnoreCase)) return args;
            return args.Insert(at, "--name=YouTubeCDN --filter-tcp=443 --hostlist-domains=googlevideo.com " + tls);
        }
        const string redirect = "--name=YouTubeRedirect --filter-tcp=443 --hostlist-domains=redirector.googlevideo.com " + tls;
        return args.Insert(at, options + " " + redirect + profile + " ");
    }

    private static string ReadProfile(string script)
    {
        var match = ProfileRegex.Match(script);
        return match.Success ? match.Groups[1].Value : BuiltInProfile;
    }

    private static IReadOnlyList<YoutubeWsMode> ParseModes(string script)
    {
        var modes = ModeRegex.Matches(script)
            .Select(m => new YoutubeWsMode(m.Groups[1].Value, m.Groups[2].Value, m.Groups[3].Value))
            .ToList();
        if (modes.Count == 0) modes.AddRange(BuiltInModes);
        var fake = modes.FirstOrDefault(m => m.Name == "ws-fake");
        if (fake != null && modes.All(m => m.Name != FourK) &&
            ReadProfile(script).Contains(FixedWindow, StringComparison.Ordinal))
            modes.Add(fake with { Name = FourK });
        return modes;
    }

    private static string FlagFile(string zapretDir) => Path.Combine(zapretDir, "utils", "youtube_ws.enabled");

    private static string ReadServiceScript(string zapretDir)
    {
        try
        {
            var path = Path.Combine(zapretDir, "service.bat");
            return File.Exists(path) ? File.ReadAllText(path).Replace("\r", "") : "";
        }
        catch (IOException ex)
        {
            ServiceDebugLog.Write("apply", $"YouTube WS: service.bat не прочитан: {ex.Message}");
            return "";
        }
    }
}
