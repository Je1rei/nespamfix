//! Public WebSocket handshakes. No Telegram account, secret, browser cookies,
//! proxy process or network configuration is needed to compare routes.
use crate::{servers::http, tg_profile as profile};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    net::Ipv4Addr,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
type Res<T> = Result<T, String>;
const CANCEL: &str = "Сравнение остановлено";
const DOMAIN_ERROR: &str = "Нет доменов Cloudflare. Проверьте подключение и повторите.";
pub type Routes = BTreeMap<u16, Ipv4Addr>;
#[derive(Clone, Debug)]
pub struct Preset {
    pub title: String,
    pub direct: Routes,
}
impl Preset {
    pub fn apply(&self, cfg: &mut Value) {
        cfg["dc_ip"] = json!(
            self.direct
                .iter()
                .map(|(dc, ip)| format!("{dc}:{ip}"))
                .collect::<Vec<_>>()
        );
        cfg["cfproxy"] = true.into();
        cfg["h2"] = false.into();
    }
    pub fn active(&self, cfg: &Value) -> bool {
        cfg["cfproxy"] == true
            && cfg["h2"] == false
            && profile::routes(&cfg["dc_ip"]).ok().as_ref() == Some(&self.direct)
    }
}
pub fn presets(v: &Value, known: Option<&Routes>) -> Res<Vec<Preset>> {
    let mut all = profile::routes(&v["dc_ip"])?;
    for (&k, &ip) in known.into_iter().flatten() {
        all.entry(k).or_insert(ip);
    }
    for k in [2, 4] {
        all.entry(k).or_insert(Ipv4Addr::new(149, 154, 167, 220));
    }
    let mut list = vec![Preset {
        title: "Обычное подключение".into(),
        direct: all.clone(),
    }];
    for k in all.keys() {
        let mut actual = all.clone();
        actual.remove(k);
        list.push(Preset {
            title: format!("Обход для сервера №{k}"),
            direct: actual,
        });
    }
    list.push(Preset {
        title: "Обход для всех серверов".into(),
        direct: Routes::new(),
    });
    Ok(list)
}
pub fn allowed(v: &Value) -> Res<()> {
    if v["force_test_dc"] == true {
        return Err("Отключите тестовые дата-центры для сравнения.".into());
    }
    if v["cfproxy_worker_enabled"] == true {
        return Err("Для сравнения отключите Worker.".into());
    }
    if v["pool_size"] == 0 {
        return Err("Задайте ненулевой размер пула WebSocket.".into());
    }
    Ok(())
}
pub fn route_id(v: &Value, p: &[Preset]) -> String {
    let info = json!([
        p.first().map(|x| &x.direct),
        v["no_secure"],
        v["cfproxy_user_domain_enabled"],
        v["cfproxy_user_domain"],
        v["pool_size"]
    ]);
    Sha256::digest(info.to_string().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[derive(Clone)]
pub struct Plan {
    pub presets: Vec<Preset>,
    tls: bool,
    domains: Option<Vec<String>>,
}
impl Plan {
    pub fn new(v: &Value, list: Vec<Preset>) -> Res<Self> {
        allowed(v)?;
        let all = list.first().ok_or("Нет пресетов")?;
        if all.direct.len() > 8 {
            return Err("Для проверки оставьте до восьми дата-центров.".into());
        }
        if all.direct.is_empty() || !all.direct.values().all(|ip| http::public(*ip)) {
            return Err("Проверяются только общедоступные адреса дата-центров.".into());
        }
        let domains = if v["cfproxy_user_domain_enabled"] == true {
            let d = v["cfproxy_user_domain"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|s| profile::domain(s))
                .map(str::to_string)
                .collect::<Vec<_>>();
            if d.is_empty() {
                return Err(DOMAIN_ERROR.into());
            }
            Some(d)
        } else {
            None
        };
        Ok(Self {
            presets: list,
            tls: v["no_secure"] != true,
            domains,
        })
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Score {
    pub ok: usize,
    pub total: usize,
    pub ms: u32,
    pub missed: Vec<u16>,
}
pub fn winner(scores: &[Score]) -> Option<usize> {
    let mut complete = scores
        .iter()
        .enumerate()
        .filter(|(_, r)| r.total > 0 && r.ok == r.total)
        .map(|(i, r)| (r.ms, i))
        .collect::<Vec<_>>();
    complete.sort_unstable();
    let &(best, i) = complete.first()?;
    if complete.get(1).is_some_and(|(next, _)| *next == best) {
        None
    } else {
        Some(i)
    }
}
fn score(results: &BTreeMap<u16, [Option<u32>; 2]>) -> Score {
    let values = results
        .values()
        .flatten()
        .flatten()
        .copied()
        .collect::<Vec<_>>();
    let ok = values.len();
    let total = results.len() * 2;
    let ms = if ok == 0 {
        0
    } else {
        (values.iter().map(|&v| v as f64).sum::<f64>() / ok as f64).round() as u32
    };
    let missed = results
        .iter()
        .filter(|(_, r)| r.contains(&None))
        .map(|(&id, _)| id)
        .collect();
    Score {
        ok,
        total,
        ms,
        missed,
    }
}
fn published(line: &str) -> Option<String> {
    let line = line.trim().to_ascii_lowercase();
    if !profile::domain(&line) {
        return None;
    }
    let Some(part) = line.strip_suffix(".com") else {
        return Some(line);
    };
    let shift = (part.bytes().filter(u8::is_ascii_lowercase).count() % 26) as u8;
    let stem = part
        .bytes()
        .map(|b| {
            if b.is_ascii_lowercase() {
                (b - b'a' + 26 - shift) % 26 + b'a'
            } else {
                b
            }
        })
        .map(char::from)
        .collect::<String>();
    let result = format!("{stem}.co.uk");
    profile::domain(&result).then_some(result)
}
fn cloud(dc: u16, d: &str, tls: bool, stop: &AtomicBool) -> Option<u32> {
    if stop.load(Ordering::Acquire) || !profile::domain(d) {
        return None;
    }
    http::socket(
        &format!("{}://kws{dc}.{d}/apiws", if tls { "https" } else { "http" }),
        None,
        true,
        stop,
    )
}
fn direct(dc: u16, ip: Ipv4Addr, stop: &AtomicBool) -> Option<u32> {
    let id = if dc == 203 { 2 } else { dc };
    for suffix in ["-1", ""] {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        if let Some(ms) = http::socket(
            &format!("https://kws{id}{suffix}.web.telegram.org/apiws"),
            Some(ip),
            true,
            stop,
        ) {
            return Some(ms);
        }
    }
    None
}
fn checked(stop: &AtomicBool) -> Res<()> {
    if stop.load(Ordering::Acquire) {
        Err(CANCEL.into())
    } else {
        Ok(())
    }
}
fn parallel<T: Copy + Send, R: Send>(
    list: &[T],
    stop: &AtomicBool,
    f: impl Fn(T) -> R + Sync,
) -> Res<Vec<R>> {
    let mut results = vec![];
    for batch in list.chunks(5) {
        checked(stop)?;
        std::thread::scope(|scope| -> Res<()> {
            let mut handles = vec![];
            let action = &f;
            for &item in batch {
                handles.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || action(item))
                        .map_err(|_| "Недостаточно ресурсов для проверки")?,
                );
            }
            for h in handles {
                results.push(h.join().map_err(|_| "Проверка прервана")?);
            }
            Ok(())
        })?;
    }
    checked(stop)?;
    Ok(results)
}
fn available(plan: &Plan, ids: &[u16], stop: &AtomicBool) -> Res<Vec<String>> {
    let domains = match &plan.domains {
        Some(v) => v.clone(),
        None => http::published_domains(stop)
            .ok_or(DOMAIN_ERROR)?
            .lines()
            .filter_map(published)
            .take(32)
            .collect::<Vec<_>>(),
    };
    if domains.is_empty() {
        return Err(DOMAIN_ERROR.into());
    }
    let mut results = vec![];
    let indices = (0..domains.len().min(32)).collect::<Vec<_>>();
    for batch in indices.chunks(5) {
        let mut items = parallel(batch, stop, |i| {
            cloud(ids[i % ids.len()], &domains[i], plan.tls, stop)
                .map(|ms| (ms, domains[i].clone()))
        })?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        items.sort();
        results.extend(items.into_iter().map(|(_, d)| d));
        if results.len() >= 3 {
            break;
        }
    }
    if results.is_empty() {
        results.push(domains[0].clone())
    }
    Ok(results)
}
pub fn compare(
    plan: Plan,
    stop: &AtomicBool,
    mut notify: impl FnMut(usize, Option<Score>),
) -> Res<Vec<Score>> {
    let ids = plan.presets[0].direct.keys().copied().collect::<Vec<_>>();
    let mut out = vec![];
    let mut domains = vec![];
    for (i, p) in plan.presets.iter().enumerate() {
        checked(stop)?;
        notify(i, None);
        if p.direct.len() < ids.len() && domains.is_empty() {
            domains = available(&plan, &ids, stop)?
        }
        let mut results = BTreeMap::<u16, [Option<u32>; 2]>::new();
        for round in 0..2 {
            for (dc, ms) in parallel(&ids, stop, |dc| {
                let now = Instant::now();
                let reached = if let Some(ip) = p.direct.get(&dc) {
                    direct(dc, *ip, stop).is_some()
                } else {
                    (0..domains.len().min(3)).any(|j| {
                        cloud(dc, &domains[(round + j) % domains.len()], plan.tls, stop).is_some()
                    })
                };
                (dc, reached.then(|| now.elapsed().as_millis() as u32))
            })? {
                results.entry(dc).or_default()[round] = ms;
            }
        }
        let raw = score(&results);
        notify(i, Some(raw.clone()));
        out.push(raw);
    }
    Ok(out)
}
pub fn test_domains(list: Vec<String>, worker: bool, tls: bool, stop: &AtomicBool) -> Res<String> {
    if list.is_empty() || list.len() > 32 || list.iter().any(|d| !profile::domain(d)) {
        return Err("Укажите до 32 корректных доменов.".into());
    }
    let ids = (0..list.len()).collect::<Vec<_>>();
    let count = parallel(&ids, stop, |i| {
        if worker {
            http::socket(
                &format!(
                    "{}://{}/apiws?dst=149.154.167.51&dc=2&media=0",
                    if tls { "https" } else { "http" },
                    list[i]
                ),
                None,
                true,
                stop,
            )
        } else {
            cloud(2, &list[i], tls, stop)
        }
    })?
    .iter()
    .flatten()
    .count();
    Ok(format!("WebSocket · ответили {count} из {}", list.len()))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn initial() -> Value {
        json!({"dc_ip":[],"cfproxy":true,"h2":false,"no_secure":false})
    }
    #[test]
    fn comparison_requires_unambiguous_complete_result() {
        let a = score(
            &[(2, [Some(30), Some(36)]), (4, [Some(31), None])]
                .into_iter()
                .collect(),
        );
        assert_eq!(a.missed, vec![4]);
        assert_eq!(winner(std::slice::from_ref(&a)), None);
        let b = score(
            &[(2, [Some(150), Some(170)]), (4, [Some(140), Some(160)])]
                .into_iter()
                .collect(),
        );
        assert_eq!(winner(&[a, b.clone()]), Some(1));
        assert_eq!(winner(&[b.clone(), b]), None);
        let cfg = initial();
        let p = presets(&cfg, None).unwrap();
        assert_eq!(p.len(), 4);
        let mut edited = cfg.clone();
        edited["secret"] = "unit secret".into();
        assert_eq!(route_id(&cfg, &p), route_id(&edited, &p));
        let plan = Plan::new(&cfg, p).unwrap();
        assert!(compare(plan, &AtomicBool::new(true), |_, _| panic!()).is_err());
        let cfg = json!({"dc_ip":["2:127.0.0.1"]});
        assert!(Plan::new(&cfg, presets(&cfg, None).unwrap()).is_err());
    }
    #[test]
    #[ignore = "Uses public WebSocket endpoints only in the lab"]
    fn vm_compare() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let c = initial();
        let p = presets(&c, None).unwrap();
        let original = crate::tg::read_config(&crate::updates::runtime::active().unwrap()).unwrap();
        let result = compare(
            Plan::new(&c, p).unwrap(),
            &AtomicBool::new(false),
            |i, r| println!("preset {i}: {r:?}"),
        )
        .unwrap();
        assert_eq!(result.len(), 4);
        assert!(result.iter().all(|r| r.total == 4));
        println!("winner={:?}", winner(&result));
        assert_eq!(
            original,
            crate::tg::read_config(&crate::updates::runtime::active().unwrap()).unwrap()
        );
    }
}
