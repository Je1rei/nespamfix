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
    internal bool ExactSelection { get; private init; }
    private const string Store = "Магазин и сервисы";
    private const string Library = "Обложки и библиотека";
    private const string Activity = "Активность друзей";
    private const string Community = "Сообщество и новости";
    private const string Workshop = "Мастерская";
    private const string Cloud = "Облако и сохранения";
    private const string shared = "/store_item_assets/steam/apps/292030/";
    private const string logo = "/steamcommunity/public/images/apps/730/d0595ff02f5c79fd19b06f4d6165c3fda2372820.jpg";
    private const string thumbnail = "/ugc/10717790759958244173/E2867C7935BD5BE9E869A30D247FA72B91E439BA/" +
        "?ima=fit&impolicy=Letterbox&imcolor=%23000000&imw=320&imh=180&letterbox=false";

    private sealed record Probe(string Id, string Group, string Label, string Url, string Kind)
    {
        internal SteamMode Mode => Group switch { Store => SteamMode.All, Cloud => SteamMode.Cloud, _ => SteamMode.Media };
    }

    private static readonly Probe[] Probes =
    [
        new("Store", Store, "Магазин", "store.steampowered.com/about/", "html"),
        new("Community", Store, "Сообщество", "steamcommunity.com/", "html"),
        new("API", Store, "Web API", "api.steampowered.com/ISteamWebAPIUtil/GetServerInfo/v1/", "api"),
        new("Akamai", Library, "Обложки Akamai", "shared.akamai.steamstatic.com" + shared + "header.jpg", "image"),
        new("Fastly", Library, "Обложки Fastly", "shared.fastly.steamstatic.com" + shared + "header.jpg", "image"),
        new("LibraryAkamai", Library, "Библиотека Akamai", "cdn.akamai.steamstatic.com/steam/apps/292030/library_600x900.jpg", "image"),
        new("LibraryFastly", Library, "Библиотека Fastly", "cdn.fastly.steamstatic.com/steam/apps/292030/library_600x900.jpg", "image"),
        new("LibraryCloudflare", Library, "Библиотека Cloudflare", "cdn.cloudflare.steamstatic.com/steam/apps/292030/library_600x900.jpg", "image"),
        new("Capsule", Activity, "Карточка 231×87", "shared.fastly.steamstatic.com" + shared + "capsule_231x87.jpg", "small"),
        new("Mini", Activity, "Карточка 184×69", "cdn.cloudflare.steamstatic.com/steam/apps/730/capsule_184x69.jpg", "small"),
        new("MediaLogo", Activity, "Логотип Media", "media.steampowered.com" + logo, "small"),
        new("CdnLogo", Activity, "Логотип Fastly", "cdn.fastly.steamstatic.com" + logo, "small"),
        new("Icon", Activity, "Значок игры", "steamcdn-a.akamaihd.net/steamcommunity/public/images/apps/730/69f7ebe2735c366c65c0b33dae00e12dc40edbe4.jpg", "small"),
        new("CommunityStyles", Community, "Стили сообщества", SteamRules.CommunityAssets + "/public/shared/css/shared_global.css", "css"),
        new("CommunityScript", Community, "Скрипты сообщества", SteamRules.CommunityAssets + "/public/javascript/prototype-1.7.js", "js"),
        new("Avatars", Community, "Аватары", "avatars.akamai.steamstatic.com/fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb_full.jpg", "small"),
        new("Achievement", Community, "Достижения", "shared.fastly.steamstatic.com/community_assets/images/apps/440/6bcf1a1c0832ffe817a921569d5a47f8bbfb26b1.jpg", "small"),
        new("News", Community, "Новости", "clan.fastly.steamstatic.com/images/3381077/8d881c9e69922ab988c6304052979d16bc920346_400x225.png", "image"),
        new("WorkshopImages", Workshop, "Мастерская Images", "images.steamusercontent.com" + thumbnail, "small"),
        new("WorkshopCdn", Workshop, "Мастерская CDN", "cdn.steamusercontent.com" + thumbnail, "small"),
        new("WorkshopLegacy", Workshop, "Мастерская Akamai", "steamuserimages-a.akamaihd.net" + thumbnail, "small"),
        new("CloudS3", Cloud, "Cloud · Amazon", SteamRules.Cloud + "/", "s3"),
        new("CloudGoogle", Cloud, "Cloud · Google", "steamcloud-eu-ams.storage.googleapis.com/", "google"),
        new("CloudAzure", Cloud, "Cloud · Azure", "steamcloudams2.blob.core.windows.net/", "azure"),
        new("CloudAzureSweden", Cloud, "Cloud · Швеция", SteamRules.Sweden + "/", "azure"),
        new("S3Transfer", Cloud, "AWS · контрольная загрузка 64 КБ", SteamRules.Sample + "/latest/debian_amd64/amazon-ssm-agent.deb", "range")
    ];
    private static readonly Dictionary<string, Probe> Catalog = Probes.ToDictionary(p => p.Id);
    private static IEnumerable<Probe> Selected(SteamMode mode) => Probes.Where(p => mode.HasFlag(p.Mode));
    internal static ServerResult DescribeResult(ExperimentalStrategyScan.Check check)
    {
        var p = Catalog[check.SteamId!];
        var result = new ServerResult(p.Id, p.Group, p.Label, p.Url.Split('/')[0], check.Success, check.Detail) { Measured = check.Measured };
        if (check.SteamFirstFailure is not { } reason) return result;
        var first = result with { Ok = false, Measured = true, Detail = reason };
        return first.Confirm(result);
    }
    internal static IEnumerable<ServerResult> CatalogRows() =>
        Probes.Select(p => new ServerResult(p.Id, p.Group, p.Label, p.Url.Split('/')[0], true, ""));
    internal static bool IsMedia(string? id) => id != null && Catalog.TryGetValue(id, out var item) && item.Mode == SteamMode.Media;
    internal static bool Includes(SteamMode mode, string key) => key.StartsWith("Steam", StringComparison.Ordinal) &&
        Catalog.TryGetValue(key[5..], out var probe) && mode.HasFlag(probe.Mode);
    internal static bool ShowProgress(string line, SteamMode mode) => mode != SteamMode.Off || !line.Contains("Steam · ");
    internal static int GroupCount(SteamMode mode) => Selected(mode).Select(p => p.Group).Distinct().Count();
    internal static string Status(int passed, int total) =>
        passed == total ? "Работает" : passed == 0 ? "Не работает" : "Частично";

    internal static (int Passed, int Total) DisplayCounts(ZapretConfig config)
    {
        int passed = config.SuccessCount, total = config.TotalTests;
        foreach (var group in Groups(config, SteamMode.All))
        {
            total -= group.Tested - 1;
            passed -= group.Ok - (group.Ok == group.Size ? 1 : 0);
        }
        return (passed, total);
    }

    internal static string[] KeysFor(SteamMode mode) => Selected(mode).Select(p => "Steam" + p.Id).ToArray();
    internal static int CountFor(SteamMode mode) => Selected(mode).Count();
    internal static string[] LegacyKeys(SteamMode mode) => KeysFor(mode).Where(k => k is
        "SteamStore" or "SteamCommunity" or "SteamAPI" or "SteamAkamai" or "SteamFastly" or "SteamAvatars" or
        "SteamCloudS3" or "SteamCloudGoogle" or "SteamCloudAzure" or "SteamS3Transfer").ToArray();

    private static IEnumerable<(string Name, int Size, int Tested, int Ok)> Groups(ZapretConfig config, SteamMode mode)
    {
        foreach (var group in Selected(mode).GroupBy(p => p.Group))
        {
            int ok = 0, tested = 0;
            foreach (var probe in group)
            {
                string key = "Steam" + probe.Id;
                if (config.Tests.TryGetValue(key, out var test) && test.TransferOk.HasValue)
                {
                    tested++;
                    if (test.TransferOk.Value) ok++;
                }
                else if (config.Tests.Count == 0 && config.ConfirmedSteamKeys.Contains(key)) { tested++; ok++; }
            }
            if (tested > 0) yield return (group.Key, group.Count(), tested, ok);
        }
    }

    internal static IEnumerable<string> GroupResults(ZapretConfig config, SteamMode mode) =>
        Groups(config, mode).Select(g => $"Steam · {g.Name}: " +
            (g.Tested < g.Size ? "Нужна проверка" : Status(g.Ok, g.Size)));

    internal static int Score(ZapretConfig config, SteamMode mode)
    {
        var groups = Groups(config, mode).ToArray();
        if (mode == SteamMode.Off || groups.Length != GroupCount(mode) || groups.Any(g => g.Size != g.Tested)) return -1;
        return groups.Count(g => g.Ok == g.Size);
    }

    private readonly SteamMode _mode;
    private readonly Action<string>? _progress;
    private SteamScan(string script, SteamMode mode, Action<string>? progress) =>
        (Script, _mode, _progress) = (script, mode, progress);

    private static async Task<string> ProbeSourceAsync(SteamMode mode, IReadOnlySet<string>? keys = null)
    {
        if (mode == SteamMode.Off) return "";
        using var resource = typeof(SteamScan).Assembly.GetManifestResourceStream("NetFix.SteamChecks.ps1")
            ?? throw new InvalidDataException("Не найден модуль проверки Steam.");
        using var reader = new StreamReader(resource);
        var rows = Selected(mode).Where(p => keys == null || keys.Contains(p.Id)).Select(p => $"@('{p.Id}','{p.Url}','{p.Kind}')");
        return "$steamChecks = @(\r\n" + string.Join(",\r\n", rows) + "\r\n)\r\n" + await reader.ReadToEndAsync();
    }

    private static string Describe(string line)
    {
        string[] fields = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        return fields.Length > 1 && Catalog.TryGetValue(fields[1], out var p)
            ? $"{line} · {p.Group} · {p.Label} · https://{p.Url}" : line;
    }

    // Use the scanner's exact response checks, including Content-Range and the downloaded body size.
    internal static async Task<List<ExperimentalStrategyScan.Check>> ProbeAsync(SteamMode mode, string context,
        CancellationToken token, Action<string> log, IReadOnlySet<string>? keys = null, Action<ProbeUpdate>? progress = null)
    {
        if (mode == SteamMode.Off) return [];
        var ids = Selected(mode).Where(p => keys == null || keys.Contains(p.Id)).Select(p => p.Id).ToArray();
        if (ids.Length == 0) return [];
        var source = await ProbeSourceAsync(mode, keys);
        if (progress != null) source = "$reportStarts = $true\r\n" + source;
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
        var errors = process.StandardError.ReadToEndAsync(timeout.Token);
        var config = new ZapretConfig();
        var elapsed = new Dictionary<string, double>();
        var measured = new HashSet<string>();
        var retries = new Dictionary<string, string>(StringComparer.Ordinal);
        ExperimentalStrategyScan.Check ReadCheck(string id)
        {
            config.Tests.TryGetValue("Steam" + id, out var test);
            return new("Steam · " + Catalog[id].Group, 1, test?.TransferOk == true,
                elapsed.TryGetValue(id, out var ms) ? ms : null, test?.TransferDetails ?? "Нет результата", id)
                { Measured = measured.Contains(id), SteamFirstFailure = retries.GetValueOrDefault(id) };
        }
        try
        {
            while (await process.StandardOutput.ReadLineAsync(timeout.Token).ConfigureAwait(false) is { } line)
            {
                if (!line.StartsWith("[STEAM", StringComparison.Ordinal)) continue;
                const string started = "[STEAM-START] ";
                if (line.StartsWith(started, StringComparison.Ordinal))
                {
                    progress?.Invoke(new(line[started.Length..], null));
                    continue;
                }
                log($"{context} · {Describe(line)}");
                if (line.StartsWith("[STEAM-RETRY] ", StringComparison.Ordinal))
                {
                    var retry = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                    if (retry.Length >= 4 && Catalog.ContainsKey(retry[1]))
                    {
                        var reason = retry[2] == "curl=28" ? "Время ожидания истекло" :
                            retry[3] == "stage=tls" ? "Ошибка TLS" : "Нет соединения";
                        retries[retry[1]] = $"{reason} · {retry[2]}";
                        progress?.Invoke(new(retry[1], null) { Rechecking = true });
                    }
                    continue;
                }
                if (!ParseResult(line, config) || !line.StartsWith("[STEAM] ")) continue;
                var fields = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
                if (fields.Length is not (7 or 9) || !Catalog.ContainsKey(fields[1])) continue;
                if (IsMeasured(fields)) measured.Add(fields[1]);
                if (fields.Length == 9 && double.TryParse(fields[5], System.Globalization.CultureInfo.InvariantCulture, out var seconds))
                    elapsed[fields[1]] = seconds * 1000;
                progress?.Invoke(new(fields[1], DescribeResult(ReadCheck(fields[1]))));
            }
            await process.WaitForExitAsync(timeout.Token).ConfigureAwait(false);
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
            var check = ReadCheck(id);
            if (!config.Tests.ContainsKey("Steam" + id))
            {
                log($"{context} · {id} · {Catalog[id].Url} · нет результата");
                progress?.Invoke(new(id, DescribeResult(check)));
            }
            return check;
        }).ToList();
    }

    internal static bool IsMeasured(string[] fields) =>
        fields.Length == 7 || fields.Length == 9 && fields[8] is "connect" or "tls" or "http";

    internal static async Task<SteamScan> PrepareAsync(string original, string root, SteamMode mode, Action<string>? progress, bool single = false)
    {
        string source = await File.ReadAllTextAsync(original);
        // PowerShell and .NET sort punctuation differently (autogen_ vs auto-generated-).
        // Select the real local file by name; never interpolate the name into script text.
        const string select = "$selected = Read-ConfigSelection -allFiles $batFiles";
        bool exact = single && source.Contains(select, StringComparison.Ordinal);
        if (exact)
            source = source.Replace(select, """
                $selected = @($batFiles | Where-Object { $_.Name -eq $env:NESPAMFIX_TEST_CONFIG })
                if ($selected.Count -ne 1) { throw 'Selected configuration is unavailable' }
                """, StringComparison.Ordinal);
        else if (single && StrategyShare.Testing)
            throw new InvalidDataException("Для проверки импорта обновите компонент Zapret.");
        // Windows PowerShell may also match the display name "zapret" of our own service.
        // During import its registration is retained. Only ignore that exact, stopped service.
        if (StrategyShare.Testing)
            source = source.Replace("Get-Service -Name \"zapret\" -ErrorAction SilentlyContinue",
                "Get-Service -Name \"zapret\" -ErrorAction SilentlyContinue | Where-Object { $_.ServiceName -ne 'NespamfixZapret' -or $_.Status -ne 'Stopped' }",
                StringComparison.Ordinal);
        // Run the same bounded Steam queue alongside the stock runspaces. Join it before changing strategy.
        if (mode != SteamMode.Off)
        {
            const string begin = "$targetResults = @()";
            const string end = "$targetLookup = @{}";
            int finish = source.IndexOf(end, StringComparison.Ordinal);
            int start = finish > 0 ? source.LastIndexOf(begin, finish, StringComparison.Ordinal) : -1;
            if (start < source.LastIndexOf("Wait-WinwsReady", StringComparison.Ordinal) || start < 0 ||
                source.Split(end).Length != 2)
                throw new InvalidDataException("Неподдерживаемая версия скрипта проверки Zapret. Обновите компонент.");
            string probes = await ProbeSourceAsync(mode);
            source = source.Insert(finish, """
                try {
                    foreach ($nfLine in $nfSteam.EndInvoke($nfRun)) { Write-Host $nfLine }
                    if ($nfSteam.HadErrors) { Write-Host '[STEAM-ERROR] worker' }
                } finally { $nfSteam.Dispose() }

                """).Insert(start,
                $"Write-Host '[STEAM-MODE] {mode}'\r\n$nfSteam = [powershell]::Create().AddScript(@'\r\n" +
                probes + "\r\n'@\r\n)\r\n$nfRun = $nfSteam.BeginInvoke()\r\n");
        }
        // A generated BAT can have standalone Steam profiles even after the user disables Steam.
        if (mode != SteamMode.Off || (ZapretPaths.IsInsideV2(root) &&
            (Directory.EnumerateFiles(root, "auto-generated-*-steam-*.bat").Any() ||
             Directory.EnumerateFiles(root, "autogen_*.bat").Any())))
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
        if (mode != SteamMode.Off)
            progress?.Invoke($"Steam · {SteamRules.Label(mode)} · групп для проверки: {GroupCount(mode)}.");
        string path = Path.Combine(Path.GetDirectoryName(original)!, $"nf-scan-{Guid.NewGuid():N}.ps1");
        var copy = new SteamScan(path, mode, progress) { ExactSelection = exact };
        try
        {
            await using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
            await using var writer = new StreamWriter(file, new UTF8Encoding(true));
            await writer.WriteAsync(source);
            return copy;
        }
        catch { copy.Dispose(); throw; }
    }

    internal bool Record(string line, ZapretConfig config)
    {
        if (!line.StartsWith("[STEAM", StringComparison.Ordinal)) return false;
        ServiceDebugLog.Write("steam", $"{config.Name} · {Describe(line)}");
        return ParseResult(line, config);
    }

    private static bool ParseResult(string line, ZapretConfig config)
    {
        if (line.StartsWith("[STEAM-MODE] ", StringComparison.Ordinal) && Enum.TryParse<SteamMode>(line[13..], out var mode))
        {
            config.SteamRulesTested = SteamRules.Label(mode);
            return true;
        }
        if (!line.StartsWith("[STEAM] ", StringComparison.Ordinal)) return false;
        string[] fields = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (fields.Length is not (7 or 9) || !Catalog.TryGetValue(fields[1], out var probe)) return true;
        string key = "Steam" + fields[1];
        bool ok = fields[2] == "OK";
        string info = $"HTTP {fields[3]} · {fields[4]} Б · {fields[5]} с";
        if (fields[6] != "0") info += " · curl " + fields[6];
        if (fields.Length == 9)
        {
            if (fields[7] == "2") info += " · повтор";
            if (!ok) info += fields[8] switch
            {
                "deadline" => " · общий тайм-аут",
                "queued" => " · не успели запустить",
                "connect" => " · нет соединения",
                "tls" => " · сбой TLS",
                "http" when fields[6] == "28" => " · тайм-аут передачи",
                "http" => " · ответ сервера",
                _ => " · запуск проверки"
            };
        }
        var result = new ServiceTestResult { ServiceName = "Steam · " + probe.Label, HttpStatus = fields[3],
            TransferOk = ok, TransferDetails = info };
        if (config.Tests.TryAdd(key, result))
        {
            if (ok) config.SuccessCount++; else config.ErrorCount++;
        }
        return true;
    }

    internal void Complete(ZapretConfig config)
    {
        if (config.Tests.Count == 0 || _mode == SteamMode.Off) return;
        config.SteamRulesTested = SteamRules.Label(_mode);
        foreach (var probe in Selected(_mode))
        {
            if (!config.Tests.TryAdd("Steam" + probe.Id, new ServiceTestResult { ServiceName = "Steam · " + probe.Label,
                    TransferOk = false, TransferDetails = "Нет результата" })) continue;
            config.ErrorCount++;
            ServiceDebugLog.Write("steam", $"{config.Name} · {probe.Id} · {probe.Url} · нет результата");
        }
        foreach (var group in Selected(_mode).GroupBy(p => p.Group))
        {
            int ok = group.Count(p => config.Tests["Steam" + p.Id].IsSuccess);
            bool success = ok == group.Count();
            _progress?.Invoke($"   {(success ? "🟢" : "🔴")} Steam · {group.Key} | " +
                (success ? "РАБОТАЕТ" : ok > 0 ? "ЧАСТИЧНО" : "НЕ РАБОТАЕТ"));
        }
    }

    public void Dispose()
    {
        try { File.Delete(Script); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        { ServiceDebugLog.Write("steam", $"Не удалось удалить копию скрипта: {ex.Message}"); }
    }
}
