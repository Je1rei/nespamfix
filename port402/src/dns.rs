//! DNS address lists and explicit, adapter-scoped choices.
use crate::{assets, store, traffic};
use serde::{Deserialize, Serialize};
use std::{
    net::{Ipv4Addr, Ipv6Addr, UdpSocket},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
#[path = "dns_catalog.rs"]
pub mod catalog;
#[path = "dns_apply.rs"]
mod changes;
#[path = "dns_windows.rs"]
mod windows;
pub(crate) use changes::history::{SavedDns, apply_copy, saved_adapters, with_copies};
#[cfg_attr(test, allow(unused_imports))]
pub use changes::{Change, Outcome, State, apply, read, reset_selected};
#[path = "dns_check.rs"]
pub mod check;
type Res<T> = Result<T, String>;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Preset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doh: String,
    pub primary: Ipv4Addr,
    #[serde(default, deserialize_with = "optional")]
    pub secondary: Option<Ipv4Addr>,
    #[serde(
        default,
        deserialize_with = "optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub primary6: Option<Ipv6Addr>,
    #[serde(
        default,
        deserialize_with = "optional",
        skip_serializing_if = "Option::is_none"
    )]
    pub secondary6: Option<Ipv6Addr>,
}
fn optional<'de, D: serde::Deserializer<'de>, T: std::str::FromStr>(
    d: D,
) -> Result<Option<T>, D::Error>
where
    T::Err: std::fmt::Display,
{
    let s = Option::<String>::deserialize(d)?;
    s.filter(|v| !v.is_empty())
        .map(|v| v.parse().map_err(serde::de::Error::custom))
        .transpose()
}
fn acceptable(ip: Ipv4Addr) -> bool {
    !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && ip.octets()[0] != 0
}
impl Preset {
    pub fn addresses(&self) -> Vec<Ipv4Addr> {
        std::iter::once(self.primary)
            .chain(self.secondary)
            .collect()
    }
    /// Keep the description and consent in sync with the actual lookup loop.
    pub(crate) fn can_probe(&self) -> bool {
        self.addresses()
            .into_iter()
            .any(crate::servers::http::public)
    }
    pub(crate) fn unverified_message(&self) -> &'static str {
        if self.can_probe() {
            "Сервер не подтвердил обычный запрос."
        } else {
            "Автопроверка пропущена. Она доступна только для публичных DNS."
        }
    }
    pub fn addresses6(&self) -> Vec<Ipv6Addr> {
        self.primary6.into_iter().chain(self.secondary6).collect()
    }
    pub fn summary(&self) -> String {
        let v6 = if self.primary6.is_some() {
            " + IPv6"
        } else {
            ""
        };
        let method = if self.doh.is_empty() {
            "обычный DNS"
        } else {
            "DNS-over-HTTPS"
        };
        format!("{} · {}{} · {method}", self.name, self.text(), v6)
    }
    pub fn text(&self) -> String {
        self.addresses()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub(crate) fn validate(&self) -> Res<()> {
        if self.name.trim().is_empty()
            || self.secondary6.is_some()
                && (self.primary6.is_none() || self.secondary6 == self.primary6)
            || self.addresses6().iter().any(|a| {
                a.is_unspecified()
                    || a.is_loopback()
                    || a.is_multicast()
                    || a.is_unicast_link_local()
                    || a.to_ipv4_mapped().is_some()
            })
            || self.tags.len() > 16
            || self
                .tags
                .iter()
                .any(|t| t.len() > 32 || t.chars().any(|c| c.is_control()))
            || self.name.chars().count() > 40
            || self.description.chars().count() > 140
            || self.description.chars().any(char::is_control)
            || !self.doh.is_empty()
                && (self.doh.len() > 2048
                    || self
                        .doh
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace())
                    || self.doh.contains(['{', '}', '"', '\\', '<', '>'])
                    || !url::Url::parse(&self.doh).is_ok_and(|url| {
                        url.scheme() == "https"
                            && url.domain().is_some_and(|s| {
                                s.contains('.')
                                    && s.len() <= 253
                                    && s.split('.').all(|l| {
                                        !l.is_empty()
                                            && l.len() <= 63
                                            && l.bytes()
                                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                                    })
                            })
                            && url.port_or_known_default() == Some(443)
                            && url.path() != "/"
                            && url.username().is_empty()
                            && url.password().is_none()
                            && url.fragment().is_none()
                    }))
            || self.name.chars().any(|c| c.is_control())
            || self.secondary == Some(self.primary)
            || !self.addresses().into_iter().all(acceptable)
        {
            return Err("Проверьте имя, IP-адреса и HTTPS-ссылку DNS".into());
        }
        Ok(())
    }
}
pub fn presets(conf: &serde_json::Value) -> Vec<Preset> {
    presets_with_source(conf).0
}
/// The boundary comes from the same catalogue snapshot as the entries, even
/// when a refresh completes halfway through one frame.
pub fn presets_with_source(conf: &serde_json::Value) -> (Vec<Preset>, usize) {
    let mut list = catalog::items();
    let builtin = list.len();
    if let Some(items) = conf["customDns"].as_array() {
        for value in items.iter().take(40) {
            if let Ok(p) = serde_json::from_value::<Preset>(value.clone()) {
                if p.validate().is_ok() && !list.iter().any(|q| q.primary == p.primary) {
                    list.push(p)
                }
            }
        }
    }
    (list, builtin)
}
pub fn export(conf: &serde_json::Value) -> Res<String> {
    let items: Vec<Preset> = serde_json::from_value(conf["customDns"].clone()).unwrap_or_default();
    if items.is_empty() {
        return Err("Своих записей пока нет".into());
    }
    let list:Vec<_>=items.iter().map(|p|{
        let mut v=serde_json::json!({"name":p.name,"description":p.description,"primary":p.primary,"secondary":p.secondary.map(|ip|ip.to_string()).unwrap_or_default(),"doh":p.doh});
        if let Some(ip)=p.primary6{v["primary6"]=ip.to_string().into()}
        if let Some(ip)=p.secondary6{v["secondary6"]=ip.to_string().into()}
        v
    }).collect();
    let text = serde_json::to_string_pretty(
        &serde_json::json!({"format":"netfix-dns","version":1,"servers":list}),
    )
    .map_err(|_| "Не удалось сохранить список DNS")?;
    parse(&text)?;
    Ok(text)
}
pub fn read_list(file: &std::path::Path) -> Res<Vec<Preset>> {
    use std::io::Read;
    assets::ordinary(file, false)?;
    let mut body = String::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(65537).read_to_string(&mut body))
        .map_err(|_| "Не удалось прочитать список DNS")?;
    parse(&body)
}
pub fn write_list(file: &std::path::Path, body: &str) -> Res<()> {
    use std::io::Write;
    let file = if file.extension().is_none() {
        file.with_extension("json")
    } else {
        file.to_owned()
    };
    if !file
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("json"))
    {
        return Err("Выберите расширение .json".into());
    }
    let mut f =
        std::fs::File::create_new(file).map_err(|_| "Укажите свободное имя для файла DNS")?;
    f.write_all(body.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|_| "Ошибка сохранения списка DNS".into())
}
pub fn parse(input: &str) -> Res<Vec<Preset>> {
    if input.len() > 65536 {
        return Err("Список DNS слишком большой".into());
    }
    let input = input.trim_start_matches('\u{feff}').trim_start();
    let list = if input.starts_with('{') {
        let doc: serde_json::Value =
            serde_json::from_str(input).map_err(|_| "Проверьте JSON со списком DNS")?;
        if doc["format"] != "netfix-dns" || doc["version"] != 1 {
            return Err("Неизвестный формат или версия файла DNS".into());
        }
        serde_json::from_value::<Vec<Preset>>(doc["servers"].clone())
            .map_err(|_| "Проверьте записи в файле DNS")?
    } else if input.starts_with('[') {
        serde_json::from_str::<Vec<Preset>>(input).map_err(|_| "Проверьте JSON со списком DNS")?
    } else {
        let mut entries = vec![];
        for line in input.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let (name, addresses) = line.split_once('=').unwrap_or(("Свой DNS", line));
            let ips = addresses
                .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';')
                .filter(|s| !s.is_empty())
                .map(str::parse::<Ipv4Addr>)
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "Ожидается имя = IPv4, IPv4")?;
            if !(1..=2).contains(&ips.len()) {
                return Err("Укажите один или два IPv4-адреса".into());
            }
            entries.push(Preset {
                name: name.trim().to_owned(),
                tags: vec![],
                primary: ips[0],
                primary6: None,
                secondary6: None,
                description: String::new(),
                doh: String::new(),
                secondary: ips.get(1).copied(),
            });
        }
        entries
    };
    if list.is_empty() || list.len() > 40 {
        return Err("Добавьте от 1 до 40 серверов".into());
    }
    for item in &list {
        item.validate()?
    }
    Ok(list)
}
pub(crate) fn system(exe: &str) -> Result<Command, String> {
    let file = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Windows")?)
        .join("System32")
        .join(exe);
    let mut cmd = Command::new(file);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}
pub fn flush() -> Res<String> {
    if system("ipconfig.exe")?
        .arg("/flushdns")
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        Ok("Кеш DNS Windows очищен".into())
    } else {
        Err("Не удалось очистить кеш DNS".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_resolver_is_not_reported_as_unresponsive() {
        let mut preset: Preset = serde_json::from_value(serde_json::json!({
            "name": "Local", "primary": "192.168.1.1"
        }))
        .unwrap();
        assert!(!preset.can_probe());
        assert!(preset.unverified_message().contains("пропущена"));
        preset.secondary = Some("1.1.1.1".parse().unwrap());
        assert!(preset.can_probe());
        assert!(preset.unverified_message().contains("не подтвердил"));
    }
    #[test]
    fn wpf_list_import_and_export() {
        let sample = r#"{"format":"netfix-dns","version":1,"servers":[{"name":"Тест","description":"Два адреса","primary":"192.0.2.2","secondary":"","doh":"https://dns.test/dns-query"}]}"#;
        let imported = parse(sample).unwrap();
        let data = export(&serde_json::json!({"customDns":imported})).unwrap();
        assert_eq!(parse(&data).unwrap(), imported);
        assert!(parse(&sample.replace("https://", "http://")).is_err());
        assert!(parse(&sample.replace("netfix-dns", "other")).is_err());
        assert!(parse(&sample.replace("\"version\":1", "\"version\":2")).is_err());
        let file = std::env::temp_dir().join(format!("dns-list-{}.json", std::process::id()));
        write_list(&file, &data).unwrap();
        assert_eq!(read_list(&file).unwrap(), imported);
        assert!(write_list(&file, &data).is_err());
        std::fs::remove_file(file).unwrap();
        let list = (1..=40)
            .map(|i| format!("Lab{i} = 192.0.2.{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(parse(&list).unwrap().len(), 40);
        assert!(parse(&format!("{list}\n192.0.2.41")).is_err());
    }
    #[test]
    fn offline_dns_catalog() {
        let items = presets(&serde_json::json!({}));
        assert_eq!(items.len(), 16);
        assert_eq!(
            parse(&serde_json::to_string(&items).unwrap()).unwrap(),
            items
        );
        assert_eq!(
            parse("Lab = 192.0.2.1,192.0.2.2\n1.1.1.1").unwrap().len(),
            2
        );
        for bad in [
            "127.0.0.1",
            "0.0.0.0",
            "9.9.9.9;calc",
            "a = 255.255.255.255",
            "1.1.1.1 1.1.1.1",
            "x = 1.1.1.1/32",
        ] {
            assert!(parse(bad).is_err())
        }
    }
    #[test]
    #[ignore = "Read-only DNS inspection in Windows lab guest"]
    fn vm_dns_state() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let (index, _) = traffic::uplinks().into_iter().next().unwrap();
        let before = read(index).unwrap();
        let (key, guid) = windows::id(index).unwrap();
        let v4 = windows::family(guid, false).unwrap();
        let v6 = windows::family(guid, true).unwrap();
        let (effective, effective6) = windows::effective(index).unwrap();
        println!(
            "native DNS static {} / {} active {} / {} profiles {} {}, encrypted {} {}",
            v4.fixed.len(),
            v6.fixed.len(),
            effective.len(),
            effective6.len(),
            v4.profile,
            v6.profile,
            v4.encrypted(),
            v6.encrypted()
        );
        assert_eq!(v4.fixed.is_empty(), before.automatic);
        assert!(key.eq_ignore_ascii_case(&before.guid));
        assert_eq!(effective, before.servers);
        assert_eq!(before.index, index);
        assert!(!before.servers.is_empty());
        assert!(!before.guid.is_empty());
        let reply = check::reachable(before.servers[0]);
        println!(
            "adapter {index} automatic={}, DNS probe ms={reply:?}",
            before.automatic
        );
        assert!(reply.is_some());
        assert_eq!(before, read(index).unwrap())
    }
}
