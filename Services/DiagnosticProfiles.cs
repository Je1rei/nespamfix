using System.IO;
using System.Net.NetworkInformation;
using System.Security.Cryptography;
using System.Text;

namespace NetFix.Services;

internal static class DiagnosticProfiles
{
    internal static string Hash(string value) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(value)));
    internal static string Network()
    {
        try
        {
            // NLM distinguishes Wi-Fi networks even if they share the same private gateway.
            var type = Type.GetTypeFromCLSID(new Guid("DCB00C01-570F-4A9B-8D69-199FDBA5723B"), true)!;
            dynamic manager = Activator.CreateInstance(type)!;
            var ids = new SortedSet<string>(StringComparer.Ordinal);
            foreach (dynamic network in manager.GetNetworks(1))
                ids.Add(((Guid)network.GetNetworkId()).ToString("N"));
            if (ids.Count > 0) return Hash(string.Join("|",ids));
        }
        catch (Exception) { /* Network List Service may be disabled. */ }
        var links = NetworkInterface.GetAllNetworkInterfaces().Where(n => n.OperationalStatus==OperationalStatus.Up)
            .Select(n => (n.Id, Gateways:n.GetIPProperties().GatewayAddresses.Select(g=>g.Address.ToString()).Order().ToArray()))
            .Where(x=>x.Gateways.Length>0).Select(x=>x.Id+":"+string.Join(",",x.Gateways)).Order();
        return Hash(string.Join("|",links));
    }

    internal static string Location(string key,string network) =>
        Path.Combine(ForkIdentity.DataRoot,"steam-profiles",network,key+".json");

    // Profile strings only select methods and exact public hosts from our own catalog.
    internal static readonly Dictionary<string,string> Targets = ServerDiagnostics.Sites
        .Where(s => s.Url.StartsWith("https://",StringComparison.Ordinal) &&
            (ServerDiagnostics.Group(s.Name) is "Discord" or "YouTube" or "GitHub" or "Twitch" or "Epic Games"
                or "Вход, чат и площадки" or "Загрузка игр и клиента" or "Облако и сохранения" ||
            s.Name.StartsWith("Cloudflare",StringComparison.Ordinal)))
        .ToDictionary(s=>"site:"+s.Url,s=>new Uri(s.Url).Host);
    private static readonly HashSet<string> Hosts = Targets.Values.Where(h=>h!="redirector.googlevideo.com").ToHashSet();
    internal static SortedDictionary<string,int> Decode(string settings)
    {
        var result=new SortedDictionary<string,int>(StringComparer.Ordinal);
        if(string.IsNullOrEmpty(settings)) return result;
        foreach(var part in settings.Split(';'))
        {
            var fields=part.Split('=');
            // Discard only the obsolete direct Telegram overrides from earlier previews.
            if (fields.Length == 2 && fields[0] is ("web.telegram.org" or "t.me" or "desktop.telegram.org" or "telegram.org" or "api.telegram.org")
                && int.TryParse(fields[1],out int legacy) && legacy > 0 && legacy <= SteamRules.CommunityCount) continue;
            if(fields.Length!=2 || !Hosts.Contains(fields[0]) || !int.TryParse(fields[1],out var method) ||
                method<=0 || method>SteamRules.CommunityCount || !result.TryAdd(fields[0],method))
                throw new InvalidDataException("Профиль сети повреждён.");
        }
        return result;
    }
    internal static string Encode(SortedDictionary<string,int> rules) =>
        string.Join(";",rules.Select(r=>r.Key+"="+r.Value));

    internal static IEnumerable<string> ChangedHosts(SteamPreference before,SteamPreference after)
    {
        var a=Decode(before.Sites);
        var b=Decode(after.Sites);
        return a.Keys.Union(b.Keys).Where(h=>a.GetValueOrDefault(h)!=b.GetValueOrDefault(h));
    }
    internal static IEnumerable<SteamPreference> Candidates(ServerReport report,SteamPreference current)
    {
        var rules=Decode(current.Sites);
        var failed=report.Results.Where(r=>!r.Ok && r.Retryable && Targets.ContainsKey(r.Key))
            .Select(r=>Targets[r.Key]).Distinct().Where(Hosts.Contains).ToArray();
        // Give every affected site a first attempt before exhausting the rest of the catalog.
        for(int i=1;i<=SteamRules.CommunityCount;i++)
        {
            foreach(var host in failed)
            {
                int old=rules.GetValueOrDefault(host);
                int next=(old+i)%(SteamRules.CommunityCount+1);
                var edits=new SortedDictionary<string,int>(rules,StringComparer.Ordinal);
                if(next==0) edits.Remove(host); else edits[host]=next;
                yield return current with { Sites=Encode(edits) };
            }
        }
    }

    internal static HashSet<string> Focus(ServerReport baseline,SteamPreference before,SteamPreference after)
    {
        var hosts=ChangedHosts(before,after).ToHashSet();
        if(before.Video!=after.Video) hosts.Add("redirector.googlevideo.com");
        var keys=baseline.Results.Where(r=>hosts.Count==0 ? r.Steam : hosts.Contains(r.Host)).Select(r=>r.Key).ToHashSet();
        keys.Add("site:https://example.com/");
        return keys;
    }
}
