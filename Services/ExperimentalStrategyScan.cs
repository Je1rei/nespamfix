using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.NetworkInformation;
using System.Runtime.InteropServices;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Unicode;
using Microsoft.Win32.SafeHandles;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static class ExperimentalStrategyScan
{
    private const int Repeats = 3;
    private sealed record Endpoint(string Label, string Url, HttpStatusCode Expected, bool ApplyStrategy = false);

    private static readonly Endpoint[] Endpoints =
    [
        new("Контрольный сайт", "https://example.com/", HttpStatusCode.OK),
        new("YouTube HTTPS", "https://www.youtube.com/generate_204", HttpStatusCode.NoContent, ApplyStrategy: true),
        new("Discord HTTPS", "https://discord.com/api/v10/gateway", HttpStatusCode.OK, ApplyStrategy: true),
    ];

    private static int _running;
    public static bool IsRunning => Volatile.Read(ref _running) != 0;

    public sealed record Check(string Service, int Round, bool Success, double? Milliseconds, string Detail);

    public sealed record Attempt(string Name, IReadOnlyList<Check> Checks, string? Failure = null)
    {
        public int Passed => Checks.Count(check => check.Success);
        public bool FullyPassed => Failure is null && Checks.Count == Endpoints.Length * Repeats && Passed == Checks.Count;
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
        bool Cancelled, Attempt? Baseline, IReadOnlyList<Attempt> Candidates, IReadOnlyList<Attempt> Confirmation);

    public static async Task<Report> RunAsync(string zapretPath, IProgress<string>? progress, CancellationToken token)
    {
        if (Interlocked.CompareExchange(ref _running, 1, 0) != 0)
            throw new InvalidOperationException("Подбор стратегий уже выполняется.");

        try { return await RunOnceAsync(zapretPath, progress, token).ConfigureAwait(false); }
        finally { Volatile.Write(ref _running, 0); }
    }

    private static async Task<Report> RunOnceAsync(string zapretPath, IProgress<string>? progress, CancellationToken token)
    {
        if (!string.Equals(zapretPath, ZapretPaths.ServiceBatFor(ZapretPaths.GenerationV2), StringComparison.OrdinalIgnoreCase) ||
            !ZapretPaths.IsInstalled(ZapretPaths.GenerationV2))
            throw new InvalidOperationException("Подбор доступен для установленного и выбранного Zapret 2.");

        var candidates = ExperimentalStrategyCandidate.Generate();
        var domains = string.Join(",", Endpoints.Where(endpoint => endpoint.ApplyStrategy).Select(endpoint => new Uri(endpoint.Url).Host));

        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(TimeSpan.FromMinutes(3));
        var cancellation = limit.Token;
        cancellation.ThrowIfCancellationRequested();
        if (VpnRuntime.Instance.IsConnected || await VpnRuntime.Instance.IsKillSwitchArmedAsync(cancellation).ConfigureAwait(false))
            throw new InvalidOperationException("Для подбора отключите VPN и снимите блокировку киллсвитча.");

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
        }) { Timeout = Timeout.InfiniteTimeSpan };

        var clock = Stopwatch.StartNew();
        var results = new List<Attempt>();
        var confirmation = new List<Attempt>();
        Attempt? baseline = null;
        ExperimentalStrategyCandidate? winner = null;
        string? failure = null;
        bool restore = false, restored = true, cancelled = false;
        try
        {
            if (originalPid.HasValue)
            {
                progress?.Report("Временно останавливаю службу Nespamfix Zapret.");
                restore = true;
                service!.Stop();
                await service.WaitForStateAsync(OwnService.Stopped, cancellation).ConfigureAwait(false);
            }

            EnsureNoOtherPreset(null);
            progress?.Report("Проверяю соединение без стратегии.");
            baseline = new Attempt("Без стратегии", await MeasureAsync(client, cancellation).ConfigureAwait(false));
            EnsureNoOtherPreset(null);
            for (int i = 0; i < candidates.Length; i++)
            {
                cancellation.ThrowIfCancellationRequested();
                EnsureNoOtherPreset(null);
                var candidate = candidates[i];
                progress?.Report($"Проверяю вариант {i + 1} из {candidates.Length} · {candidate.Name}");
                results.Add(await RunCandidateAsync(client, candidate, domains, cancellation).ConfigureAwait(false));
                EnsureNoOtherPreset(null);
            }

            if (!baseline.FullyPassed)
            {
                foreach (var result in Rank(results).Where(result => result.FullyPassed).Take(2))
                {
                    var candidate = candidates.Single(item => item.Name == result.Name);
                    progress?.Report($"Повторно проверяю · {candidate.Name}");
                    confirmation.Add(await RunCandidateAsync(client, candidate, domains, cancellation).ConfigureAwait(false));
                    EnsureNoOtherPreset(null);
                }

                var best = Rank(confirmation).FirstOrDefault(result => result.FullyPassed);
                if (best is not null) winner = candidates.Single(item => item.Name == best.Name);
            }
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
        {
            cancelled = token.IsCancellationRequested;
            failure = cancelled ? "Подбор остановлен." : "Истекло время подбора.";
        }
        catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or IOException or TimeoutException)
        {
            failure = ex is Win32Exception native
                ? $"Не удалось завершить подбор. Код Windows {native.NativeErrorCode}."
                : ex is StrategyConflictException
                    ? "Подбор остановлен, поскольку другой процесс Zapret начал работу."
                    : "Не удалось безопасно завершить подбор.";
        }
        finally
        {
            if (restore)
            {
                progress?.Report("Восстанавливаю работу исходной службы.");
                try { await service!.RestoreAsync().ConfigureAwait(false); }
                catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or OperationCanceledException or TimeoutException)
                {
                    restored = false;
                }
            }
        }

        if (failure is not null || !restored) winner = null;
        var summary = failure ?? (baseline?.FullyPassed == true
            ? "Без стратегии пройдены все проверки. На этом соединении смена стратегии не требуется."
            : winner is not null
                ? $"Стратегия {winner.Name} прошла основную и повторную проверки на текущем соединении."
                : results.All(result => result.Failure is not null && result.Checks.Count == 0)
                    ? "Не удалось запустить ни один вариант. Проверьте установку Zapret 2."
                    : "Ни один вариант не прошёл основную и повторную проверки.");
        if (!restored)
            summary += " Не удалось вернуть запущенную службу Nespamfix Zapret.";

        var folder = Path.Combine(ForkIdentity.DataRoot, "logs");
        Directory.CreateDirectory(folder);
        var reportPath = Path.Combine(folder, $"strategy-scan-{DateTime.UtcNow:yyyyMMdd-HHmmss}-{Guid.NewGuid():N}.json");
        var strategyPath = winner is null ? null : Path.ChangeExtension(reportPath, ".bat");
        if (winner is not null)
            await File.WriteAllTextAsync(strategyPath!, winner.ToStrategyFile(domains), CancellationToken.None).ConfigureAwait(false);
        var report = new Report(winner?.Name, reportPath, strategyPath, summary, restored, cancelled,
            baseline, Rank(results), Rank(confirmation));
        var reportData = new
        {
            TimeUtc = DateTimeOffset.UtcNow,
            DurationSeconds = Math.Round(clock.Elapsed.TotalSeconds, 1),
            WindowsBuild = Environment.OSVersion.Version.Build,
            Architecture = RuntimeInformation.OSArchitecture.ToString(),
            ActiveLinkTypes = NetworkInterface.GetAllNetworkInterfaces()
                .Where(adapter => adapter.OperationalStatus == OperationalStatus.Up && adapter.NetworkInterfaceType != NetworkInterfaceType.Loopback)
                .Select(adapter => adapter.NetworkInterfaceType.ToString()).Distinct().Order().ToArray(),
            GeneratedCandidates = candidates.Select(candidate => candidate.Name).ToArray(),
            report.Summary,
            report.Winner,
            WinnerStrategyFile = strategyPath is null ? null : Path.GetFileName(strategyPath),
            report.Restored,
            report.Cancelled,
            report.Baseline,
            report.Candidates,
            report.Confirmation,
        };
        var json = JsonSerializer.Serialize(reportData, new JsonSerializerOptions
        {
            WriteIndented = true,
            Encoder = JavaScriptEncoder.Create(UnicodeRanges.BasicLatin, UnicodeRanges.Cyrillic),
        });
        await File.WriteAllTextAsync(reportPath, json, CancellationToken.None).ConfigureAwait(false);
        return report;
    }

    private static Attempt[] Rank(IEnumerable<Attempt> attempts) => attempts.OrderByDescending(item => item.FullyPassed)
        .ThenByDescending(item => item.Passed).ThenBy(item => item.MedianMilliseconds ?? double.MaxValue).ToArray();

    private static async Task<Attempt> RunCandidateAsync(HttpClient client, ExperimentalStrategyCandidate candidate,
        string domains, CancellationToken token)
    {
        var checks = new List<Check>();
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
                for (int i = 1; i <= Repeats && !child.HasExited; i++)
                    checks.AddRange(await Task.WhenAll(Endpoints.Select(endpoint => ProbeAsync(client, endpoint, i, token)))
                        .ConfigureAwait(false));
                return new Attempt(candidate.Name, checks, child.HasExited ? $"Процесс завершился с кодом {child.ExitCode}." : null);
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
                : "Вариант не удалось запустить.");
        }
    }

    private static async Task<IReadOnlyList<Check>> MeasureAsync(HttpClient client, CancellationToken token)
    {
        var checks = new List<Check>();
        for (int i = 1; i <= Repeats; i++)
            checks.AddRange(await Task.WhenAll(Endpoints.Select(endpoint => ProbeAsync(client, endpoint, i, token)))
                .ConfigureAwait(false));
        return checks;
    }

    private static async Task<Check> ProbeAsync(HttpClient client, Endpoint endpoint, int round, CancellationToken token)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(4.5));
        using var request = new HttpRequestMessage(HttpMethod.Get, endpoint.Url);
        request.Headers.ConnectionClose = true;
        var clock = Stopwatch.StartNew();
        try
        {
            using var response = await client.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, deadline.Token)
                .ConfigureAwait(false);
            bool success = response.StatusCode == endpoint.Expected;
            return new Check(endpoint.Label, round, success, Math.Round(clock.Elapsed.TotalMilliseconds, 1),
                $"HTTP {(int)response.StatusCode}");
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested)
        {
            return new Check(endpoint.Label, round, false, null, "Тайм-аут");
        }
        catch (HttpRequestException ex)
        {
            var reason = ex.HttpRequestError switch
            {
                HttpRequestError.NameResolutionError => "Ошибка DNS",
                HttpRequestError.SecureConnectionError => "Ошибка TLS",
                HttpRequestError.ConnectionError => "Ошибка соединения",
                _ => "Ошибка HTTP",
            };
            return new Check(endpoint.Label, round, false, null, reason);
        }
    }

    private static void EnsureNoOtherPreset(int? ownServicePid)
    {
        if (VpnRuntime.Instance.IsConnected)
            throw new StrategyConflictException();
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

    private sealed class StrategyConflictException() : InvalidOperationException(
        "Для подбора остановите другие запущенные экземпляры Zapret или VPN.");

    private sealed class OwnService : IDisposable
    {
        private readonly ServiceHandle handle;

        private OwnService(ServiceHandle handle) => this.handle = handle;

        private const uint StopControl = 1;
        public const uint Stopped = 1;
        public const uint StartPending = 2;
        public const uint StopPending = 3;
        public const uint Running = 4;

        public static OwnService? Open()
        {
            using var manager = OpenSCManager(null, null, 1);
            if (manager.IsInvalid) throw new Win32Exception();
            var service = OpenService(manager, ZapretServiceController.SERVICE_NAME, 4 | 16 | 32);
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

        public async Task RestoreAsync()
        {
            var state = ReadStatus().Status.CurrentState;
            if (state == StopPending)
            {
                await WaitForStateAsync(Stopped, CancellationToken.None).ConfigureAwait(false);
                state = Stopped;
            }
            if (state == Running) return;
            if (state == Stopped && !StartService(handle, 0, nint.Zero) && Marshal.GetLastWin32Error() != 1056)
                throw new Win32Exception();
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
