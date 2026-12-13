using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Text;
using System.Windows;
using NetFix.Services;

namespace NetFix;

public partial class MainWindow
{
    private const int ReportLogLines = 600;
    private bool _reportRunning;

    private async void SupportReportBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_reportRunning) return;
        _reportRunning = true;
        try
        {
            AppendLog("Собираю отчёт для поддержки…", "info");
            string text = await BuildSupportReportAsync();
            string file = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                $"NetFix_отчёт_{DateTime.Now:yyyy-MM-dd_HH-mm}.txt");
            await File.WriteAllTextAsync(file, text, new UTF8Encoding(true));
            try { Process.Start(new ProcessStartInfo("explorer.exe", $"/select,\"{file}\"") { UseShellExecute = true })?.Dispose(); }
            catch (Exception ex) { ServiceDebugLog.Write("report", $"Не открылся проводник: {ex.Message}"); }
            AppendLog("Отчёт сохранён на рабочем столе.", "ok");
            ShowNotification("Отчёт готов", "Файл лежит на рабочем столе. Отправьте его в поддержку: в нём версии, настройки и последние строки журнала.", isError: false);
        }
        catch (Exception ex)
        {
            AppendLog($"Не удалось собрать отчёт: {ex.Message}", "error");
            ShowNotification("Отчёт не собран", ex.Message, isError: true);
        }
        finally
        {
            _reportRunning = false;
        }
    }

    private async Task<string> BuildSupportReportAsync()
    {
        var sb = new StringBuilder();
        string zapretDir = Path.GetDirectoryName(_settings.ZapretPath) ?? "";
        var status = DiagnosticsEngine.CheckAppStatus();
        var cache = ZapretConfigService.LoadCache();

        sb.AppendLine($"Nespamfix {AppVersion.Display}");
        sb.AppendLine($"Дата: {DateTime.Now:yyyy-MM-dd HH:mm:ss}");
        sb.AppendLine($"Windows: {System.Runtime.InteropServices.RuntimeInformation.OSDescription}");
        sb.AppendLine();
        sb.AppendLine("== Компоненты ==");
        sb.AppendLine($"Zapret: {ReadVersion(Path.Combine(zapretDir, "version.txt"))}, ветка {_settings.ZapretGeneration}, {(status.ZapretRunning ? "запущен" : "не запущен")}");
        sb.AppendLine($"TgWsProxy: {ReadVersion(Path.Combine(zapretDir, "tgwsproxy_version.txt"))}, {(status.TgWsProxyRunning ? "запущен" : "не запущен")}");
        sb.AppendLine($"Стратегия: {(string.IsNullOrEmpty(cache?.CurrentConfig) ? "не выбрана" : cache.CurrentConfig)}");
        sb.AppendLine($"Проверенных стратегий: {cache?.ValidConfigs.Count ?? 0} рабочих, {cache?.PartialConfigs.Count ?? 0} частично");
        sb.AppendLine();
        sb.AppendLine("== Настройки ==");
        sb.AppendLine($"Режим: {_settings.Mode}; Zapret: {_settings.EnableZapret}; TgWsProxy: {_settings.EnableTgWsProxy}");
        sb.AppendLine($"Автопочинка: {_settings.AutoRepair}; макс. производительность: {_settings.MaxPerformance}; экономия видеокарты: {_settings.PerformanceMode}");
        sb.AppendLine($"Моды: стратегии {_settings.ActiveStrategyMods.Count}, списки {_settings.ActiveListMods.Count}, hosts {_settings.ActiveHostsMods.Count}");
        sb.AppendLine($"Схема: при включении {_settings.PostStartActions.Count}, при выключении {_settings.PostStopActions.Count}, по запуску программ {_settings.AutoStartPrograms.Count}");
        sb.AppendLine();
        sb.AppendLine("== Steam ==");
        if (ZapretPaths.IsInsideV2(zapretDir))
        {
            sb.AppendLine($"В настройках выбран режим «{SteamRules.Label(SteamRules.GetMode(zapretDir))}»");
            var registered = ZapretServiceController.RegisteredSteamMode();
            sb.AppendLine(registered.HasValue
                ? $"В команде службы Zapret 2 — «{SteamRules.Label(registered.Value)}»"
                : "Не удалось определить режим службы Zapret 2");
        }
        var config = cache?.GetSelectableConfigs().FirstOrDefault(c => c.Name == cache.CurrentConfig);
        if (config?.SteamRulesTested is string mode)
        {
            sb.AppendLine($"Сохранённая проверка выбранной стратегии, режим «{mode}»");
            foreach (var test in config.Tests.Values.Where(t => t.TransferOk.HasValue))
                sb.AppendLine($"{test.ServiceName} — {(test.IsSuccess ? "OK" : "ошибка")}, {test.TransferDetails}");
        }
        sb.AppendLine("Загрузка изображений при создании отчёта, текущая сеть");
        foreach (var line in await CheckSteamImagesAsync()) sb.AppendLine(line);
        sb.AppendLine();
        sb.AppendLine("== Сайты ==");
        foreach (var result in await SiteProbe.ProbeAllAsync(SiteProbe.All))
            sb.AppendLine($"{result.Site.Name}: {(result.Ok ? $"открывается, {result.Milliseconds} мс" : $"не открывается ({result.Error})")}");
        sb.AppendLine();
        sb.AppendLine($"== Журнал служб (последние {ReportLogLines} строк) ==");
        sb.AppendLine(ReadLogTail(ServiceDebugLog.LogPath, ReportLogLines));

        return Anonymize(sb.ToString());
    }

    private static async Task<string[]> CheckSteamImagesAsync()
    {
        const string cover = "/store_item_assets/steam/apps/292030/header.jpg";
        const string library = "/store_item_assets/steam/apps/292030/library_600x900.jpg";
        var urls = new[]
        {
            "https://shared.akamai.steamstatic.com" + cover,
            "https://shared.fastly.steamstatic.com" + cover,
            "https://shared.akamai.steamstatic.com" + library,
            "https://cdn.akamai.steamstatic.com/steam/apps/292030/library_600x900.jpg",
            "https://avatars.akamai.steamstatic.com/fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb_full.jpg"
        };
        var pinned = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        bool readHosts = false;
        try
        {
            foreach (var row in File.ReadLines(ZapretOptionsService.GetSystemHostsPath()))
            {
                var fields = row.Split('#')[0].Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
                if (fields.Length > 1 && System.Net.IPAddress.TryParse(fields[0], out _))
                    foreach (var host in fields.Skip(1)) pinned.Add(host.TrimEnd('.'));
            }
            readHosts = true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }

        using var client = new HttpClient(new SocketsHttpHandler
        {
            AllowAutoRedirect = false, UseCookies = false, UseProxy = false, ConnectTimeout = TimeSpan.FromSeconds(5)
        }) { Timeout = TimeSpan.FromSeconds(8), MaxResponseContentBufferSize = 512 * 1024 };
        return await Task.WhenAll(urls.Select(async url =>
        {
            var uri = new Uri(url);
            string source = !readHosts ? "hosts не проверен" : pinned.Contains(uri.Host) ? "есть в hosts" : "нет в hosts";
            bool avatar = uri.Host.StartsWith("avatars.", StringComparison.OrdinalIgnoreCase);
            string kind = avatar ? "Аватар" : url.EndsWith(cover, StringComparison.Ordinal) ? "Магазин" : "Библиотека";
            string prefix = $"{kind} · {uri.Host} ({source})";
            var sw = Stopwatch.StartNew();
            try
            {
                using var response = await client.GetAsync(uri);
                var body = await response.Content.ReadAsByteArrayAsync();
                bool image = response.StatusCode == System.Net.HttpStatusCode.OK &&
                    response.Content.Headers.ContentType?.MediaType?.StartsWith("image/", StringComparison.OrdinalIgnoreCase) == true &&
                    body.Length > (avatar ? 512 : 20480);
                return $"{prefix} — {(image ? "OK" : "ошибка")}, HTTP {(int)response.StatusCode}, {body.Length} Б, {sw.ElapsedMilliseconds} мс";
            }
            catch (OperationCanceledException) { return $"{prefix} — тайм-аут, {sw.ElapsedMilliseconds} мс"; }
            catch (HttpRequestException ex) { return $"{prefix} — {ex.HttpRequestError}, {sw.ElapsedMilliseconds} мс"; }
        }));
    }

    private static string ReadVersion(string path)
    {
        try { return File.Exists(path) ? File.ReadAllText(path).Trim() : "не установлен"; }
        catch (Exception ex) { return $"не прочитана ({ex.Message})"; }
    }

    private static string ReadLogTail(string path, int lines)
    {
        try
        {
            if (!File.Exists(path)) return "(журнала нет)";
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
            using var reader = new StreamReader(stream);
            var queue = new Queue<string>(lines);
            string? line;
            while ((line = reader.ReadLine()) is not null)
            {
                if (queue.Count == lines) queue.Dequeue();
                queue.Enqueue(line);
            }
            return string.Join(Environment.NewLine, queue);
        }
        catch (Exception ex)
        {
            return $"(журнал не прочитан: {ex.Message})";
        }
    }

    private static string Anonymize(string text) =>
        string.IsNullOrWhiteSpace(Environment.UserName)
            ? text
            : text.Replace(Environment.UserName, "user", StringComparison.OrdinalIgnoreCase);
}
