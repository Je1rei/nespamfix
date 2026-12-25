using System.IO;
using System.Text.Json;

namespace NetFix.Services;

// Store display data only. The live context includes the service command and network identity.
internal sealed record DiagnosticEntry(DateTimeOffset Time, bool Quick, string Strategy, int Seconds,
    bool Tuning, int Gained, DiagnosticEntry.Row[] Rows)
{
    // Keep only the keys that passed before applying the winner, never its launch context.
    public string[]? PassedBefore { get; init; }
    public string? UnchangedReason { get; init; }
    public string[]? Trials { get; init; }
    internal bool Applied => Tuning && (PassedBefore != null || Gained > 0);

    internal sealed record Row(string Key, string Group, string Label, string Host, bool Ok, string Detail,
        bool Measured, bool Retryable)
    {
        public bool Unstable { get; init; }
        public bool? FirstOk { get; init; }
        internal bool Mixed => Unstable || (!Ok && Detail == "Нестабильно · 1 из 2 соединений");
        internal bool Optional => ServerResult.IsOptional(Host);
    }

    internal static DiagnosticEntry Capture(ServerReport report, string strategy, TimeSpan duration, bool tuning, int gained) =>
        new(DateTimeOffset.Now, report.Quick, strategy, (int)Math.Ceiling(duration.TotalSeconds), tuning, gained,
            report.Results.Select(r => new Row(r.Key, r.Group, r.Label, r.Host, r.Ok, r.Detail, r.Measured, r.Retryable)
                { Unstable = r.Unstable, FirstOk = r.FirstOk }).ToArray());

    internal ServerReport ForViewing() => new(Rows.Select(r =>
        new ServerResult(r.Key, r.Group, r.Label, r.Host, r.Ok, r.Detail)
        { Measured = r.Measured, Retryable = r.Retryable && !r.Mixed, Unstable = r.Mixed, FirstOk = r.FirstOk }).ToArray(), "", Time) { Quick = Quick };

    private int MainGain => PassedBefore == null ? Gained :
        Rows.Count(r => !r.Optional && r.Ok) - Rows.Count(r => !r.Optional && PassedBefore.Contains(r.Key));
    private string Kind => !Tuning ? Quick ? "Быстрая" : "Полная" :
        Applied ? $"Подбор ({MainGain:+0;−0;0})" : "Без изменений";
    public string Title => $"{Time.LocalDateTime:dd.MM.yyyy  HH:mm:ss}   ·   {Kind}";
    public string Subtitle => $"{TimeSpan.FromSeconds(Seconds):mm\\:ss}   ·   " +
        (Rows.Count(r => r.Mixed && !r.Optional) is > 0 and var count ? $"Нестабильно {count}   ·   " : "") + Strategy;
    public string Score => $"{Rows.Count(r => !r.Optional && r.Measured && r.Ok)} из {Rows.Count(r => !r.Optional)}";
    public bool Passed => Rows.All(r => r.Optional || r.Measured && r.Ok);

    internal bool Valid => Time != default && Strategy is { Length: <= 260 } && Seconds is >= 0 and <= 86400 &&
        Rows is { Length: > 0 and <= 512 } && Rows.All(r => r is { Key: not null, Group: not null,
            Label: not null, Host: not null, Detail: not null }) && Rows.Select(r => r.Key).Distinct().Count() == Rows.Length;
}

internal sealed class DiagnosticHistory(string path)
{
    internal const int Limit = 20;
    private static readonly JsonSerializerOptions Options = new() { IgnoreReadOnlyProperties = true };

    internal DiagnosticEntry[] Load()
    {
        try
        {
            if (!File.Exists(path) || new FileInfo(path).Length > 4 * 1024 * 1024) return [];
            using var file = File.OpenRead(path);
            return (JsonSerializer.Deserialize<DiagnosticEntry[]>(file, Options) ?? [])
                .Where(e => e is { Valid: true }).Take(Limit).ToArray();
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            ServiceDebugLog.Write("diagnostics", $"Чтение истории: {ex.GetType().Name}");
            return [];
        }
    }

    internal bool Save(DiagnosticEntry[] entries)
    {
        var temp = $"{path}.{Guid.NewGuid():N}.tmp";
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            using (var file = File.Create(temp))
                JsonSerializer.Serialize(file, entries.Take(Limit).ToArray(), Options);
            File.Move(temp, path, overwrite: true);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException)
        {
            ServiceDebugLog.Write("diagnostics", $"Запись истории: {ex.GetType().Name}");
            return false;
        }
        finally
        {
            try { File.Delete(temp); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }
    }
}
