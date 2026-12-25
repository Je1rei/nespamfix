using System.Diagnostics;
using System.IO;
using System.Net.NetworkInformation;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Attempt = NetFix.Services.ExperimentalStrategyScan.Attempt;
using Candidate = NetFix.Services.ExperimentalStrategyCandidate;

namespace NetFix.Services;

// The queue and completed observations are kept together across pause/resume boundaries.
// History only affects ordering; it can never supply an executable or a passing score.
internal sealed class GenerationSession
{
    internal sealed record Match(Candidate Candidate, Attempt First, Attempt Repeat)
    {
        public double Latency => Math.Max(First.MedianMilliseconds ?? double.MaxValue, Repeat.MedianMilliseconds ?? double.MaxValue);
        public string? Installed { get; set; }
        public string? Error { get; set; }
    }

    internal sealed record Entry(string Id, string Name, int Passed, int Total, bool Confirmed, int Ping, StrategyShare.Recipe? Recipe = null);
    internal sealed record History(DateTimeOffset Started, string Network, int Minutes, SteamMode Mode,
        double Seconds, string State, string Summary, Entry[] Results, string Report);
    internal sealed record Leader(string Name, string Score);
    internal sealed record Snapshot(int Count, int Total, string Status, Leader[] Leaders);
    internal static string ShortTitle(string name)
    {
        const string prefix = "Раздельные правила · ";
        if (name.StartsWith(prefix, StringComparison.Ordinal) && name.Length >= prefix.Length + 12)
            name = prefix + name.Substring(prefix.Length, 6).ToUpperInvariant() + name[(prefix.Length + 12)..];
        return name.Replace("Steam (медиа и облако)", "Steam (все)");
    }
    internal readonly int Minutes;
    internal readonly bool Remember;
    internal readonly DateTimeOffset Started = DateTimeOffset.UtcNow;
    internal readonly string Id = Guid.NewGuid().ToString("N");
    internal readonly List<Attempt> Results = [];
    internal readonly List<Attempt> Repeats = [];
    internal readonly List<Match> Confirmed = [];
    internal readonly Stopwatch Active = new();
    internal List<Candidate>? Queue;
    internal Attempt? Pending;
    internal Attempt? Original;
    internal Attempt? Baseline;
    internal volatile bool PauseRequested;
    internal bool Paused;
    internal bool Finished;
    internal int Skipped;
    internal string? Network;
    internal string? ReportPath;
    internal SteamMode Mode;
    internal IProgress<Snapshot>? Progress;
    private readonly HashSet<string> _failed = new(StringComparer.Ordinal);
    internal GenerationSession(int minutes, bool remember)
    {
        if (minutes is not (0 or 1 or 5 or 15)) throw new ArgumentOutOfRangeException(nameof(minutes));
        Minutes = minutes;
        Remember = remember;
    }

    internal Match[] Best => Confirmed.OrderBy(m => m.Latency)
        .ThenBy(m => m.Candidate.FileSlug, StringComparer.Ordinal).Take(3).ToArray();
    internal TimeSpan Remaining => Minutes == 0 ? Timeout.InfiniteTimeSpan : TimeSpan.FromMinutes(Minutes) - Active.Elapsed;
    internal static string Folder => Path.Combine(ForkIdentity.DataRoot, "logs");
    internal static string Profile(SteamMode mode)
    {
        var links = NetworkInterface.GetAllNetworkInterfaces().Where(n => n.OperationalStatus == OperationalStatus.Up &&
                n.NetworkInterfaceType != NetworkInterfaceType.Loopback)
            .Select(n => (n.Id, Ip: n.GetIPProperties())).Where(n => n.Ip.GatewayAddresses.Count > 0)
            .Select(n => n.Id + ":" + string.Join(",", n.Ip.GatewayAddresses.Select(g => g.Address).OrderBy(a => a.ToString())) +
                ":" + string.Join(",", n.Ip.UnicastAddresses.Select(a => a.Address.ToString()).Order()))
            .Order().ToArray();
        var key = string.Join("|", links) + $"|{mode}|{AppVersion.Current}|{ZapretYoutubeWs.GetMode(ZapretPaths.RootV2)}|{ZapretOptionsService.GetGameFilterMode(ZapretPaths.RootV2)}|" +
            string.Join(",", SteamScan.KeysFor(mode)) + (mode.HasFlag(SteamMode.Media) ? $"/community-{SteamRules.CommunityCount}" : "") + "|" + string.Join(",", ExperimentalStrategyScan.StrategyHosts());
        return Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(key)));
    }

    internal void Prepare(List<Candidate> source, SteamMode mode)
    {
        if (Finished) throw new InvalidOperationException("Этот поиск уже завершён.");
        var network = Profile(mode);
        if (Network != null && Network != network)
            throw new InvalidOperationException("Сеть или фильтры изменились. Начните новый поиск.");
        Network = network;
        Mode = mode;
        if (Queue != null) return;
        var seen = new Dictionary<string, Entry>();
        if (Remember && NetworkInterface.GetIsNetworkAvailable())
        {
            foreach (var run in LoadHistory().Where(h => h.Network == network && h.Started > Started.AddHours(-24) && h.Started < Started))
                foreach (var entry in run.Results) seen.TryAdd(entry.Id, entry);
            foreach (var e in seen.Values.Where(e => !e.Confirmed && e.Passed < e.Total)) _failed.Add(e.Id);
        }
        // Recreate successful adaptive splits from built-in recipes even if their failed
        // parent candidates are skipped this time. Never use a previous score as confirmation.
        foreach (var e in seen.Values.Where(e => e.Confirmed && e.Recipe != null).OrderBy(e => e.Ping).Take(12))
        {
            try
            {
                var candidate = StrategyShare.Render(e.Recipe!);
                if (candidate.Mode == mode && candidate.FileSlug == e.Id && source.All(c => c.FileSlug != e.Id))
                    source.Add(candidate);
            }
            catch (InvalidDataException) { }
        }
        Queue = source.DistinctBy(c => c.FileSlug).Where(c => !_failed.Contains(c.FileSlug))
            .OrderBy(c => seen.ContainsKey(c.FileSlug) ? 1 : 0).ToList();
        Skipped = source.Count - Queue.Count;
    }

    internal void PrunePending()
    {
        var known = Queue!.Take(Results.Count).Select(c => c.FileSlug).ToHashSet();
        for (int i = Results.Count; i < Queue!.Count;)
        {
            if (_failed.Contains(Queue[i].FileSlug) || !known.Add(Queue[i].FileSlug))
            {
                Queue.RemoveAt(i);
                Skipped++;
            }
            else i++;
        }
    }

    internal void Notify(string status)
    {
        Progress?.Report(new(Results.Count, Queue?.Count ?? 0, status,
            Best.Select(m => new Leader(ShortTitle(m.Candidate.Name),
                $"{m.Repeat.DisplayPassed}/{m.Repeat.DisplayExpected}   ·   2 из 2 замеров   ·   {m.Latency:F0} мс")).ToArray()));
    }

    internal static List<History> LoadHistory()
    {
        var history = new List<History>();
        try
        {
            if (!Directory.Exists(Folder)) return history;
            foreach (var path in Directory.EnumerateFiles(Folder, "autogen2-*.json")
                .OrderByDescending(File.GetLastWriteTimeUtc).Take(30))
            {
                try
                {
                    if (new FileInfo(path).Length > 262144) continue;
                    var h = JsonSerializer.Deserialize<History>(File.ReadAllText(path));
                    if (h?.Results is { Length: <= 256 } && h.Results.All(e => e?.Id != null && e.Name != null) &&
                        h.Report != null && Path.GetFileName(h.Report) == h.Report && h.Report.StartsWith("strategy-scan-") &&
                        h.Report.EndsWith(".json", StringComparison.OrdinalIgnoreCase)) history.Add(h);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException) { }
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { ServiceDebugLog.Write("autogen", ex.Message); }
        return history;
    }

    internal void Record(string state, string summary, string path)
    {
        var entries = Results.Select((result, index) =>
        {
            var match = Confirmed.FirstOrDefault(m => m.First == result);
            var measured = Repeats.FirstOrDefault(r => r.Name == result.Name) ?? result;
            StrategyShare.Recipe? recipe = null;
            if (match != null && (match.Candidate.Combined || match.Candidate.Adaptive))
            {
                try { recipe = StrategyShare.Identify(match.Candidate.ToStrategyFile(string.Join(",", ExperimentalStrategyScan.StrategyHosts()))); }
                catch (InvalidDataException) { }
            }
            return new Entry(Queue![index].FileSlug, result.Name, measured.DisplayPassed, measured.Failure == null ? measured.DisplayExpected : 0,
                match != null, (int)Math.Round(match?.Latency ?? result.MedianMilliseconds ?? 0), recipe);
        }).ToArray();
        var history = new History(Started, Network!, Minutes, Mode, Active.Elapsed.TotalSeconds, state, summary, entries, Path.GetFileName(path));
        Directory.CreateDirectory(Folder);
        var target = Path.Combine(Folder, $"autogen2-{Id}.json");
        var tmp = target + ".tmp";
        try
        {
            File.WriteAllText(tmp, JsonSerializer.Serialize(history));
            File.Move(tmp, target, true);
        }
        finally { File.Delete(tmp); }
    }
}
