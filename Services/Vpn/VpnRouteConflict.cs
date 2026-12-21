using System.Net;
using System.Buffers.Binary;
using System.Diagnostics;
using System.IO;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;

namespace NetFix.Services.Vpn;

internal sealed class VpnConflictException(string adapterName)
    : InvalidOperationException($"Активно подключение «{adapterName}». Отключите его, чтобы включить VPN Nespamfix.")
{
    internal string AdapterName { get; } = adapterName;
}

internal static class VpnRouteConflict
{
    // Two unrelated destination networks reduce false positives from a single specific route.
    private static readonly uint FirstDestination = ToNativeAddress("104.16.0.1");
    private static readonly uint SecondDestination = ToNativeAddress("142.250.0.1");

    internal static bool TunnelRoutesReady(int index, string? resolver)
    {
        uint Lookup(uint destination) => GetBestInterface(destination, out uint best) == 0 ? best : 0;
        return RoutesReady(index, Lookup(FirstDestination), Lookup(SecondDestination),
            resolver is null ? null : Lookup(ToNativeAddress(resolver)));
    }

    // A specific route can override one sample. Never treat a failed lookup as a working route.
    internal static bool RoutesReady(int index, uint first, uint second, uint? dns) =>
        index > 0 && first != 0 && second != 0 && (first == index || second == index) &&
        (dns is null || dns == index);

    public static string? FindActiveVpn(string ownAdapterName)
    {
        if (!OperatingSystem.IsWindows()) return null;
        if (FindConnectedWindowsVpn() is { } windowsVpn)
            return string.IsNullOrWhiteSpace(windowsVpn.EntryName) ? "VPN Windows" : windowsVpn.EntryName;
        uint? bestIndex =
            GetBestInterface(FirstDestination, out uint firstIndex) == 0 && firstIndex != 0 &&
            GetBestInterface(SecondDestination, out uint secondIndex) == 0 && firstIndex == secondIndex
                ? firstIndex : null;
        var defaultRoutes = ReadDefaultRouteInterfaces();

        try
        {
            foreach (var adapter in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (adapter.OperationalStatus != OperationalStatus.Up ||
                    adapter.Name.Equals(ownAdapterName, StringComparison.OrdinalIgnoreCase) ||
                    !LooksLikeVpn(adapter) || IsWindowsTransitionAdapter(adapter))
                    continue;

                var properties = adapter.GetIPProperties();
                var index = properties.GetIPv4Properties()?.Index;
                // A competing default route can remain installed even when Windows picks Ethernet for our samples.
                if ((index is int ifIndex && (bestIndex == (uint)ifIndex || defaultRoutes.Contains((uint)ifIndex))) ||
                    properties.GatewayAddresses.Any(gateway => !gateway.Address.Equals(IPAddress.Any) &&
                        !gateway.Address.Equals(IPAddress.IPv6Any)) ||
                    IsKnownVpnAdapter(adapter) && properties.UnicastAddresses.Any(entry => IsUsableVpnAddress(entry.Address)))
                    return adapter.Name;
            }
        }
        catch (NetworkInformationException)
        {
            // Routing information can disappear while Windows changes network.
        }
        return null;
    }

    private static HashSet<uint> ReadDefaultRouteInterfaces()
    {
        const uint insufficientBuffer = 122;
        const int rowSize = 14 * sizeof(uint);
        const int tableCountSize = sizeof(uint);
        const int maximumTableSize = 16 * 1024 * 1024;
        const uint invalidRoute = 2;
        uint size = 0;
        if (GetIpForwardTable(null, ref size, false) != insufficientBuffer) return [];
        for (int attempt = 0; attempt < 2 && size is >= tableCountSize and <= maximumTableSize; attempt++)
        {
            var table = new byte[size];
            uint result = GetIpForwardTable(table, ref size, false);
            if (result == insufficientBuffer) continue;
            if (result != 0) return [];
            var interfaces = new HashSet<uint>();
            uint rowCount = BinaryPrimitives.ReadUInt32LittleEndian(table);
            if (rowCount > (table.Length - tableCountSize) / rowSize) return [];
            for (int i = 0; i < rowCount; i++)
            {
                var row = table.AsSpan(tableCountSize + i * rowSize, rowSize);
                uint destination = BinaryPrimitives.ReadUInt32LittleEndian(row);
                uint mask = BinaryPrimitives.ReadUInt32LittleEndian(row.Slice(sizeof(uint)));
                uint type = BinaryPrimitives.ReadUInt32LittleEndian(row.Slice(5 * sizeof(uint)));
                if (destination == 0 && mask == 0 && type != invalidRoute)
                    interfaces.Add(BinaryPrimitives.ReadUInt32LittleEndian(row.Slice(4 * sizeof(uint))));
            }
            return interfaces;
        }
        return [];
    }

    private static bool IsWindowsTransitionAdapter(NetworkInterface adapter) =>
        new[] { "Teredo", "ISATAP", "6to4" }.Any(name =>
            adapter.Name.Contains(name, StringComparison.OrdinalIgnoreCase) ||
            adapter.Description.Contains(name, StringComparison.OrdinalIgnoreCase));

    private static bool IsUsableVpnAddress(IPAddress address) =>
        !IPAddress.IsLoopback(address) && !address.Equals(IPAddress.Any) && !address.Equals(IPAddress.IPv6Any) &&
        !address.IsIPv6LinkLocal && !address.IsIPv6Multicast &&
        !(address.AddressFamily == AddressFamily.InterNetwork &&
            address.GetAddressBytes() is [169, 254, _, _]);

    internal static bool LooksLikeVpn(NetworkInterface adapter) =>
        adapter.NetworkInterfaceType == NetworkInterfaceType.Tunnel || IsKnownVpnAdapter(adapter);

    private static bool IsKnownVpnAdapter(NetworkInterface adapter) =>
        adapter.Name.Equals("Nespamfix VPN", StringComparison.OrdinalIgnoreCase) ||
        adapter.Name.StartsWith("happ-", StringComparison.OrdinalIgnoreCase) ||
        IsThroneTunName(adapter.Name) ||
        HasKnownVpnDriver(adapter);

    private static bool IsThroneTunName(string name)
    {
        const string prefix = "throne-tun";
        return name.Equals(prefix, StringComparison.OrdinalIgnoreCase) ||
            name.StartsWith(prefix + " ", StringComparison.OrdinalIgnoreCase) &&
            int.TryParse(name.AsSpan(prefix.Length + 1), out int suffix) && suffix > 0;
    }

    private static bool HasKnownVpnDriver(NetworkInterface adapter) =>
        adapter.Description.Contains("Happ Tunnel", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("Throne Tunnel", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("sing-tun", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("WireGuard", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("Wintun", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("OpenVPN", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("Tailscale", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("ZeroTier", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("TAP-Windows", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("TAP Adapter", StringComparison.OrdinalIgnoreCase);

    internal static bool CanDisconnectWindowsVpn(string name) =>
        FindConnectedWindowsVpn(name) is not null;

    internal static Guid? GetExternalAdapterForDisconnect(string name)
    {
        if (!AdminRights.IsElevated || name.Equals("Nespamfix VPN", StringComparison.OrdinalIgnoreCase)) return null;
        var matches = NetworkInterface.GetAllNetworkInterfaces().Where(adapter =>
            adapter.OperationalStatus == OperationalStatus.Up && HasKnownVpnDriver(adapter) &&
            adapter.Name.Equals(name, StringComparison.OrdinalIgnoreCase)).ToArray();
        return matches is [var adapter] && Guid.TryParse(adapter.Id, out var id) ? id : null;
    }

    internal static async Task DisableExternalAdapterAsync(string name, Guid id)
    {
        if (GetExternalAdapterForDisconnect(name) != id)
            throw new InvalidOperationException("Сетевой адаптер изменился. Повторите проверку.");

        string script = $$"""
            $ErrorActionPreference = 'Stop'
            $adapter = @(Get-NetAdapter -IncludeHidden | Where-Object {
                $_.InterfaceGuid -and ([guid]$_.InterfaceGuid) -eq [guid]'{{id:D}}'
            })
            if ($adapter.Count -ne 1 -or $adapter[0].HardwareInterface) { throw 'Expected a virtual VPN adapter.' }
            Disable-NetAdapter -InputObject $adapter[0] -Confirm:$false
            """;
        var start = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe"))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardError = true,
        };
        foreach (var argument in new[] { "-NoProfile", "-NonInteractive", "-EncodedCommand",
            Convert.ToBase64String(Encoding.Unicode.GetBytes(script)) })
            start.ArgumentList.Add(argument);
        using var process = Process.Start(start) ?? throw new InvalidOperationException("Windows не запустила отключение адаптера.");
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(15));
        var standardError = process.StandardError.ReadToEndAsync(timeout.Token);
        try { await process.WaitForExitAsync(timeout.Token).ConfigureAwait(false); }
        catch (OperationCanceledException)
        {
            if (!process.HasExited) process.Kill();
            throw new InvalidOperationException($"Windows не подтвердила отключение адаптера «{name}».");
        }
        if (process.ExitCode != 0 || GetExternalAdapterForDisconnect(name) == id)
        {
            ServiceDebugLog.Write("vpn", $"Отключение адаптера «{name}»: {ServiceDebugLog.Compact(await standardError.ConfigureAwait(false))}");
            throw new InvalidOperationException($"Не удалось отключить адаптер «{name}». Проверьте его состояние в сетевых подключениях.");
        }
    }

    internal static async Task DisconnectWindowsVpnAsync(string name)
    {
        const uint invalidHandle = 6;
        if (FindConnectedWindowsVpn(name) is not { } target) return;
        uint result = RasHangUpW(target.Handle);
        if (result == invalidHandle) return;
        if (result != 0) throw new InvalidOperationException($"Windows не отключила «{name}» (код {result}).");
        for (int attempt = 0; attempt < 30; attempt++)
        {
            if (FindConnectedWindowsVpn(name) is null) return;
            await Task.Delay(200).ConfigureAwait(false);
        }
        throw new InvalidOperationException($"Подключение «{name}» всё ещё активно.");
    }

    private static RasConnection? FindConnectedWindowsVpn(string? name = null)
    {
        const uint bufferTooSmall = 603;
        const uint maximumBufferSize = 1024 * 1024;
        int entrySize = Marshal.SizeOf<RasConnection>();
        uint bytes = (uint)entrySize;
        for (int attempt = 0; attempt < 2 && bytes <= maximumBufferSize; attempt++)
        {
            uint capacity = bytes;
            nint buffer = Marshal.AllocHGlobal((int)capacity);
            try
            {
                Marshal.WriteInt32(buffer, entrySize);
                uint result = RasEnumConnectionsW(buffer, ref bytes, out uint count);
                if (result == bufferTooSmall) continue;
                if (result != 0 || count > capacity / (uint)entrySize) return null;
                for (int i = 0; i < count; i++)
                {
                    var connection = Marshal.PtrToStructure<RasConnection>(buffer + i * entrySize);
                    if (string.Equals(connection.DeviceType, "vpn", StringComparison.OrdinalIgnoreCase) &&
                        (name is null || string.Equals(name, connection.EntryName, StringComparison.OrdinalIgnoreCase)))
                        return connection;
                }
                return null;
            }
            finally { Marshal.FreeHGlobal(buffer); }
        }
        return null;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode, Pack = 4)]
    private struct RasConnection
    {
        public uint Size;
        public nint Handle;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 257)] public string EntryName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 17)] public string DeviceType;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 129)] public string DeviceName;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string Phonebook;
        public uint SubEntry;
        public Guid EntryGuid;
        public uint Flags;
        public long Luid;
        public Guid CorrelationGuid;
    }

    [DllImport("rasapi32.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint RasEnumConnectionsW(nint connections, ref uint bytes, out uint count);

    [DllImport("rasapi32.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint RasHangUpW(nint connection);

    internal static string? FindProbeUplink(string? previousName = null)
    {
        try
        {
            var uplinks = NetworkInterface.GetAllNetworkInterfaces().Where(adapter =>
                adapter.OperationalStatus == OperationalStatus.Up &&
                adapter.NetworkInterfaceType != NetworkInterfaceType.Loopback && !LooksLikeVpn(adapter)).ToArray();
            // TUN can change the best route and Windows' reported gateway addresses after startup.
            var original = uplinks.FirstOrDefault(adapter => adapter.Name == previousName);
            if (original is not null) return original.Name;
            if (GetBestInterface(FirstDestination, out uint index) == 0)
            {
                var best = uplinks.FirstOrDefault(adapter => adapter.GetIPProperties().GetIPv4Properties()?.Index == index);
                if (best is not null) return best.Name;
            }
            var gateways = uplinks.Where(adapter => adapter.GetIPProperties().GatewayAddresses.Count > 0).ToArray();
            return gateways.Length == 1 ? gateways[0].Name : null;
        }
        catch (NetworkInformationException) { return null; }
    }

    private static uint ToNativeAddress(string ipAddress) =>
        BitConverter.ToUInt32(IPAddress.Parse(ipAddress).GetAddressBytes());

    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetBestInterface(uint destinationAddress, out uint interfaceIndex);

    [DllImport("iphlpapi.dll", ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    private static extern uint GetIpForwardTable([Out] byte[]? table, ref uint size, [MarshalAs(UnmanagedType.Bool)] bool order);
}
