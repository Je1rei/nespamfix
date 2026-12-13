using System.Diagnostics;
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

    internal static bool Includes(SteamMode mode, string key) => mode switch
    {
        SteamMode.Media => key is "SteamAkamai" or "SteamFastly" or "SteamAvatars",
        SteamMode.Cloud => key is "SteamCloudS3" or "SteamCloudGoogle" or "SteamCloudAzure" or "SteamS3Transfer",
        SteamMode.All => true,
        _ => false
    };

    internal static bool ShowProgress(string line, SteamMode mode)
    {
        foreach (var (id, label) in Labels)
            if (line.Contains("Steam · " + label + ":", StringComparison.Ordinal)) return Includes(mode, "Steam" + id);
        return true;
    }

    internal static string[] KeysFor(SteamMode mode) =>
        Labels.Keys.Select(id => "Steam" + id).Where(key => Includes(mode, key)).ToArray();

    internal static int CountFor(SteamMode mode) => Labels.Keys.Count(id => Includes(mode, "Steam" + id));

    // Do not rank legacy, incomplete or untested configs as if they passed the current suite.
    internal static int Score(ZapretConfig config, SteamMode mode)
    {
        if (mode == SteamMode.Off) return -1;
        if (config.Tests.Count == 0 && config.ConfirmedSteamKeys.Length != 0)
            return KeysFor(mode).All(k => config.ConfirmedSteamKeys.Contains(k)) ? CountFor(mode) : -1;
        int ok = 0;
        foreach (var id in Labels.Keys)
        {
            if (!Includes(mode, "Steam" + id)) continue;
            if (!config.Tests.TryGetValue("Steam" + id, out var test) || test.TransferOk is null) return -1;
            if (test.TransferOk.Value) ok++;
        }
        return ok;
    }

    private SteamScan(string script) => Script = script;

    private static async Task<string> ProbeSourceAsync()
    {
        using var resource = typeof(SteamScan).Assembly.GetManifestResourceStream("NetFix.SteamChecks.ps1")
            ?? throw new InvalidDataException("Не найден модуль проверки Steam.");
        using var reader = new StreamReader(resource);
        return await reader.ReadToEndAsync();
    }

    // Use the scanner's exact response checks, including Content-Range and the downloaded body size.
    internal static async Task<List<ExperimentalStrategyScan.Check>> ProbeAsync(SteamMode mode, string context,
        CancellationToken token, Action<string> log)
    {
        if (mode == SteamMode.Off) return [];
        var ids = Labels.Keys.Where(id => Includes(mode, "Steam" + id)).ToArray();
        var source = (await ProbeSourceAsync()).Replace("$pendingSteam = $steamChecks",
            "$pendingSteam = @($steamChecks | Where-Object { $_[0] -in '" + string.Join("','", ids) + "' })");
        var start = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
        {
            UseShellExecute = false, CreateNoWindow = true, RedirectStandardOutput = true, RedirectStandardError = true
        };
        start.ArgumentList.Add("-NoProfile");
        start.ArgumentList.Add("-NonInteractive");
        start.ArgumentList.Add("-Command");
        start.ArgumentList.Add(source);
        using var process = Process.Start(start) ?? throw new InvalidOperationException("Не запустилась проверка Steam.");
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(24));
        var output = process.StandardOutput.ReadToEndAsync(timeout.Token);
        var errors = process.StandardError.ReadToEndAsync(timeout.Token);
        var config = new ZapretConfig();
        var elapsed = new Dictionary<string, double>();
        try
        {
            await process.WaitForExitAsync(timeout.Token).ConfigureAwait(false);
            if (process.ExitCode == 0)
                foreach (string line in (await output).Split(new[] { '\r', '\n' }, StringSplitOptions.RemoveEmptyEntries))
                {
                    if (!line.StartsWith("[STEAM", StringComparison.Ordinal)) continue;
                    log($"{context} · {line}");
                    if (!Record(line, config, null) || !line.StartsWith("[STEAM] ")) continue;
                    var fields = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                    if (fields.Length == 9 && double.TryParse(fields[5], System.Globalization.CultureInfo.InvariantCulture, out var seconds))
                        elapsed[fields[1]] = seconds * 1000;
                }
            if ((await errors).Length > 0 || process.ExitCode != 0) log($"{context} · PowerShell Steam · код {process.ExitCode}");
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            log($"{context} · истекло время проверки Steam");
        }
        finally
        {
            if (!process.HasExited)
            {
                try { process.Kill(entireProcessTree: true); }
                catch (InvalidOperationException) when (process.HasExited) { }
                await process.WaitForExitAsync(CancellationToken.None).ConfigureAwait(false);
            }
        }
        token.ThrowIfCancellationRequested();
        return ids.Select(id =>
        {
            config.Tests.TryGetValue("Steam" + id, out var test);
            return new ExperimentalStrategyScan.Check("Steam · " + Labels[id], 1, test?.TransferOk == true,
                elapsed.TryGetValue(id, out var ms) ? ms : null, test?.TransferDetails ?? "Нет результата", id);
        }).ToList();
    }

    internal static async Task<SteamScan> PrepareAsync(string original, string root, SteamMode mode, Action<string>? progress)
    {
        string source = await File.ReadAllTextAsync(original);
        string probes = await ProbeSourceAsync();
        // Wait until the upstream runspace pool has drained to avoid 26 concurrent targets.
        const string hook = "$targetLookup = @{}";
        if (source.Split(hook).Length != 2 || source.IndexOf(hook, StringComparison.Ordinal) < source.IndexOf("Wait-WinwsReady", StringComparison.Ordinal))
            throw new InvalidDataException("Неподдерживаемая версия скрипта проверки Zapret. Обновите компонент.");
        source = source.Replace(hook, probes + "\r\n" + hook);
        // A generated BAT can have standalone Steam profiles even after the user disables Steam.
        if (mode != SteamMode.Off || (ZapretPaths.IsInsideV2(root) &&
            Directory.EnumerateFiles(root, "auto-generated-*-steam-*.bat").Any()))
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
                    if (args.Length != 0) map[name] = ZapretVpnCaptureFilter.Restrict(args, Path.Combine(root, "bin"));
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
        if (fields.Length is not (7 or 9) || !Labels.TryGetValue(fields[1], out var label)) return true;
        string key = "Steam" + fields[1];
        bool ok = fields[2] == "OK";
        string info = $"HTTP {fields[3]} · {fields[4]} Б · {fields[5]} с";
        if (fields[6] != "0") info += " · curl " + fields[6];
        if (fields.Length == 9)
        {
            if (fields[7] == "2") info += " · повтор";
            if (!ok) info += fields[8] switch
            {
                "connect" => " · нет соединения",
                "tls" => " · сбой TLS",
                "http" when fields[6] == "28" => " · тайм-аут передачи",
                "http" => " · ответ сервера",
                _ => " · запуск проверки"
            };
        }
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
