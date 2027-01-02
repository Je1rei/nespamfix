//! VLESS and HAPP import from 402's Services/Vpn/VpnProfiles.cs.
//! Inputs and generated configs contain credentials. Never include them in logs.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::net::IpAddr;
use url::{Host, Url};

const LIMIT: usize = 2 * 1024 * 1024;
const INVALID: &str = "Ссылка VLESS должна содержать UUID, адрес и порт.";
const UNSUPPORTED: &str = "Этот транспорт или тип защиты VLESS пока не поддерживается.";
const BAD_ENCODING: &str = "Подписка должна содержать VLESS-ссылки или список в Base64.";
const BAD_ROUTING: &str = "Не удалось прочитать профиль маршрутизации подписки.";

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub host: String,
    pub port: u16,
    id: String,
    params: BTreeMap<String, String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Subscription {
    pub profiles: Vec<Profile>,
    pub routing: Option<Routing>,
    pub title: Option<String>,
    #[serde(default)]
    pub details: Details,
}
#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Details {
    pub website: Option<String>,
    pub announcement: Option<String>,
    pub used: Option<u64>,
    pub total: Option<u64>,
    pub update_hours: Option<u16>,
    pub invalid_rules: bool,
}
pub type Headers = BTreeMap<String, String>;
pub fn metadata(h: &mut Headers, key: &str, value: &str) {
    let key = key.trim().to_ascii_lowercase();
    if matches!(
        key.as_str(),
        "profile-title"
            | "announce"
            | "profile-web-page-url"
            | "subscription-userinfo"
            | "profile-update-interval"
            | "routing"
    ) {
        h.insert(key, value.trim().to_owned());
    }
}
pub fn website(value: &str) -> Option<Url> {
    if value.len() > 4096
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        return None;
    }
    let u = Url::parse(value).ok()?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.host().is_none()
    {
        return None;
    }
    Some(u)
}
fn info(meta: &Headers, invalid_rules: bool) -> Details {
    let read = |field: &str| {
        meta.get("subscription-userinfo")?
            .split(';')
            .filter_map(|s| s.split_once('='))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(field))
            .and_then(|(_, v)| v.trim().parse::<u64>().ok())
            .filter(|v| *v <= i64::MAX as u64)
    };
    let (a, b) = (read("upload"), read("download"));
    Details {
        announcement: meta.get("announce").and_then(|v| label(v, 200)),
        website: meta
            .get("profile-web-page-url")
            .and_then(|v| website(v))
            .map(|u| u.to_string()),
        used: (a.is_some() || b.is_some())
            .then(|| (a.unwrap_or(0) + b.unwrap_or(0)).min(i64::MAX as u64)),
        total: read("total"),
        update_hours: meta
            .get("profile-update-interval")
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|v| (1..=168).contains(v)),
        invalid_rules,
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routing {
    #[serde(default)]
    pub geoip: Option<String>,
    #[serde(default)]
    pub geosite: Option<String>,
    pub name: String,
    pub direct: Vec<String>,
    pub proxy: Vec<String>,
    pub block: Vec<String>,
    pub global_proxy: bool,
    pub(crate) strategy: String,
    pub(crate) order: Vec<String>,
}

fn starts(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
}

// Unlike URL form encoding, Uri.UnescapeDataString keeps literal plus signs.
fn unescape(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut s = raw.as_bytes();
    while let Some(&next) = s.first() {
        if next == b'%' && s.len() >= 3 {
            let hi = (s[1] as char).to_digit(16);
            let lo = (s[2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (hi, lo) {
                bytes.push((a * 16 + b) as u8);
                s = &s[3..];
                continue;
            }
        }
        bytes.push(next);
        s = &s[1..];
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn decode(raw: &str) -> Result<String, String> {
    let mut data = unescape(raw).replace('-', "+").replace('_', "/");
    data.retain(|c| !c.is_whitespace());
    while data.len() % 4 != 0 {
        data.push('=');
    }
    String::from_utf8(STANDARD.decode(data).map_err(|_| BAD_ENCODING)?)
        .map_err(|_| BAD_ENCODING.to_owned())
}

fn label(raw: &str, limit: usize) -> Option<String> {
    let decoded;
    let text = if starts(raw, "base64:") {
        decoded = decode(&raw[7..]).ok()?;
        &decoded
    } else {
        raw
    };
    let text: String = text
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    (!text.is_empty()).then_some(text)
}

fn uuid(raw: &str) -> Result<String, String> {
    let value = raw
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
        .or_else(|| raw.strip_prefix('(').and_then(|v| v.strip_suffix(')')))
        .unwrap_or(raw);
    if !matches!(value.len(), 32 | 36)
        || !value.bytes().enumerate().all(|(i, b)| {
            if value.len() == 36 && matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err(INVALID.into());
    }
    let mut id = value.to_ascii_lowercase();
    if id.len() == 32 {
        for i in [8, 13, 18, 23] {
            id.insert(i, '-');
        }
    }
    Ok(id)
}

impl Profile {
    fn get<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.params.get(key).map(String::as_str).unwrap_or(fallback)
    }

    fn validate(&self) -> Result<(), String> {
        if self.port == 0 || self.host.is_empty() || self.host.chars().any(char::is_control) {
            return Err(INVALID.into());
        }
        if !matches!(
            self.get("type", "tcp"),
            "tcp" | "raw" | "ws" | "grpc" | "xhttp"
        ) || !matches!(self.get("security", "none"), "none" | "tls" | "reality")
        {
            return Err(UNSUPPORTED.into());
        }
        if self.get("security", "none") == "reality" && self.get("pbk", "").is_empty() {
            return Err("В профиле Reality отсутствует публичный ключ.".into());
        }
        Ok(())
    }

    pub(crate) fn classic_uri(&self) -> Result<String,String>{
        let host=if self.host.contains(':'){format!("[{}]",self.host)}else{self.host.clone()};
        let mut u=Url::parse(&format!("vless://{}@{}:{}",self.id,host,self.port)).map_err(|_|INVALID)?;
        if !self.params.is_empty(){u.query_pairs_mut().extend_pairs(&self.params);}
        let fragment=url::form_urlencoded::byte_serialize(self.name.as_bytes()).collect::<String>();
        u.set_fragment(Some(&fragment));
        let link=u.to_string().replace('+',"%20");
        if Self::from_link(&link)?!=*self{return Err(INVALID.into())}
        Ok(link)
    }
    pub(crate) fn from_link(line: &str) -> Result<Self, String> {
        let url = Url::parse(line).map_err(|_| INVALID)?;
        if url.scheme() != "vless" || url.password().is_some() {
            return Err(INVALID.into());
        }
        // VLESS is a non-special scheme. Parse its domain as a DNS name to apply IDNA.
        let host = match Host::parse(url.host_str().ok_or(INVALID)?).map_err(|_| INVALID)? {
            Host::Ipv6(ip) => ip.to_string(),
            other => other.to_string(),
        };
        let name = unescape(url.fragment().unwrap_or_default());
        let params = url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter(|v| !v.is_empty())
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                (unescape(key).to_ascii_lowercase(), unescape(value))
            })
            .collect();
        let profile = Self {
            id: uuid(&unescape(url.username()))?,
            port: url.port().ok_or(INVALID)?,
            name: if name.is_empty() { host.clone() } else { name },
            host,
            params,
        };
        profile.validate()?;
        Ok(profile)
    }

    fn outbound(&self) -> Result<Value, String> {
        self.validate()?;
        let network = self.get("type", "tcp");
        let security = self.get("security", "none");
        let mut stream = json!({"network": network, "security": security});
        let sni = self.get("sni", &self.host);
        let fp = self.get("fp", "chrome");
        if security == "reality" {
            stream["realitySettings"] = json!({
                "serverName": sni, "fingerprint": fp, "password": self.get("pbk", ""),
                "shortId": self.get("sid", ""), "spiderX": self.get("spx", "/")
            });
        } else if security == "tls" {
            let alpn: Vec<_> = self
                .get("alpn", "")
                .split(',')
                .filter(|v| !v.is_empty())
                .collect();
            stream["tlsSettings"] = json!({"serverName": sni, "fingerprint": fp, "alpn": alpn});
        }
        let path = self.get("path", "/");
        let host = self.get("host", "");
        match network {
            "ws" => stream["wsSettings"] = json!({"path": path, "host": host}),
            "grpc" => {
                stream["grpcSettings"] = json!({
                    "serviceName": self.get("servicename", ""), "authority": self.get("authority", ""),
                    "multiMode": self.get("mode", "") == "multi"
                })
            }
            "xhttp" => {
                stream["xhttpSettings"] = json!({
                    "path": path, "host": host, "mode": self.get("mode", "auto")
                })
            }
            _ => {}
        }
        Ok(json!({
            "tag": "proxy", "protocol": "vless", "streamSettings": stream,
            // Flat settings are accepted by the patched 26.11.9 and required
            // by the stable 26.12.22 release. Keep all transport options.
            "settings": {
                "address": self.host, "port": self.port,
                "id": uuid(&self.id)?, "encryption": self.get("encryption", "none"),
                "flow": self.get("flow", "")
            }
        }))
    }
}

#[cfg(test)]
pub fn parse(text: &str) -> Result<Vec<Profile>, String> {
    Ok(parse_subscription(text, None)?.profiles)
}

pub fn parse_subscription(
    text: &str,
    routing_header: Option<&str>,
) -> Result<Subscription, String> {
    if text.len() > LIMIT || routing_header.is_some_and(|h| h.len() > LIMIT) {
        return Err("Подписка превышает 2 МБ.".into());
    }
    let mut headers = Headers::new();
    if let Some(h) = routing_header {
        metadata(&mut headers, "routing", h)
    }
    parse_response(text, headers)
}
pub fn parse_response(text: &str, headers: Headers) -> Result<Subscription, String> {
    if text.len() > LIMIT {
        return Err("Подписка превышает 2 МБ.".into());
    }
    let text = text.trim().trim_start_matches('\u{feff}').trim();
    if starts(text, "vless://") && !text.contains('\n') {
        Profile::from_link(text)?;
    }
    let lines = || text.lines().map(str::trim).filter(|s| !s.is_empty());
    let mut decoded = String::new();
    if !lines().any(|line| starts(line, "vless://")) {
        let body: String = lines()
            .filter(|s| !s.starts_with('#') && !s.contains("://"))
            .collect();
        if !body.is_empty() {
            decoded = decode(&body)?;
        }
    }
    let mut profiles = Vec::new();
    let mut seen = HashSet::new();
    let mut meta = Headers::new();
    for line in lines().chain(
        decoded
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim),
    ) {
        if starts(line, "vless://") && seen.insert(line) {
            if let Ok(profile) = Profile::from_link(line) {
                profiles.push(profile);
            }
        } else if starts(line, "happ://routing/") {
            metadata(&mut meta, "routing", line);
        } else if let Some((key, value)) = line.strip_prefix('#').and_then(|s| s.split_once(':')) {
            metadata(&mut meta, key, value);
        }
    }
    if profiles.is_empty() {
        return Err("В подписке нет поддерживаемых профилей VLESS.".into());
    }
    meta.extend(headers);
    let parsed = meta.get("routing").map_or(Ok(None), |r| parse_routing(r));
    let details = info(&meta, parsed.is_err());
    let title = meta.get("profile-title").and_then(|v| label(v, 120));
    Ok(Subscription {
        profiles,
        routing: parsed.unwrap_or_default(),
        title,
        details,
    })
}

pub fn parse_routing(input: &str) -> Result<Option<Routing>, String> {
    let input = input.trim();
    if input.eq_ignore_ascii_case("happ://routing/off") {
        return Ok(None);
    }
    if input.len() > LIMIT {
        return Err(BAD_ROUTING.into());
    }
    let mut raw = input.to_owned();
    for prefix in ["happ://routing/onadd/", "happ://routing/add/"] {
        if starts(input, prefix) {
            raw = decode(&input[prefix.len()..]).map_err(|_| BAD_ROUTING)?;
            break;
        }
    }
    let root: Value = serde_json::from_str(&raw).map_err(|_| BAD_ROUTING)?;
    if !root.is_object() {
        return Err(BAD_ROUTING.into());
    }
    let mut order = Vec::new();
    let order_text = root["RouteOrder"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    for tag in order_text
        .split([',', ';', ' ', '-'])
        .chain(["block", "direct", "proxy"])
    {
        if matches!(tag, "block" | "direct" | "proxy") && !order.iter().any(|v| v == tag) {
            order.push(tag.to_owned());
        }
    }
    let entries = |prefix: &str| {
        let mut rules = Vec::new();
        for suffix in ["Sites", "Ip"] {
            if let Some(items) = root[format!("{prefix}{suffix}")].as_array() {
                rules.extend(
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .take(4096)
                        .map(str::to_owned),
                );
            }
        }
        rules
    };
    let global = &root["GlobalProxy"];
    Ok(Some(Routing {
        geoip: root["Geoipurl"].as_str().and_then(crate::geo::link),
        geosite: root["Geositeurl"].as_str().and_then(crate::geo::link),
        name: root["Name"]
            .as_str()
            .and_then(|s| label(s, 100))
            .unwrap_or_else(|| "Правила подписки".into()),
        strategy: match root["DomainStrategy"].as_str() {
            Some("AsIs") => "AsIs",
            Some("IPOnDemand") => "IPOnDemand",
            _ => "IPIfNonMatch",
        }
        .into(),
        order,
        global_proxy: global.as_bool() != Some(false)
            && !global
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("false")),
        direct: entries("Direct"),
        block: entries("Block"),
        proxy: entries("Proxy"),
    }))
}

pub(crate) fn route_rules(routing: &Routing) -> Result<Vec<Value>, String> {
    let mut rules = Vec::new();
    for tag in &routing.order {
        let items = match tag.as_str() {
            "block" => &routing.block,
            "direct" => &routing.direct,
            "proxy" => &routing.proxy,
            _ => return Err(BAD_ROUTING.into()),
        };
        let mut seen = HashSet::new();
        let mut ips = Vec::new();
        let mut domains = Vec::new();
        for value in items.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            if !seen.insert(value.to_ascii_lowercase()) {
                continue;
            }
            if starts(value, "geoip:")
                || value
                    .split('/')
                    .next()
                    .unwrap_or("")
                    .parse::<IpAddr>()
                    .is_ok()
            {
                ips.push(value);
            } else if value.contains(':') {
                domains.push(value.to_owned());
            } else {
                domains.push(format!("domain:{value}"));
            }
        }
        if !domains.is_empty() {
            rules.push(json!({"type": "field", "outboundTag": tag, "domain": domains}));
        }
        if !ips.is_empty() {
            rules.push(json!({"type": "field", "outboundTag": tag, "ip": ips}));
        }
    }
    if !routing.global_proxy {
        rules.push(json!({"type": "field", "network": "tcp,udp", "outboundTag": "direct"}));
    }
    Ok(rules)
}

/// Probe connections must always reach the selected server, even for direct domains.
pub fn config(p: &Profile, socks_port: u16) -> Result<Value, String> {
    config_with_routing(p, socks_port, None)
}

/// Only pass a routing profile for the user-facing SOCKS listener.
/// A separate VPN tunnel, app selection and system DNS are outside this module.
pub fn config_with_routing(
    p: &Profile,
    socks_port: u16,
    routing: Option<&Routing>,
) -> Result<Value, String> {
    if socks_port == 0 {
        return Err("Укажите порт локального прокси.".into());
    }
    let mut inbound = json!({
        "tag": "local-probe", "listen": "127.0.0.1", "port": socks_port,
        "protocol": "socks", "settings": {"udp": true}
    });
    let (strategy, rules) = if let Some(r) = routing {
        inbound["tag"] = json!("local-app-relay");
        inbound["sniffing"] = json!({
            "enabled": true, "destOverride": ["http", "tls", "quic"], "routeOnly": true
        });
        (r.strategy.as_str(), route_rules(r)?)
    } else {
        (
            "IPIfNonMatch",
            vec![json!({
                "type": "field", "outboundTag": "proxy", "inboundTag": ["local-probe"]
            })],
        )
    };
    Ok(json!({
        "log": {"loglevel": "warning"},
        "inbounds": [inbound],
        "outbounds": [
            p.outbound()?,
            {"tag": "direct", "protocol": "freedom"},
            {"tag": "block", "protocol": "blackhole"}
        ],
        "routing": {"domainStrategy": strategy, "rules": rules}
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "vless://00000000-0000-4000-8000-000000000001@edge.example:443";

    #[test]
    fn transport_and_credentials() {
        let text = format!(
            "{LINK}?type=ws&security=tls&path=%2Fa+b&ALPN=h2%2Chttp%2F1.1&sni=test.example#%D0%A0%D0%A4+1"
        );
        let profiles = parse(&text).unwrap();
        let profile = &profiles[0];
        assert_eq!(profile.name, "РФ+1");
        let cfg = config(profile, 10800).unwrap();
        assert_eq!(cfg["inbounds"].as_array().unwrap().len(), 1);
        assert_eq!(cfg["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(cfg["inbounds"][0]["port"], 10800);
        let stream = &cfg["outbounds"][0]["streamSettings"];
        assert_eq!(stream["wsSettings"]["path"], "/a+b");
        assert_eq!(stream["tlsSettings"]["serverName"], "test.example");
        assert_eq!(stream["tlsSettings"]["alpn"], json!(["h2", "http/1.1"]));
        assert!(config(profile, 0).is_err());
    }

    #[test]
    fn reality_grpc_and_ipv6() {
        let text = format!(
            "{}?security=reality&pbk=placeholder&sid=aa&type=grpc&serviceName=test&mode=multi",
            LINK.replace("edge.example", "[2001:db8::1]")
        );
        let profile = parse(&text).unwrap().remove(0);
        assert_eq!(profile.host, "2001:db8::1");
        let cfg = config(&profile, 10801).unwrap();
        let stream = &cfg["outbounds"][0]["streamSettings"];
        assert_eq!(stream["grpcSettings"]["multiMode"], true);
        assert_eq!(stream["grpcSettings"]["serviceName"], "test");
        assert_eq!(stream["realitySettings"]["password"], "placeholder");
        assert_eq!(stream["realitySettings"]["fingerprint"], "chrome");
    }

    #[test]
    fn reject_invalid_without_echoing_credentials() {
        for text in [
            "vless://private@edge.example:443".to_owned(),
            format!("{LINK}?security=reality"),
            format!("{LINK}?type=unsupported"),
            format!("{LINK}?security=unsupported"),
            LINK.replace(":443", ":0"),
            LINK.replace(":443", ""),
        ] {
            let err = parse(&text).err().unwrap();
            assert!(
                !err.contains("private") && !err.contains("0000") && !err.contains("edge.example")
            );
        }
        assert!(parse(&"a".repeat(LIMIT + 1)).is_err());
    }

    #[test]
    fn subscription_normalization_and_roundtrip() {
        let data = format!(
            "{LINK}\n{LINK}\n{LINK}?type=xhttp&path=%2Fstream\nvless://bad\n{LINK}?type=raw\n"
        );
        let body = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data);
        let text = format!("\u{feff}#profile-title: base64:VGVzdA==\n{body}\n");
        let sub = parse_subscription(&text, None).unwrap();
        assert_eq!(sub.profiles.len(), 3);
        assert_eq!(sub.title.as_deref(), Some("Test"));
        let saved = serde_json::to_string(&sub).unwrap();
        let saved: Subscription = serde_json::from_str(&saved).unwrap();
        let cfg = config(&saved.profiles[1], 10900).unwrap();
        assert_eq!(
            cfg["outbounds"][0]["streamSettings"]["xhttpSettings"]["path"],
            "/stream"
        );
    }

    #[test]
    fn header_precedence_traffic_and_invalid_routing() {
        let text = format!(
            "#profile-title: Old\n#Subscription-Userinfo: upload=9223372036854775807; download=4; total=123\n#announce: base64:SGVsbG8=\n#profile-web-page-url: https://website.example/info\n#profile-update-interval: 168\n{LINK}\n"
        );
        let mut h = Headers::new();
        metadata(&mut h, "pRoFiLE-TITLE", "New");
        metadata(&mut h, "routing", "happ://routing/onadd/invalid");
        metadata(&mut h, "set-cookie", "never");
        assert_eq!(h.len(), 2);
        let sub = parse_response(&text, h).unwrap();
        assert_eq!(sub.profiles.len(), 1);
        assert!(sub.routing.is_none() && sub.details.invalid_rules);
        assert_eq!(sub.details.announcement.as_deref(), Some("Hello"));
        assert_eq!(sub.title.as_deref(), Some("New"));
        assert_eq!(sub.details.used, Some(i64::MAX as u64));
        assert_eq!(sub.details.total, Some(123));
        assert_eq!(sub.details.update_hours, Some(168));
        assert_eq!(
            sub.details.website.as_deref(),
            Some("https://website.example/info")
        );
        for bad in [
            "https://user:pass@bad.example/foo",
            "file:///c:/foo",
            "javascript:alert(1)",
            "https://bad.example/\nxyz",
        ] {
            assert!(website(bad).is_none())
        }
        let mut old = serde_json::to_value(sub).unwrap();
        old.as_object_mut().unwrap().remove("details");
        assert!(
            serde_json::from_value::<Subscription>(old)
                .unwrap()
                .details
                .used
                .is_none()
        );
    }
    #[test]
    fn subscription_routes_do_not_override_probes() {
        let routing = json!({
            "RouteOrder": "direct-proxy-block", "GlobalProxy": false, "DomainStrategy": "AsIs",
            "DirectSites": ["test.example", "TEST.EXAMPLE"], "DirectIp": ["192.0.2.0/24"],
            "ProxySites": ["full:edge.example"], "BlockSites": ["block.example"]
        });
        let text = format!(
            "{LINK}\n#routing: happ://routing/onadd/{}",
            STANDARD.encode(routing.to_string())
        );
        let sub = parse_subscription(&text, None).unwrap();
        let cfg = config_with_routing(&sub.profiles[0], 10900, sub.routing.as_ref()).unwrap();
        let rules = &cfg["routing"]["rules"];
        assert_eq!(rules[0]["domain"], json!(["domain:test.example"]));
        assert_eq!(rules[1]["ip"], json!(["192.0.2.0/24"]));
        assert_eq!(rules[2]["outboundTag"], "proxy");
        assert_eq!(rules[3]["outboundTag"], "block");
        assert_eq!(rules[4]["outboundTag"], "direct");
        let probe = config(&sub.profiles[0], 10901).unwrap();
        assert_eq!(probe["routing"]["rules"][0]["outboundTag"], "proxy");
        assert!(
            parse_subscription(&text, Some("happ://routing/off"))
                .unwrap()
                .routing
                .is_none()
        );
    }
}
