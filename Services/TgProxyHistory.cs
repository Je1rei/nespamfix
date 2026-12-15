using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace NetFix.Services;

internal sealed record TgProxyTransfer(long Bytes, double Seconds, int Dc)
{
    internal double Rate => Bytes / (double)TgProxyMeter.MiB / Seconds;
    internal double DisplayRate => Math.Round(Rate, 2);
    internal string Speed => FormattableString.Invariant($"{DisplayRate:F2} МБ/с");
    internal string Summary => $"{Speed} · 32 МБ за {Seconds:F2} с · DC{Dc}";
    internal bool Valid => Bytes == TgProxyMeter.Target && Seconds is >= 0.2 and <= TgProxyMeter.LimitSeconds && Dc is > 0 and <= 999;
}

internal sealed record TgProxyRun(DateTimeOffset At, TgProxyScore[] Scores);
internal sealed record TgProxySample(DateTimeOffset At, TgProxyTransfer Transfer);

internal sealed class TgProxyHistory
{
    public Dictionary<string, TgProxyRun> Runs { get; set; } = new();
    public Dictionary<string, TgProxySample> FileLoads { get; set; } = new();

    private static string Digest(string value) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(value)));

    // Do not store credentials, host names, IPs, log lines or the configuration itself.
    internal static string RouteKey(JsonObject config)
    {
        JsonObject route = new();
        foreach (var (key, value) in config.OrderBy(p => p.Key, StringComparer.Ordinal))
        {
            if (key is "secret" or "language" or "appearance" or "verbose" or "check_updates" or "autostart" or "log_max_mb") continue;
            route[key] = key == "dc_ip" && TgProxyConfig.TextList(value)
                ? JsonSerializer.SerializeToNode(TgProxyConfig.List(value).Order(StringComparer.Ordinal).ToArray())
                : value?.DeepClone();
        }
        return Digest(route.ToJsonString());
    }

    internal static string RunKey(JsonObject config, List<TgProxyPreset> presets) =>
        Digest(string.Join("|", presets.Select(p => RouteKey(p.Apply(config)))));

    internal static TgProxyHistory Read(string path)
    {
        try
        {
            if (File.Exists(path) && new FileInfo(path).Length < 1_048_576 &&
                JsonSerializer.Deserialize<TgProxyHistory>(File.ReadAllBytes(path)) is { Runs: not null, FileLoads: not null } history)
            {
                history.Runs = history.Runs.Where(p => p.Value is { Scores.Length: > 0 } &&
                    p.Value.Scores.All(s => s is { Total: > 0, Passed: >= 0, Milliseconds: >= 0, Missing: not null } && s.Passed <= s.Total))
                    .ToDictionary();
                history.FileLoads = history.FileLoads.Where(p => p.Value is { Transfer.Valid: true }).ToDictionary();
                return history;
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException) { }
        return new();
    }

    internal bool Save(string path)
    {
        string temp = path + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            Runs = Runs.OrderByDescending(p => p.Value.At).Take(12).ToDictionary();
            FileLoads = FileLoads.OrderByDescending(p => p.Value.At).Take(48).ToDictionary();
            Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(path))!);
            File.WriteAllBytes(temp, JsonSerializer.SerializeToUtf8Bytes(this));
            File.Move(temp, path, true);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { return false; }
        finally
        {
            try { if (File.Exists(temp)) File.Delete(temp); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }
    }
}
