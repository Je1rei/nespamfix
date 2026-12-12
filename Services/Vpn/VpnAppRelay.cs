using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Threading.Channels;

namespace NetFix.Services.Vpn;

internal sealed class VpnAppRelay : IDisposable
{
    internal const string WorkerFileName = "NespamfixVpnRelay.exe";
    internal const string WorkerArgument = "--vpn-relay-worker";
    private static readonly string WorkerPath = Path.Combine(AppContext.BaseDirectory, WorkerFileName);
    private static readonly string PackagePath = Path.Combine(AppContext.BaseDirectory, "Vpn", "ProxyBridge");
    private const string CoreName = "ProxyBridgeCore.dll";
    private static readonly (string Name, string Sha256)[] Package =
    [
        (CoreName, "0E94DD60C1EAB81F37C8F571E31B7D410DE0187B5D053B78844C17E0BB68F2E3"),
        ("WinDivert.dll", "C1E060EE19444A259B2162F8AF0F3FE8C4428A1C6F694DCE20DE194AC8D7D9A2"),
        ("WinDivert64.sys", "8DA085332782708D8767BCACE5327A6EC7283C17CFB85E40B03CD2323A90DDC2"),
    ];

    private readonly EngineJob _job;
    private readonly SemaphoreSlim _commands = new(1, 1);
    private int _stopRequested;
    private int _disposed;
    internal Process Process { get; }
    internal static bool IsAvailable => OperatingSystem.IsWindows() && File.Exists(WorkerPath) &&
        Package.All(file => File.Exists(Path.Combine(PackagePath, file.Name)));

    private enum CommandKind { Start, Update, Stop }
    private sealed record Command(CommandKind Kind, int Port = 0, VpnAppMode Mode = VpnAppMode.All,
        string[]? RootNames = null, string[]? ExactPaths = null, string[]? ServicePaths = null);

    private VpnAppRelay(Process process, EngineJob job)
    {
        Process = process;
        _job = job;
    }

    internal static async Task<VpnAppRelay> StartAsync(int socksPort, VpnAppMode mode, string[] rootNames,
        string[] exactPaths, string[] servicePaths, CancellationToken token)
    {
        if (!IsAvailable)
            throw new IOException("В архиве отсутствует компонент маршрутизации VPN по приложениям.");
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(25));
        var job = new EngineJob();
        var startup = new ProcessStartInfo(WorkerPath)
        {
            ArgumentList = { WorkerArgument },
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            StandardInputEncoding = new UTF8Encoding(false), StandardOutputEncoding = Encoding.UTF8, StandardErrorEncoding = Encoding.UTF8,
            WorkingDirectory = PackagePath,
        };
        VpnAppRelay? relay = null;
        try
        {
            var process = Process.Start(startup) ?? throw new IOException("Не удалось запустить маршрутизацию VPN.");
            relay = new VpnAppRelay(process, job);
            job.Attach(process);
            process.ErrorDataReceived += (_, e) =>
            {
                if (e.Data is not { Length: < 2048 } data || !data.StartsWith("ROUTE ", StringComparison.Ordinal)) return;
                try
                {
                    if (JsonSerializer.Deserialize<ServiceRouteLog.RelayEvent>(data.AsSpan(6)) is { } item)
                        ServiceRouteLog.Enqueue(ServiceRouteLog.DescribeRelay(item));
                }
                catch (JsonException) { }
            };
            process.BeginErrorReadLine();
            await relay.ExchangeAsync(new Command(CommandKind.Start, socksPort, mode, rootNames, exactPaths, servicePaths),
                "RELAY_READY", deadline.Token).ConfigureAwait(false);
            return relay;
        }
        catch
        {
            if (relay is null) job.Dispose();
            else
            {
                try { await relay.StopAsync().ConfigureAwait(false); }
                finally { relay.Dispose(); }
            }
            throw;
        }
    }

    internal async Task UpdateApplicationsAsync(string[] rootNames, string[] exactPaths, CancellationToken token)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
        deadline.CancelAfter(TimeSpan.FromSeconds(4));
        try
        {
            await ExchangeAsync(new Command(CommandKind.Update, RootNames: rootNames, ExactPaths: exactPaths),
                "RELAY_UPDATED", deadline.Token).ConfigureAwait(false);
        }
        catch (OperationCanceledException)
        {
            // A late response cannot be allowed to acknowledge a different update.
            RequestStop();
            token.ThrowIfCancellationRequested();
            throw new IOException("Маршрутизация VPN не подтвердила обновление приложений.");
        }
    }

    private async Task ExchangeAsync(Command request, string expected, CancellationToken token)
    {
        await _commands.WaitAsync(token).ConfigureAwait(false);
        try
        {
            if (Volatile.Read(ref _stopRequested) != 0 || Process.HasExited)
                throw new IOException("Процесс маршрутизации VPN завершился.");
            await Process.StandardInput.WriteLineAsync(JsonSerializer.Serialize(request).AsMemory(), token).ConfigureAwait(false);
            await Process.StandardInput.FlushAsync(token).ConfigureAwait(false);
            string? reply = await Process.StandardOutput.ReadLineAsync(token).ConfigureAwait(false);
            if (reply == expected) return;
            throw new IOException(reply switch
            {
                "RELAY_PACKAGE_INVALID" => "Изменены файлы компонента VPN. Распакуйте официальную сборку заново.",
                "RELAY_FIREWALL_ERROR" => "Не удалось настроить локальные правила брандмауэра для VPN.",
                "RELAY_BUSY" => "Маршрутизацию VPN уже использует другой экземпляр Nespamfix.",
                "RELAY_INVALID_RULE" => "Список приложений содержит путь, который маршрутизация VPN не поддерживает.",
                _ => "Процесс маршрутизации VPN не подтвердил операцию.",
            });
        }
        finally { _commands.Release(); }
    }

    internal void RequestStop()
    {
        if (Interlocked.Exchange(ref _stopRequested, 1) != 0) return;
        _ = Task.Run(() =>
        {
            try { Process.StandardInput.Close(); }
            catch (Exception ex) when (ex is IOException or InvalidOperationException) { }
        });
    }

    internal async Task StopAsync()
    {
        try
        {
            if (Volatile.Read(ref _stopRequested) == 0 && !Process.HasExited)
            {
                using var stop = new CancellationTokenSource(TimeSpan.FromSeconds(2));
                try { await ExchangeAsync(new Command(CommandKind.Stop), "RELAY_STOPPING", stop.Token).ConfigureAwait(false); }
                catch (Exception ex) when (ex is IOException or InvalidOperationException or OperationCanceledException) { }
            }
            RequestStop();
            if (!Process.HasExited)
            {
                using var wait = new CancellationTokenSource(TimeSpan.FromSeconds(10));
                try { await Process.WaitForExitAsync(wait.Token).ConfigureAwait(false); }
                catch (OperationCanceledException)
                {
                    if (!Process.HasExited) Process.Kill(entireProcessTree: true);
                    await Process.WaitForExitAsync().ConfigureAwait(false);
                }
            }
        }
        finally
        {
            if (Process.HasExited)
                await CleanupStaleAsync(CancellationToken.None).ConfigureAwait(false);
        }
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref _disposed, 1) != 0) return;
        RequestStop();
        _job.Dispose();
        Process.Dispose();
    }

    internal static async Task CleanupStaleAsync(CancellationToken token)
    {
        if (!OperatingSystem.IsWindows()) return;
        await Task.Run(() =>
        {
            using var mutex = VpnAppRelayPlatform.CreateMutex();
            if (!VpnAppRelayPlatform.TryAcquire(mutex)) return;
            try
            {
                if (!VpnAppRelayPlatform.IsWorkerRunning(WorkerPath))
                    VpnAppRelayPlatform.RemoveOwnedFirewallRules(WorkerPath);
            }
            finally { mutex.ReleaseMutex(); }
        }, token).ConfigureAwait(false);
    }

    internal static int RunWorker()
    {
        Console.InputEncoding = new UTF8Encoding(false);
        Console.OutputEncoding = new UTF8Encoding(false);
        if (!string.Equals(Environment.ProcessPath, WorkerPath, StringComparison.OrdinalIgnoreCase)) return 2;
        using var mutex = VpnAppRelayPlatform.CreateMutex();
        if (!VpnAppRelayPlatform.TryAcquire(mutex)) { Reply("RELAY_BUSY"); return 1; }
        var packageLocks = new List<FileStream>();
        bool started = false;
        bool nativeStartAttempted = false;
        bool firewallAttempted = false;
        try
        {
            var start = ReadCommand();
            if (start is not { Kind: CommandKind.Start, Mode: VpnAppMode.ExceptSelected or VpnAppMode.OnlySelected,
                    Port: >= 1024 and <= 65535 })
                return 2;
            string applications = BuildApplicationList(start.RootNames, start.ExactPaths);
            string services = BuildApplicationList([], (start.ServicePaths ?? []).Append(WorkerPath).ToArray());
            try
            {
                foreach (var file in Package)
                {
                    var stream = File.Open(Path.Combine(PackagePath, file.Name), FileMode.Open, FileAccess.Read, FileShare.Read);
                    packageLocks.Add(stream);
                    if (!Convert.ToHexString(SHA256.HashData(stream)).Equals(file.Sha256, StringComparison.Ordinal))
                        throw new InvalidDataException();
                }
                NativeLibrary.SetDllImportResolver(typeof(VpnAppRelay).Assembly, ResolveLibrary);
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                Reply("RELAY_PACKAGE_INVALID");
                return 1;
            }

            firewallAttempted = true;
            try { VpnAppRelayPlatform.PrepareFirewall(WorkerPath); }
            catch (Exception) { Reply("RELAY_FIREWALL_ERROR"); return 1; }
            uint proxy = Bridge.AddProxy(1, "127.0.0.1", (ushort)start.Port, "", "", false);
            if (proxy == 0) throw new IOException();
            Add(services, "*", "*", Bridge.Direct);
            bool onlySelected = start.Mode == VpnAppMode.OnlySelected;
            int appAction = onlySelected ? Bridge.Proxy : Bridge.Direct;
            uint appProxy = onlySelected ? proxy : 0;
            uint appRule = Add(applications, "*", "*", appAction, appProxy);
            if (onlySelected)
                Add("*", "*", "*", Bridge.Direct);
            else
            {
                Add("*", "*", "53", Bridge.Proxy, proxy);
                Add("*", "0.0.0.0/8;127.0.0.0/8;10.0.0.0/8;169.254.0.0/16;172.16.0.0/12;192.168.0.0/16;224.0.0.0/4;255.255.255.255;::1;fc00::/7;fe80::/10;ff00::/8",
                    "*", Bridge.Direct);
                Add("*", "*", "*", Bridge.Proxy, proxy);
            }
            try
            {
                Bridge.SetConnectionCallback(Callback);
                _ = Task.Run(WriteObservationsAsync);
            }
            catch (EntryPointNotFoundException) { }
            nativeStartAttempted = true;
            started = Bridge.Start();
            if (!started || !VpnAppRelayPlatform.WaitForRelayPorts()) throw new IOException();
            Reply("RELAY_READY");

            while (ReadCommand() is { } command)
            {
                if (command.Kind == CommandKind.Stop) { Reply("RELAY_STOPPING"); break; }
                if (command.Kind != CommandKind.Update) throw new InvalidDataException();
                try
                {
                    applications = BuildApplicationList(command.RootNames, command.ExactPaths);
                    Reply(Bridge.EditRule(appRule, applications, "*", "*", "*", Bridge.Both, appAction, appProxy, false)
                        ? "RELAY_UPDATED" : "RELAY_ERROR");
                }
                catch (InvalidDataException) { Reply("RELAY_INVALID_RULE"); }
            }
            return 0;
        }
        catch (InvalidDataException) { Reply("RELAY_INVALID_RULE"); return 1; }
        catch (Exception) { Reply("RELAY_ERROR"); return 1; }
        finally
        {
            try
            {
                // A failed native start may leave its asynchronous firewall check running until exit.
                // The parent reconciles after the worker exits in that case.
                bool nativeStopped = started && Bridge.Stop();
                if (firewallAttempted && (nativeStopped || !nativeStartAttempted))
                    VpnAppRelayPlatform.RemoveOwnedFirewallRules(WorkerPath);
            }
            catch (Exception ex)
            {
                ServiceDebugLog.Write("vpn", $"Не удалось завершить очистку маршрутизации VPN ({ex.GetType().Name}).");
            }
            finally
            {
                foreach (var packageLock in packageLocks) packageLock.Dispose();
                mutex.ReleaseMutex();
            }
        }
    }

    // Keep callbacks alive until process exit. Never write into the command/response pipe.
    private static readonly Bridge.ConnectionCallback Callback = Observe;
    private static readonly Channel<ServiceRouteLog.RelayEvent> Observations =
        Channel.CreateBounded<ServiceRouteLog.RelayEvent>(256);

    private static void Observe(nint file, uint pid, nint destination, ushort port, nint info)
    {
        try
        {
            if (ServiceRouteLog.ParseRelay(Marshal.PtrToStringUTF8(file) ?? "", pid,
                Marshal.PtrToStringUTF8(destination) ?? "", port, Marshal.PtrToStringUTF8(info) ?? "") is { } item)
                Observations.Writer.TryWrite(item);
        }
        catch (Exception) { } // No managed exception may cross the native callback boundary.
    }

    private static async Task WriteObservationsAsync()
    {
        try
        {
            await foreach (var item in Observations.Reader.ReadAllAsync())
                await Console.Error.WriteLineAsync("ROUTE " + JsonSerializer.Serialize(item));
        }
        catch (IOException) { }
    }

    private static Command? ReadCommand() => Console.ReadLine() is { } line
        ? JsonSerializer.Deserialize<Command>(line) ?? throw new InvalidDataException()
        : null;

    private static void Reply(string reply)
    {
        try { Console.WriteLine(reply); Console.Out.Flush(); }
        catch (IOException) { }
    }

    private static string BuildApplicationList(string[]? names, string[]? paths)
    {
        static bool Safe(string value) => value.Length > 0 && value.AsSpan().Trim().SequenceEqual(value) &&
            !value.Any(char.IsControl) && value.IndexOfAny([';', ',', '*', '?', '"']) < 0;

        var rootNames = names ?? [];
        var exactPaths = paths ?? [];
        if (rootNames.Any(name => !Safe(name) || Path.GetFileName(name) != name || !name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) ||
            exactPaths.Any(path => !Safe(path) || !VpnApplications.IsLocalExecutable(path)))
            throw new InvalidDataException();
        // A non-existent executable token keeps an empty rule from turning into the native wildcard.
        string list = string.Join(';', rootNames.Concat(exactPaths.Select(Path.GetFullPath)).Distinct(StringComparer.OrdinalIgnoreCase));
        if (Encoding.UTF8.GetByteCount(list) >= 24576) throw new InvalidDataException();
        return list.Length == 0 ? "Nespamfix-EmptyRelaySelection-1c73c9.exe" : list;
    }

    private static uint Add(string applications, string hosts, string ports, int action, uint proxy = 0)
    {
        uint id = Bridge.AddRule(applications, hosts, ports, "*", Bridge.Both, action, proxy, false);
        return id != 0 ? id : throw new IOException();
    }

    private static nint ResolveLibrary(string name, Assembly assembly, DllImportSearchPath? _) =>
        name == CoreName
            ? NativeLibrary.Load(Path.Combine(PackagePath, CoreName), assembly,
                DllImportSearchPath.UseDllDirectoryForDependencies | DllImportSearchPath.System32)
            : 0;

    private static class Bridge
    {
        internal const int Both = 2;
        internal const int Direct = 1;
        internal const int Proxy = 0;

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        internal delegate void ConnectionCallback(nint file, uint pid, nint destination, ushort port, nint info);

        [DllImport(CoreName, EntryPoint = "ProxyBridge_SetConnectionCallback", CallingConvention = CallingConvention.Cdecl)]
        internal static extern void SetConnectionCallback(ConnectionCallback callback);

        [DllImport(CoreName, EntryPoint = "ProxyBridge_AddProxyConfig", CallingConvention = CallingConvention.Cdecl)]
        internal static extern uint AddProxy(int type, [MarshalAs(UnmanagedType.LPUTF8Str)] string address, ushort port,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string user, [MarshalAs(UnmanagedType.LPUTF8Str)] string password, bool resolveViaProxy);

        [DllImport(CoreName, EntryPoint = "ProxyBridge_AddRule", CallingConvention = CallingConvention.Cdecl)]
        internal static extern uint AddRule([MarshalAs(UnmanagedType.LPUTF8Str)] string applications,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string hosts, [MarshalAs(UnmanagedType.LPUTF8Str)] string ports,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string domains, int protocol, int action, uint configId, bool proxyLocalhost);

        [DllImport(CoreName, EntryPoint = "ProxyBridge_EditRule", CallingConvention = CallingConvention.Cdecl)]
        internal static extern bool EditRule(uint ruleId, [MarshalAs(UnmanagedType.LPUTF8Str)] string applications,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string hosts, [MarshalAs(UnmanagedType.LPUTF8Str)] string ports,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string domains, int protocol, int action, uint configId, bool proxyLocalhost);

        [DllImport(CoreName, EntryPoint = "ProxyBridge_Start", CallingConvention = CallingConvention.Cdecl)]
        internal static extern bool Start();

        [DllImport(CoreName, EntryPoint = "ProxyBridge_Stop", CallingConvention = CallingConvention.Cdecl)]
        internal static extern bool Stop();
    }
}
