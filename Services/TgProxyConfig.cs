using System.Globalization;
using System.IO;
using System.Net;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace NetFix.Services;

// The installed proxy owns the schema. A change only patches fields present in the
// snapshot. Old and future keys (including structured values) survive a preset.
internal sealed class TgProxyConfig
{
    internal string FileName { get; }
    internal JsonObject Values { get; }
    private readonly byte[] _source;
    private static readonly JsonSerializerOptions Format = new() { WriteIndented = true };

    private TgProxyConfig(string path, byte[] source)
    {
        FileName = path;
        _source = source;
        var skip = source.AsSpan().StartsWith(System.Text.Encoding.UTF8.Preamble) ? 3 : 0;
        Values = JsonNode.Parse(source.AsSpan(skip)) as JsonObject ?? throw new JsonException();
        _ = Values.Count;
    }

    internal static TgProxyConfig Read(string path) => new(path, File.ReadAllBytes(path));
    internal bool IsCurrent() => File.Exists(FileName) && File.ReadAllBytes(FileName).AsSpan().SequenceEqual(_source);

    internal TgProxyConfig Save(JsonObject next)
    {
        foreach (var (key, value) in Values)
        {
            if (!next.TryGetPropertyValue(key, out var updated) || Kind(value) != Kind(updated) && value != null)
                throw Invalid(key);
        }
        if (next.Count != Values.Count) throw new InvalidDataException("Состав настроек изменился. Перечитайте файл.");
        Validate(next);
        return Replace(JsonSerializer.SerializeToUtf8Bytes(next, Format));
    }

    internal TgProxyConfig Restore(TgProxyConfig old) => Replace(old._source);

    private TgProxyConfig Replace(byte[] bytes)
    {
        var result = new TgProxyConfig(FileName, bytes);
        string temp = FileName + "." + Guid.NewGuid().ToString("N") + ".tmp";
        try
        {
            File.WriteAllBytes(temp, bytes);
            if (!IsCurrent()) throw new InvalidDataException("Настройки изменились в TgWsProxy. В разделе «Все настройки» нажмите «Загрузить заново».");
            File.Replace(temp, FileName, null);
            return result;
        }
        finally { if (File.Exists(temp)) File.Delete(temp); }
    }

    internal static JsonValueKind Kind(JsonNode? n) => n?.GetValueKind() switch
    {
        JsonValueKind.False => JsonValueKind.True,
        null => JsonValueKind.Null,
        var k => k.Value
    };

    internal static bool Flag(JsonObject o, string key) => o[key]?.GetValueKind() == JsonValueKind.True;
    internal static bool HasBool(JsonObject o, string key) => Kind(o[key]) == JsonValueKind.True;
    internal static int Number(JsonObject o, string key) => int.TryParse(o[key]?.ToString(), out int i) ? i : -1;
    internal static bool Domain(string s) => s.Length is > 2 and <= 253 && s.Contains('.') &&
        Uri.CheckHostName(s) == UriHostNameType.Dns && !s.Contains('_') && !s.EndsWith('.');
    internal static string[] Items(string s) => s.Split([',', ';', ' ', '\r', '\n', '\t'], StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
    internal static string[] List(JsonNode? n) => n switch
    {
        JsonArray a => a.Select(v => v?.GetValue<string>() ?? "").ToArray(),
        JsonValue v when v.GetValueKind() == JsonValueKind.String => Items(v.GetValue<string>()),
        _ => []
    };
    internal static bool TextList(JsonNode? n) => n is JsonArray a && a.All(i => Kind(i) == JsonValueKind.String);
    internal static bool IsDomainKey(string k) => k is "cfproxy_worker_domain" or "cfproxy_user_domain";
    internal static bool SimpleList(string k, JsonNode? n) => (k == "dc_ip" || IsDomainKey(k)) && TextList(n);
    internal static string Display(string key, JsonNode? n) => SimpleList(key, n)
        ? string.Join(key == "dc_ip" ? Environment.NewLine : ", ", List(n))
        : Kind(n) == JsonValueKind.String ? n!.GetValue<string>() : n?.ToJsonString() ?? "null";
    internal static InvalidDataException Invalid(string k) => new($"Проверьте значение поля «{k}».");

    internal static JsonNode? ParseField(string key, JsonNode? original, string input)
    {
        if (Display(key, original) == input) return original?.DeepClone();
        if (SimpleList(key, original)) return JsonSerializer.SerializeToNode(Items(input));
        if (Kind(original) == JsonValueKind.String) return JsonValue.Create(input);
        if (Kind(original) == JsonValueKind.Number) input = input.Trim().Replace(',', '.');
        try
        {
            var n = JsonNode.Parse(input);
            if (original != null && Kind(original) != Kind(n)) throw Invalid(key);
            return n;
        }
        catch (JsonException) { throw Invalid(key); }
    }

    internal static Dictionary<int, string> Routes(JsonObject cfg)
    {
        Dictionary<int, string> routes = new();
        if (!TextList(cfg["dc_ip"])) throw Invalid("dc_ip");
        foreach (string row in List(cfg["dc_ip"]))
        {
            var p = row.Split(':', 2, StringSplitOptions.TrimEntries);
            if (p.Length != 2 || !int.TryParse(p[0], out int dc) || dc is < 1 or > 32767 ||
                !IPv4(p[1]) || !routes.TryAdd(dc, p[1]))
                throw new InvalidDataException("Для каждого DC укажите одну строку вида 2:149.154.167.220.");
        }
        return routes;
    }

    private static bool IPv4(string s) => IPAddress.TryParse(s, out var ip) && ip.AddressFamily ==
        System.Net.Sockets.AddressFamily.InterNetwork && ip.ToString() == s;

    internal static string? TelegramUrl(JsonObject o)
    {
        string host = o["host"]?.ToString() ?? "", secret = o["secret"]?.ToString() ?? "";
        int port = Number(o, "port");
        if (!IPv4(host) || port is < 1 or > 65535 || !Regex.IsMatch(secret, @"\A[a-fA-F0-9]{32}\z")) return null;
        return $"tg://proxy?server={(host == "0.0.0.0" ? "127.0.0.1" : host)}&port={port}&secret=dd{secret}";
    }

    internal static void Validate(JsonObject o)
    {
        if (o.ContainsKey("port") && Number(o, "port") is < 1 or > 65535) throw Invalid("Порт");
        if (o["host"] != null && !IPv4(o["host"]!.ToString())) throw Invalid("IP-адрес");
        if (o["secret"] != null && !Regex.IsMatch(o["secret"]!.ToString(), @"\A[a-fA-F0-9]{32}\z")) throw Invalid("Секрет • 32 символа 0–9, a–f");
        if (o.ContainsKey("pool_size") && Number(o, "pool_size") < 0) throw Invalid("Пул соединений");
        if (o.ContainsKey("buf_kb") && Number(o, "buf_kb") < 1) throw Invalid("Буфер");
        if (o.ContainsKey("log_max_mb") && (!decimal.TryParse(o["log_max_mb"]?.ToJsonString(), NumberStyles.Float, CultureInfo.InvariantCulture, out var size) || size <= 0))
            throw Invalid("Размер журнала");
        if (TextList(o["dc_ip"])) _ = Routes(o);
        foreach (var key in new[] { "cfproxy_user_domain", "cfproxy_worker_domain" })
        {
            if (!o.ContainsKey(key) || !Flag(o, key + "_enabled") || key == "cfproxy_user_domain" && !Flag(o, "cfproxy")) continue;
            var domains = List(o[key]);
            if (domains.Length == 0 || !domains.All(Domain)) throw Invalid(key == "cfproxy_user_domain" ? "Домены Cloudflare" : "Домены Worker");
        }
    }

    internal static string? Unsupported(JsonObject o)
    {
        if (!HasBool(o, "cfproxy") || !HasBool(o, "h2") || !HasBool(o, "no_secure") || !TextList(o["dc_ip"]) || Number(o, "pool_size") < 0)
            return "Формат маршрутов изменился. Откройте «Все настройки».";
        if (Flag(o, "force_test_dc")) return "Для сравнения отключите тестовые дата-центры.";
        if (Flag(o, "cfproxy_worker_enabled")) return "Для сравнения обычных маршрутов отключите Worker. Его домены можно проверить во вкладке «Все настройки».";
        if (Number(o, "pool_size") == 0) return "Прямые подключения отключены. Для сравнения задайте размер пула больше нуля.";
        return null;
    }
}

internal sealed record TgProxyPreset(string Title, string Detail, Dictionary<int, string> Direct)
{
    internal JsonObject Apply(JsonObject current)
    {
        if (TgProxyConfig.Unsupported(current) is string reason) throw new InvalidDataException(reason);
        var next = current.DeepClone().AsObject();
        next["dc_ip"] = JsonSerializer.SerializeToNode(Direct.OrderBy(k => k.Key).Select(k => $"{k.Key}:{k.Value}").ToArray());
        next["cfproxy"] = true;
        next["h2"] = false;
        return next;
    }

    internal bool Active(JsonObject o) => TgProxyConfig.Flag(o, "cfproxy") && !TgProxyConfig.Flag(o, "h2") &&
        TgProxyConfig.Routes(o).OrderBy(p => p.Key).SequenceEqual(Direct.OrderBy(p => p.Key));

    internal static List<TgProxyPreset> Create(JsonObject o, IReadOnlyDictionary<int, string>? previous = null)
    {
        var routes = TgProxyConfig.Routes(o);
        foreach (var (dc, ip) in previous ?? new Dictionary<int, string>()) routes.TryAdd(dc, ip);
        routes.TryAdd(2, "149.154.167.220");
        routes.TryAdd(4, "149.154.167.220");
        var ids = routes.Keys.Order().ToArray();
        List<TgProxyPreset> result = [new("Обычное подключение", "TgWsProxy подключается напрямую к " + string.Join(", ", ids.Select(i => $"DC{i}")) + ". Cloudflare в резерве.", routes)];
        foreach (int id in ids)
            result.Add(new($"Обход для сервера №{id}", $"TgWsProxy подключается к DC{id} через Cloudflare. Для остальных серверов из списка сначала пробует прямое соединение.",
                routes.Where(e => e.Key != id).ToDictionary()));
        result.Add(new("Обход для всех серверов", "TgWsProxy подключается ко всем дата-центрам Telegram через Cloudflare.", new()));
        return result;
    }
}
