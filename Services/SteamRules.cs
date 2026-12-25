using System.IO;
using System.Text.RegularExpressions;

namespace NetFix.Services;

[Flags]
internal enum SteamMode { Off = 0, Media = 1, Cloud = 2, All = Media | Cloud }

internal static class SteamRules
{
    internal const string GeneratedMarker = "rem Nespamfix Steam: ";
    internal const string CommunityAssets = "community.fastly.steamstatic.com";
    internal const string ChatUploadIp = "135.130.16.65";
    internal const string Sweden = "steamcloudsweden.blob.core.windows.net";
    internal const string Cloud = "steamcloud-dub.s3.dualstack.eu-west-1.amazonaws.com";
    internal const string Sample = "amazon-ssm-eu-west-1.s3.dualstack.eu-west-1.amazonaws.com";
    private const string LegacyImages = "steamstatic.com,steamusercontent.com";
    internal const string Images = LegacyImages +
        ",media.steampowered.com,steamcdn-a.akamaihd.net,steamuserimages-a.akamaihd.net";
    private static string Flag(string root) => Path.Combine(root, "utils", "steam.enabled");

    internal static string Label(SteamMode mode) => mode switch
    {
        SteamMode.Media => "медиа",
        SteamMode.Cloud => "облако",
        SteamMode.All => "медиа и облако",
        _ => "выключен"
    };

    internal static SteamMode GetMode(string root)
    {
        if (!ZapretPaths.IsInsideV2(root) || !File.Exists(Flag(root))) return SteamMode.Off;
        try
        {
            return File.ReadAllText(Flag(root)).Trim() switch
            {
                "Media" => SteamMode.Media,
                "Cloud" => SteamMode.Cloud,
                "All" => SteamMode.All,
                _ => SteamMode.Off
            };
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ServiceDebugLog.Write("apply", $"Steam: {ex.Message}");
            return SteamMode.Off;
        }
    }

    internal static bool SetMode(string root, SteamMode mode)
    {
        if (!string.Equals(root.TrimEnd('\\'), ZapretPaths.RootV2, StringComparison.OrdinalIgnoreCase)) return false;
        try
        {
            if (mode == SteamMode.Off) File.Delete(Flag(root));
            else
            {
                string temporary = Flag(root) + $".{Guid.NewGuid():N}.tmp";
                try
                {
                    File.WriteAllText(temporary, mode.ToString());
                    File.Move(temporary, Flag(root), overwrite: true);
                }
                finally { File.Delete(temporary); }
            }
            ZapretTrafficMatcher.Invalidate();
            return GetMode(root) == mode;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ServiceDebugLog.Write("apply", $"Steam: {ex.Message}");
            return false;
        }
    }

    // Append only: non-default indices are part of saved recipes and file names.
    private static readonly string[] CommunityMethods =
    [
        "multidisorder:pos=1,midsld",
        "multisplit:pos=sniext+1",
        "multidisorder:pos=sniext+4",
        "multisplit:pos=64,128,256",
        "fake:blob=fake_default_tls:tcp_md5:tls_mod=rnd,dupsid --lua-desync=multisplit:pos=1,midsld",
        "hostfakesplit:midhost=midsld:nofake2:tcp_md5",
        "multisplit:pos=host+1",
        "multidisorder:pos=2",
        "multisplit:pos=1,midsld,1220",
        "fakedsplit:pos=sniext+1:tcp_md5",
        "fakeddisorder:pos=midsld:tcp_md5",
        "fake:blob=fake_default_tls:tcp_seq=-3000:tls_mod=rnd,dupsid --lua-desync=multidisorder:pos=host+1"
    ];
    internal static int CommunityCount => CommunityMethods.Length;
    internal static bool ValidCommunity(SteamMode mode, int variant) =>
        variant == 0 || (mode.HasFlag(SteamMode.Media) && variant > 0 && variant < CommunityCount);

    internal static string InsertSiteRules(string args, int video, string sites)
    {
        if (video == 0 && string.IsNullOrEmpty(sites)) return args;
        int at = args.IndexOf("--name=\"Youtube\"", StringComparison.Ordinal);
        // The stock WS profile already matches all of googlevideo.com. An exact override must win first.
        int ws = args.IndexOf("--name=GooglevideoWS ", StringComparison.Ordinal);
        if (video != 0 && ws >= 0 && (at < 0 || ws < at)) at = ws;
        int domain = args.IndexOf("--name=\"Domain TLS\"", StringComparison.Ordinal);
        if (at < 0 || domain >= 0 && domain < at) at = domain;
        if (at < 0 || !args.Contains("zapret-antidpi.lua", StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException("Конфигурация не поддерживает отдельные правила сайтов.");
        string import = args[..at].Contains("--template=i ", StringComparison.Ordinal) ? "--import=i " : "";
        var rules = DiagnosticProfiles.Decode(sites);
        string Rule(string name, string hosts, int index) =>
            $"--name={name} --filter-tcp=443 --hostlist-domains={hosts} {import}" +
            $"--payload=tls_client_hello --lua-desync={CommunityMethods[index-1]} --new ";
        string extra = video == 0 ? "" : Rule("YouTubeRedirect", "redirector.googlevideo.com", video);
        foreach (var group in rules.GroupBy(x => x.Value))
            extra += Rule("ServiceTLS" + group.Key, string.Join(",",group.Select(x=>x.Key)),group.Key);
        return args.Insert(at, extra);
    }

    private const string CommunityName = "--name=SteamCommunityFastly ";
    private static string CommunityProfile(int variant, string import) =>
        $"{CommunityName}--filter-tcp=443 --hostlist-domains={CommunityAssets} {import}" +
        $"--payload=tls_client_hello --lua-desync={CommunityMethods[variant]} --new ";

    internal static string InsertCommunity(string args, int variant)
    {
        int images = args.IndexOf("--name=SteamImages ", StringComparison.Ordinal);
        if (images < 0) throw new InvalidDataException("Не найден профиль изображений Steam.");
        string import = args[..images].Contains("--template=i ", StringComparison.Ordinal) ? "--import=i " : "";
        return args.Insert(images, CommunityProfile(variant, import));
    }

    // Old BATs have no embedded community rule. Accept only the exact profiles emitted by this generator.
    internal static string StripCommunity(string args, SteamMode saved, out int variant)
    {
        variant = 0;
        int at = args.IndexOf(CommunityName, StringComparison.Ordinal);
        if (at < 0) return args;
        for (int i = 1; i < CommunityCount && saved.HasFlag(SteamMode.Media); i++)
        {
            string profile = CommunityProfile(i, "");
            if (!args.AsSpan(at).StartsWith(profile + "--name=SteamImages ", StringComparison.Ordinal)) continue;
            string rest = args.Remove(at, profile.Length);
            if (rest.Contains(CommunityName, StringComparison.Ordinal)) break;
            variant = i;
            return rest;
        }
        throw new InvalidDataException("Неизвестный или повторный профиль сообщества Steam.");
    }

    internal static string ApplyForLaunch(string args, SteamMode mode, bool testing, SteamMode alternate, int community = 0)
    {
        args = Apply(args, mode, testing, alternate);
        // The general SteamImages rule matches all steamstatic.com subdomains. Match this CDN first.
        if (mode.HasFlag(SteamMode.Media) && !args.Contains(CommunityName, StringComparison.Ordinal))
            args = InsertCommunity(args, community);
        if (!mode.HasFlag(SteamMode.Cloud)) return args;

        // Stock strategies import h for both domain and IP rules. Generated BATs have no templates.
        const string exclude = "--hostlist-exclude-domains=" + Sweden;
        const string template = "--template=h ";
        int at = args.IndexOf(template, StringComparison.Ordinal);
        if (at >= 0) return args.Insert(at + template.Length, exclude + " ");
        return Regex.Replace(args, @"(?<!\S)--filter-tcp=(?:\d+(?:-\d+)?,)*443(?:,\d+(?:-\d+)?)*(?=\s|$)",
            match => match.Value + " " + exclude);
    }

    // Insert at a profile boundary. Never edit the user's BAT, hosts or exclusion lists.
    internal static string Apply(string args, SteamMode mode, bool testing, SteamMode alternate = SteamMode.Off)
    {
        if (mode == SteamMode.Off) return args;
        if (!args.Contains("zapret-antidpi.lua", StringComparison.OrdinalIgnoreCase) ||
            !Regex.IsMatch(args, @"--wf-tcp(?:-out)?=(?:\d+(?:-\d+)?,)*443(?:,|\s|$)"))
            throw new InvalidDataException("Для правил Steam нужен конфиг Zapret 2 с TLS на порту 443.");

        int at = args.IndexOf("--name=\"Domain TLS\"", StringComparison.Ordinal);
        if (at < 0)
        {
            // Generated strategies use one TLS profile without named templates.
            at = args.IndexOf("--filter-tcp=", StringComparison.Ordinal);
            if (at < 0 || args[..at].Contains("--new") || args[..at].Contains("--name="))
                throw new InvalidDataException("Не найдено место для правил Steam в этой стратегии. Отключите Steam или выберите другой конфиг.");
        }

        string before = args[..at];
        string cloudImport = before.Contains("--template=h ") ? "--import=h " : "";
        string imagesImport = before.Contains("--template=i ") ? "--import=i " : "";
        if (args.Contains("--name=SteamCloudDUB ")) mode &= ~SteamMode.Cloud;
        if (args.Contains("--name=SteamImages ")) mode &= ~SteamMode.Media;
        return args.Insert(at, Profiles(mode, testing, alternate, cloudImport, imagesImport));
    }

    // Older generated BATs include the exact previous domain list. Leave the file and its metrics intact.
    internal static string RemoveGeneratedProfiles(string args, SteamMode saved, SteamMode alternate)
    {
        string embedded = Profiles(saved, false, alternate);
        int start = args.IndexOf(embedded, StringComparison.Ordinal);
        if (start < 0 && saved.HasFlag(SteamMode.Media))
        {
            embedded = embedded.Replace(Images, LegacyImages, StringComparison.Ordinal);
            start = args.IndexOf(embedded, StringComparison.Ordinal);
        }
        if (start < 0 || (start > 0 && args[start - 1] != ' '))
            throw new InvalidDataException("Правила Steam в сгенерированном конфиге изменились. Запустите автогенерацию заново.");

        string remaining = args.Remove(start, embedded.Length);
        if (remaining.Contains("--name=SteamImages ", StringComparison.Ordinal) ||
            remaining.Contains("--name=SteamCloudDUB ", StringComparison.Ordinal))
            throw new InvalidDataException("В сгенерированном конфиге повторяются правила Steam.");
        return remaining;
    }

    internal static string Profiles(SteamMode mode, bool testing, SteamMode alternate,
        string cloudImport = "", string imagesImport = "")
    {
        string hosts = testing ? $"{Cloud},{Sample}" : Cloud;
        string profiles = "";
        if (mode.HasFlag(SteamMode.Cloud))
            profiles += $"--name=SteamCloudDUB --filter-tcp=443 --hostlist-domains={hosts} {cloudImport}" +
                "--payload=tls_client_hello --lua-desync=" + (alternate.HasFlag(SteamMode.Cloud)
                    ? "multisplit:pos=1,midsld" : "hostfakesplit:host=ozon.ru:tcp_ts=-600000:tcp_md5:repeats=4") + " --new ";
        if (mode.HasFlag(SteamMode.Media))
            profiles += $"--name=SteamImages --filter-tcp=443 --hostlist-domains={Images} {imagesImport}" +
                "--payload=tls_client_hello --lua-desync=multisplit:pos=" + (alternate.HasFlag(SteamMode.Media)
                    ? "sniext+1" : "2,sld+2,midsld+2,endhost-3") + " --new ";
        return profiles;
    }
}
