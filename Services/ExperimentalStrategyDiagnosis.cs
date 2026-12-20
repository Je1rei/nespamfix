using System.IO;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Unicode;

namespace NetFix.Services;

internal static class ExperimentalStrategyDiagnosis
{
    public sealed record Option(string Id, string Label);
    public sealed record Question(string Key, string Title, string? Hint, IReadOnlyList<Option> Options);
    public sealed record Result(string Summary, string ReportPath, IReadOnlyList<string> Findings);

    private static readonly Question Service = new("service", "Где возникает проблема?", null,
        [new("youtube", "YouTube"), new("discord", "Discord")]);

    private static readonly Question YoutubeProblem = new("youtube_problem", "Что происходит на YouTube?", null,
        [new("start", "Видео не запускается"), new("slow", "Видео часто останавливается или долго загружается"),
            new("site", "Не открывается сама страница")]);
    private static readonly Question YoutubePreviews = new("youtube_previews", "Загружаются ли превью роликов?", null,
        [new("yes", "Да"), new("no", "Нет"), new("unknown", "Не проверял")]);
    private static readonly Question YoutubeBrowsers = new("youtube_browsers", "Где повторяется проблема?", null,
        [new("all", "В нескольких браузерах"), new("one", "Только в одном браузере"),
            new("unknown", "Другой браузер пока не проверял")]);
    private static readonly Question YoutubeQuality = new("youtube_quality", "Что происходит при снижении качества видео?", null,
        [new("works", "На низком качестве играет нормально"), new("slow", "Даже на низком качестве тормозит"),
            new("unknown", "Не проверял")]);

    private static readonly Question DiscordProblem = new("discord_problem", "Что не работает в Discord?", null,
        [new("voice", "Голосовой канал или звук"), new("media", "Картинки и превью"),
            new("both", "Голос, картинки или превью"), new("login", "Discord не открывается или не подключается")]);
    private static readonly Question DiscordMedia = new("discord_media", "Загружаются ли картинки и превью?", null,
        [new("yes", "Загружаются и картинки, и превью"), new("previews", "Картинки есть, превью ссылок нет"),
            new("no", "Не загружаются картинки или вложения"), new("unknown", "Не проверял")]);
    private static readonly Question DiscordVoice = new("discord_voice", "Что происходит в голосовом канале?", null,
        [new("rtc", "Не подключается или застревает на подключении RTC"), new("listen", "Я никого не слышу"),
            new("mic", "Меня не слышат"), new("silent", "Нет звука в обе стороны"),
            new("cuts", "Звук прерывается или сильно запаздывает")]);
    private static readonly Question DiscordVoiceScope = new("discord_voice_scope", "В каких звонках это повторяется?", null,
        [new("all", "На разных серверах или в личном звонке тоже"), new("one", "Только в одном канале или на одном сервере"),
            new("unknown", "Другие звонки пока не проверял")]);
    private static readonly Question DiscordClients = new("discord_clients", "Где повторяется проблема?", null,
        [new("both", "В приложении и браузере"), new("app", "Только в приложении"), new("web", "Только в браузере"),
            new("unknown", "В другом клиенте пока не проверял")]);

    public static Question? NextQuestion(IReadOnlyDictionary<string, string> answers)
    {
        if (!answers.ContainsKey(Service.Key)) return Service;
        return answers[Service.Key] switch
        {
            "youtube" => YoutubeQuestions(answers).FirstOrDefault(question => !answers.ContainsKey(question.Key)),
            "discord" => DiscordQuestions(answers).FirstOrDefault(question => !answers.ContainsKey(question.Key)),
            _ => throw new InvalidDataException("Выберите YouTube или Discord."),
        };
    }

    private static IEnumerable<Question> YoutubeQuestions(IReadOnlyDictionary<string, string> answers)
    {
        yield return YoutubeProblem;
        if (answers.GetValueOrDefault(YoutubeProblem.Key) != "site") yield return YoutubePreviews;
        yield return YoutubeBrowsers;
        if (answers.GetValueOrDefault(YoutubeProblem.Key) == "slow") yield return YoutubeQuality;
    }

    private static IEnumerable<Question> DiscordQuestions(IReadOnlyDictionary<string, string> answers)
    {
        yield return DiscordProblem;
        var problem = answers.GetValueOrDefault(DiscordProblem.Key);
        if (problem != "login") yield return DiscordMedia;
        if (problem is "voice" or "both")
        {
            yield return DiscordVoice;
            yield return DiscordVoiceScope;
        }
        yield return DiscordClients;
    }

    public static async Task<Result> SaveAsync(ExperimentalStrategyScan.Report scan, IReadOnlyDictionary<string, string> answers)
    {
        var service = Service.Options.SingleOrDefault(option => option.Id == answers.GetValueOrDefault(Service.Key))
            ?? throw new InvalidDataException("Сервис не выбран.");
        var questions = service.Id == "youtube" ? YoutubeQuestions(answers) : DiscordQuestions(answers);
        var observations = questions.Select(question => new
        {
            Question = question.Title,
            Answer = question.Options.SingleOrDefault(option => option.Id == answers.GetValueOrDefault(question.Key))?.Label
                ?? throw new InvalidDataException("Ответьте на оставшиеся вопросы диагностики."),
        }).ToArray();
        var (summary, findings) = service.Id == "youtube" ? DiagnoseYoutube(answers) : DiagnoseDiscord(answers);
        var assessed = scan.Winner is null ? scan.Baseline : scan.Confirmation.FirstOrDefault(attempt => attempt.Name == scan.Winner);
        var checks = assessed?.Checks.Where(item => item.Service.StartsWith(service.Label, StringComparison.Ordinal)).ToArray() ?? [];
        var evidence = checks.Length == 0 ? "Нет измерений HTTPS для этого сервиса в исходном отчёте."
            : $"Исходная проверка HTTPS прошла {checks.Count(check => check.Success)} из {checks.Length} запросов к {service.Label}. " +
                (service.Id == "youtube" ? "Она проверяла ответ сайта. Воспроизведение и скорость загрузки видео измеряются отдельно."
                    : "Она проверяла ответ API. Голос и загрузка вложений требуют отдельных проверок.");
        string[] fullFindings = [evidence, .. findings];
        var directory = Path.Combine(ForkIdentity.DataRoot, "logs");
        Directory.CreateDirectory(directory);
        var path = Path.Combine(directory, $"strategy-diagnosis-{DateTime.UtcNow:yyyyMMdd-HHmmss}-{Guid.NewGuid():N}.json");
        var report = new { TimeUtc = DateTimeOffset.UtcNow, Service = service.Label, Scan = Path.GetFileName(scan.ReportPath),
            scan.Winner, Summary = summary, Observations = observations, Findings = fullFindings };
        await File.WriteAllTextAsync(path, JsonSerializer.Serialize(report, new JsonSerializerOptions
        {
            WriteIndented = true,
            Encoder = JavaScriptEncoder.Create(UnicodeRanges.BasicLatin, UnicodeRanges.Cyrillic),
        })).ConfigureAwait(false);
        return new Result(summary, path, fullFindings);
    }

    private static (string Summary, string[] Findings) DiagnoseYoutube(IReadOnlyDictionary<string, string> answers)
    {
        if (answers[YoutubeBrowsers.Key] == "one")
            return ("Проблема проявляется в одном браузере.",
                ["Откройте тот же ролик в приватном окне без расширений. Если он заработает, сравните настройки браузера и расширения."]);

        string compare = answers[YoutubeBrowsers.Key] == "unknown"
            ? "Повторите проверку с тем же роликом и качеством в другом браузере."
            : "Повторите проверку с тем же роликом через другую сеть. Это поможет отделить проблему сети от проблемы устройства.";
        return answers[YoutubeProblem.Key] switch
        {
            "site" => ("Проблема возникает при открытии YouTube.", [compare]),
            "slow" when answers[YoutubeQuality.Key] == "works" => ("На низком качестве YouTube работает устойчивее.",
                ["Сравните «Скорость соединения» и «Состояние буфера» в статистике для сисадминов на одном ролике.", compare]),
            "slow" => ("YouTube открывается, но воспроизведение прерывается.",
                ["Проверьте один ролик на 360p и на исходном качестве. Отметьте, опустошается ли буфер перед паузой.", compare]),
            _ when answers[YoutubePreviews.Key] == "yes" => ("Превью загружаются, а видео не запускается.",
                ["Повторите на другом ролике и проверьте, появляется ли ошибка плеера или индикатор загрузки.", compare]),
            _ => ("YouTube не начинает воспроизведение.", [compare]),
        };
    }

    private static (string Summary, string[] Findings) DiagnoseDiscord(IReadOnlyDictionary<string, string> answers)
    {
        string compare = answers[DiscordClients.Key] switch
        {
            "app" => "Проверьте настройки и обновления настольного клиента. Для сравнения повторите в браузере тот же звонок или откройте то же вложение.",
            "web" => "Проверьте разрешения сайта на звук и микрофон. Повторите в приватном окне без расширений.",
            "unknown" => "Сравните приложение Discord и Discord в браузере с тем же звонком или вложением.",
            _ => "Повторите тот же тест в другой сети, чтобы сравнить поведение на том же устройстве.",
        };

        var problem = answers[DiscordProblem.Key];
        var voice = problem is "voice" or "both" ? answers[DiscordVoice.Key] : null;
        if (voice is not null)
        {
            string specific = voice switch
            {
                "mic" => "Проверьте индикатор микрофона в «Голос и видео», выбранный вход и разрешение Windows на микрофон.",
                "listen" => "Проверьте выбранное устройство вывода, громкость Discord и громкость участников.",
                "silent" => "Проверьте устройства ввода и вывода в «Голос и видео» и убедитесь, что звук и микрофон включены.",
                "rtc" => "Сравните подключение к тому же каналу и к личному звонку. Если оба зависают на RTC, проверьте через другую сеть.",
                _ => "Сравните задержку и потерю пакетов в сведениях о голосовом соединении в двух звонках.",
            };
            var common = new List<string> { specific, compare };
            var media = answers.GetValueOrDefault(DiscordMedia.Key);
            if (media == "yes") common.Add("Картинки и превью работают. Отчёт выделяет голос как отдельный симптом.");
            if (media is "no" or "previews") common.Add("Проблему с картинками или превью стоит воспроизвести отдельно на том же вложении или ссылке.");
            if (answers[DiscordVoiceScope.Key] == "one") common.Add("Сбой пока воспроизводится в одном канале или на одном сервере. Сравните с личным звонком.");
            return (voice == "rtc" ? "Discord не устанавливает голосовое соединение." : "Discord подключается, но в голосовом канале есть проблема со звуком.",
                common.ToArray());
        }

        if (problem == "login")
            return ("Проблема возникает при открытии Discord или входе.", [compare]);

        return answers[DiscordMedia.Key] switch
        {
            "previews" => ("Картинки Discord открываются, проблема проявляется в превью ссылок.",
                ["Проверьте настройки отображения предпросмотра Discord и повторите с двумя разными ссылками.", compare]),
            "no" => ("В Discord не загружаются картинки или вложения.", ["Откройте одно и то же вложение в приложении и браузере.", compare]),
            _ => ("Для уточнения проблемы с медиа Discord нужно проверить конкретное вложение или ссылку.", [compare]),
        };
    }
}
