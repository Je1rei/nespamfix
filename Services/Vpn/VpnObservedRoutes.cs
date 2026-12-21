using System.Net;
using System.Text.RegularExpressions;
using NetFix.Models;

namespace NetFix.Services.Vpn;

internal sealed class VpnObservedRoutes
{
    private const int Capacity = 4096;
    internal readonly record struct Socket(string Protocol, IPEndPoint Local, IPEndPoint Remote);
    internal readonly record struct Observation(VpnEgress Egress, DateTime SeenAt);

    private static readonly Regex AccessLine = new(
        @"\bfrom (?:tcp:|udp:)?(?<local>\S+) accepted (?<protocol>tcp|udp):(?<remote>\S+) \[(?<inbound>windows-tun|local-app-relay) (?:->|>>|==>) (?<tag>direct|proxy|block|tun-dns-tcp)\]",
        RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);

    private readonly Dictionary<Socket, Observation> _routes = [];

    internal void Record(string line)
    {
        if (!line.Contains("[windows-tun ", StringComparison.Ordinal) &&
            !line.Contains("[local-app-relay ", StringComparison.Ordinal)) return;
        var match = AccessLine.Match(line);
        if (!match.Success || !IPEndPoint.TryParse(match.Groups["local"].Value, out var local) ||
            !IPEndPoint.TryParse(match.Groups["remote"].Value, out var remote)) return;

        bool relay = match.Groups["inbound"].Value == "local-app-relay";
        if (relay && (match.Groups["protocol"].Value != "tcp" || !IPAddress.IsLoopback(local.Address))) return;
        var socket = new Socket(relay ? "RELAY-TCP" : match.Groups["protocol"].Value.ToUpperInvariant(), Normalize(local), Normalize(remote));
        var egress = match.Groups["tag"].Value switch
        {
            "direct" => VpnEgress.Direct,
            "proxy" or "tun-dns-tcp" => VpnEgress.Proxy,
            _ => VpnEgress.Block,
        };
        lock (_routes)
        {
            if (_routes.Count >= Capacity && !_routes.ContainsKey(socket))
                foreach (var old in _routes.OrderBy(pair => pair.Value.SeenAt).Take(Capacity / 4).ToArray())
                    _routes.Remove(old.Key);
            _routes[socket] = new Observation(egress, DateTime.UtcNow);
        }
    }

    internal Dictionary<Socket, Observation> Snapshot()
    {
        lock (_routes) return new(_routes);
    }

    internal static IPEndPoint Endpoint(IPAddress address, int port) =>
        new(address.IsIPv4MappedToIPv6 ? address.MapToIPv4() : address, port);

    private static IPEndPoint Normalize(IPEndPoint endpoint) => Endpoint(endpoint.Address, endpoint.Port);
}
