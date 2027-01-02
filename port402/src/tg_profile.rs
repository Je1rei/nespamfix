//! TgWsProxy editor transaction. The clear-text snapshot and undo buffer
//! belong to this dialog only; never put the Telegram secret in app settings.
use crate::{tg, updates::runtime};
use serde_json::{Value, json};
use std::{collections::BTreeMap, net::Ipv4Addr, path::Path};
type Res<T> = Result<T, String>;
const CHANGED: &str = "Профиль изменён. Перечитайте настройки перед сохранением.";
const BROKEN: &str = "Не удалось прочитать профиль TgWsProxy";
const KEYS: [&str; 9] = [
    "tgPort",
    "tgNoTls",
    "tgWsProxyCheckUpdates",
    "tgPreset",
    "tgBind",
    "startTelegram",
    "noTelegramWindow",
    "enableTgWsProxy",
    "tgManualRoutes",
];
pub const FIELDS: &[(&str, &str)] = &[
    ("host", "IP-адрес"),
    ("port", "Порт"),
    ("secret", "Секрет"),
    ("dc_ip", "Адреса дата-центров"),
    ("force_test_dc", "Тестовые дата-центры"),
    ("cfproxy", "Использовать Cloudflare"),
    ("h2", "Медиа через HTTP/2"),
    ("cfproxy_user_domain_enabled", "Свои домены"),
    ("cfproxy_user_domain", "Домены Cloudflare"),
    ("cfproxy_worker_enabled", "Использовать Worker"),
    ("cfproxy_worker_domain", "Домены Worker"),
    ("no_secure", "Отключить TLS для Cloudflare и Worker"),
    ("pool_size", "Пул WebSocket"),
    ("buf_kb", "Буфер, КБ"),
    ("verbose", "Подробный журнал"),
    ("log_max_mb", "Размер журнала, МБ"),
    ("appearance", "Тема"),
    ("language", "Язык"),
    ("autostart", "Запускать вместе с Nespamfix"),
    ("check_updates", "Проверять обновления"),
    ("start_client", "Открывать Telegram при запуске"),
    ("use_component", "Использовать TgWsProxy"),
];
pub fn label(k: &str) -> &str {
    FIELDS.iter().find(|f| f.0 == k).map_or(k, |f| f.1)
}
pub fn sensitive(k: &str) -> bool {
    let key = k.to_ascii_lowercase();
    [
        "secret",
        "password",
        "token",
        "private_key",
        "api_key",
        "credential",
        "authorization",
        "passphrase",
    ]
    .iter()
    .any(|v| key.contains(v))
}
pub fn domain(s: &str) -> bool {
    let Ok(url::Host::Domain(host)) = url::Host::parse(s) else {
        return false;
    };
    host == s
        && (3..=253).contains(&s.len())
        && s.contains('.')
        && s.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}
pub fn routes(v: &Value) -> Res<BTreeMap<u16, Ipv4Addr>> {
    let error = "Каждому DC нужен один адрес, например 2:149.154.167.220";
    let mut out = BTreeMap::new();
    for s in v.as_array().filter(|v| v.len() <= 32).ok_or(error)? {
        let (dc, ip) = s.as_str().and_then(|v| v.split_once(':')).ok_or(error)?;
        let id = dc
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|n| (1..=32767).contains(n))
            .ok_or(error)?;
        let address = ip.trim().parse::<Ipv4Addr>().map_err(|_| error)?;
        if out.insert(id, address).is_some() {
            return Err(error.into());
        }
    }
    Ok(out)
}
pub fn parse_field(k: &str, current: &Value, raw: &str) -> Res<Value> {
    let invalid = || format!("Проверьте поле «{}»", label(k));
    let text = raw.trim();
    if text.len() > 16384 {
        return Err(invalid());
    }
    let result = match k {
        "dc_ip" | "cfproxy_user_domain" | "cfproxy_worker_domain" => {
            let list = text
                .split([',', ';', '\n', '\r'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_ascii_lowercase())
                .collect::<Vec<_>>();
            if list.len() > 64 || k != "dc_ip" && !list.iter().all(|d| domain(d)) {
                return Err(invalid());
            }
            json!(list)
        }
        "pool_size" | "buf_kb" | "port" => json!(text.parse::<u32>().map_err(|_| invalid())?),
        "log_max_mb" => json!(
            text.replace(',', ".")
                .parse::<f64>()
                .map_err(|_| invalid())?
        ),
        "appearance" | "language" if !current.is_number() => json!(text),
        "secret" | "host" => json!(text),
        _ if current.is_string() => json!(raw),
        _ => {
            let value: Value = serde_json::from_str(text).map_err(|_| invalid())?;
            if !current.is_null()
                && std::mem::discriminant(&value) != std::mem::discriminant(current)
            {
                return Err(invalid());
            }
            value
        }
    };
    validate_field(k, &result)?;
    Ok(result)
}
pub fn shown(v: &Value, k: &str) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(list)
            if matches!(k, "dc_ip" | "cfproxy_user_domain" | "cfproxy_worker_domain") =>
        {
            list.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        }
        _ => v.to_string(),
    }
}
pub fn boolean(k: &str) -> bool {
    matches!(
        k,
        "force_test_dc"
            | "cfproxy"
            | "h2"
            | "cfproxy_user_domain_enabled"
            | "cfproxy_worker_enabled"
            | "no_secure"
            | "verbose"
            | "autostart"
            | "check_updates"
            | "start_client"
            | "use_component"
    )
}
fn validate_field(k: &str, v: &Value) -> Res<()> {
    let ok = match k {
        "host" => v
            .as_str()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .is_some_and(|ip| ip.is_private() || ip == Ipv4Addr::LOCALHOST || ip.is_unspecified()),
        "port" => v.as_u64().is_some_and(|n| (1..=65535).contains(&n)),
        "secret" => v
            .as_str()
            .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())),
        "buf_kb" => v.as_u64().is_some_and(|n| (1..=1048576).contains(&n)),
        "pool_size" => v.as_u64().is_some_and(|n| n <= 65535),
        "log_max_mb" => v.as_f64().is_some_and(|n| n.is_finite() && n > 0.),
        "dc_ip" => {
            routes(v)?;
            true
        }
        _ if boolean(k) => v.is_boolean(),
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(format!("Проверьте поле «{}»", label(k)))
    }
}
fn validate(o: &Value) -> Res<()> {
    for (k, v) in o.as_object().ok_or(BROKEN)? {
        validate_field(k, v)?;
    }
    for k in ["cfproxy_user_domain", "cfproxy_worker_domain"] {
        if o[format!("{k}_enabled")] == true && (k != "cfproxy_user_domain" || o["cfproxy"] == true)
        {
            let list = o[k].as_array().ok_or("Заполните список доменов")?;
            if list.is_empty()
                || list.len() > 64
                || !list.iter().all(|s| s.as_str().is_some_and(domain))
            {
                return Err("Проверьте список доменов".into());
            }
        }
    }
    if o["h2"] == true && (o["cfproxy"] != true || o["no_secure"] == true) {
        return Err("Для HTTP/2 включите Cloudflare и TLS.".into());
    }
    Ok(())
}
pub fn new_secret() -> Res<String> {
    let mut data = [0u8; 16];
    if !crate::servers::http::random(&mut data) {
        return Err("Не удалось создать секрет".into());
    }
    Ok(format!("{:032x}", u128::from_be_bytes(data)))
}
fn projection(c: &Value) -> Value {
    let mut v = json!({});
    for k in KEYS {
        if let Some(value) = c.get(k) {
            v[k] = value.clone()
        }
    }
    v
}
pub fn bind(c: &Value) -> Ipv4Addr {
    c["tgBind"]
        .as_str()
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|ip| ip.is_private() || ip.is_unspecified())
        .unwrap_or(Ipv4Addr::LOCALHOST)
}
fn config(raw: &str, c: &Value) -> Res<Value> {
    let mut v = if raw.is_empty() {
        json!({})
    } else {
        serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).map_err(|_| BROKEN)?
    };
    if v.as_object().is_none_or(|o| {
        o.len() > 256
            || o.keys()
                .any(|k| k.is_empty() || k.len() > 180 || k.chars().any(char::is_control))
    }) {
        return Err(BROKEN.into());
    }
    v["host"] = json!(bind(c).to_string());
    v["port"] = json!(
        c["tgPort"]
            .as_u64()
            .unwrap_or_else(|| v["port"].as_u64().unwrap_or(1443))
    );
    v["check_updates"] = json!(
        c["tgWsProxyCheckUpdates"]
            .as_bool()
            .unwrap_or_else(|| v["check_updates"].as_bool().unwrap_or(true))
    );
    v["no_secure"] = json!(c["tgNoTls"].as_bool().unwrap_or(v["no_secure"] == true));
    v["autostart"] = json!(c["startTelegram"] == true);
    v["start_client"] = json!(c["noTelegramWindow"] == false);
    v["use_component"] = json!(c["enableTgWsProxy"] == true);
    if v.get("dc_ip").is_none() {
        v["dc_ip"] = json!(["2:149.154.167.220", "4:149.154.167.220"])
    }
    if v.get("cfproxy").is_none() {
        v["cfproxy"] = json!(true)
    }
    if v.get("h2").is_none() {
        v["h2"] = json!(false)
    }
    Ok(v)
}
struct Snapshot {
    raw: String,
    app: Value,
}
pub struct Draft {
    original: Snapshot,
    undo: Option<Snapshot>,
    pub data: Value,
    pub fields: Vec<String>,
    pub dirty: bool,
}
impl Draft {
    pub fn open(c: &Value) -> Res<Self> {
        Self::read(&runtime::active()?, c)
    }
    fn read(base: &Path, c: &Value) -> Res<Self> {
        let raw = tg::read_config(base)?;
        let data = config(&raw, c)?;
        let mut fields = FIELDS
            .iter()
            .map(|(k, _)| k.to_string())
            .collect::<Vec<_>>();
        for key in data.as_object().unwrap().keys() {
            if !fields.contains(key) {
                fields.push(key.clone())
            }
        }
        Ok(Self {
            original: Snapshot {
                raw,
                app: projection(c),
            },
            undo: None,
            data,
            fields,
            dirty: false,
        })
    }
    pub fn changed(&mut self, k: &str, v: Value) {
        self.data[k] = v;
        self.dirty = true;
    }
    pub fn has_file(&self) -> bool {
        !self.original.raw.is_empty()
    }
    pub fn can_undo(&self) -> bool {
        self.undo.is_some()
    }
    pub fn warning(&self) -> Option<&'static str> {
        if self.data["host"] != "127.0.0.1" {
            Some("Будут разрешены подключения из сети. Сохранить?")
        } else if self.data["no_secure"] == true {
            Some("Cloudflare и Worker будут работать без TLS. Сохранить?")
        } else {
            None
        }
    }
    pub fn save(
        &mut self,
        c: &Value,
        undo: bool,
        write: impl FnOnce(&Value) -> Res<()>,
    ) -> Res<Value> {
        self.commit(&runtime::active()?, c, undo, write)
    }
    fn commit(
        &mut self,
        base: &Path,
        c: &Value,
        undo: bool,
        write: impl FnOnce(&Value) -> Res<()>,
    ) -> Res<Value> {
        if projection(c) != self.original.app || tg::read_config(base)? != self.original.raw {
            return Err(CHANGED.into());
        }
        let mut next = c.clone();
        let raw = if undo {
            let previous = self.undo.as_ref().ok_or("Нет изменений для возврата")?;
            for k in KEYS {
                if let Some(v) = previous.app.get(k) {
                    next[k] = v.clone()
                } else if let Some(obj) = next.as_object_mut() {
                    obj.remove(k);
                }
            }
            previous.raw.clone()
        } else {
            let mut cfg = self.data.clone();
            if cfg["secret"].is_null() {
                cfg["secret"] = new_secret()?.into()
            }
            validate(&cfg)?;
            for (k, f) in [
                ("tgPort", "port"),
                ("tgNoTls", "no_secure"),
                ("tgWsProxyCheckUpdates", "check_updates"),
                ("startTelegram", "autostart"),
                ("tgBind", "host"),
                ("enableTgWsProxy", "use_component"),
            ] {
                next[k] = cfg[f].clone();
            }
            next["noTelegramWindow"] = json!(cfg["start_client"] != true);
            let choices = crate::tg_compare::presets(&cfg, None)?;
            next["tgPreset"] = json!(choices.iter().position(|p| p.active(&cfg)));
            next["tgManualRoutes"] = true.into();
            // Only the owning application may schedule this component.
            cfg["autostart"] = false.into();
            for key in ["start_client", "use_component"] {
                cfg.as_object_mut().unwrap().remove(key);
            }
            serde_json::to_string_pretty(&cfg).map_err(|_| BROKEN)?
        };
        let edited = config(&raw, &next)?;
        tg::save_config(base, &raw)?;
        if let Err(e) = write(&next) {
            if tg::read_config(base).as_deref() != Ok(raw.as_str())
                || tg::save_config(base, &self.original.raw).is_err()
            {
                return Err("Ошибка записи. Нужно проверить оба файла настроек.".into());
            }
            return Err(e);
        }
        let old = std::mem::replace(
            &mut self.original,
            Snapshot {
                raw,
                app: projection(&next),
            },
        );
        self.undo = if undo { None } else { Some(old) };
        self.data = edited;
        self.dirty = false;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_transaction_rejects_stale_profile_and_restores_bytes() {
        let base = std::env::temp_dir().join(format!("tg-draft-{}", std::process::id()));
        let dir = base.join("Components").join("TgWsProxy");
        std::fs::create_dir_all(&dir).unwrap();
        let original=json!({"host":"127.0.0.1","port":1443,"dc_ip":["2:149.154.167.220"],"secret":"01".repeat(16),"extra":{"v":1}}).to_string();
        tg::save_config(&base, &original).unwrap();
        let c = json!({"tgPort":1443,"enableTgWsProxy":true,"other":"x"});
        let mut d = Draft::read(&base, &c).unwrap();
        d.changed("port", json!(2443));
        let mut changed = c.clone();
        changed["tgPort"] = json!(3443);
        assert!(d.commit(&base, &changed, false, |_| panic!()).is_err());
        assert!(
            d.commit(&base, &c, false, |_| Err("failed".into()))
                .is_err()
        );
        assert_eq!(tg::read_config(&base).unwrap(), original);
        let mut now = d
            .commit(&base, &c, false, |next| {
                assert!(!next.to_string().contains(&"01".repeat(16)));
                Ok(())
            })
            .unwrap();
        assert!(d.can_undo());
        assert_eq!(now["tgPort"], 2443);
        assert_eq!(d.data["extra"]["v"], 1);
        let saved = tg::read_config(&base).unwrap();
        tg::save_config(&base, "{}").unwrap();
        assert!(d.commit(&base, &now, true, |_| panic!()).is_err());
        assert_eq!(tg::read_config(&base).unwrap(), "{}");
        tg::save_config(&base, &saved).unwrap();
        now["other"] = "current".into();
        let restored = d.commit(&base, &now, true, |_| Ok(())).unwrap();
        assert_eq!(restored["other"], "current");
        assert_eq!(restored["tgPort"], 1443);
        assert_eq!(tg::read_config(&base).unwrap(), original);
        assert!(parse_field("port", &Value::Null, "0").is_err());
        assert!(parse_field("dc_ip", &Value::Null, "2:1.2.3.4,2:4.3.2.1").is_err());
        assert!(parse_field("cfproxy_user_domain", &Value::Null, "a.org/b").is_err());
        assert!(parse_field("secret", &Value::Null, "not a secret").is_err());
        assert!(parse_field("secret", &Value::Null, &new_secret().unwrap()).is_ok());
        assert!(sensitive("access_token"));
        for (p, folder) in [
            (dir.join("TgWsProxy_data").join("config.json"), false),
            (dir.join("TgWsProxy_data"), true),
            (dir.clone(), true),
            (base.join("Components"), true),
            (base, true),
        ] {
            if folder {
                std::fs::remove_dir(p).unwrap()
            } else {
                std::fs::remove_file(p).unwrap()
            }
        }
    }
}
