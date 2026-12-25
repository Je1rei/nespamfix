using System.IO;
using System.Net.NetworkInformation;
using System.Text.RegularExpressions;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal static class ZapretVpnCaptureFilter
{
    private static readonly Regex FilterOption = new(
        "(?<!\\S)--(?<name>wf-raw(?:-filter)?)(?:=|\\s+)(?:\"(?<value>[^\"]*)\"|(?<value>\\S+))",
        RegexOptions.CultureInvariant);

    public static string Restrict(string arguments, string binaryDirectory, SteamMode steam)
    {
        // Include disconnected uplinks so reconnecting to a known Ethernet or Wi-Fi adapter keeps working.
        var indices = new SortedSet<int>();
        var adapters = new List<string>();
        foreach (var adapter in NetworkInterface.GetAllNetworkInterfaces())
        {
            if (adapter.NetworkInterfaceType == NetworkInterfaceType.Loopback || VpnRouteConflict.LooksLikeVpn(adapter))
                continue;

            try
            {
                var properties = adapter.GetIPProperties();
                // The interface can have just one protocol enabled.
                var ipv4 = 0;
                var ipv6 = 0;
                try { ipv4 = properties.GetIPv4Properties()?.Index ?? 0; }
                catch (NetworkInformationException) { }
                try { ipv6 = properties.GetIPv6Properties()?.Index ?? 0; }
                catch (NetworkInformationException) { }
                if (ipv4 > 0) indices.Add(ipv4);
                if (ipv6 > 0) indices.Add(ipv6);
                if (ipv4 > 0 || ipv6 > 0)
                    adapters.Add($"{adapter.Name} (IPv4 {ipv4}, IPv6 {ipv6})");
            }
            catch (NetworkInformationException) { }
        }

        if (indices.Count == 0)
            ServiceDebugLog.Write("apply", "Не удалось определить интерфейсы для совместной работы Zapret 2 и VPN.");
        else
            ServiceDebugLog.Write("apply", $"Захват Zapret 2 ограничен сетевыми интерфейсами вне VPN ({indices.Count}): {string.Join(", ", adapters)}.");
        return Merge(arguments, binaryDirectory, steam, string.Join(" or ", indices.Select(index => $"ifIdx == {index}")));
    }

    // Apply at launch so existing BATs, shared strategy hashes and manual IP exclusions stay intact.
    internal static string Merge(string arguments, string binaryDirectory, SteamMode steam, string restriction)
    {
        if (steam.HasFlag(SteamMode.Media))
        {
            const string ip = SteamRules.ChatUploadIp;
            // WinDivert accepts "not" on a field, but not on a parenthesized expression.
            const string chat = $"(not tcp or not ip or ((inbound or ip.DstAddr != {ip} or tcp.DstPort != 443) and " +
                                $"(outbound or ip.SrcAddr != {ip} or tcp.SrcPort != 443)))";
            restriction = restriction.Length == 0 ? chat : $"({restriction}) and {chat}";
        }
        if (restriction.Length == 0) return arguments;
        var options = FilterOption.Matches(arguments).Cast<Match>().ToArray();
        // winws2 ignores --wf-raw-filter when the strategy supplies an entire --wf-raw filter.
        var original = options.LastOrDefault(option => option.Groups["name"].Value == "wf-raw") ?? options.LastOrDefault();
        if (original is null)
            return $"{arguments} --wf-raw-filter=\"{restriction}\"";

        string value = original.Groups["value"].Value;
        if (value.StartsWith('@'))
            value = File.ReadAllText(Path.GetFullPath(value[1..], Path.GetFullPath(binaryDirectory)));
        if (string.IsNullOrWhiteSpace(value) || value.Contains('"'))
            throw new InvalidDataException("Не удалось прочитать фильтр WinDivert для выбранной стратегии Zapret 2.");

        string merged = $"--{original.Groups["name"].Value}=\"({value.Trim()}) and ({restriction})\"";
        return arguments[..original.Index] + merged + arguments[(original.Index + original.Length)..];
    }
}
