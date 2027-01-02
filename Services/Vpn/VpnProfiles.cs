using System.IO;
using System.Net;
using System.Net.Http;
using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;

namespace NetFix.Services.Vpn;

internal enum VpnAppMode { All, OnlySelected, ExceptSelected }
internal enum VpnDnsProvider { Cloudflare, Google }

internal sealed record VpnSubscription(string Source, string[] Servers, string[] Direct, string[] Proxy, string[] Block)
{
    public string? Title { get; init; }
    public string? Announcement { get; init; }
    public string? Website { get; init; }
    public long? TrafficUsed { get; init; }
    public long? TrafficLimit { get; init; }
    public int? UpdateHours { get; init; }
    public DateTimeOffset? UpdatedAt { get; init; }
    public VpnRoutingProfile? Routing { get; init; }
}

internal sealed record VpnRoutingProfile(string Name, string? GeoIp, string? GeoSite, string DomainStrategy,
    string[] Order, bool GlobalProxy, string[] Direct, string[] Proxy, string[] Block);

internal sealed record VpnAppSelection(string[] Applications, Dictionary<string, string> Files,
    Dictionary<string, VpnAppPreview> Previews);

internal sealed record VpnOptions(
    string ActiveServer, VpnSubscription[] Subscriptions, VpnAppMode AppMode, string[] Applications,
    string[] Direct, string[] Proxy, string[] Block)
{
    // Keep the active selection in the original fields for the runtime and older settings.
    public VpnAppSelection? OtherSelection { get; init; }
    public bool DirectSelectedWhenDisabled { get; init; }
    internal bool EditingDirect => AppMode == VpnAppMode.ExceptSelected ||
        (AppMode == VpnAppMode.All && DirectSelectedWhenDisabled);

    public static VpnOptions Empty { get; } = new("", [], VpnAppMode.All, [], [], [], []);
    public VpnDnsProvider DnsProvider { get; init; }
    public int TunnelMtu { get; init; } = 1500;
    public bool SniffDomains { get; init; } = true;
    public bool KillSwitchEnabled { get; init; } = true;
    internal bool UsesKillSwitch => AppMode == VpnAppMode.OnlySelected && KillSwitchEnabled;
    public bool UseSubscriptionRules { get; init; } = true;
    public bool AutoUpdateSubscriptions { get; init; } = true;
    public int SubscriptionUpdateHours { get; init; } = 6;
    public VpnRoutingProfile? ImportedRouting { get; init; }
    public Dictionary<string, string> ApplicationFiles { get; init; } = [];
    public Dictionary<string, VpnAppPreview> AppPreviews { get; init; } = [];
}

internal static class VpnProfiles
{
    private const int MaxSubscriptionBytes = 2 * 1024 * 1024;
    private sealed record ComponentPaths(string ProxyPath, string[] Paths);
    private static volatile ComponentPaths? _components;
    internal static string[] DirectComponentPaths
    {
        get
        {
            string proxy = TgProxyConflicts.Expected;
            var cached = _components;
            if (cached?.ProxyPath == proxy) return cached.Paths;
            var paths = BuildComponentPaths(proxy);
            _components = new(proxy, paths);
            return paths;
        }
    }

    private static string[] BuildComponentPaths(string proxy) => new[]
    {
        Path.Combine(ZapretPaths.RootV1, "bin", ZapretPaths.BinaryNameFor(ZapretPaths.GenerationV1)),
        Path.Combine(ZapretPaths.RootV2, "bin", ZapretPaths.BinaryNameFor(ZapretPaths.GenerationV2)),
        proxy,
    }.Select(path => path.Replace('\\', '/'))
        .SelectMany(path => new[] { path, path.ToLowerInvariant(), char.ToUpperInvariant(path[0]) + path[1..].ToLowerInvariant() })
        .Distinct(StringComparer.Ordinal).ToArray();
    private static readonly HttpClient Http = new(new HttpClientHandler { AllowAutoRedirect = false })
    {
        Timeout = TimeSpan.FromSeconds(25),
    };

    public static async Task<VpnSubscription> FetchAsync(string input, CancellationToken cancellationToken)
    {
        if (!Uri.TryCreate(input.Trim(), UriKind.Absolute, out var address) || address.Scheme != Uri.UriSchemeHttps
            || address.UserInfo.Length != 0)
            throw new InvalidDataException("Введите ссылку HTTPS на подписку.");

        using var request = new HttpRequestMessage(HttpMethod.Get, address);
        request.Headers.UserAgent.ParseAdd("Nespamfix/1.2.1");
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(TimeSpan.FromSeconds(25));
        try
        {
            using var response = await Http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token);
            response.EnsureSuccessStatusCode();
            await using var stream = await response.Content.ReadAsStreamAsync(timeout.Token);
            using var bytes = new MemoryStream();
            var buffer = new byte[8192];
            int read;
            while ((read = await stream.ReadAsync(buffer, timeout.Token)) != 0)
            {
                if (bytes.Length + read > MaxSubscriptionBytes)
                    throw new InvalidDataException("Подписка превышает 2 МБ.");
                bytes.Write(buffer, 0, read);
            }
            var headers = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var key in MetadataKeys)
                if (response.Headers.TryGetValues(key, out var values) && values.FirstOrDefault() is { } value)
                    headers[key] = value;
            return ParseSubscription(address.AbsoluteUri, Encoding.UTF8.GetString(bytes.ToArray()), headers)
                with { UpdatedAt = DateTimeOffset.UtcNow };
        }
        catch (HttpRequestException ex) when (ex.HttpRequestError == HttpRequestError.SecureConnectionError)
        {
            throw new InvalidDataException("Не удалось установить защищённое соединение с сервером подписки. Проверьте его TLS-сертификат.", ex);
        }
        catch (HttpRequestException ex) when (ex.StatusCode is { } status)
        {
            throw new InvalidDataException($"Сервер подписки вернул HTTP {(int)status}.", ex);
        }
    }

    private static readonly string[] MetadataKeys =
        ["profile-title", "announce", "profile-web-page-url", "subscription-userinfo", "profile-update-interval", "routing"];

    public static VpnSubscription ParseSubscription(string source, string content, IReadOnlyDictionary<string, string>? headers = null)
    {
        content = content.Trim().TrimStart('\ufeff');
        var lines = content.Split('\n').Select(line => line.Trim()).Where(line => line.Length != 0).ToArray();
        if (!lines.Any(line => line.StartsWith("vless://", StringComparison.OrdinalIgnoreCase)))
        {
            var encoded = lines.Where(line => !line.StartsWith('#') && !line.Contains("://", StringComparison.Ordinal)).ToArray();
            if (encoded.Length > 0) lines = [.. lines.Except(encoded), .. DecodeBase64(string.Concat(encoded)).Split('\n')];
        }

        List<string> profiles = [];
        var metadata = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var raw in lines)
        {
            var line = raw.Trim();
            if (line.StartsWith("vless://", StringComparison.OrdinalIgnoreCase))
            {
                try { ParseServer(line); }
                catch (InvalidDataException) { continue; }
                profiles.Add(line);
            }
            else if (line.StartsWith("happ://routing/", StringComparison.OrdinalIgnoreCase))
                metadata["routing"] = line;
            else if (line.StartsWith('#'))
            {
                var separator = line.IndexOf(':');
                if (separator > 1 && line[1..separator].Trim() is { } key &&
                    MetadataKeys.Contains(key, StringComparer.OrdinalIgnoreCase))
                    metadata[key] = line[(separator + 1)..].Trim();
            }
        }
        if (profiles.Count == 0) throw new InvalidDataException("В подписке нет поддерживаемых профилей VLESS.");
        if (headers is not null)
            foreach (var (key, value) in headers) metadata[key] = value;

        VpnRoutingProfile? routing = null;
        if (metadata.TryGetValue("routing", out var routingValue) &&
            !routingValue.Equals("happ://routing/off", StringComparison.OrdinalIgnoreCase))
        {
            try { routing = ParseRouting(routingValue); }
            catch (Exception ex) when (ex is InvalidDataException or JsonException)
            {
                ServiceDebugLog.Write("vpn", "Не удалось прочитать профиль маршрутизации подписки.");
            }
        }

        long? ReadTraffic(string key) => metadata.GetValueOrDefault("subscription-userinfo", "").Split(';')
            .Select(field => field.Split('=', 2, StringSplitOptions.TrimEntries))
            .Where(field => field.Length == 2 && field[0].Equals(key, StringComparison.OrdinalIgnoreCase))
            .Select(field => long.TryParse(field[1], NumberStyles.None, CultureInfo.InvariantCulture, out var value)
                ? (long?)value : null).FirstOrDefault();
        long? upload = ReadTraffic("upload"), download = ReadTraffic("download");
        long? used = upload.HasValue || download.HasValue
            ? Math.Min(upload ?? 0, long.MaxValue - (download ?? 0)) + (download ?? 0) : null;
        return new VpnSubscription(source, profiles.Distinct(StringComparer.Ordinal).ToArray(),
            routing?.Direct ?? [], routing?.Proxy ?? [], routing?.Block ?? [])
        {
            Routing = routing,
            Title = MetadataText(metadata.GetValueOrDefault("profile-title"), 120),
            Announcement = MetadataText(metadata.GetValueOrDefault("announce"), 200),
            Website = WebsiteUrl(metadata.GetValueOrDefault("profile-web-page-url")),
            TrafficUsed = used,
            TrafficLimit = ReadTraffic("total"),
            UpdateHours = int.TryParse(metadata.GetValueOrDefault("profile-update-interval"), out var hours) && hours is > 0 and <= 168 ? hours : null,
        };
    }

    public static VpnRoutingProfile ParseRouting(string input)
    {
        var value = input.Trim();
        foreach (var prefix in new[] { "happ://routing/onadd/", "happ://routing/add/" })
        {
            if (!value.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) continue;
            value = DecodeBase64(value[prefix.Length..]);
            break;
        }
        using var json = JsonDocument.Parse(value);
        var root = json.RootElement;
        if (root.ValueKind != JsonValueKind.Object)
            throw new InvalidDataException("Профиль маршрутизации должен быть объектом JSON.");
        string? Read(string key) => root.TryGetProperty(key, out var item) &&
            item.ValueKind is JsonValueKind.String or JsonValueKind.True or JsonValueKind.False ? item.ToString() : null;
        var strategy = Read("DomainStrategy");
        var order = (Read("RouteOrder") ?? "").Split([',', ';', ' ', '-'], StringSplitOptions.RemoveEmptyEntries)
            .Select(item => item.ToLowerInvariant()).Where(item => item is "block" or "direct" or "proxy")
            .Concat(["block", "direct", "proxy"]).Distinct(StringComparer.Ordinal).ToArray();
        return new(MetadataText(Read("Name"), 100) ?? "Правила подписки",
            WebsiteUrl(Read("Geoipurl"), httpsOnly: true), WebsiteUrl(Read("Geositeurl"), httpsOnly: true),
            strategy is "AsIs" or "IPIfNonMatch" or "IPOnDemand" ? strategy : "IPIfNonMatch", order,
            !string.Equals(Read("GlobalProxy"), "false", StringComparison.OrdinalIgnoreCase),
            [.. ReadRules(root, "DirectSites"), .. ReadRules(root, "DirectIp")],
            [.. ReadRules(root, "ProxySites"), .. ReadRules(root, "ProxyIp")],
            [.. ReadRules(root, "BlockSites"), .. ReadRules(root, "BlockIp")]);
    }

    public static VpnSubscription? SubscriptionFor(VpnOptions options) =>
        options.Subscriptions.FirstOrDefault(item => item.Servers.Contains(options.ActiveServer, StringComparer.Ordinal));

    public static VpnRoutingProfile? RoutingFor(VpnOptions options) =>
        options.UseSubscriptionRules ? options.ImportedRouting ?? SubscriptionFor(options)?.Routing : null;

    private static string? MetadataText(string? value, int maxLength)
    {
        if (string.IsNullOrWhiteSpace(value)) return null;
        if (value.StartsWith("base64:", StringComparison.OrdinalIgnoreCase))
        {
            try { value = DecodeBase64(value[7..]); }
            catch (InvalidDataException) { return null; }
        }
        value = value.Trim();
        return value.Length > maxLength ? value[..maxLength] : value;
    }

    private static string? WebsiteUrl(string? value, bool httpsOnly = false) =>
        Uri.TryCreate(value, UriKind.Absolute, out var address) && address.UserInfo.Length == 0 &&
        (address.Scheme == Uri.UriSchemeHttps || !httpsOnly && address.Scheme == Uri.UriSchemeHttp)
            ? address.AbsoluteUri : null;

    private static string[] ReadRules(JsonElement root, string key) =>
        root.TryGetProperty(key, out var value) && value.ValueKind == JsonValueKind.Array
            ? value.EnumerateArray().Where(item => item.ValueKind == JsonValueKind.String)
                .Select(item => item.GetString()!).Take(4096).ToArray()
            : [];

    private static string DecodeBase64(string input)
    {
        try
        {
            var clean = string.Concat(Uri.UnescapeDataString(input).Where(c => !char.IsWhiteSpace(c)))
                .Replace('-', '+').Replace('_', '/');
            clean = clean.PadRight((clean.Length + 3) / 4 * 4, '=');
            return Encoding.UTF8.GetString(Convert.FromBase64String(clean));
        }
        catch (FormatException)
        {
            throw new InvalidDataException("Подписка должна содержать VLESS-ссылки или список в Base64.");
        }
    }

    public static string DisplayName(string link)
    {
        if (!Uri.TryCreate(link, UriKind.Absolute, out var uri)) return "Профиль VLESS";
        var name = Uri.UnescapeDataString(uri.Fragment.TrimStart('#'));
        return name.Length == 0 ? uri.IdnHost : name;
    }

    public static JsonObject ParseServer(string link)
    {
        if (!Uri.TryCreate(link, UriKind.Absolute, out var uri) || uri.Scheme != "vless"
            || !Guid.TryParse(uri.UserInfo, out var id) || uri.Port is < 1 or > 65535 || uri.Host.Length == 0)
            throw new InvalidDataException("Ссылка VLESS должна содержать UUID, адрес и порт.");

        var query = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var pair in uri.Query.TrimStart('?').Split('&', StringSplitOptions.RemoveEmptyEntries))
        {
            var parts = pair.Split('=', 2);
            query[Uri.UnescapeDataString(parts[0])] = parts.Length == 2 ? Uri.UnescapeDataString(parts[1]) : "";
        }

        string Get(string key, string fallback = "") => query.GetValueOrDefault(key, fallback);
        string security = Get("security", "none");
        string network = Get("type", "tcp");
        if (security is not ("none" or "tls" or "reality") ||
            network is not ("tcp" or "raw" or "ws" or "grpc" or "xhttp"))
            throw new InvalidDataException("Этот транспорт или тип защиты VLESS пока не поддерживается.");

        var stream = new JsonObject { ["network"] = network, ["security"] = security };
        if (security == "reality" && Get("pbk").Length == 0)
            throw new InvalidDataException("В профиле Reality отсутствует публичный ключ.");

        if (security == "reality")
            stream["realitySettings"] = new JsonObject
            {
                ["serverName"] = Get("sni", uri.IdnHost), ["fingerprint"] = Get("fp", "chrome"),
                ["password"] = Get("pbk"), ["shortId"] = Get("sid"), ["spiderX"] = Get("spx", "/"),
            };
        if (security == "tls")
            stream["tlsSettings"] = new JsonObject
            {
                ["serverName"] = Get("sni", uri.IdnHost), ["fingerprint"] = Get("fp", "chrome"),
                ["alpn"] = JsonSerializer.SerializeToNode(Get("alpn").Split(',', StringSplitOptions.RemoveEmptyEntries)),
            };
        if (network == "ws")
            stream["wsSettings"] = new JsonObject { ["path"] = Get("path", "/"), ["host"] = Get("host") };
        if (network == "grpc")
            stream["grpcSettings"] = new JsonObject
            {
                ["serviceName"] = Get("serviceName"), ["authority"] = Get("authority"),
                ["multiMode"] = Get("mode") == "multi",
            };
        if (network == "xhttp")
            stream["xhttpSettings"] = new JsonObject
            {
                ["path"] = Get("path", "/"), ["host"] = Get("host"), ["mode"] = Get("mode", "auto"),
            };

        return new JsonObject
        {
            ["tag"] = "proxy", ["protocol"] = "vless", ["streamSettings"] = stream,
            ["settings"] = JsonSerializer.SerializeToNode(new { vnext = new[] {
                new { address = uri.IdnHost, port = uri.Port, users = new[] {
                    new { id, encryption = Get("encryption", "none"), flow = Get("flow") },
                } },
            } }),
        };
    }

    public static string[] AppNames(IEnumerable<string> names) => names.Select(name => name.Trim())
        .Where(name => Regex.IsMatch(name, @"^[\p{L}\p{N} _().+-]{1,120}\.exe$", RegexOptions.IgnoreCase))
        .Distinct(StringComparer.OrdinalIgnoreCase).ToArray();

    internal static void ConfigureServerDns(JsonObject config, JsonObject proxy, VpnDnsProvider provider,
        string? bootstrapTag = null)
    {
        string host = proxy["settings"]!["vnext"]![0]!["address"]!.GetValue<string>().TrimEnd('.');
        if (!host.Contains('.') || IPAddress.TryParse(host.Trim('[', ']'), out _) ||
            host.EndsWith(".local", StringComparison.OrdinalIgnoreCase)) return;

        // Only resolve the proxy itself directly. Application DNS keeps using the tunnel's rules.
        var (primary, secondary) = provider == VpnDnsProvider.Google
            ? ("8.8.8.8", "8.8.4.4") : ("1.1.1.1", "1.0.0.1");
        // Xray tries matching servers in order. Keep both attempts within
        // the HTTPS probe budget and never fall back to plaintext DNS.
        JsonObject Resolver(string ip, int timeout)
        {
            string scheme = bootstrapTag is null ? "https+local" : "https";
            var value = new JsonObject
            {
                ["address"] = $"{scheme}://{ip}/dns-query",
                ["domains"] = new JsonArray($"full:{host}"),
                ["skipFallback"] = true,
                ["timeoutMs"] = timeout,
            };
            if (bootstrapTag is not null) value["tag"] = bootstrapTag;
            return value;
        }
        JsonArray servers = [Resolver(primary, 1850), Resolver(secondary, 3000)];
        if (bootstrapTag is null) servers.Add("localhost");
        proxy["streamSettings"]!["sockopt"] = new JsonObject
        {
            ["domainStrategy"] = "ForceIP",
            ["happyEyeballs"] = new JsonObject { ["tryDelayMs"] = 250, ["interleave"] = 1, ["maxConcurrentTry"] = 2 },
        };
        config["dns"] = new JsonObject
        {
            ["useSystemHosts"] = true,
            ["disableFallbackIfMatch"] = true,
            ["servers"] = servers,
        };
    }

    public static JsonObject BuildConfig(VpnOptions options, int localPort, bool useTun)
        => BuildConfig(options, localPort, useTun, []);

    internal static string[] TunnelDnsAddresses(VpnDnsProvider provider) => provider == VpnDnsProvider.Google
        ? ["8.8.8.8", "2001:4860:4860::8888"]
        : ["1.1.1.1", "2606:4700:4700::1111"];

    internal static JsonObject BuildConfig(VpnOptions options, int localPort, bool useTun, string[] descendantPaths,
        int? applicationRelayPort = null)
        => BuildConfig(options, localPort, useTun, descendantPaths, applicationRelayPort, tunnelDnsOverTcp: false);

    internal static JsonObject BuildConfig(VpnOptions options, int localPort, bool useTun, string[] descendantPaths,
        int? applicationRelayPort, bool tunnelDnsOverTcp)
    {
        tunnelDnsOverTcp &= useTun ? options.AppMode == VpnAppMode.All :
            applicationRelayPort is not null && options.AppMode == VpnAppMode.ExceptSelected;
        var proxy = ParseServer(options.ActiveServer);
        string[] dnsServers = TunnelDnsAddresses(options.DnsProvider);
        bool onlySelected = options.AppMode == VpnAppMode.OnlySelected;
        bool relayOnlySelected = applicationRelayPort is not null && onlySelected;
        bool isolated = options.UsesKillSwitch && useTun;
        if (options.UsesKillSwitch && applicationRelayPort is not null)
            throw new InvalidOperationException("Киллсвитч требует изолированного туннеля.");
        JsonArray inbounds = [new JsonObject
        {
            ["tag"] = "local-probe", ["listen"] = "127.0.0.1", ["port"] = localPort, ["protocol"] = "socks",
            ["settings"] = new JsonObject { ["udp"] = true },
        }];
        if (useTun)
            inbounds.Add(JsonSerializer.SerializeToNode(new
            {
                tag = "windows-tun", port = 0, protocol = "tun",
                settings = new
                {
                    name = "Nespamfix VPN", mtu = options.TunnelMtu == 1280 ? 1280 : 1500,
                    gateway = new[] { "198.18.96.1/30", "fd73:796e:1::1/64" },
                    // Selected sockets are bound to this adapter by the split driver.
                    // Never let Xray change the preferred route or Windows DNS in this mode.
                    dns = isolated ? Array.Empty<string>() : dnsServers,
                    autoSystemRoutingTable = isolated ? [] : new[] { "0.0.0.0/0", "::/0" },
                    autoSystemWfpBlockLeak = isolated ? [] : new[] { "dns", "misconfigtun" },
                },
                sniffing = new { enabled = options.SniffDomains, destOverride = new[] { "http", "tls", "quic" }, routeOnly = true },
            }));
        if (applicationRelayPort is int relayPort)
            inbounds.Add(JsonSerializer.SerializeToNode(new
            {
                tag = "local-app-relay", listen = "127.0.0.1", port = relayPort, protocol = "socks",
                settings = new { udp = true },
                sniffing = new { enabled = options.SniffDomains, destOverride = new[] { "http", "tls", "quic" }, routeOnly = true },
            }));

        JsonArray rules = [Rule("proxy", "inboundTag", ["local-probe"])];
        JsonArray outbounds = [proxy, Outbound("direct", "freedom"), Outbound("block", "blackhole")];
        if (applicationRelayPort is not null)
        {
            var dns = Rule("app-dns", "inboundTag", ["local-app-relay"]);
            dns["network"] = "tcp,udp";
            dns["port"] = "53";
            rules.Add(dns);
            // Forward all query types with the configured DNS transport, including Windows TCP retries.
            outbounds.Add(tunnelDnsOverTcp ? TcpDnsOutbound("app-dns", dnsServers[0]) : new JsonObject
            {
                ["tag"] = "app-dns", ["protocol"] = "freedom",
                ["settings"] = new JsonObject { ["redirect"] = dnsServers[0] + ":53" },
                ["streamSettings"] = new JsonObject
                {
                    ["sockopt"] = new JsonObject { ["dialerProxy"] = "proxy" },
                },
            });
        }
        var apps = AppNames(options.Applications)
            .SelectMany(app => new[] { app, app.ToLowerInvariant(), app.ToUpperInvariant().Replace(".EXE", ".exe") })
            .Concat(descendantPaths.Select(path => path.Replace('\\', '/')))
            .Distinct(StringComparer.Ordinal).ToArray();
        if (options.AppMode == VpnAppMode.OnlySelected && apps.Length == 0)
            throw new InvalidDataException("Добавьте хотя бы одно приложение для режима «Только выбранные».");
        if (useTun)
        {
            var dns = Rule(tunnelDnsOverTcp ? "tun-dns-tcp" : "proxy", "ip", dnsServers);
            dns["port"] = "53";
            if (isolated) dns["process"] = JsonSerializer.SerializeToNode(apps);
            rules.Add(dns);
            if (tunnelDnsOverTcp)
            {
                dns["inboundTag"] = new JsonArray("windows-tun");
                outbounds.Add(TcpDnsOutbound("tun-dns-tcp", dnsServers[0]));
            }
            // In the default modes, use the direct outbound for the bundled services' sockets.
            // WinDivert's packets still belong to the applications whose traffic it processes.
            if (options.AppMode != VpnAppMode.OnlySelected)
            {
                var components = Rule("direct", "process", DirectComponentPaths);
                components["inboundTag"] = new JsonArray("windows-tun");
                rules.Add(components);
            }
        }
        if (applicationRelayPort is null && apps.Length > 0 && options.AppMode == VpnAppMode.ExceptSelected)
            rules.Add(Rule("direct", "process", apps));

        var subscription = options.UseSubscriptionRules ? SubscriptionFor(options) : null;
        var routing = RoutingFor(options);
        // Selection scopes the traffic. The subscription chooses the exit within that scope.
        // Keep local blocks, but don't activate previously ignored local bypasses in OnlySelected.
        foreach (var tag in routing?.Order ?? ["block", "proxy", "direct"])
        {
            var values = tag switch
            {
                "block" => options.Block.Concat(routing?.Block ?? subscription?.Block ?? []),
                "direct" when onlySelected => routing?.Direct ?? subscription?.Direct ?? [],
                "proxy" when onlySelected => routing?.Proxy ?? subscription?.Proxy ?? [],
                "direct" => options.Direct.Concat(routing?.Direct ?? subscription?.Direct ?? []),
                _ => options.Proxy.Concat(routing?.Proxy ?? subscription?.Proxy ?? []),
            };
            if (!isolated || tag != "direct") AppendRules(values, tag);
        }

        var defaultExit = !isolated && routing?.GlobalProxy == false ? "direct" : "proxy";
        if (relayOnlySelected)
        {
            rules.Add(Rule(defaultExit, "inboundTag", ["local-app-relay"]));
        }
        else if (onlySelected)
        {
            rules.Add(Rule(defaultExit, "process", apps));
            if (!isolated)
            {
                var driveRoots = Enumerable.Range('A', 26)
                    .SelectMany(letter => new[] { $"{(char)letter}:/", $"{char.ToLowerInvariant((char)letter)}:/" }).ToArray();
                rules.Add(Rule("direct", "process", driveRoots));
            }
            rules.Add(new JsonObject { ["type"] = "field", ["network"] = "tcp,udp", ["outboundTag"] = "block" });
        }
        else if (routing?.GlobalProxy == false)
            rules.Add(new JsonObject { ["type"] = "field", ["network"] = "tcp,udp", ["outboundTag"] = "direct" });
        var config = new JsonObject
        {
            ["log"] = new JsonObject { ["loglevel"] = "warning" },
            ["inbounds"] = inbounds,
            ["outbounds"] = outbounds,
            ["routing"] = new JsonObject { ["domainStrategy"] = routing?.DomainStrategy ?? "IPIfNonMatch", ["rules"] = rules },
        };
        if (useTun || options.UsesKillSwitch || applicationRelayPort is not null)
            ConfigureServerDns(config, proxy, options.DnsProvider);
        return config;

        void AppendRules(IEnumerable<string> entries, string target)
        {
            var values = entries.Select(value => value.Trim()).Where(value => value.Length > 0)
                .Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
            var ips = values.Where(value => value.StartsWith("geoip:", StringComparison.OrdinalIgnoreCase)
                || IPAddress.TryParse(value.Split('/')[0], out _)).ToArray();
            var domains = values.Except(ips).Select(value => value.Contains(':') ? value : "domain:" + value).ToArray();
            foreach (var (key, items) in new[] { ("domain", domains), ("ip", ips) })
            {
                if (items.Length == 0) continue;
                var rule = Rule(target, key, items);
                if (relayOnlySelected)
                    rule["inboundTag"] = new JsonArray("local-app-relay");
                else if (onlySelected)
                    rule["process"] = JsonSerializer.SerializeToNode(apps);
                rules.Add(rule);
            }
        }
    }

    // Forward the entire message (including non-A/AAAA queries). "direct" here skips
    // the built-in resolver. The TCP dial itself must go through the VPN.
    private static JsonObject TcpDnsOutbound(string tag, string resolver) => new()
    {
        ["tag"] = tag, ["protocol"] = "dns",
        ["settings"] = new JsonObject
        {
            ["rewriteNetwork"] = "tcp", ["rewriteAddress"] = resolver, ["rewritePort"] = 53,
            ["rules"] = new JsonArray(new JsonObject { ["action"] = "direct" }),
        },
        ["streamSettings"] = new JsonObject
        {
            ["sockopt"] = new JsonObject { ["dialerProxy"] = "proxy" },
        },
    };

    private static JsonObject Rule(string tag, string field, string[] values) =>
        new() { ["type"] = "field", ["outboundTag"] = tag, [field] = JsonSerializer.SerializeToNode(values) };

    private static JsonObject Outbound(string tag, string protocol) =>
        new() { ["tag"] = tag, ["protocol"] = protocol };
}
