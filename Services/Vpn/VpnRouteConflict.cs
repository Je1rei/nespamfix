using System.Net;
using System.Buffers.Binary;
using System.Net.NetworkInformation;
using System.Net.Sockets;
using System.Runtime.InteropServices;

namespace NetFix.Services.Vpn;

internal static class VpnRouteConflict
{
    // Two unrelated destination networks reduce false positives from a single specific route.
    private static readonly uint FirstDestination = ToNativeAddress("104.16.0.1");
    private static readonly uint SecondDestination = ToNativeAddress("142.250.0.1");

    public static bool RoutesBypassAdapter(int interfaceIndex) =>
        OperatingSystem.IsWindows() &&
        GetBestInterface(FirstDestination, out uint firstIndex) == 0 && firstIndex != interfaceIndex &&
        GetBestInterface(SecondDestination, out uint secondIndex) == 0 && secondIndex != interfaceIndex;

    public static string? FindActiveIpv4Vpn(string ownAdapterName)
    {
        if (!OperatingSystem.IsWindows()) return null;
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
                    !LooksLikeVpn(adapter))
                    continue;

                var properties = adapter.GetIPProperties();
                var index = properties.GetIPv4Properties()?.Index;
                // A competing default route can remain installed even when Windows picks Ethernet for our samples.
                if ((index is int ifIndex && (bestIndex == (uint)ifIndex || defaultRoutes.Contains((uint)ifIndex))) ||
                    properties.GatewayAddresses.Any(gateway => gateway.Address.AddressFamily == AddressFamily.InterNetwork))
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

    internal static bool LooksLikeVpn(NetworkInterface adapter) =>
        adapter.NetworkInterfaceType == NetworkInterfaceType.Tunnel ||
        adapter.Name.Equals("Nespamfix VPN", StringComparison.OrdinalIgnoreCase) ||
        adapter.Name.StartsWith("happ-", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("Happ Tunnel", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("WireGuard", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("Wintun", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("TAP-Windows", StringComparison.OrdinalIgnoreCase) ||
        adapter.Description.Contains("TAP Adapter", StringComparison.OrdinalIgnoreCase);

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
