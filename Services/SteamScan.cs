using System.IO;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using NetFix.Models;

namespace NetFix.Services;

// Keep the checks inside the lifetime of the strategy being measured. The upstream
// script and targets stay untouched. Both scan modes use the same per-run copy.
internal sealed class SteamScan : IDisposable
{
    internal string Script { get; }
    private static readonly Dictionary<string, string> Labels = new()
    {
        ["Store"] = "Магазин", ["Community"] = "Сообщество", ["API"] = "Web API",
        ["Akamai"] = "Обложки Akamai", ["Fastly"] = "Обложки Fastly", ["Avatars"] = "Аватары",
        ["CloudS3"] = "Cloud · Amazon", ["CloudGoogle"] = "Cloud · Google",
        ["CloudAzure"] = "Cloud · Azure", ["S3Transfer"] = "S3 · загрузка 64 КБ"
    };
    public static int Count => Labels.Count;

    private SteamScan(string script) => Script = script;

    internal static async Task<SteamScan> PrepareAsync(string original, string root, SteamMode mode, Action<string>? progress)
    {
        string source = await File.ReadAllTextAsync(original);
        using var resource = typeof(SteamScan).Assembly.GetManifestResourceStream("NetFix.SteamChecks.ps1")
            ?? throw new InvalidDataException("Не найден модуль проверки Steam.");
        using var reader = new StreamReader(resource);
        string probes = await reader.ReadToEndAsync();
        const string hook = "$targetResults = @()";
        if (source.Split(hook).Length != 2 || source.IndexOf(hook, StringComparison.Ordinal) < source.IndexOf("Wait-WinwsReady", StringComparison.Ordinal))
            throw new InvalidDataException("Неподдерживаемая версия скрипта проверки Zapret. Обновите компонент.");
        source = source.Replace(hook, probes + "\r\n" + hook);
        if (mode != SteamMode.Off)
        {
            // Let the same parser as the service expand game/YouTube settings and Steam profiles.
            // JSON remains data. Never execute BAT text or a file name as a PowerShell command.
            var map = new Dictionary<string, string>();
            foreach (string file in Directory.EnumerateFiles(root, "*.bat"))
            {
                string name = Path.GetFileName(file);
                if (name.StartsWith("service", StringComparison.OrdinalIgnoreCase) ||
                    File.GetAttributes(file).HasFlag(FileAttributes.ReparsePoint)) continue;
                try
                {
                    var args = await ZapretConfigService.ParseConfigArgsV2Async(file, root, quoteForService: false, steamTest: mode);
                    if (args.Length != 0) map[name] = args;
                }
                catch (InvalidDataException ex) { ServiceDebugLog.Write("steam", $"{name}: {ex.Message}"); }
            }

            var launch = new Regex(@"(?m)^[ \t]*\$proc = Start-Process -FilePath ""cmd\.exe"" [^\r\n]*\$file\.FullName[^\r\n]*");
            if (launch.Matches(source).Count != 1)
                throw new InvalidDataException("Скрипт Zapret не поддерживает проверку с включённым Steam.");
            source = launch.Replace(source, _ => """
                    $proc = $null
                    $nfArgs = $nfProfiles.PSObject.Properties[$file.Name].Value
                    if ($nfArgs) {
                        $nfBin = Join-Path $rootDir 'bin'
                        $proc = Start-Process -FilePath (Join-Path $nfBin 'winws2.exe') -ArgumentList $nfArgs -WorkingDirectory $nfBin -PassThru -WindowStyle Hidden
                    }
                """);
            source = "$nfProfiles = ConvertFrom-Json '" + JsonSerializer.Serialize(map) + "'\r\n" + source;
        }
        source = source.Replace("$steamChecks = @(", $"Write-Host '[STEAM-MODE] {mode}'\r\n$steamChecks = @(");
        progress?.Invoke($"Steam · {SteamRules.Label(mode)}. Проверяем серверы и передачу 64 КБ. Сохранения не читаем.");
        string path = Path.Combine(Path.GetDirectoryName(original)!, $"nf-scan-{Guid.NewGuid():N}.ps1");
        var copy = new SteamScan(path);
        try
        {
            await using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
            await using var writer = new StreamWriter(file, new UTF8Encoding(true));
            await writer.WriteAsync(source);
            return copy;
        }
        catch { copy.Dispose(); throw; }
    }

    internal static bool Record(string line, ZapretConfig config, Action<string>? progress)
    {
        if (line.StartsWith("[STEAM-MODE] ", StringComparison.Ordinal) && Enum.TryParse<SteamMode>(line[13..], out var mode))
        {
            config.SteamRulesTested = SteamRules.Label(mode);
            return true;
        }
        if (!line.StartsWith("[STEAM] ", StringComparison.Ordinal)) return false;
        string[] fields = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (fields.Length != 7 || !Labels.TryGetValue(fields[1], out var label)) return true;
        string key = "Steam" + fields[1];
        bool ok = fields[2] == "OK";
        string info = $"HTTP {fields[3]} · {fields[4]} Б · {fields[5]} с";
        if (fields[6] != "0") info += " · curl " + fields[6];
        var result = new ServiceTestResult { ServiceName = "Steam · " + label, HttpStatus = fields[3],
            TransferOk = ok, TransferDetails = info };
        if (config.Tests.TryAdd(key, result))
        {
            if (ok) config.SuccessCount++; else config.ErrorCount++;
            progress?.Invoke($"   {(ok ? "🟢" : "🔴")} {result.ServiceName}: {(ok ? "РАБОТАЕТ" : "НЕ РАБОТАЕТ")} | {info}");
        }
        return true;
    }

    internal static void Complete(ZapretConfig config)
    {
        if (config.Tests.Count == 0) return;
        foreach (var (id, label) in Labels)
            if (config.Tests.TryAdd("Steam" + id, new ServiceTestResult { ServiceName = "Steam · " + label,
                    TransferOk = false, TransferDetails = "Нет результата" })) config.ErrorCount++;
    }

    public void Dispose()
    {
        try { File.Delete(Script); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        { ServiceDebugLog.Write("steam", $"Не удалось удалить копию скрипта: {ex.Message}"); }
    }
}
