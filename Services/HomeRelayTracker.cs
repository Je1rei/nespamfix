using System.Net;
using NetFix.Models;
using NetFix.Services.Vpn;

namespace NetFix.Services;

// The local SOCKS TCP leg is reported separately from the original application.
// Associate only an existing accepted Xray socket with its exact client endpoint.
internal sealed class HomeRelayTracker
{
    internal sealed record Route(ConnectionAnalysisService.RawSocketInfo Socket, IPEndPoint Target, VpnEgress Exit, DateTime SeenAt);
    private Dictionary<IPEndPoint, VpnObservedRoutes.Socket> _previous = [];
    private int _generation = int.MinValue;

    internal Route[] Read(IEnumerable<ConnectionAnalysisService.RawSocketInfo> sockets,
        Dictionary<VpnObservedRoutes.Socket, VpnObservedRoutes.Observation> observed,
        int corePid, int relayPort, int generation)
    {
        if (_generation != generation)
        {
            _previous.Clear();
            _generation = generation;
        }
        var current = new Dictionary<IPEndPoint, VpnObservedRoutes.Socket>();
        var result = new List<Route>();
        if (corePid > 0 && relayPort > 0)
        {
            var byClient = observed.Where(item => item.Key.Protocol == "RELAY-TCP")
                .GroupBy(item => item.Key.Local).ToDictionary(group => group.Key,
                    group => group.OrderByDescending(item => item.Value.SeenAt).First());
            var now = DateTime.UtcNow;
            foreach (var socket in sockets)
            {
                if (socket.ProcessId != corePid || socket.State != "ESTABLISHED" || socket.LocalPort != relayPort ||
                    !IPAddress.TryParse(socket.LocalAddress, out var local) || !IPAddress.IsLoopback(local) ||
                    !IPAddress.TryParse(socket.RemoteAddress, out var remote) || !IPAddress.IsLoopback(remote)) continue;
                var client = VpnObservedRoutes.Endpoint(remote, socket.RemotePort);
                if (!byClient.TryGetValue(client, out var match)) continue;
                if (now - match.Value.SeenAt > TimeSpan.FromSeconds(8) &&
                    (!_previous.TryGetValue(client, out var saved) || saved != match.Key)) continue;
                if (match.Value.Egress is not (VpnEgress.Direct or VpnEgress.Proxy)) continue;
                current[client] = match.Key;
                result.Add(new(socket, match.Key.Remote, match.Value.Egress, match.Value.SeenAt));
            }
        }
        _previous = current;
        return result.ToArray();
    }
}
