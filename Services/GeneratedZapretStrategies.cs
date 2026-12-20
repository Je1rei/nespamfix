using System.Globalization;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using NetFix.Models;

namespace NetFix.Services;

internal static class GeneratedZapretStrategies
{
    private const string Prefix = "auto-generated-";
    private const string LegacyPrefix = "autogen_";
    internal const string Header = "rem Nespamfix Autogen: ";

    internal const string MetricsHeader = "rem Nespamfix Autogen Metrics: ";

    public static async Task<string> SaveAsync(string script, string displayName, string fileSlug, int averagePing, int passed, int total, SteamMode mode)
    {
        var root = ZapretPaths.RootV2;
        if ((File.GetAttributes(root) & FileAttributes.ReparsePoint) != 0)
            throw new IOException("Папка Zapret 2 перенаправлена в другое место.");

        var id = ScriptId(script);
        var name = $"{Prefix}{fileSlug}.bat";
        if (!IsGeneratedName(name)) throw new IOException("Недопустимое имя стратегии автогенерации.");
        var metrics = FormattableString.Invariant($"{id}|{averagePing}|{passed}|{total}|{string.Join(",", SteamScan.KeysFor(mode))}");
        var target = Path.Combine(root, name);
        // A previous generator version may have used the same slug for a different host list.
        bool SameBody(string path)
        {
            if (File.GetAttributes(path).HasFlag(FileAttributes.ReparsePoint)) return false;
            using var reader = File.OpenText(path);
            return reader.ReadLine() == Header + displayName && reader.ReadLine()?.StartsWith(MetricsHeader, StringComparison.Ordinal) == true
                && reader.ReadToEnd() == script;
        }
        if (File.Exists(target) && !SameBody(target))
        {
            name = $"{Prefix}{fileSlug}-{id[..8].ToLowerInvariant()}.bat";
            if (!IsGeneratedName(name)) throw new IOException("Слишком длинное имя стратегии.");
            target = Path.Combine(root, name);
            if (File.Exists(target) && !SameBody(target)) throw new IOException("Имя стратегии уже занято.");
        }
        var temporary = Path.Combine(root, $"{name}.{Guid.NewGuid():N}.tmp");
        try
        {
            await File.WriteAllTextAsync(temporary, $"{Header}{displayName}\r\n{MetricsHeader}{metrics}\r\n{script}").ConfigureAwait(false);
            File.Move(temporary, target, overwrite: true);
        }
        finally
        {
            File.Delete(temporary);
        }

        return name;
    }

    private static string ScriptId(string script) =>
        Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(script)))[..24];

    public static bool IsGeneratedName(string name)
    {
        if (!name.EndsWith(".bat", StringComparison.OrdinalIgnoreCase)) return false;
        if (name.StartsWith(Prefix, StringComparison.OrdinalIgnoreCase))
        {
            var slug = name[Prefix.Length..^4];
            return slug.Length is > 0 and <= 72 && slug.All(c => char.IsAsciiLetterOrDigit(c) || c == '-');
        }

        return name.Length == LegacyPrefix.Length + 24 + 4
            && name.StartsWith(LegacyPrefix, StringComparison.OrdinalIgnoreCase)
            && name.Substring(LegacyPrefix.Length, 24).All(Uri.IsHexDigit);
    }

    public static ZapretConfigCache? MergeInto(ZapretConfigCache? cache)
    {
        if (ZapretPaths.Active != ZapretPaths.GenerationV2) return cache;

        try
        {
            var root = ZapretPaths.RootV2;
            if (!Directory.Exists(root) || (File.GetAttributes(root) & FileAttributes.ReparsePoint) != 0)
                return cache;

            var stored = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var path in Directory.EnumerateFiles(root, "*.bat").Where(path => IsGeneratedName(Path.GetFileName(path))))
            {
                if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0) continue;
                using var reader = File.OpenText(path);
                if (reader.ReadLine() is not { } marker || !marker.StartsWith(Header, StringComparison.Ordinal)) continue;
                var name = Path.GetFileName(path);
                int ping = 0, passed = 0, total = 0;
                var steam = SteamMode.Off;
                string[] confirmedKeys = [];
                if (name.StartsWith(Prefix, StringComparison.OrdinalIgnoreCase))
                {
                    if (reader.ReadLine() is not { } metrics || !metrics.StartsWith(MetricsHeader, StringComparison.Ordinal)) continue;
                    var values = metrics[MetricsHeader.Length..].Split('|');
                    var script = reader.ReadToEnd();
                    if (values.Length is not (4 or 5) || !values[0].Equals(ScriptId(script), StringComparison.OrdinalIgnoreCase)
                        || !int.TryParse(values[1], NumberStyles.None, CultureInfo.InvariantCulture, out ping)
                        || !int.TryParse(values[2], NumberStyles.None, CultureInfo.InvariantCulture, out passed)
                        || !int.TryParse(values[3], NumberStyles.None, CultureInfo.InvariantCulture, out total)
                        || total == 0 || passed > total) continue;
                    if (script.StartsWith(SteamRules.GeneratedMarker, StringComparison.Ordinal) &&
                        (!Enum.TryParse(script[SteamRules.GeneratedMarker.Length..].Split(' ')[0], out steam) ||
                         !Enum.IsDefined(steam) || passed != total)) continue;
                    // Four fields identify the original ten-probe suite. Never grant unmeasured checks.
                    confirmedKeys = values.Length == 4 ? SteamScan.LegacyKeys(steam) :
                        values[4].Split(',', StringSplitOptions.RemoveEmptyEntries);
                    if (total <= confirmedKeys.Length || confirmedKeys.Distinct().Count() != confirmedKeys.Length ||
                        confirmedKeys.Any(key => !SteamScan.Includes(steam, key))) continue;
                }
                else if (!name.Equals($"{LegacyPrefix}{ScriptId(reader.ReadToEnd())}.bat", StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }

                cache ??= new ZapretConfigCache();
                stored.Add(name);
                var existing = cache.ValidConfigs.FirstOrDefault(config => config.Name == name)
                    ?? cache.PartialConfigs.FirstOrDefault(config => config.Name == name);
                if (existing is not null)
                {
                    existing.IsGenerated = true;
                    if (existing.Tests.Count == 0 && total > 0)
                    {
                        existing.ConfirmedSteamKeys = confirmedKeys;
                        existing.AveragePing = ping;
                        existing.SuccessCount = passed;
                        existing.ErrorCount = total - passed;
                    }
                    continue;
                }

                cache.ValidConfigs.Add(new ZapretConfig
                {
                    Name = name,
                    CustomName = marker[Header.Length..],
                    IsGenerated = true,
                    ConfirmedSteamKeys = confirmedKeys,
                    AveragePing = ping,
                    SuccessCount = passed,
                    ErrorCount = total - passed,
                });
            }
            cache?.ValidConfigs.RemoveAll(config => config.IsGenerated && !stored.Contains(config.Name));
            cache?.PartialConfigs.RemoveAll(config => config.IsGenerated && !stored.Contains(config.Name));
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            ServiceDebugLog.Write("autogen", $"Не удалось прочитать список сохранённых стратегий · {ex.Message}");
        }

        return cache;
    }
}
