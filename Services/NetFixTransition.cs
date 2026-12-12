using System.IO;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Nodes;
using NetFix.Models;

namespace NetFix.Services;

internal static class NetFixTransition
{
    private static readonly string Source = Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "NetFix");
    private static readonly string[] Preferences = ["theme", "performanceMode", "maxPerformance",
        "uiSoundsEnabled", "uiSoundsVolume", "showActivityFeed", "showAdvancedSettings",
        "rememberWindowSize", "showLongCheckDialog", "startMinimizedToTray", "discordRpcEnabled"];

    // Setup uses the same checks as a normal start. Each change requires its own selection.
    internal static async Task<int> RunAsync(string[] args)
    {
        try
        {
            using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(45));
            var state = await ExternalZapretRepair.DetectAsync(timeout.Token).ConfigureAwait(false);
            if (args is ["--netfix-check"])
            {
                bool profile = File.Exists(Path.Combine(Source, "settings.json")) ||
                    new[] { 1, 2 }.Any(g => File.Exists(Path.Combine(Source, ZapretPaths.ConfigCacheFileName(g))));
                return (profile ? 1 : 0) | (state.HasNetFix || state.HasZapret ? 2 : 0) |
                    (state.LegacyCommand != null ? 4 : 0);
            }
            if (args is not ["--netfix-transition", var selection] || !int.TryParse(selection, out int flags) ||
                flags is < 1 or > 7) return 16;
            if ((flags & 2) != 0 && (state.HasNetFix || state.HasZapret))
            {
                var error = await ExternalZapretRepair.StopAsync(state, state.HasNetFix, timeout.Token).ConfigureAwait(false);
                if (error != null) throw new IOException(error);
            }
            if ((flags & 4) != 0 && state.LegacyCommand is { } command)
            {
                var error = await ZapretServiceController.RemoveLegacyServiceAsync(timeout.Token, command).ConfigureAwait(false);
                if (error != null) throw new IOException(error);
            }
            if ((flags & 1) != 0)
            {
                Directory.CreateDirectory(ForkIdentity.DataRoot);
                ImportPreferences();
                foreach (int generation in new[] { 1, 2 }) ImportScores(generation);
            }
            return 0;
        }
        catch (Exception ex)
        {
            ServiceDebugLog.Write("setup", $"Переход с NetFix: {ex.Message}");
            return 16;
        }
    }

    private static void ImportPreferences()
    {
        string source = Path.Combine(Source, "settings.json");
        string target = Path.Combine(ForkIdentity.DataRoot, "settings.json");
        if (!File.Exists(source) || File.Exists(target) || File.Exists(target + ".bak")) return;
        var settings = JsonNode.Parse(File.ReadAllText(source))?.AsObject() ?? throw new JsonException();
        var result = new JsonObject();
        foreach (string key in Preferences)
        {
            if (settings[key] is not JsonValue value) continue;
            bool valid = key switch
            {
                "theme" => value.TryGetValue<string>(out var theme) && theme is "Dark" or "Light" or "System",
                "uiSoundsVolume" => value.TryGetValue<double>(out var volume) && volume is >= 0 and <= 1,
                _ => value.TryGetValue<bool>(out _)
            };
            if (valid) result[key] = value.DeepClone();
        }
        if (result.Count > 0) WriteNew(target, result.ToJsonString());
    }

    private static void ImportScores(int generation)
    {
        string name = ZapretPaths.ConfigCacheFileName(generation);
        string source = Path.Combine(Source, name);
        string target = Path.Combine(ForkIdentity.DataRoot, name);
        if (!File.Exists(source) || File.Exists(target)) return;
        var cache = JsonSerializer.Deserialize<ZapretConfigCache>(File.ReadAllText(source)) ?? throw new JsonException();
        using var stream = ReserveComponentProvider.GetZapretStream(generation);
        if (stream == null) return;
        using var zip = new ZipArchive(stream);
        var stock = zip.Entries.Where(e => e.Name.StartsWith("general", StringComparison.OrdinalIgnoreCase) &&
            e.Name.EndsWith(".bat", StringComparison.OrdinalIgnoreCase)).ToDictionary(e => e.Name, StringComparer.OrdinalIgnoreCase);
        var accepted = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        bool installedGeneration = ZapretPaths.IsInstalled(generation);
        bool Compatible(ZapretConfig? config)
        {
            if (config == null || config.IsGenerated || config.IsFromMod || config.Tests == null ||
                config.Tests.Values.Any(v => v == null) || string.IsNullOrEmpty(config.Name) ||
                !stock.TryGetValue(config.Name, out var entry)) return false;
            string local = Path.Combine(ZapretPaths.RootFor(generation), entry.Name);
            if (installedGeneration && !File.Exists(local)) return false;
            if (File.Exists(local))
            {
                using var installed = File.OpenRead(local);
                using var bundled = entry.Open();
                if (!SHA256.HashData(installed).SequenceEqual(SHA256.HashData(bundled))) return false;
            }
            config.Name = entry.Name;
            return accepted.Add(entry.Name);
        }
        cache.ValidConfigs = (cache.ValidConfigs ?? []).Where(Compatible).ToList();
        cache.PartialConfigs = (cache.PartialConfigs ?? []).Where(Compatible).ToList();
        cache.FavoriteConfigs = cache.FavoriteConfigs.Where(accepted.Contains).ToList();
        if (!accepted.Contains(cache.CurrentConfig)) cache.CurrentConfig = "";
        if (cache.HasAnyConfigs) WriteNew(target, JsonSerializer.Serialize(cache));
        ServiceDebugLog.Write("setup", $"Zapret {generation}: перенесено результатов NetFix — {accepted.Count}.");
    }

    private static void WriteNew(string path, string json)
    {
        string temp = $"{path}.{Guid.NewGuid():N}.tmp";
        try
        {
            File.WriteAllText(temp, json);
            File.Move(temp, path);
        }
        finally { File.Delete(temp); }
    }
}
