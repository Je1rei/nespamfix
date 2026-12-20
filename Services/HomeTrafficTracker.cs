namespace NetFix.Services;

// Keep only consecutive, successfully measured sockets. A newly seen socket or a
// counter reset establishes a baseline without claiming that bytes moved.
internal sealed class HomeTrafficTracker
{
    private readonly record struct SocketKey(int Pid, string Protocol, string LocalAddress, int LocalPort,
        string RemoteAddress, int RemotePort);
    private Dictionary<SocketKey, (ulong In, ulong Out)> _previous = [];
    private int _generation = int.MinValue;

    internal HashSet<ConnectionAnalysisService.RawSocketInfo> Update(
        IEnumerable<ConnectionAnalysisService.RawSocketInfo> sockets, int generation)
    {
        if (_generation != generation)
        {
            _previous.Clear();
            _generation = generation;
        }
        var current = new Dictionary<SocketKey, (ulong In, ulong Out)>();
        var moving = new HashSet<ConnectionAnalysisService.RawSocketInfo>();
        foreach (var socket in sockets)
        {
            if (!socket.TrafficMeasured || socket.State != "ESTABLISHED") continue;
            var key = new SocketKey(socket.ProcessId, socket.Protocol, socket.LocalAddress, socket.LocalPort,
                socket.RemoteAddress, socket.RemotePort);
            current[key] = (socket.BytesIn, socket.BytesOut);
            if (_previous.TryGetValue(key, out var old) &&
                socket.BytesIn >= old.In && socket.BytesOut >= old.Out &&
                (socket.BytesIn > old.In || socket.BytesOut > old.Out))
                moving.Add(socket);
        }
        _previous = current;
        return moving;
    }
}
