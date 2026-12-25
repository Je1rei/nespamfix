using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Unicode;
using Microsoft.Win32.SafeHandles;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static partial class ExperimentalStrategyScan
{
    private const int Repeats = 3;
    public const int SearchMinutes = 5;
    private static readonly HttpRequestOptionsKey<ProbeConnection> ProbeConnectionKey = new(nameof(ProbeConnection));

    private enum ProbeStage { Unknown, Dns, Tcp, Tls, Http }

    private sealed class ProbeConnection
    {
        internal volatile ProbeStage Stage;
        internal string? Peer;
    }

    private sealed record Endpoint(string Label, string Url, HttpStatusCode Expected, bool ApplyStrategy = false);

    private static readonly Endpoint[] Endpoints =
    [
        new("Контрольный сайт", "https://example.com/", HttpStatusCode.OK),
        new("YouTube HTTPS", "https://www.youtube.com/generate_204", HttpStatusCode.NoContent, ApplyStrategy: true),
        new("Discord HTTPS", "https://discord.com/api/v10/gateway", HttpStatusCode.OK, ApplyStrategy: true),
        new("YouTube · миниатюры", "https://i.ytimg.com/vi/jNQXAC9IVRw/hqdefault.jpg", HttpStatusCode.OK, ApplyStrategy: true),
        new("Discord · аватары", "https://cdn.discordapp.com/embed/avatars/0.png", HttpStatusCode.OK, ApplyStrategy: true),
    ];

    internal static string[] StrategyHosts() => Endpoints.Where(endpoint => endpoint.ApplyStrategy)
        .Select(endpoint => new Uri(endpoint.Url).Host).Distinct().ToArray();

    private static int _running;
    public static bool IsRunning => Volatile.Read(ref _running) != 0;

    public sealed record Check(string Service, int Round, bool Success, double? Milliseconds, string Detail, string? SteamId = null)
    {
        public bool Measured { get; init; } = true;
        internal string? SteamFirstFailure { get; init; }
    }

    internal static int VisibleCount(SteamMode mode) => Endpoints.Length * Repeats + SteamScan.GroupCount(mode);

    public sealed record Attempt(string Name, IReadOnlyList<Check> Checks, string? Failure = null, SteamMode Mode = SteamMode.Off)
    {
        public int Expected => Endpoints.Length * Repeats + SteamScan.CountFor(Mode);
        internal int DisplayExpected => VisibleCount(Mode);
        internal int DisplayPassed => Checks.Count(c => c.SteamId == null && c.Success) +
            Checks.Where(c => c.SteamId != null).GroupBy(c => c.Service).Count(g => g.All(c => c.Success));
        public int Passed => Checks.Count(check => check.Success);
        public bool FullyPassed => Failure is null && Checks.Count == Expected && Passed == Checks.Count;
        public double? MedianMilliseconds
        {
            get
            {
                var elapsed = Checks.Where(check => check.Success && check.Milliseconds.HasValue)
                    .Select(check => check.Milliseconds!.Value).Order().ToArray();
                if (elapsed.Length == 0) return null;
                var mid = elapsed.Length / 2;
                return elapsed.Length % 2 == 0 ? (elapsed[mid - 1] + elapsed[mid]) / 2 : elapsed[mid];
            }
        }
    }

    public sealed record Report(string? Winner, string ReportPath, string? WinnerStrategyPath, string Summary, bool Restored,
        bool Cancelled, Attempt? Baseline, IReadOnlyList<Attempt> Candidates, IReadOnlyList<Attempt> Confirmation,
        Attempt? CurrentStrategy = null, int Batch = 0, string? InstalledStrategy = null);

    public static Task<Report> RunAsync(string zapretPath, IProgress<string>? progress, CancellationToken token, int batch = 0) =>
        RunSessionAsync(new GenerationSession(SearchMinutes, false), zapretPath, progress, token, batch);

    internal static async Task<Report> RunSessionAsync(GenerationSession session, string zapretPath,
        IProgress<string>? progress, CancellationToken token, int batch = 0)
    {
        if (StrategyShare.Testing || Interlocked.CompareExchange(ref _running, 1, 0) != 0)
            throw new InvalidOperationException("Подбор стратегий уже выполняется.");

        void Log(string message) => ServiceDebugLog.Write("autogen", $"scan={session.Id} {message}");
        try
        {
            session.Paused = false;
            Log($"Автогенерация 2.0 · повторов={Repeats} · лимит={session.Minutes} мин · продолжение с {session.Results.Count}");
            return await RunOnceAsync(zapretPath, progress, token, batch, Log, session).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            Log($"Проверка прервана · {ex.GetType().Name} · {ServiceDebugLog.Compact(ex.Message)}");
            throw;
        }
        finally { Volatile.Write(ref _running, 0); }
    }

    private static async Task<Report> RunOnceAsync(string zapretPath, IProgress<string>? progress, CancellationToken token,
        int batch, Action<string> log, GenerationSession session)
    {
        if (!string.Equals(zapretPath, ZapretPaths.ServiceBatFor(ZapretPaths.GenerationV2), StringComparison.OrdinalIgnoreCase) ||
            !ZapretPaths.IsInstalled(ZapretPaths.GenerationV2))
            throw new InvalidOperationException("Подбор доступен для установленного и выбранного Zapret 2.");

        var mode = SteamRules.GetMode(ZapretPaths.RootV2);
        log($"Steam · {SteamRules.Label(mode)} · проверок за замер={SteamScan.CountFor(mode)} · тест передачи S3 использует публичный файл");
        var candidates = Enumerable.Range(0, ExperimentalStrategyCandidate.BatchCount)
            .SelectMany(offset => ExperimentalStrategyCandidate.Generate((batch + offset) % ExperimentalStrategyCandidate.BatchCount))
            .Select(c => c.WithSteam(mode)).ToList();
        var hosts = StrategyHosts();
        var domains = string.Join(",", hosts);
        if (batch == 0 && hosts.Contains("www.youtube.com") && hosts.Length > 1)
        {
            var youtube = candidates.FirstOrDefault(c => c.FileSlug.StartsWith("fakeddisorder-domen", StringComparison.Ordinal));
            var other = candidates.FirstOrDefault(c => c.FileSlug.StartsWith("fake-multisplit-domen", StringComparison.Ordinal));
            if (youtube != null && other != null)
            {
                var combined = youtube.Combine(other, hosts.Where(h => h != "www.youtube.com").ToArray(), domains);
                candidates.Insert(0, combined);
                log($"{combined.Name} · www.youtube.com → {youtube.Name} · остальные → {other.Name}");
            }
        }

        session.Prepare(candidates, mode);
        candidates = session.Queue!;
        if (candidates.Count == 0)
            throw new InvalidOperationException("Все варианты уже проверены. Выключите учёт истории для повторного поиска.");
        session.Notify($"В очереди {candidates.Count} · пропущено по истории {session.Skipped}");
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        var remaining = session.Remaining;
        if (session.Minutes != 0) limit.CancelAfter(remaining > TimeSpan.Zero ? remaining : TimeSpan.Zero);
        var cancellation = limit.Token;
        cancellation.ThrowIfCancellationRequested();
        if (VpnRuntime.Instance.IsConnected || await VpnRuntime.Instance.IsKillSwitchArmedAsync(cancellation).ConfigureAwait(false))
            throw new InvalidOperationException("Для подбора отключите VPN и снимите блокировку киллсвитча.");
        if (VpnRuntime.FindExternalVpn() is { } externalVpn)
            throw new InvalidOperationException($"Для подбора отключите VPN «{externalVpn}», чтобы проверить соединение напрямую.");

        using var service = OwnService.Open();
        var originalState = service?.ReadStatus();
        if (originalState is { } state && state.Status.CurrentState is not (OwnService.Stopped or OwnService.Running))
            throw new InvalidOperationException("Дождитесь завершения запуска или остановки Zapret и повторите.");
        var originalPid = originalState is { Status.CurrentState: OwnService.Running } running ? (int?)running.ProcessId : null;
        EnsureNoOtherPreset(originalPid);
        if (originalPid is int pid)
        {
            using var runningService = Process.GetProcessById(pid);
            if (runningService.MainModule?.FileName is not { } executable || !ForkIdentity.IsOwnedPath(executable))
                throw new InvalidOperationException("Запущенная служба использует исполняемый файл другой установки.");
        }

        using var client = new HttpClient(new SocketsHttpHandler
        {
            UseProxy = false,
            AllowAutoRedirect = false,
            ConnectTimeout = TimeSpan.FromSeconds(4),
            ConnectCallback = ConnectProbeAsync,
            PlaintextStreamFilter = (context, _) =>
            {
                if (context.InitialRequestMessage.Options.TryGetValue(ProbeConnectionKey, out var connection))
                    connection.Stage = ProbeStage.Http;
                return ValueTask.FromResult(context.PlaintextStream);
            },
        }) { Timeout = Timeout.InfiniteTimeSpan };

        var clock = session.Active;
        clock.Start();
        var results = session.Results;
        var confirmation = session.Repeats;
        Attempt? baseline = session.Baseline;
        Attempt? currentStrategy = session.Original;
        ExperimentalStrategyCandidate? winner = null;
        string? failure = null;
        bool restore = false, restored = true, cancelled = false;
        try
        {
            if (originalPid.HasValue)
            {
                if (currentStrategy == null)
                {
                    progress?.Report("Проверяю текущую стратегию Zapret для сравнения.");
                    currentStrategy = new Attempt("Текущая стратегия Zapret", await MeasureAsync(client, "Текущая стратегия Zapret", mode, cancellation, log).ConfigureAwait(false), Mode: mode);
                    cancellation.ThrowIfCancellationRequested();
                    session.Original = currentStrategy;
                    LogAttempt(log, "Исходный замер", currentStrategy);
                }
                EnsureNoOtherPreset(originalPid);
                if (service?.ReadStatus().ProcessId != (uint)originalPid.Value)
                    throw new StrategyConflictException("Текущая служба Zapret изменилась во время замера.");
                progress?.Report("Временно останавливаю службу Nespamfix Zapret.");
                restore = true;
                service!.Stop();
                await service.WaitForStateAsync(OwnService.Stopped, cancellation).ConfigureAwait(false);
            }

            EnsureNoOtherPreset(null);
            if (baseline == null)
            {
                progress?.Report("Проверяю соединение без стратегии.");
                baseline = new Attempt("Без стратегии", await MeasureAsync(client, "Без стратегии", mode, cancellation, log).ConfigureAwait(false), Mode: mode);
                cancellation.ThrowIfCancellationRequested();
                session.Baseline = baseline;
                LogAttempt(log, "Прямое соединение", baseline);
            }
            EnsureNoOtherPreset(null);
            if (!baseline.Checks.Any(check => check.Success && check.Service == Endpoints[0].Label))
            {
                failure = "Контрольный сайт не ответил. Проверьте подключение и повторите автогенерацию.";
                log($"Подбор пропущен · {failure}");
            }
            else
            {
                for (int i = results.Count; i < candidates.Count; i++)
                {
                    cancellation.ThrowIfCancellationRequested();
                    EnsureNoOtherPreset(null);
                    var candidate = candidates[i];
                    if (mode != SteamRules.GetMode(ZapretPaths.RootV2) || GenerationSession.Profile(mode) != session.Network)
                        throw new StrategyConflictException("Сеть или фильтры изменились. Начните новый поиск.");
                    session.Notify($"Проверяем · {candidate.Name}");
                    var result = session.Pending ?? await RunCandidateAsync(client, candidate, domains, "Основная проверка", cancellation, log).ConfigureAwait(false);
                    EnsureNoOtherPreset(null);
                    cancellation.ThrowIfCancellationRequested();
                    LogAttempt(log, "Основная проверка", result);
                    if (result.FullyPassed)
                    {
                        session.Pending = result;
                        session.Notify($"Проверяем повторно · {candidate.Name}");
                        var repeated = await RunCandidateAsync(client, candidate, domains, "Повторная проверка", cancellation, log).ConfigureAwait(false);
                        EnsureNoOtherPreset(null);
                        cancellation.ThrowIfCancellationRequested();
                        LogAttempt(log, "Повторная проверка", repeated);
                        confirmation.Add(repeated);
                        session.Pending = null;
                        if (repeated.FullyPassed) session.Confirmed.Add(new(candidate, result, repeated));
                        else TrySteamAlternative(candidates, i, repeated);
                    }
                    results.Add(result);
                    if (!result.FullyPassed)
                    {
                        TryCombination(candidates, i, results, domains, log);
                        TrySteamAlternative(candidates, i, result);
                    }
                    session.PrunePending();
                    session.Notify($"Проверено · {candidate.Name}");
                    if (session.Minutes == 1 && session.Confirmed.Count >= 1 ||
                        session.Minutes == 5 && session.Confirmed.Count >= 3) break;
                }
            }
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
        {
            cancelled = token.IsCancellationRequested;
            failure = cancelled ? (session.PauseRequested ? "Поиск на паузе." : "Поиск остановлен.") : "Время поиска истекло.";
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or IOException or TimeoutException)
        {
            failure = ex is Win32Exception native
                ? $"Не удалось завершить подбор. Код Windows {native.NativeErrorCode}."
                : ex is StrategyConflictException conflict
                    ? conflict.Message
                    : "Не удалось безопасно завершить подбор.";
        }
        finally
        {
            clock.Stop();
            if (restore)
            {
                session.Notify("Возвращаем исходную службу Zapret…");
                try { await service!.RestoreAsync(log).ConfigureAwait(false); }
                catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or OperationCanceledException or TimeoutException)
                {
                    log($"Восстановление службы не удалось · {ex.Message}");
                    restored = false;
                }
            }
        }

        session.Paused = cancelled && session.PauseRequested && restored && (session.Minutes == 0 || session.Remaining > TimeSpan.Zero);
        session.Finished = !session.Paused;
        var best = session.Best;
        var summary = !restored ? "Не удалось восстановить службу Zapret. Проверьте её состояние."
            : failure ?? (best.Length > 0 ? $"Подтверждено стратегий: {session.Confirmed.Count}."
                : "Ни один вариант не прошёл две полные проверки. Попробуйте ещё раз.");
        if (baseline?.FullyPassed == true) summary += " Прямое подключение тоже прошло все проверки.";
        if (session.Skipped > 0) summary += $" Пропущено по истории: {session.Skipped}.";
        log($"Итог · длительность={clock.Elapsed.TotalSeconds:F1} с · восстановлена={restored} · отменено={cancelled} · {summary}");
        var folder = GenerationSession.Folder;
        Directory.CreateDirectory(folder);
        var reportPath = session.ReportPath ??= Path.Combine(folder, $"strategy-scan-{DateTime.UtcNow:yyyyMMdd-HHmmss}-{session.Id}.json");
        string? strategyPath = null, installedStrategy = null;
        if (restored)
        {
            foreach (var match in best)
            {
                if (match.Installed != null) continue;
                var c = match.Candidate;
                try
                {
                    var script = c.ToStrategyFile(domains);
                    match.Installed = await GeneratedZapretStrategies.SaveAsync(script, c.Name, c.FileSlug,
                        (int)Math.Round(match.Latency), match.Repeat.Passed, match.Repeat.Expected, mode).ConfigureAwait(false);
                    match.Error = null;
                    log($"В списке стратегий · {match.Installed}");
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                {
                    match.Error = ex.Message;
                    log($"Не удалось сохранить {c.FileSlug} · {ex.Message}");
                }
            }
            if (best.FirstOrDefault() is { } first)
            {
                winner = first.Candidate;
                installedStrategy = first.Installed;
                strategyPath = Path.ChangeExtension(reportPath, ".bat");
                await File.WriteAllTextAsync(strategyPath, winner.ToStrategyFile(domains), CancellationToken.None).ConfigureAwait(false);
            }
            if (best.Any(m => m.Error != null)) summary += " Часть файлов не удалось сохранить.";
        }
        var report = new Report(winner?.Name, reportPath, strategyPath, summary, restored, cancelled,
            baseline, Rank(results), Rank(confirmation), currentStrategy, batch, installedStrategy);
        var reportData = new
        {
            TimeUtc = DateTimeOffset.UtcNow,
            DurationSeconds = Math.Round(clock.Elapsed.TotalSeconds, 1),
            WindowsBuild = Environment.OSVersion.Version.Build,
            Architecture = RuntimeInformation.OSArchitecture.ToString(),
            ActiveLinkTypes = NetworkInterface.GetAllNetworkInterfaces()
                .Where(adapter => adapter.OperationalStatus == OperationalStatus.Up && adapter.NetworkInterfaceType != NetworkInterfaceType.Loopback)
                .Select(adapter => adapter.NetworkInterfaceType.ToString()).Distinct().Order().ToArray(),
            Steam = mode.ToString(),
            StrategyBatch = batch + 1,
            session.Minutes, session.Paused, session.Skipped,
            Top = best.Select(m => new { m.Candidate.Name, m.Installed, m.Latency, m.Error }),
            Pending = session.Pending,
            GeneratedCandidates = candidates.Select(candidate => candidate.Name).ToArray(),
            report.Summary,
            report.Winner,
            report.InstalledStrategy,
            WinnerStrategyFile = strategyPath is null ? null : Path.GetFileName(strategyPath),
            report.Restored,
            report.Cancelled,
            report.Baseline,
            report.CurrentStrategy,
            report.Candidates,
            report.Confirmation,
        };
        var json = JsonSerializer.Serialize(reportData, new JsonSerializerOptions
        {
            WriteIndented = true,
            Encoder = JavaScriptEncoder.Create(UnicodeRanges.BasicLatin, UnicodeRanges.Cyrillic),
        });
        await File.WriteAllTextAsync(reportPath, json, CancellationToken.None).ConfigureAwait(false);
        session.Record(!restored ? "Ошибка восстановления" : session.Paused ? "Пауза" : cancelled ? "Остановлено" : "Завершено", summary, reportPath);
        log($"Отчёт · {Path.GetFileName(reportPath)}");
        return report;
    }

    private static void TryCombination(List<ExperimentalStrategyCandidate> list, int index, List<Attempt> results,
        string domains, Action<string> log)
    {
        if (list[index].Combined || list[index].Adaptive || results[index].Failure != null ||
            list.Count(c => c.Combined && !c.Adaptive) >= 3) return;
        static bool Passed(Attempt a, Endpoint e) =>
            a.Checks.Count(c => c.Service == e.Label && c.Success) == Repeats;
        var targets = Endpoints.Where(e => e.ApplyStrategy).ToArray();
        for (int j = 0; j < index; j++)
        {
            if (list[j].Combined || list[j].Adaptive || results[j].Failure != null) continue;
            var missing = targets.Where(e => !Passed(results[index], e)).ToArray();
            if (missing.Length == 0 || missing.Length == targets.Length || !missing.All(e => Passed(results[j], e))) continue;
            var hosts = missing.Select(e => new Uri(e.Url).Host).ToArray();
            var combined = list[index].Combine(list[j], hosts, domains);
            if (list.Any(c => c.FileSlug == combined.FileSlug)) continue;
            log($"{combined.Name} · {string.Join(",", hosts)} → {list[j].Name} · остальные → {list[index].Name}");
            list.Insert(index + 1, combined);
            return;
        }
    }

    private static void TrySteamAlternative(List<ExperimentalStrategyCandidate> list, int index, Attempt result)
    {
        if (result.Failure != null || result.Mode == SteamMode.Off ||
            result.Checks.Any(c => !c.Measured || c.SteamId == null && !c.Success)) return;
        var current = list[index];
        var retry = current.Alternate;
        int community = current.Community;
        bool communityFailed = false;
        foreach (var check in result.Checks.Where(c => !c.Success))
        {
            if (check.SteamId is "CommunityStyles" or "CommunityScript") communityFailed = true;
            else if (SteamScan.IsMedia(check.SteamId)) retry |= SteamMode.Media;
            else if (check.SteamId is "CloudS3" or "S3Transfer") retry |= SteamMode.Cloud;
        }
        // Advance once even when both assets failed. Never multiply unrelated candidates.
        if (communityFailed && result.Mode.HasFlag(SteamMode.Media) && community + 1 < SteamRules.CommunityCount)
            community++;
        if (retry == current.Alternate && community == current.Community) return;
        var next = current.WithVariants(result.Mode, retry, community);
        if (!list.Any(c => c.FileSlug == next.FileSlug)) list.Insert(index + 1, next);
    }

    private static void LogAttempt(Action<string> log, string phase, Attempt attempt) =>
        log($"{phase} · {attempt.Name} · пройдено={attempt.Passed}/{attempt.Expected} · " +
            (attempt.Failure ?? (attempt.FullyPassed ? "все пробы пройдены" : "есть непройденные пробы")));

    private static Attempt[] Rank(IEnumerable<Attempt> attempts) => attempts.OrderByDescending(item => item.FullyPassed)
        .ThenByDescending(item => item.Passed).ThenBy(item => item.MedianMilliseconds ?? double.MaxValue).ToArray();

    private static async Task<Attempt> RunCandidateAsync(HttpClient client, ExperimentalStrategyCandidate candidate,
        string domains, string phase, CancellationToken token, Action<string> log)
    {
        var checks = new List<Check>();
        var context = $"{phase} · {candidate.Name}";
        log($"{context} · запуск");
        try
        {
            var start = candidate.CreateStart(ZapretPaths.RootV2, domains);
            using var job = new EngineJob();
            using var child = Process.Start(start) ?? throw new InvalidOperationException("Процесс не запустился.");
            try
            {
                job.Attach(child);
                child.BeginOutputReadLine();
                child.BeginErrorReadLine();
                await Task.Delay(TimeSpan.FromMilliseconds(650), token).ConfigureAwait(false);
                if (!child.HasExited)
                    checks.AddRange(await MeasureAsync(client, context, candidate.Mode, token, log, child).ConfigureAwait(false));
                return new Attempt(candidate.Name, checks, child.HasExited ? $"Процесс завершился с кодом {child.ExitCode}." : null, candidate.Mode);
            }
            finally
            {
                if (!child.HasExited)
                {
                    try { child.Kill(entireProcessTree: true); }
                    catch (InvalidOperationException) when (child.HasExited) { }
                    using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(6));
                    try { await child.WaitForExitAsync(stop.Token).ConfigureAwait(false); }
                    catch (OperationCanceledException) { throw new StrategyConflictException(); }
                }
            }
        }
        catch (Exception ex) when (ex is not StrategyConflictException && (ex is Win32Exception or IOException or InvalidOperationException))
        {
            return new Attempt(candidate.Name, checks, ex is Win32Exception native
                ? $"Процесс не запустился. Код Windows {native.NativeErrorCode}."
                : "Вариант не удалось запустить.", candidate.Mode);
        }
    }

    private static async Task<IReadOnlyList<Check>> MeasureAsync(HttpClient client, string context, SteamMode mode,
        CancellationToken token, Action<string> log, Process? child = null)
    {
        async Task<List<Check>> StandardChecks()
        {
            var results = new List<Check>();
            for (int i = 1; i <= Repeats && child?.HasExited != true; i++)
                results.AddRange(await Task.WhenAll(Endpoints.Select(endpoint => ProbeAsync(client, endpoint, i, context, token, log)))
                    .ConfigureAwait(false));
            return results;
        }

        // Both workers must finish before the active strategy is stopped or replaced.
        var standard = StandardChecks();
        var steam = SteamScan.ProbeAsync(mode, context, token, log);
        await Task.WhenAll(standard, steam).ConfigureAwait(false);
        var checks = await standard;
        checks.AddRange(await steam);
        return checks;
    }

    private static async Task<Check> ProbeAsync(HttpClient client, Endpoint endpoint, int round, string context, CancellationToken token, Action<string> log)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(4.5));
        using var request = new HttpRequestMessage(HttpMethod.Get, endpoint.Url);
        request.Headers.ConnectionClose = true;
        var connection = new ProbeConnection();
        request.Options.Set(ProbeConnectionKey, connection);
        var clock = Stopwatch.StartNew();
        Check Record(bool success, string detail)
        {
            var elapsed = Math.Round(clock.Elapsed.TotalMilliseconds, 1);
            log($"{context} · раунд={round}/{Repeats} · {endpoint.Label} · {endpoint.Url} · " +
                $"ожидался HTTP {(int)endpoint.Expected} · {(success ? "OK" : "FAIL")} · {detail} · {elapsed:F1} мс · сервер={connection.Peer ?? "—"}");
            return new Check(endpoint.Label, round, success, elapsed, detail);
        }

        try
        {
            using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token)
                .ConfigureAwait(false);
            bool success = response.StatusCode == endpoint.Expected;
            if (success && request.RequestUri?.Host == "i.ytimg.com")
            {
                connection.Stage = ProbeStage.Http;
                var image = await DiagnosticTargets.Body(response, endpoint.Url, deadline.Token).ConfigureAwait(false);
                return Record(image.Ok, $"HTTP 200 · {image.Detail}");
            }
            return Record(success, $"HTTP {(int)response.StatusCode}");
        }
        catch (OperationCanceledException)
        {
            if (token.IsCancellationRequested)
            {
                Record(false, $"Прервано · этап={connection.Stage}");
                throw;
            }

            return Record(false, DescribeTimeout(connection.Stage));
        }
        catch (HttpRequestException ex)
        {
            if (token.IsCancellationRequested)
            {
                Record(false, $"Прервано · этап={connection.Stage}");
                token.ThrowIfCancellationRequested();
            }

            var reason = deadline.IsCancellationRequested || HasConnectionTimeout(ex)
                ? DescribeTimeout(connection.Stage)
                : ex.HttpRequestError switch
            {
                HttpRequestError.NameResolutionError => "Ошибка DNS",
                HttpRequestError.SecureConnectionError => "Ошибка TLS",
                HttpRequestError.ConnectionError when connection.Stage == ProbeStage.Dns => "Ошибка DNS",
                HttpRequestError.ConnectionError when connection.Stage == ProbeStage.Tcp => "Ошибка TCP",
                HttpRequestError.ConnectionError => "Ошибка соединения",
                _ => "Ошибка HTTP",
            };
            return Record(false, reason);
        }
        catch (IOException)
        {
            token.ThrowIfCancellationRequested();
            return Record(false, "Ответ получен не полностью");
        }
    }

    private static async ValueTask<Stream> ConnectProbeAsync(SocketsHttpConnectionContext context, CancellationToken token)
    {
        context.InitialRequestMessage.Options.TryGetValue(ProbeConnectionKey, out var connection);
        if (connection is not null) connection.Stage = ProbeStage.Dns;
        var endpoint = context.DnsEndPoint;
        var addresses = await Dns.GetHostAddressesAsync(endpoint.Host, endpoint.AddressFamily, token).ConfigureAwait(false);
        if (addresses.Length == 0) throw new SocketException((int)SocketError.HostNotFound);

        if (connection is not null) connection.Stage = ProbeStage.Tcp;
        // ConnectAsync(addresses, ...) can spend the entire deadline on one unreachable IP.
        // Fall back only while connecting. Keep the same host, TLS validation and overall timeout.
        for (int i = 0; i < addresses.Length; i++)
        {
            var address = addresses[i];
            var socket = new Socket(address.AddressFamily, SocketType.Stream, ProtocolType.Tcp) { NoDelay = true };
            try
            {
                using var attempt = CancellationTokenSource.CreateLinkedTokenSource(token);
                if (i + 1 < addresses.Length) attempt.CancelAfter(TimeSpan.FromMilliseconds(1500));
                if (connection != null) connection.Peer = string.IsNullOrEmpty(connection.Peer)
                    ? address.ToString() : $"{connection.Peer} → {address}";
                await socket.ConnectAsync(address, endpoint.Port, attempt.Token).ConfigureAwait(false);
                if (connection != null) connection.Stage = ProbeStage.Tls;
                return new NetworkStream(socket, ownsSocket: true);
            }
            catch (Exception ex) when (ex is SocketException or OperationCanceledException &&
                !token.IsCancellationRequested && i + 1 < addresses.Length)
            {
                socket.Dispose();
                if (connection != null) connection.Peer += ex is SocketException error
                    ? $" ({error.SocketErrorCode})" : " (тайм-аут TCP)";
            }
            catch
            {
                socket.Dispose();
                throw;
            }
        }
        throw new SocketException((int)SocketError.HostUnreachable);
    }

    private static string DescribeTimeout(ProbeStage stage) => stage switch
    {
        ProbeStage.Dns => "Тайм-аут DNS",
        ProbeStage.Tcp => "Тайм-аут подключения TCP",
        ProbeStage.Tls => "Тайм-аут рукопожатия TLS",
        ProbeStage.Http => "Тайм-аут ожидания ответа HTTP",
        _ => "Тайм-аут, этап неизвестен",
    };

    private static bool HasConnectionTimeout(Exception error)
    {
        for (Exception? current = error; current is not null; current = current.InnerException)
            if (current is TimeoutException or SocketException { SocketErrorCode: SocketError.TimedOut }) return true;
        return false;
    }

    internal static void EnsureNoOtherPreset(int? ownServicePid)
    {
        if (VpnRuntime.Instance.IsConnected)
            throw new StrategyConflictException("Подбор остановлен, поскольку подключился VPN Nespamfix.");
        if (VpnRuntime.FindExternalVpn() is { } externalVpn)
            throw new StrategyConflictException($"Подбор остановлен, поскольку подключился VPN «{externalVpn}». Результаты больше не отражают прямое соединение.");
        foreach (var name in new[] { "winws", "winws2" })
        {
            var processes = Process.GetProcessesByName(name);
            try
            {
                if (processes.Any(process => process.Id != ownServicePid && !process.HasExited))
                    throw new StrategyConflictException();
            }
            finally { foreach (var process in processes) process.Dispose(); }
        }
    }

    private sealed class StrategyConflictException(string message = "Подбор остановлен, поскольку работает другой процесс Zapret.")
        : InvalidOperationException(message);

    internal sealed class OwnService : IDisposable
    {
        private readonly ServiceHandle handle;

        private OwnService(ServiceHandle handle) => this.handle = handle;

        private const uint StopControl = 1;
        public const uint Stopped = 1;
        public const uint StartPending = 2;
        public const uint StopPending = 3;
        public const uint Running = 4;

        public static OwnService? Open() => OpenWithAccess(4 | 16 | 32);
        internal static OwnService? OpenForTuning() => OpenWithAccess(2 | 4 | 16 | 32);

        // Update the executable arguments on the open service only. Leave its boot mode and account intact.
        internal void SetCommand(string command)
        {
            if (!ChangeServiceConfig(handle, uint.MaxValue, uint.MaxValue, uint.MaxValue, command,
                0, 0, 0, 0, 0, 0)) throw new Win32Exception();
        }

        [DllImport("advapi32.dll", EntryPoint = "ChangeServiceConfigW", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool ChangeServiceConfig(ServiceHandle service, uint type, uint start, uint error,
            string binaryPath, nint group, nint tag, nint dependencies, nint account, nint password, nint display);

        internal static uint? QueryState()
        {
            using var service = OpenWithAccess(4); // SERVICE_QUERY_STATUS only
            return service?.ReadStatus().Status.CurrentState;
        }

        private static OwnService? OpenWithAccess(uint access)
        {
            using var manager = OpenSCManager(null, null, 1);
            if (manager.IsInvalid) throw new Win32Exception();
            var service = OpenService(manager, ZapretServiceController.SERVICE_NAME, access);
            if (!service.IsInvalid) return new OwnService(service);
            int error = Marshal.GetLastWin32Error();
            service.Dispose();
            if (error == 1060) return null;
            throw new Win32Exception(error);
        }

        public ServiceStatusProcess ReadStatus()
        {
            if (!QueryServiceStatusEx(handle, 0, out var status, (uint)Marshal.SizeOf<ServiceStatusProcess>(), out _))
                throw new Win32Exception();
            return status;
        }

        public void Stop()
        {
            if (!ControlService(handle, StopControl, out _) && Marshal.GetLastWin32Error() != 1062)
                throw new Win32Exception();
        }

        public async Task WaitForStateAsync(uint wanted, CancellationToken token)
        {
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            deadline.CancelAfter(TimeSpan.FromSeconds(15));
            try
            {
                while (ReadStatus().Status.CurrentState != wanted)
                    await Task.Delay(150, deadline.Token).ConfigureAwait(false);
            }
            catch (OperationCanceledException) when (!token.IsCancellationRequested) { throw new TimeoutException(); }
        }

        public async Task RestoreAsync(Action<string> log)
        {
            var state = ReadStatus().Status.CurrentState;
            if (state == StopPending)
            {
                await WaitForStateAsync(Stopped, CancellationToken.None).ConfigureAwait(false);
                state = Stopped;
            }
            if (state == Running) return;
            if (state == Stopped && !StartService(handle, 0, nint.Zero))
            {
                int error = Marshal.GetLastWin32Error();
                if (error == 1053)
                {
                    log("Windows не дождалась ответа службы (1053). Повторно проверяю состояние.");
                    await Task.Delay(1000).ConfigureAwait(false);
                    var current = ReadStatus();
                    state = current.Status.CurrentState;
                    if (state == Running) return;
                    if (state == Stopped && current.ProcessId == 0)
                    {
                        log("Служба остановлена. Повторяю запуск исходной стратегии.");
                        if (!StartService(handle, 0, nint.Zero) && Marshal.GetLastWin32Error() != 1056)
                            throw new Win32Exception();
                    }
                }
                else if (error != 1056) throw new Win32Exception(error);
            }
            if (state is Stopped or StartPending)
                await WaitForStateAsync(Running, CancellationToken.None).ConfigureAwait(false);
            else throw new InvalidOperationException("Исходная служба изменила состояние независимо от подбора.");
        }

        public void Dispose() => handle.Dispose();

        [StructLayout(LayoutKind.Sequential)]
        public struct ServiceStatus
        {
            public uint ServiceType;
            public uint CurrentState;
            public uint ControlsAccepted;
            public uint Win32ExitCode;
            public uint ServiceSpecificExitCode;
            public uint CheckPoint;
            public uint WaitHint;
        }

        [StructLayout(LayoutKind.Sequential)]
        public struct ServiceStatusProcess
        {
            public ServiceStatus Status;
            public uint ProcessId;
            public uint ServiceFlags;
        }

        private sealed class ServiceHandle() : SafeHandleZeroOrMinusOneIsInvalid(true)
        {
            protected override bool ReleaseHandle() => CloseServiceHandle(handle);
        }

        [DllImport("advapi32.dll", EntryPoint = "OpenSCManagerW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern ServiceHandle OpenSCManager(string? machineName, string? database, uint access);

        [DllImport("advapi32.dll", EntryPoint = "OpenServiceW", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern ServiceHandle OpenService(ServiceHandle manager, string name, uint access);

        [DllImport("advapi32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool QueryServiceStatusEx(ServiceHandle service, int infoLevel,
            out ServiceStatusProcess status, uint bufferSize, out uint bytesNeeded);

        [DllImport("advapi32.dll", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool ControlService(ServiceHandle service, uint control, out ServiceStatus status);

        [DllImport("advapi32.dll", EntryPoint = "StartServiceW", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool StartService(ServiceHandle service, uint argumentCount, nint arguments);

        [DllImport("advapi32.dll")]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool CloseServiceHandle(nint service);
    }
}
