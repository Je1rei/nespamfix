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

    private void SetReportBusy(bool running)
    {
        _reportRunning = running;
        JournalSaveButton.IsEnabled = JournalSupportButton.IsEnabled = SettingsSupportButton.IsEnabled = !running;
    }

    private async void SupportReportBtn_Click(object sender, RoutedEventArgs e)
    {
        if (_reportRunning) return;
        SetReportBusy(true);
        JournalSupportText.Text = "Собираю отчёт…";
        try
        {
            AppendLog("Собираю отчёт для поддержки…", "info");
            string text = await BuildSupportReportAsync();
            string file = Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                $"Nespamfix_отчёт_{DateTime.Now:yyyy-MM-dd_HH-mm-ss}.txt");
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
            JournalSupportText.Text = "Отчёт для поддержки";
            SetReportBusy(false);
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
        if (EditionBridge.LastImportFailure is { } failure) sb.AppendLine(failure);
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
        await AppendSteamReportAsync(sb, zapretDir, cache);
        sb.AppendLine("== Сайты ==");
        foreach (var result in await SiteProbe.ProbeAllAsync(SiteProbe.All))
            sb.AppendLine($"{result.Site.Name}: {(result.Ok ? $"открывается, {result.Milliseconds} мс" : $"не открывается ({result.Error})")}");
        sb.AppendLine();
        sb.AppendLine($"== Журнал служб (последние {ReportLogLines} строк) ==");
        sb.AppendLine(ReadLogTail(ServiceDebugLog.LogPath, ReportLogLines));

        return Anonymize(sb.ToString());
    }

    private static async Task AppendSteamReportAsync(StringBuilder sb, string zapretDir, NetFix.Models.ZapretConfigCache? cache)
    {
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
        sb.AppendLine("Публичные изображения Steam из Nespamfix. Личную ленту «Активность» не запрашиваем.");
        sb.AppendLine($"Стратегия из кэша: {cache?.CurrentConfig} · дата сканирования: {cache?.LastTested}");
        foreach (var line in await CheckSteamImagesAsync()) sb.AppendLine(line);
        sb.AppendLine();
    }

    private static async Task<string[]> CheckSteamImagesAsync()
    {
        const string cover = "/store_item_assets/steam/apps/292030/header.jpg";
        const string library = "/store_item_assets/steam/apps/292030/library_600x900.jpg";
        const string cdnLibrary = "/steam/apps/292030/library_600x900.jpg";
        const string logo = "/public/images/v6/logo_steam_footer.png";
        const string capsule = "/store_item_assets/steam/apps/292030/capsule_231x87.jpg";
        const string community = "/steamcommunity/public/images/apps/730/d0595ff02f5c79fd19b06f4d6165c3fda2372820.jpg";
        const string achievement = "/community_assets/images/apps/440/6bcf1a1c0832ffe817a921569d5a47f8bbfb26b1.jpg";
        const string workshop = "/ugc/10717790759958244173/E2867C7935BD5BE9E869A30D247FA72B91E439BA/" +
            "?ima=fit&impolicy=Letterbox&imcolor=%23000000&imw=320&imh=180&letterbox=false";
        const string news = "/images/3381077/8d881c9e69922ab988c6304052979d16bc920346_400x225.png";
        // Public samples only. The user's Steam session and friends feed are never read.
        var probes = new (string Kind, string Url, int MinBytes)[]
        {
            ("Магазин", "https://shared.akamai.steamstatic.com" + cover, 20480),
            ("Магазин", "https://shared.fastly.steamstatic.com" + cover, 20480),
            ("Библиотека", "https://shared.akamai.steamstatic.com" + library, 20480),
            ("Библиотека", "https://shared.fastly.steamstatic.com" + library, 20480),
            ("Библиотека", "https://cdn.akamai.steamstatic.com" + cdnLibrary, 20480),
            ("Библиотека", "https://cdn.fastly.steamstatic.com" + cdnLibrary, 20480),
            ("Библиотека", "https://cdn.cloudflare.steamstatic.com" + cdnLibrary, 20480),
            ("Логотип магазина", "https://store.fastly.steamstatic.com" + logo, 512),
            ("Логотип магазина", "https://store.akamai.steamstatic.com" + logo, 512),
            ("Аватар", "https://avatars.akamai.steamstatic.com/fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb_full.jpg", 512),
            ("Миниатюра игры", "https://shared.akamai.steamstatic.com" + capsule, 4096),
            ("Миниатюра игры", "https://shared.fastly.steamstatic.com" + capsule, 4096),
            ("Миниатюра игры", "https://cdn.cloudflare.steamstatic.com/steam/apps/292030/capsule_231x87.jpg", 4096),
            ("Логотип игры в сообществе", "https://cdn.fastly.steamstatic.com" + community, 2048),
            ("Логотип игры в сообществе", "https://cdn.akamai.steamstatic.com" + community, 2048),
            ("Логотип игры в сообществе", "https://media.steampowered.com" + community, 2048),
            ("Карточка игры 184×69", "https://cdn.cloudflare.steamstatic.com/steam/apps/730/capsule_184x69.jpg", 2048),
            ("Значок игры", "https://steamcdn-a.akamaihd.net/steamcommunity/public/images/apps/730/69f7ebe2735c366c65c0b33dae00e12dc40edbe4.jpg", 512),
            ("Достижения", "https://shared.fastly.steamstatic.com" + achievement, 512),
            ("Достижения", "https://shared.akamai.steamstatic.com" + achievement, 512),
            ("Новости", "https://clan.fastly.steamstatic.com" + news, 4096),
            ("Новости", "https://clan.akamai.steamstatic.com" + news, 4096),
            ("Мастерская", "https://images.steamusercontent.com" + workshop, 2048),
            ("Мастерская", "https://cdn.steamusercontent.com" + workshop, 2048),
            ("Мастерская", "https://steamuserimages-a.akamaihd.net" + workshop, 2048),
            ("Значки сообщества", "https://community.fastly.steamstatic.com/public/images//apphubs/icons/icon_stats.png", 256),
            ("Реакции", "https://store.fastly.steamstatic.com/public/images/loyalty/reactions/still/24.png", 512)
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
        return await Task.WhenAll(probes.Select(async probe =>
        {
            var uri = new Uri(probe.Url);
            string source = !readHosts ? "hosts не проверен" : pinned.Contains(uri.Host) ? "есть в hosts" : "нет в hosts";
            string prefix = $"{probe.Kind} · {uri.Host} ({source})";
            var sw = Stopwatch.StartNew();
            try
            {
                using var response = await client.GetAsync(uri);
                var body = await response.Content.ReadAsByteArrayAsync();
                if (response.StatusCode is System.Net.HttpStatusCode.NotFound or System.Net.HttpStatusCode.Gone)
                    return $"{prefix} — тестовый файл недоступен, HTTP {(int)response.StatusCode}, {sw.ElapsedMilliseconds} мс";
                bool image = response.StatusCode == System.Net.HttpStatusCode.OK &&
                    response.Content.Headers.ContentType?.MediaType?.StartsWith("image/", StringComparison.OrdinalIgnoreCase) == true &&
                    body.Length > probe.MinBytes;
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
