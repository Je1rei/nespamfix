using System.IO;
using System.Text.RegularExpressions;

namespace NetFix.Services;

[Flags]
internal enum SteamMode { Off = 0, Media = 1, Cloud = 2, All = Media | Cloud }

internal static class SteamRules
{
    internal const string Cloud = "steamcloud-dub.s3.dualstack.eu-west-1.amazonaws.com";
    internal const string Sample = "amazon-ssm-eu-west-1.s3.dualstack.eu-west-1.amazonaws.com";
    internal const string Images = "steamstatic.com,steamusercontent.com";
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

    // Insert at a profile boundary. Never edit the user's BAT, hosts or exclusion lists.
    internal static string Apply(string args, SteamMode mode, bool testing)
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
        string blobs = before.Contains("blobs.lua") ? "" : @"--lua-init=@..\lua\blobs.lua ";
        string hosts = testing ? $"{Cloud},{Sample}" : Cloud;
        string profiles = "";
        if (mode.HasFlag(SteamMode.Cloud) && !args.Contains("--name=SteamCloudDUB "))
            profiles += $"--name=SteamCloudDUB --filter-tcp=443 --hostlist-domains={hosts} {cloudImport}" +
            "--payload=tls_client_hello --lua-desync=hostfakesplit:host=ozon.ru:tcp_ts=-600000:tcp_md5:repeats=4 --new ";
        if (mode.HasFlag(SteamMode.Media) && !args.Contains("--name=SteamImages "))
            profiles = blobs + profiles + $"--name=SteamImages --filter-tcp=443 --hostlist-domains={Images} {imagesImport}" +
            "--payload=tls_client_hello --lua-desync=multisplit:pos=2,sld+2,midsld+2,endhost-3:seqovl=600:seqovl_pattern=tls_google3 --new ";
        return args.Insert(at, profiles);
    }
}
