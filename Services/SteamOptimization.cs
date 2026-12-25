using System.Diagnostics;
using System.IO;
using Microsoft.Win32;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal sealed record SteamOutcome(ServerReport Report, SteamMode Mode, bool Applied, int Before = 0)
{
    internal ServerReport? Baseline { get; init; }
    internal string? UnchangedReason { get; init; }
    internal string[] Trials { get; init; } = [];

    internal static SteamOutcome Unchanged(ServerReport report, SteamMode mode, string reason) =>
        new(report, mode, false) { UnchangedReason = reason };
}

internal static partial class ExperimentalStrategyScan
{
    // Never persist an executable service command in a user-editable settings file.
    private sealed record UndoSnapshot(string File, string Key, string Network, string Original, SteamMode Mode,
        SteamPreference? Saved, SteamPreference Winner, SteamMode WinnerMode, string Applied);
    private static UndoSnapshot? _undo;

    internal static bool CanUndo(string context) => _undo is { } undo && context.Length > 0 &&
        context.StartsWith(undo.File + "|" + undo.Key + "|" + undo.Network + "|",StringComparison.Ordinal) &&
        context.EndsWith("|" + undo.Applied,StringComparison.Ordinal);

    private static string RegisteredCommand()
    {
        using var key = Registry.LocalMachine.OpenSubKey($@"SYSTEM\CurrentControlSet\Services\{ZapretServiceController.SERVICE_NAME}");
        return key?.GetValue("ImagePath") as string ?? "";
    }

    private static string StockFile()
    {
        var name = ZapretConfigService.LoadCache()?.CurrentConfig;
        if (ZapretPaths.Active != 2 || string.IsNullOrWhiteSpace(name) || Path.GetFileName(name) != name ||
            !name.EndsWith(".bat", StringComparison.OrdinalIgnoreCase) || GeneratedZapretStrategies.IsGeneratedName(name))
            return "";
        return Path.Combine(ZapretPaths.RootV2, name);
    }

    internal static string CheckContext()
    {
        var file = StockFile();
        if (file == "" || !File.Exists(file) || !ZapretServiceController.IsOwnServiceRegistered() ||
            OwnService.QueryState() != OwnService.Running) return "";
        var mode = SteamRules.GetMode(ZapretPaths.RootV2);
        if (ZapretServiceController.RegisteredSteamMode() != mode) return "";
        return file + "|" + SteamPreference.Key(file) + "|" + DiagnosticProfiles.Network() + "|" + GenerationSession.Profile(mode) + "|" + RegisteredCommand();
    }

    internal static async Task<SteamOutcome> OptimizeSteamAsync(ServerReport initial, IProgress<string> status, CancellationToken token, bool undo = false,
        IProgress<(int Done, int Total)>? steps = null, IProgress<(int Phase, bool After, ProbeUpdate? Update)>? fullProgress = null)
    {
        if (initial.Context == "" || (undo ? !CanUndo(initial.Context) : !initial.Complete || (!initial.Quick && !initial.CanRunTrials) || DateTimeOffset.Now - initial.Time > TimeSpan.FromMinutes(10)))
            throw new InvalidOperationException("Сначала проверьте соединение ещё раз.");
        if (StrategyShare.Testing || Interlocked.CompareExchange(ref _running, 1, 0) != 0)
            throw new InvalidOperationException("Дождитесь окончания проверки стратегий.");
        try
        {
            if (!AdminRights.IsElevated) throw new InvalidOperationException("Для настройки службы нужны права администратора.");
            if ((ZapretConfigService.CheckStockTestVpn() ?? ZapretConfigService.CheckStockTestConflict()) is { } problem)
                throw new InvalidOperationException(problem);
            if (await VpnRuntime.Instance.IsKillSwitchArmedAsync(token))
                throw new InvalidOperationException("Киллсвитч блокирует проверку прямого соединения.");
            if (initial.Context != CheckContext()) throw new InvalidOperationException("Сеть или стратегия изменились. Повторите проверку.");
            int phase = 0;
            async Task<ServerReport> FullCheck(bool after)
            {
                status.Report(after ? "Полная проверка после подбора" : "Полная проверка перед подбором");
                int current = ++phase;
                fullProgress?.Report((current, after, null));
                return await ServerDiagnostics.CheckAsync(initial.Context,
                    update => fullProgress?.Report((current, after, update)), token, quick:false);
            }
            if (!undo && initial.Quick)
            {
                initial = await FullCheck(false);
                if (!initial.CanRunTrials)
                    return SteamOutcome.Unchanged(initial, SteamRules.GetMode(ZapretPaths.RootV2),
                        !initial.Complete ? "Полная проверка не завершилась. Запустите её ещё раз." :
                        initial.Passed == initial.Scored ? "Все основные проверки пройдены. Менять правила не требуется." :
                        "Полная проверка не выявила ошибок, для которых доступен подбор правил.");
                if (initial.Context != CheckContext()) throw new InvalidOperationException("Сеть изменилась. Повторите проверку.");
            }
            using var service = OwnService.OpenForTuning() ?? throw new InvalidOperationException("Служба не найдена.");
            var running = service.ReadStatus();
            if (running.Status.CurrentState != OwnService.Running) throw new InvalidOperationException("Запустите Zapret 2.");
            EnsureNoOtherPreset((int)running.ProcessId);
            const string root = ZapretPaths.RootV2;
            var file = StockFile();
            var bin = Path.Combine(root, "bin");
            var exe = Path.Combine(bin, "winws2.exe");
            using var originalProcess = Process.GetProcessById((int)running.ProcessId);
            if (!string.Equals(originalProcess.MainModule?.FileName, exe, StringComparison.OrdinalIgnoreCase) ||
                new[] { root, file, bin, exe }.Any(p => File.GetAttributes(p).HasFlag(FileAttributes.ReparsePoint)))
                throw new InvalidOperationException("Не удалось подтвердить установку Zapret 2.");
            var oldMode = SteamRules.GetMode(root);
            var original = RegisteredCommand();
            var key = SteamPreference.Key(file);
            var networkId = DiagnosticProfiles.Network();
            var path = DiagnosticProfiles.Location(key, networkId);
            var saved = SteamPreference.Read(path);
            var network = GenerationSession.Profile(oldMode);
            var prior = saved ?? SteamPreference.Legacy(key) ?? new();
            var snapshot = undo ? _undo : null;
            if (undo && (snapshot == null || snapshot.Winner != saved || snapshot.WinnerMode != oldMode ||
                snapshot.File != file || snapshot.Key != key || snapshot.Network != networkId || snapshot.Applied != original))
                throw new InvalidOperationException("Профиль изменился. Возврат недоступен.");
            void CheckUnchanged()
            {
                token.ThrowIfCancellationRequested();
                if (DiagnosticProfiles.Network() != networkId || StockFile() != file || SteamPreference.Key(file) != key || GenerationSession.Profile(oldMode) != network ||
                    SteamRules.GetMode(root) != oldMode || RegisteredCommand() != original || SteamPreference.Read(path) != saved)
                    throw new InvalidOperationException("Настройки изменились. Повторите проверку.");
            }

            var plan = new SteamTrialPlan(initial, oldMode, prior);
            var history = new List<string>();
            var remembered = SteamPreference.Read(path + ".order") ?? saved;
            plan.Prefer(remembered);
            void Remember(string suffix, SteamPreference preference)
            {
                try { SteamPreference.Write(path + suffix, preference); }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
                { Log($"Не удалось записать порядок подбора: {ex.GetType().Name}"); }
            }
            SteamOutcome Unchanged(string reason) =>
                SteamOutcome.Unchanged(initial, oldMode, reason) with { Trials = history.ToArray() };
            if (!undo && plan.Count == 0 && !initial.CanCompareCloud)
                return SteamOutcome.Unchanged(initial, oldMode, "Для найденных ошибок нет подходящих вариантов правил.");
            bool changed = false, modeChanged = false, committed = false;
            static void Log(string message) => ServiceDebugLog.Write("steam", message);
            async Task Stop(CancellationToken ct)
            {
                service.Stop();
                await service.WaitForStateAsync(OwnService.Stopped, ct);
            }
            CheckUnchanged();
            try
            {
                status.Report("Приостанавливаем Zapret");
                await Stop(token);
                EnsureNoOtherPreset(null);
                if (snapshot != null)
                {
                    status.Report("Возвращаем прежние настройки");
                    CheckUnchanged();
                    service.SetCommand(snapshot.Original);
                    changed = true;
                    await service.RestoreAsync(Log);
                    if (service.ReadStatus().Status.CurrentState != OwnService.Running || RegisteredCommand()!=snapshot.Original ||
                        StockFile()!=file || key!=SteamPreference.Key(file) || DiagnosticProfiles.Network()!=networkId ||
                        SteamPreference.Read(path)!=saved || SteamRules.GetMode(root)!=oldMode)
                        throw new InvalidOperationException("Не удалось подтвердить восстановление.");
                    token.ThrowIfCancellationRequested();
                    if (oldMode != snapshot.Mode)
                    {
                        modeChanged = true;
                        if (!SteamRules.SetMode(root,snapshot.Mode)) throw new IOException("Не удалось вернуть режим Steam.");
                    }
                    SteamPreference.Write(path,snapshot.Saved);
                    committed = true;
                    _undo = null;
                    return new(initial,snapshot.Mode,true);
                }
                // Only the first variant may advance from temporary probes to a live full check.
                string comparison = "";
                var cloudRounds = new[] { new TrialRounds(), new TrialRounds() };
                async Task<ServerReport?> Probe(string label, string arguments, ServerReport baseline,
                    IReadOnlySet<string> focus, TrialRounds rounds, int? candidate, string? targetHost = null)
                {
                    while (!rounds.Finished)
                    {
                        CheckUnchanged();
                        EnsureNoOtherPreset(null);
                        status.Report($"{label} · раунд {rounds.Count + 1} из {TrialRounds.Limit}");
                        var trial = await TestSteamWorker(exe, bin, arguments, baseline, focus, token);
                        CheckUnchanged();
                        if (trial == null || !trial.Complete)
                        {
                            rounds.Add([], trial == null ? "Процесс проверки завершился." : "Получены не все ответы.");
                            continue;
                        }
                        var failures = trial.Results.Where(r => focus.Contains(r.Key) && !r.Ok).ToArray();
                        var lost = failures.FirstOrDefault(r => !r.Advisory && !r.Optional &&
                            baseline.Results.Any(b => b.Key == r.Key && b.Ok));
                        string[] fixedKeys = candidate is int index ? plan.Improvements(index, trial) :
                            failures.Length == 0 ? ["Cloud"] : [];
                        var failed = failures.FirstOrDefault(r => r.Host == targetHost) ?? failures.FirstOrDefault();
                        string? reason = fixedKeys.Length > 0 ? null : lost != null ? $"Перестал отвечать адрес «{lost.Label}»." :
                            failed == null ? "Нет улучшения на целевом адресе." :
                            $"{failed.Label} · {failed.Detail.Split(" · Тест Cloud")[0]}";
                        rounds.Add(fixedKeys, reason);
                        if (rounds.Confirmed) return trial;
                    }
                    return null;
                }
                ServerReport WithEvidence(ServerReport report) => comparison.Length == 0 ? report : report with
                {
                    Results = report.Results.Select(r => r.Key == "S3Transfer" ?
                        r with { Detail = r.Detail.Split(" · Тест Cloud")[0] + comparison } : r).ToArray()
                };
                int cloudSteps = initial.CanCompareCloud ? 2 : 0;
                if (initial.CanCompareCloud)
                {
                    var keys = new HashSet<string> { "CloudS3", "CloudAzureSweden", "S3Transfer" };
                    var testMode = oldMode | SteamMode.Cloud;
                    int first = SteamPreference.Read(path + ".cloud-order")?.Alternate == SteamMode.Cloud ? 1 : 0;
                    for (int position = 0; position < 2; position++)
                    {
                        int version = first ^ position;
                        var alt = (prior.Alternate & ~SteamMode.Cloud) | (version == 0 ? SteamMode.Off : SteamMode.Cloud);
                        var test = await ZapretConfigService.BuildV2ArgumentsAsync(file, root, token, false,
                            testMode, testMode, prior with { Alternate = alt });
                        if (string.IsNullOrEmpty(test) || !test.Contains(SteamRules.Sample, StringComparison.Ordinal))
                            throw new InvalidDataException("Не удалось подготовить проверку Cloud.");
                        steps?.Report((position, cloudSteps + plan.Count + 1));
                        var label = $"Steam Cloud · вариант {version + 1}";
                        await Probe(label, test, initial, keys, cloudRounds[version], null);
                        history.Add($"{label} · {cloudRounds[version].Result}");
                    }
                    CheckUnchanged();
                    // This hint only changes which temporary test runs first, never the active Cloud rules.
                    if (cloudRounds[0].Confirmed != cloudRounds[1].Confirmed)
                        Remember(".cloud-order", new SteamPreference(cloudRounds[1].Confirmed ? SteamMode.Cloud : SteamMode.Off));
                    comparison = $" · Тест Cloud 1 — {cloudRounds[0].Hits}/{cloudRounds[0].Count}, Cloud 2 — {cloudRounds[1].Hits}/{cloudRounds[1].Count}";
                    initial = WithEvidence(initial);
                }
                var tried = new HashSet<string>();
                for (int i = 0; i < plan.Count; i++)
                {
                    CheckUnchanged();
                    var (mode, choice) = plan.At(i);
                    var previous = plan.Winner ?? prior;
                    if (comparison.Length > 0 && mode.HasFlag(SteamMode.Cloud) &&
                        (!plan.Mode.HasFlag(SteamMode.Cloud) || (choice.Alternate ^ previous.Alternate).HasFlag(SteamMode.Cloud)) &&
                        !cloudRounds[choice.Alternate.HasFlag(SteamMode.Cloud) ? 1 : 0].Confirmed)
                    {
                        history.Add($"Steam · вариант {i+1} пропущен. Проверка Cloud не подтвердила доступность.");
                        continue;
                    }
                    var host = DiagnosticProfiles.ChangedHosts(previous,choice).SingleOrDefault();
                    if (host != null && !tried.Add(host + "|" + DiagnosticProfiles.Decode(choice.Sites).GetValueOrDefault(host))) continue;
                    if (choice.Video != previous.Video && !tried.Add("video|" + choice.Video)) continue;
                    var focus = DiagnosticProfiles.Focus(plan.Best,previous,choice);
                    string target = plan.Best.Results.FirstOrDefault(r=>!r.Ok && focus.Contains(r.Key) && !r.Optional)?.Group ?? "Steam";
                    steps?.Report((cloudSteps + i, cloudSteps + plan.Count + 1));
                    string label = host != null
                        ? $"{host} · метод {DiagnosticProfiles.Decode(choice.Sites).GetValueOrDefault(host)}"
                        : choice.Video != previous.Video ? $"YouTube · метод {choice.Video}" : $"{target} · вариант {i+1}";
                    var args = await ZapretConfigService.BuildV2ArgumentsAsync(file, root, token, false, null, mode, choice);
                    if (string.IsNullOrWhiteSpace(args)) throw new InvalidDataException("Не удалось прочитать стратегию.");
                    var rounds = new TrialRounds();
                    var trial = await Probe(label, args, plan.Best, focus, rounds, i, host);
                    history.Add($"{label} · {rounds.Result}");
                    if (trial != null) plan.Record(i, trial);
                }
                CheckUnchanged();
                plan.ConsiderCloud(cloudRounds[0]);
                if (plan.Winner is not { } winner)
                    return Unchanged(plan.Count == 0 && comparison.Length > 0
                        ? prior.UsesCloudTransfer(oldMode) ? "Первый вариант Cloud уже включён. Повторно сохранять его не требуется."
                        : "Первый вариант Cloud не прошёл оба первых раунда. Оставили прежние правила."
                        : "Ни один вариант не дал устойчивого улучшения. Ниже показана исходная проверка.");
                var winnerMode = plan.Mode;
                steps?.Report((cloudSteps + plan.Count, cloudSteps + plan.Count + 1));
                status.Report("Подтверждаем результат");
                var selected = await ZapretConfigService.BuildV2ArgumentsAsync(file, root, token, false, null, winnerMode, winner);
                CheckUnchanged();
                EnsureNoOtherPreset(null);
                if (string.IsNullOrWhiteSpace(selected) ||
                    selected.Contains(SteamRules.Sample, StringComparison.OrdinalIgnoreCase) != winner.UsesCloudTransfer(winnerMode))
                    throw new InvalidDataException("Не удалось подготовить запуск.");
                if (plan.AddingCloudTransfer && !selected.Contains($"--hostlist-domains={SteamRules.Cloud},{SteamRules.Sample} ", StringComparison.Ordinal))
                    throw new InvalidDataException("Не удалось подтвердить адреса первого варианта Cloud.");
                string applied = $"\"{exe}\" {selected}";
                service.SetCommand(applied);
                changed = true;
                await service.RestoreAsync(Log);
                // The selected command is already live. Recheck every endpoint on that
                // service, keeping rollback available until the full result is accepted.
                bool StillApplied() => service.ReadStatus().Status.CurrentState == OwnService.Running &&
                    RegisteredCommand() == applied && DiagnosticProfiles.Network() == networkId && StockFile() == file &&
                    SteamRules.GetMode(root) == oldMode && SteamPreference.Read(path) == saved &&
                    network == GenerationSession.Profile(oldMode) && key == SteamPreference.Key(file);
                const string contextChanged = "Во время проверки изменилась сеть или конфигурация. Вернули прежние правила.";
                ServerReport verification;
                for (int attempt = 1; ; attempt++)
                {
                    if (!StillApplied()) return Unchanged(contextChanged);
                    verification = await FullCheck(true);
                    token.ThrowIfCancellationRequested();
                    if (!StillApplied()) return Unchanged(contextChanged);
                    if (!plan.CanRecheckCloud(verification, attempt)) break;
                    // Retry the whole suite, never substitute rows from earlier attempts.
                    history.Add($"Полная проверка {attempt} · Cloud прошёл, другие адреса не ответили. Повторяем все проверки.");
                    status.Report($"Повторяем полную проверку · попытка {attempt + 1} из {TrialRounds.Limit}");
                    await Task.Delay(TimeSpan.FromSeconds(attempt), token);
                }
                if (!plan.CanSave(verification))
                {
                    if (plan.AddingCloudTransfer && !verification.Results.Any(r => r.Key == "S3Transfer" && r.Ok))
                        history.Add("Cloud 1 · Служба не смогла загрузить все 64 КБ. Изменения отменены.");
                    foreach (var lost in plan.Best.Results.Where(r => r.Ok && !r.Advisory && !r.Optional &&
                        !verification.Results.Any(v => v.Key == r.Key && v.Ok)))
                        history.Add($"Полная проверка · {lost.Label} · доступность не подтвердилась.");
                    return Unchanged(verification.Complete
                        ? $"Полная проверка не подтвердила улучшение по всем нужным адресам ({initial.Passed} → {verification.Passed} из {verification.Scored}). Вернули прежние правила."
                        : "Повторная проверка не завершилась. Вернули прежние правила.");
                }

                if (oldMode != winnerMode)
                {
                    modeChanged = true;
                    if (!SteamRules.SetMode(root, winnerMode)) throw new IOException("Не удалось сохранить режим Steam.");
                }
                var expected = file + "|" + key + "|" + networkId + "|" + GenerationSession.Profile(winnerMode) + "|" + applied;
                if (plan.AddingCloudTransfer)
                    history.Add("Cloud 1 · Полная проверка пройдена. Получены все 64 КБ, правило сохранено.");
                SteamPreference.Write(path, winner);
                committed = true;
                _undo = new(file,key,networkId,original,oldMode,saved,winner,winnerMode,applied);
                Remember(".order", winner);
                return new(WithEvidence(verification) with { Context = expected }, winnerMode, true, initial.Passed)
                    { Baseline = initial, Trials = history.ToArray() };
            }
            finally
            {
                if (!committed)
                {
                    status.Report("Возвращаем исходную стратегию");
                    try
                    {
                        if (changed)
                        {
                            if (service.ReadStatus().Status.CurrentState == OwnService.Running) await Stop(CancellationToken.None);
                            service.SetCommand(original);
                        }
                    }
                    finally
                    {
                        try { await service.RestoreAsync(Log); }
                        finally
                        {
                            if (modeChanged && !SteamRules.SetMode(root, oldMode))
                                throw new IOException("Проверьте режим Steam в разделе «Дополнительно».");
                        }
                    }
                }
            }
        }
        finally { Volatile.Write(ref _running, 0); }
    }

    private static async Task<ServerReport?> TestSteamWorker(string exe, string bin, string args, ServerReport baseline, IReadOnlySet<string> focus, CancellationToken token)
    {
        using var job = new EngineJob();
        using var worker = Process.Start(new ProcessStartInfo(exe, args)
        {
            WorkingDirectory = bin, UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardOutput = true, RedirectStandardError = true
        }) ?? throw new IOException("Не удалось запустить проверку.");
        try
        {
            job.Attach(worker);
            worker.BeginOutputReadLine();
            worker.BeginErrorReadLine();
            await Task.Delay(750, token);
            if (worker.HasExited) return null;
            EnsureNoOtherPreset(worker.Id);
            var result = await ServerDiagnostics.CheckAsync(baseline.Context, null, token, baseline, focus:focus);
            if (worker.HasExited) return null;
            EnsureNoOtherPreset(worker.Id);
            return result;
        }
        finally
        {
            if (!worker.HasExited)
            {
                try { worker.Kill(entireProcessTree: true); }
                catch (InvalidOperationException) when (worker.HasExited) { }
                await worker.WaitForExitAsync(CancellationToken.None).WaitAsync(TimeSpan.FromSeconds(6));
            }
        }
    }
}
