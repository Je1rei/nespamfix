using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using NetFix.Models;

namespace NetFix.Services;

// The exchange format never contains a script, user-supplied command line or display label.
internal static partial class StrategyShare
{
    internal sealed record Recipe(string Base, string? Second, int Mask, SteamMode Mode, SteamMode Alternate,
        [property: System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
        int Community = 0);
    internal sealed record Package(int Format, int Generation, string Name, string Sha256, GameFilterMode Game, SteamMode Steam, Recipe? Auto);
    internal sealed record Preview(Package Data, string File, string Title, string? Body);
    private static readonly JsonSerializerOptions Json = new()
    {
        WriteIndented = true, MaxDepth = 4,
        UnmappedMemberHandling = System.Text.Json.Serialization.JsonUnmappedMemberHandling.Disallow
    };
    private static readonly ExperimentalStrategyCandidate[] Candidates = Enumerable.Range(0, ExperimentalStrategyCandidate.BatchCount)
        .SelectMany(i => ExperimentalStrategyCandidate.Generate(i)).ToArray();
    private static readonly string[] Hosts = ExperimentalStrategyScan.StrategyHosts();
    private static readonly string Domains = string.Join(",", Hosts);
    private static InvalidDataException Invalid() => new("Файл повреждён или создан в другой версии Nespamfix.");
    private static string Digest(string text) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)));

    internal static byte[] Encode(Package data) => JsonSerializer.SerializeToUtf8Bytes(data, Json);
    internal static Package[] ReadMany(string path)
    {
        if (!Path.GetExtension(path).Equals(".nespam", StringComparison.OrdinalIgnoreCase)) throw Invalid();
        using var stream = File.OpenRead(path);
        if (stream.Length is < 2 or > 262144) throw Invalid();
        var bytes = new byte[(int)stream.Length];
        stream.ReadExactly(bytes);
        return DecodeMany(bytes);
    }

    internal static Package Decode(byte[] bytes)
    {
        if (bytes.Length > 8192) throw Invalid();
        using var doc = JsonDocument.Parse(bytes, new JsonDocumentOptions { MaxDepth = 4 });
        static void Fields(JsonElement item, int count)
        {
            if (item.ValueKind != JsonValueKind.Object || item.EnumerateObject().Count() != count ||
                item.EnumerateObject().Select(p => p.Name).Distinct().Count() != count) throw Invalid();
        }
        Fields(doc.RootElement, 7);
        if (doc.RootElement.TryGetProperty("Auto", out var recipe) && recipe.ValueKind != JsonValueKind.Null)
            Fields(recipe, recipe.ValueKind == JsonValueKind.Object && recipe.TryGetProperty("Community", out _) ? 6 : 5);
        var p = doc.RootElement.Deserialize<Package>(Json) ?? throw Invalid();
        if (p.Format != (p.Auto?.Community is > 0 ? 2 : 1) ||
            p.Auto != null && !SteamRules.ValidCommunity(p.Auto.Mode, p.Auto.Community) || p.Generation is not (1 or 2) || p.Name is not { Length: > 0 and <= 100 } ||
            p.Sha256 is not { Length: 64 } || !p.Sha256.All(Uri.IsHexDigit) ||
            !Enum.IsDefined(p.Game) || !Enum.IsDefined(p.Steam) ||
            p.Generation == 1 && (p.Steam != SteamMode.Off || p.Auto != null)) throw Invalid();
        return p;
    }

    internal static ExperimentalStrategyCandidate Render(Recipe r)
    {
        if (!Enum.IsDefined(r.Mode) || !Enum.IsDefined(r.Alternate) || (r.Alternate & ~r.Mode) != 0 ||
            (r.Second == null) != (r.Mask == 0) || r.Mask < 0 || r.Mask >= (1 << Hosts.Length) - 1) throw Invalid();
        ExperimentalStrategyCandidate Lookup(string id) => Candidates.FirstOrDefault(c => c.FileSlug == id) ?? throw Invalid();
        var candidate = Lookup(r.Base);
        if (r.Second != null)
            candidate = candidate.Combine(Lookup(r.Second), Hosts.Where((_, i) => (r.Mask & (1 << i)) != 0).ToArray(), Domains);
        return candidate.WithVariants(r.Mode, r.Alternate, r.Community);
    }

    // Older versions generated single profiles for these two hosts only.
    private const string LegacyDomains = "www.youtube.com,discord.com";

    internal static Recipe Identify(string body)
    {
        var mode = SteamMode.Off;
        var alt = SteamMode.Off;
        if (body.StartsWith(SteamRules.GeneratedMarker, StringComparison.Ordinal))
        {
            var fields = body[SteamRules.GeneratedMarker.Length..].Split('\r', '\n')[0].Split(' ');
            if (fields.Length != 2 || !Enum.TryParse(fields[0], out mode) || !Enum.TryParse(fields[1], out alt) ||
                !Enum.IsDefined(mode) || !Enum.IsDefined(alt) || (alt & ~mode) != 0) throw Invalid();
        }
        SteamRules.StripCommunity(body, mode, out int community);
        // Only use local host IDs as hints. Require an exact match of the entire regenerated body.
        var groups = Regex.Matches(body, @"--hostlist-domains=([^\s]+)").Select(m => m.Groups[1].Value.Split(','))
            .Where(g => g.All(Hosts.Contains)).ToArray();
        if (groups.Length is 1 or 2)
        {
            int mask = groups.Length == 1 ? 0 : Hosts.Select((h, i) => groups[0].Contains(h) ? 1 << i : 0).Sum();
            if (mask >= (1 << Hosts.Length) - 1) throw Invalid();
            foreach (var first in Candidates)
            foreach (var second in mask == 0 ? new string?[] { null } : Candidates.Select(c => (string?)c.FileSlug))
            {
                var r = new Recipe(first.FileSlug, second, mask, mode, alt, community);
                var candidate = Render(r);
                if (candidate.ToStrategyFile(Domains) == body ||
                    mask == 0 && candidate.ToStrategyFile(LegacyDomains) == body) return r;
            }
        }
        throw new InvalidDataException("Этот вариант не совпадает со встроенными шаблонами автогенерации. Обновите Nespamfix или создайте стратегию заново.");
    }

    private static string Local(string root, string name, bool generated)
    {
        if (generated ? !GeneratedZapretStrategies.IsGeneratedName(name) :
            !Regex.IsMatch(name, @"\Ageneral(?: \([a-zA-Z0-9 _.-]{1,72}\))?\.bat\z", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant))
            throw new InvalidDataException("Обмен доступен для штатных и автосгенерированных стратегий.");
        if ((File.GetAttributes(root) & FileAttributes.ReparsePoint) != 0) throw Invalid();
        var path = Path.Combine(root, name);
        if (!File.Exists(path)) throw new InvalidDataException("Такой стратегии нет в установленном комплекте Zapret. Проверьте версию компонента.");
        if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0 || new FileInfo(path).Length > 262144) throw Invalid();
        return path;
    }

    internal static Package Export(string root, int generation, ZapretConfig config)
    {
        var file = Local(root, config.Name, config.IsGenerated);
        var game = ZapretOptionsService.GetGameFilterMode(root);
        var steam = SteamRules.GetMode(root);
        if (!config.IsGenerated)
            return new(1, generation, config.Name, Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(file))), game, steam, null);
        using var reader = File.OpenText(file);
        if (reader.ReadLine()?.StartsWith(GeneratedZapretStrategies.Header, StringComparison.Ordinal) != true) throw Invalid();
        if (config.Name.StartsWith("auto-generated-", StringComparison.OrdinalIgnoreCase)) reader.ReadLine();
        var body = reader.ReadToEnd();
        var recipe = Identify(body);
        return new(recipe.Community == 0 ? 1 : 2, generation, Render(recipe).FileSlug, Digest(body), game, steam, recipe);
    }

    internal static Preview Resolve(Package p, string root, int generation)
    {
        if (generation != p.Generation) throw new InvalidDataException($"Для этой стратегии выберите Zapret {p.Generation} в разделе «Версии и откат».");
        if (p.Auto == null)
        {
            var path = Local(root, p.Name, false);
            if (Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path))) != p.Sha256)
                throw new InvalidDataException("У вас другая версия этой стратегии. Сверьте версии Zapret с отправителем.");
            return new(p, p.Name, p.Name, null);
        }
        var c = Render(p.Auto);
        var body = c.ToStrategyFile(Domains);
        if (p.Name != c.FileSlug) throw Invalid();
        if (Digest(body) != p.Sha256 && !c.Combined) body = c.ToStrategyFile(LegacyDomains);
        if (Digest(body) != p.Sha256) throw Invalid();
        if ((File.GetAttributes(root) & FileAttributes.ReparsePoint) != 0) throw Invalid();
        var prefix = "auto-generated-" + c.FileSlug;
        foreach (var native in new[] { prefix + ".bat", prefix + "-" + p.Sha256[..8].ToLowerInvariant() + ".bat" })
        {
            if (!GeneratedZapretStrategies.IsGeneratedName(native) || !File.Exists(Path.Combine(root, native))) continue;
            using var reader = File.OpenText(Local(root, native, true));
            if (reader.ReadLine() == GeneratedZapretStrategies.Header + c.Name &&
                reader.ReadLine()?.StartsWith(GeneratedZapretStrategies.MetricsHeader + p.Sha256[..24] + "|", StringComparison.Ordinal) == true &&
                reader.ReadToEnd() == body) return new(p, native, c.Name, null);
        }
        var name = $"autogen_{Digest(body)[..24]}.bat";
        var text = $"{GeneratedZapretStrategies.Header}{c.Name}\r\n{body}";
        if (File.Exists(Path.Combine(root, name)) && File.ReadAllText(Local(root, name, true)) != text)
            throw new InvalidDataException("В папке уже есть другой файл с таким именем. Замена отменена.");
        return new(p, name, c.Name, text);
    }

    internal static bool Install(Preview item, string root)
    {
        if (item.Body == null) return false;
        var path = Path.Combine(root, item.File);
        if (File.Exists(path))
        {
            if (File.ReadAllText(Local(root, item.File, true)) != item.Body) throw Invalid();
            return false;
        }
        var tmp = Path.Combine(root, $"{Guid.NewGuid():N}.tmp");
        try
        {
            File.WriteAllText(tmp, item.Body);
            File.Move(tmp, path, overwrite: false);
            return true;
        }
        finally { File.Delete(tmp); }
    }

    internal sealed class Options : IDisposable
    {
        private readonly Dictionary<string, byte[]?> _backup = new();

        internal Options(Preview item, string service, string name)
        {
            string root = ZapretPaths.ActiveRoot;
            if (!string.Equals(service, ZapretPaths.ActiveServiceBat, StringComparison.OrdinalIgnoreCase) ||
                name != item.File || Resolve(item.Data, root, ZapretPaths.Active) != item ||
                !File.Exists(Path.Combine(root, name))) throw Invalid();
            var dir = Path.Combine(root, "utils");
            if (Directory.Exists(dir) && File.GetAttributes(dir).HasFlag(FileAttributes.ReparsePoint)) throw Invalid();
            void Save(string leaf)
            {
                var path = Path.Combine(dir, leaf);
                if (new FileInfo(path).LinkTarget != null || File.Exists(path) && new FileInfo(path).Length > 16384) throw Invalid();
                _backup[path] = File.Exists(path) ? File.ReadAllBytes(path) : null;
            }
            try
            {
                if (item.Data.Game != ZapretOptionsService.GetGameFilterMode(root))
                {
                    Save("game_filter.enabled");
                    if (!ZapretOptionsService.SetGameFilterMode(root, item.Data.Game) ||
                        ZapretOptionsService.GetGameFilterMode(root) != item.Data.Game)
                        throw new IOException("Не удалось изменить игровой фильтр.");
                }
                if (item.Data.Steam != SteamRules.GetMode(root))
                {
                    Save("steam.enabled");
                    if (!SteamRules.SetMode(root, item.Data.Steam)) throw new IOException("Не удалось изменить режим Steam.");
                }
            }
            catch { Dispose(); throw; }
        }

        internal void Commit() => _backup.Clear();
        public void Dispose()
        {
            if (_backup.Count == 0) return;
            bool failed = false;
            foreach (var (path, data) in _backup)
            {
                try
                {
                    if (data == null) File.Delete(path);
                    else File.WriteAllBytes(path, data);
                }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { failed = true; }
            }
            _backup.Clear();
            ZapretTrafficMatcher.Invalidate();
            if (failed) throw new IOException("Не удалось восстановить фильтры. Проверьте раздел «Дополнительно».");
        }
    }
}
