using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;

namespace NetFix.Services.Vpn;

internal sealed class VpnNativeBypass
{
    private static readonly string Helper = Path.Combine(AppContext.BaseDirectory, "Vpn", "NespamfixBypass.exe");
    private static readonly StringComparer IgnoreCase = StringComparer.OrdinalIgnoreCase;
    private const int CleanUnavailable = 3;
    private readonly Process _process;
    private int _stopRequested;
    internal string[] Paths { get; private set; }
    internal string Adapter { get; }
    internal IPAddress Address { get; }
    internal IPAddress? IPv6 { get; }
    internal bool IsRunning => Volatile.Read(ref _stopRequested) == 0 && !_process.HasExited;

    internal bool MatchesUplink((string Adapter, IPAddress IPv4, IPAddress? IPv6) uplink) =>
        Adapter == uplink.Adapter && Address.Equals(uplink.IPv4) && Equals(IPv6, uplink.IPv6);

    internal sealed class UnavailableException(string message, Exception? inner = null) : IOException(message, inner);

    internal sealed class UnconfirmedStopException(VpnNativeBypass session, Exception inner)
        : IOException("Контроллер прямого маршрута не подтвердил освобождение драйвера. Подключение остановлено.", inner)
    {
        internal VpnNativeBypass Session { get; } = session;
    }

    private VpnNativeBypass(Process process, string[] paths, string adapter, IPAddress address, IPAddress? ipv6)
    {
        _process = process;
        Paths = paths;
        Adapter = adapter;
        Address = address;
        IPv6 = ipv6;
    }

    internal static (string Adapter, IPAddress IPv4, IPAddress? IPv6) ReadUplink(string? previous)
    {
        string? adapterName = VpnRouteConflict.FindProbeUplink(previous);
        var adapter = NetworkInterface.GetAllNetworkInterfaces().FirstOrDefault(item => item.Name == adapterName);
        if (adapter is null) throw new IOException("Сетевой интерфейс для правила «Напрямую» недоступен.");
        var properties = adapter.GetIPProperties();
        var addresses = properties.UnicastAddresses.Where(item =>
            item.DuplicateAddressDetectionState == DuplicateAddressDetectionState.Preferred).Select(item => item.Address).ToArray();
        var ipv4 = addresses.FirstOrDefault(address => address.AddressFamily == AddressFamily.InterNetwork);
        if (ipv4 is null) throw new IOException("У основного интерфейса ещё нет IPv4-адреса.");
        var ipv6 = properties.GatewayAddresses.Any(item => item.Address.AddressFamily == AddressFamily.InterNetworkV6)
            ? addresses.FirstOrDefault(item => item.AddressFamily == AddressFamily.InterNetworkV6 && !item.IsIPv6LinkLocal) : null;
        return (adapter.Name, ipv4, ipv6);
    }

    internal static string[] ResolvePaths(VpnOptions options)
    {
        var names = VpnProfiles.AppNames(options.Applications).ToHashSet(IgnoreCase);
        var matches = VpnApplications.List(options.ApplicationFiles.Values).Applications
            .Where(app => names.Contains(app.Name)).ToArray();
        var missing = names.Except(matches.Select(app => app.Name), IgnoreCase).Order(IgnoreCase).ToArray();
        if (missing.Length != 0)
            throw new IOException($"Не найдены пути для правила «Напрямую»: {string.Join(", ", missing)}.");
        var paths = matches.Select(app => app.Image).ToArray();
        var family = new CodexFamily();
        foreach (var path in paths) family.IncludeRoot(path);
        return paths.Concat(family.Paths).Distinct(IgnoreCase).Order(IgnoreCase).ToArray();
    }

    internal static string[] ResolveProtectedRoots(VpnOptions options, string[] live)
    {
        var names = VpnProfiles.AppNames(options.Applications).ToHashSet(IgnoreCase);
        var saved = options.ApplicationFiles.Values.Where(path => VpnApplications.IsLocalExecutable(path) &&
            names.Contains(Path.GetFileName(path))).ToArray();
        var installed = VpnApplications.List(saved).Applications
            .Where(app => names.Contains(app.Name)).Select(app => app.Image);
        return MergeProtectedRoots(installed.Concat(saved.SelectMany(VpnPackagePaths.CurrentImages)), live);
    }

    internal static string[] MergeProtectedRoots(IEnumerable<string> known, string[] live)
    {
        // A live image is already validated against the name and process creation
        // time in VpnProcessTree. Retain its path across exits until the file moves.
        var roots = known.Where(File.Exists).Concat(live).ToHashSet(IgnoreCase);
        foreach (var path in roots.Where(p => IgnoreCase.Equals(Path.GetFileName(p), "codex.exe")).ToArray())
        {
            // The Store launcher and the network client share their basename.
            var client = Path.Combine(Path.GetDirectoryName(path)!, "resources", "codex.exe");
            if (File.Exists(client)) roots.Add(client);
        }
        return roots.Order(IgnoreCase).ToArray();
    }

    internal static async Task<VpnNativeBypass> StartAsync(string[] paths,
        (string Adapter, IPAddress IPv4, IPAddress? IPv6) uplink, CancellationToken token, string[]? protectedChildren = null)
    {
        bool selected = protectedChildren is not null;
        if (!File.Exists(Helper)) throw new UnavailableException("Контроллер прямого маршрута отсутствует в сборке.");
        var startInfo = new ProcessStartInfo(Helper)
        {
            UseShellExecute = false, CreateNoWindow = true,
            RedirectStandardInput = true, RedirectStandardOutput = true, RedirectStandardError = true,
            ArgumentList = { "-internet4", uplink.IPv4.ToString() },
        };
        if (uplink.IPv6 is not null)
        {
            startInfo.ArgumentList.Add("-internet6");
            startInfo.ArgumentList.Add(uplink.IPv6.ToString());
        }
        if (selected) startInfo.ArgumentList.Add("-selected");
        startInfo.ArgumentList.Add("--");
        foreach (var path in paths.Union(protectedChildren ?? [], IgnoreCase)) startInfo.ArgumentList.Add(path);
        Process process;
        try { process = Process.Start(startInfo) ?? throw new UnavailableException("Контроллер прямого маршрута не запустился."); }
        catch (Win32Exception ex) { throw new UnavailableException("Windows не запустила контроллер прямого маршрута.", ex); }
        var session = new VpnNativeBypass(process, paths, uplink.Adapter, uplink.IPv4, uplink.IPv6);
        try
        {
            process.ErrorDataReceived += (_, e) =>
            {
                if (e.Data is { Length: > 0 } error) ServiceDebugLog.Write("vpn", ServiceDebugLog.Compact(error));
            };
            process.BeginErrorReadLine();
            using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
            timeout.CancelAfter(TimeSpan.FromSeconds(35));
            if (await process.StandardOutput.ReadLineAsync(timeout.Token) != (selected ? "READY-SELECTED" : "READY") || process.HasExited)
                throw new IOException("Драйвер прямого маршрута не запустился.");
            return session;
        }
        catch (Exception startup)
        {
            try { await session.StopAsync(); }
            catch (Exception cleanup) { throw new UnconfirmedStopException(session, cleanup); }
            token.ThrowIfCancellationRequested();
            throw new UnavailableException(selected
                ? "Не удалось привязать выбранные приложения к VPN. Прямой выход заблокирован."
                : "Драйвер прямого маршрута не подтвердил готовность. Подробности в журнале VPN.", startup);
        }
    }

    internal async Task UpdateProtectedPathsAsync(string[] roots, string[] descendants, CancellationToken token)
    {
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(token);
        timeout.CancelAfter(TimeSpan.FromSeconds(8));
        try
        {
            string json = System.Text.Json.JsonSerializer.Serialize(roots.Union(descendants, IgnoreCase).ToArray());
            await _process.StandardInput.WriteLineAsync(json.AsMemory(), timeout.Token);
            if (await _process.StandardOutput.ReadLineAsync(timeout.Token) != "UPDATED")
                throw new IOException("Драйвер не подтвердил обновление списка приложений.");
            Paths = roots;
        }
        catch
        {
            // A late acknowledgement must never be accepted for another path set.
            RequestStop();
            throw;
        }
    }

    internal async Task StopAsync()
    {
        RequestStop();
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(23));
        await _process.WaitForExitAsync(timeout.Token);
        if (_process.ExitCode is not (0 or CleanUnavailable))
            throw new IOException($"Контроллер прямого маршрута завершился с кодом {_process.ExitCode}.");
        _process.Dispose();
    }

    internal void RequestStop()
    {
        if (Interlocked.Exchange(ref _stopRequested, 1) != 0) return;
        try { _process.StandardInput.Close(); } catch (IOException) { }
    }
}
