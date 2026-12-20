using System.Diagnostics;
using System.IO;
using System.Net.NetworkInformation;
using NetFix.Services.Vpn;

namespace NetFix.Services;

internal sealed class GameObservation
{
    internal const string Dbd = "DeadByDaylight-Win64-Shipping";
    internal record Sample(string Environment, string Instances, string Network, int Processes, int Tcp, int Udp,
        Dictionary<string, string> Sockets);

    internal static string Normalize(string input)
    {
        var name = input.Trim();
        if (name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase)) name = name[..^4].Trim();
        if (name.Equals("Dead by Daylight", StringComparison.OrdinalIgnoreCase) || name.Equals("DBD", StringComparison.OrdinalIgnoreCase)) return Dbd;
        return name.Length is > 0 and <= 180 && name.IndexOfAny(Path.GetInvalidFileNameChars()) < 0 && name is not "." and not ".." ? name : "";
    }

    internal static Sample Capture(string target)
    {
        var all = VpnProcessTree.ReadLiveProcessTree();
        var roots = all.Where(p => Matches(p.Name, target)).ToList();
        var ids = roots.Select(p => p.Pid).ToHashSet();
        var family = roots.Concat(VpnProcessTree.ListChildren(ids, all.ToLookup(p => p.ParentPid)))
            .DistinctBy(p => p.Pid).ToDictionary(p => p.Pid);
        // A protected game may appear in the system list while its image path is inaccessible.
        foreach (var name in target.Equals(Dbd,StringComparison.OrdinalIgnoreCase)
            ? new[] { Dbd, "DeadByDaylight", "DeadByDaylight-EGS-Shipping" } : new[] { target })
        {
            foreach (var process in Process.GetProcessesByName(name))
            {
                using (process)
                    family.TryAdd(process.Id, new VpnProcessTree.ChildProcess(process.Id, 0, name + ".exe", ""));
            }
        }
        var sockets = ConnectionAnalysisService.GameSockets(family.Keys.ToHashSet());
        var rows = new Dictionary<string, string>();
        int tcp = 0, udp = 0;
        foreach (var s in sockets)
        {
            var owner = family[s.ProcessId];
            string id = $"{owner.Created}/{s.ProcessId}/{s.Protocol}/{s.LocalAddress}/{s.LocalPort}/{s.RemoteAddress}/{s.RemotePort}";
            var label = $"{owner.Name} · {s.Protocol} :{s.LocalPort}";
            if (s.Protocol.StartsWith("UDP"))
            {
                rows[id] = label;
                udp++;
            }
            else if (s.RemotePort > 0 && s.State != "TIME_WAIT")
            {
                rows[id] = $"{label} → [{s.RemoteAddress}]:{s.RemotePort} · {s.State}";
                tcp++;
            }
        }
        var worker = ServiceState();
        var exit = all.Any(p => Matches(p.Name, "ExitLag"));
        var adapters = NetworkInterface.GetAllNetworkInterfaces().Where(n => n.OperationalStatus == OperationalStatus.Up &&
            n.NetworkInterfaceType != NetworkInterfaceType.Loopback && n.GetIPProperties().GatewayAddresses.Count > 0).ToArray();
        var environment = $"Zapret {ZapretPaths.Active} {worker} · ExitLag {(exit ? "запущен" : "не обнаружен")} · сетей со шлюзом {adapters.Length}";
        return new(environment, string.Join(",",family.Values.Select(p => $"{p.Pid}/{p.Created}").Order()),
            string.Join(",",adapters.Select(a=>a.Id).Order()), family.Count,tcp,udp,rows);
    }

    private static string ServiceState()
    {
        try
        {
            return ExperimentalStrategyScan.OwnService.QueryState() switch
            {
                ExperimentalStrategyScan.OwnService.Running => "включён",
                ExperimentalStrategyScan.OwnService.Stopped or null =>
                    ZapretServiceController.IsWinwsRunning() ? "запущен отдельно" : "выключен",
                _ => "меняет состояние"
            };
        }
        catch (System.ComponentModel.Win32Exception) { return "статус недоступен"; }
    }

    internal static bool Matches(string name, string target)
    {
        string exe = Path.GetFileNameWithoutExtension(name);
        return target.Length > 0 && (exe.Equals(target,StringComparison.OrdinalIgnoreCase) ||
            target.Equals(Dbd,StringComparison.OrdinalIgnoreCase) &&
            (exe.Equals("DeadByDaylight",StringComparison.OrdinalIgnoreCase) || exe.Equals("DeadByDaylight-EGS-Shipping",StringComparison.OrdinalIgnoreCase)));
    }

    private Sample? _last;
    private readonly Dictionary<string,string> _addresses = new();
    private readonly Queue<string> _lines = new();
    internal string FileName { get; }
    internal int Errors { get; private set; }
    internal int Samples { get; private set; }
    internal bool Seen { get; private set; }
    internal string Recent => string.Join(Environment.NewLine, _lines.Reverse().Take(8));
    internal GameObservation(string target, string folder)
    {
        Directory.CreateDirectory(folder);
        FileName = Path.Combine(folder, $"game-{DateTime.Now:yyyyMMdd-HHmmss}-{Guid.NewGuid():N}.txt");
        Add($"Nespamfix {AppVersion.Current} · {target} · {DateTimeOffset.Now:yyyy-MM-dd zzz}");
        Add("Снимки Windows каждые 2 с. UDP — локальные порты. Процесс ExitLag не подтверждает маршрут. Исчезновение TCP из снимка не доказывает сбой.");
    }
    internal void Add(string line)
    {
        var entry = $"{DateTime.Now:HH:mm:ss.fff}  {line}";
        File.AppendAllText(FileName,entry + Environment.NewLine);
        _lines.Enqueue(entry);
        while (_lines.Count > 8) _lines.Dequeue();
    }
    internal void Mark(string label)
    {
        if (label == "Сбой") Errors++;
        Add($"◆ {label} · последний снимок: {(_last == null ? "нет данных" : Counts(_last))}");
    }
    private static string Counts(Sample s) => $"процессов {s.Processes} · TCP {s.Tcp} · UDP {s.Udp}";
    internal void Accept(Sample s)
    {
        Samples++;
        Seen |= s.Processes > 0;
        if (_last?.Environment != s.Environment || _last.Network != s.Network) Add(s.Environment);
        if (_last?.Instances != s.Instances || Samples % 15 == 0) Add(s.Processes == 0 ? "Ожидаем игру" : Counts(s));
        var prev = _last?.Sockets ?? new();
        foreach (var (key,value) in prev)
            if (!s.Sockets.ContainsKey(key)) Add("− " + Mask(value));
        foreach (var (key,value) in s.Sockets)
            if (!prev.TryGetValue(key,out var old) || old != value) Add((old == null ? "+ " : "↻ ") + Mask(value));
        _last = s;
    }

    private string Mask(string line)
    {
        int i = line.IndexOf("→ [",StringComparison.Ordinal);
        int j = line.LastIndexOf("]:",StringComparison.Ordinal);
        if (i < 0 || j <= i + 3) return line;
        var ip = line[(i+3)..j];
        if (!_addresses.TryGetValue(ip,out var alias)) _addresses[ip] = alias = $"узел {_addresses.Count+1}";
        return line[..(i+2)] + alias + line[(j+1)..];
    }
}
