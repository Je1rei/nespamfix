using System.Net;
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

        try
        {
            foreach (var adapter in NetworkInterface.GetAllNetworkInterfaces())
            {
                if (adapter.OperationalStatus != OperationalStatus.Up ||
                    adapter.Name.Equals(ownAdapterName, StringComparison.OrdinalIgnoreCase) ||
                    !LooksLikeVpn(adapter))
                    continue;

                var properties = adapter.GetIPProperties();
                // A competing default route can remain installed even when Windows picks Ethernet for our samples.
                if ((bestIndex.HasValue && properties.GetIPv4Properties()?.Index == bestIndex.Value) ||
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
}
