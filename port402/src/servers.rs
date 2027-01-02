//! Public endpoints from WPF 1.2.1.403. Targets are compiled into the client.
//! History holds only labels and measurements, never response bodies or addresses
//! learned from a STUN packet. A stored report is never used as a request.
use crate::{assets, store};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

#[path = "server_http.rs"]
pub(crate) mod http;
#[path = "service_sites.rs"]
pub(crate) mod sites;
#[path = "server_status.rs"]
mod status;
pub use status::{Attempt, Outcome, Trial};
#[cfg(not(test))]
pub use status::{Clock, duration};
#[path = "tg_route.rs"]
mod telegram;

pub const LIMIT: usize = 20;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Proxy {
    pub pid: u32,
    born: u64,
}
impl Proxy {
    pub fn capture(pid: u32) -> Option<Self> {
        let image = crate::processes::image(&crate::processes::Entry {
            pid,
            parent: 0,
            name: "TgWsProxy.exe".into(),
        })?;
        Some(Self {
            pid,
            born: image.born,
        })
    }
    pub fn live(self) -> bool {
        Self::capture(self.pid) == Some(self)
    }
}
const FILE: &str = "server-checks.dat";
const BAD: &str = "Не удалось прочитать историю проверок";
#[derive(Deserialize, Debug)]
pub struct Target {
    pub key: String,
    pub url: String,
    pub title: String,
    pub group: String,
    pub kind: String,
    pub mode: u8,
    pub quick: bool,
}
impl Target {
    pub fn steam(&self, mode: u8) -> bool {
        self.mode != 0 && mode & self.mode == self.mode
    }
}
pub fn catalog() -> &'static [Target] {
    static C: OnceLock<Vec<Target>> = OnceLock::new();
    C.get_or_init(|| {
        serde_json::from_str(include_str!("../data/service-probes.json"))
            .expect("compiled service catalog")
    })
}
pub fn targets(quick: bool) -> Vec<&'static Target> {
    catalog().iter().filter(|v| !quick || v.quick).collect()
}
pub fn find(key: &str) -> Option<&'static Target> {
    catalog().iter().find(|t| t.key == key)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Row {
    pub key: String,
    pub ok: bool,
    pub detail: String,
    pub ms: u32,
    #[serde(default)]
    pub recovered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<Attempt>,
    #[serde(default)]
    pub final_response: bool,
    #[serde(default)]
    pub skipped: bool,
}
impl Row {
    pub fn target(&self) -> Option<&'static Target> {
        find(&self.key)
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Report {
    pub time: String,
    pub quick: bool,
    pub rows: Vec<Row>,
    #[serde(default)]
    pub trials: Vec<String>,
    #[serde(default)]
    pub context: String,
    #[serde(skip)]
    pub proxy: Option<Proxy>,
    #[serde(default)]
    pub strategy: String,
    #[serde(default)]
    pub seconds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<Trial>,
}
impl Report {
    pub fn valid(&self) -> bool {
        let mut expected = targets(self.quick)
            .into_iter()
            .map(|t| t.key.as_str())
            .collect::<std::collections::HashSet<_>>();
        self.time.len() <= 100
            && self.context.len() <= 128
            && self.seconds <= 86400
            && self.strategy.chars().count() <= 260
            && !self.strategy.chars().any(char::is_control)
            && self.trial.as_ref().is_none_or(|t| t.valid(self))
            && self.trials.len() <= 128
            && self.trials.iter().all(|l| l.len() <= 512)
            && self.rows.iter().all(|r| {
                expected.remove(r.key.as_str())
                    && r.detail.len() <= 512
                    && !(r.ok && r.skipped)
                    && r.first
                        .as_ref()
                        .is_none_or(|f| f.detail.len() <= 512 && (!r.ok || f.ok))
            })
            && expected.is_empty()
    }
}
pub fn history(root: &Path) -> Result<Vec<Report>, String> {
    let path = root.join(FILE);
    if !path.try_exists().map_err(|_| BAD)? {
        return Ok(vec![]);
    }
    assets::ordinary(root, true)?;
    assets::ordinary(&path, false)?;
    if path.metadata().map_err(|_| BAD)?.len() > 4 * 1024 * 1024 {
        return Err(BAD.into());
    }
    let decrypted = store::dpapi(&std::fs::read(path).map_err(|_| BAD)?, false)?;
    let reports: Vec<Report> = serde_json::from_slice(&decrypted).map_err(|_| BAD)?;
    if reports.len() > LIMIT || !reports.iter().all(Report::valid) {
        return Err(BAD.into());
    }
    Ok(reports)
}
pub fn save_history(root: &Path, v: &[Report]) -> Result<(), String> {
    assets::ordinary(root, true)?;
    let path = root.join(FILE);
    if path.try_exists().map_err(|_| BAD)? {
        assets::ordinary(&path, false)?
    }
    let slice = &v[..v.len().min(LIMIT)];
    if !slice.iter().all(Report::valid) {
        return Err("Проверка не завершена".into());
    }
    let data = serde_json::to_vec(slice).map_err(|_| BAD)?;
    if data.len() > 3_990_000 {
        return Err(BAD.into());
    }
    store::save(&path, &store::dpapi(&data, true)?)
}
pub fn stamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    assets::filetime_stamp(116444736000000000 + now.as_millis() as u64 * 10000, true)
}
pub(crate) fn measure(t: &Target, pid: Option<u32>, stop: &AtomicBool) -> Row {
    measure_attempt(t, pid, stop, false)
}
fn measure_attempt(t: &Target, pid: Option<u32>, stop: &AtomicBool, alternate: bool) -> Row {
    let time = Instant::now();
    let skipped = t.kind == "tgws" && pid.is_none();
    let mut final_response = false;
    let (ok, detail) = match t.kind.as_str() {
        "tgws" => {
            if let Some(pid) = pid {
                telegram::check(pid, &t.url)
            } else {
                (false, "TGWS не запущен этой копией".into())
            }
        }
        "stun" => http::stun(&t.url, stop),
        "socket" => http::socket(&t.url, None, false, stop)
            .map(|d| (true, format!("WebSocket · {d} мс")))
            .unwrap_or((false, "WebSocket · нет ответа".into())),
        "ping" => http::ping(&t.url, stop),
        _ => {
            let (ok, detail, definitive) = http::request(t, stop, alternate);
            final_response = definitive;
            (ok, detail)
        }
    };
    Row {
        key: t.key.clone(),
        ok,
        detail,
        skipped,
        ms: time.elapsed().as_millis().min(120000) as u32,
        recovered: false,
        final_response,
        first: None,
    }
}
/// Maximum six simultaneous checks. A cancellation drains owned work before a
/// new run or a rollback may start. No unbounded queue of asynchronous jobs.
pub fn run(
    list: &[&Target],
    pid: Option<u32>,
    stop: &AtomicBool,
    retry: bool,
    notify: impl Fn(Row) + Sync,
) {
    run_with_progress(list,pid,stop,retry,|_,_|{},notify)
}
pub fn run_with_progress(
    list:&[&Target],
    pid:Option<u32>,
    stop:&AtomicBool,
    retry:bool,
    started:impl Fn(&str,bool)+Sync,
    notify:impl Fn(Row)+Sync,
) {
    let index = AtomicUsize::new(0);
    let proxy = pid.and_then(Proxy::capture);
    std::thread::scope(|scope| {
        let f = || loop {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let Some(t) = list.get(index.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            let pid = if t.kind == "tgws" {
                proxy.filter(|p| p.live()).map(|p| p.pid)
            } else {
                None
            };
            started(&t.key,false);
            let mut row = measure(t, pid, stop);
            if retry
                && !row.skipped
                && !stop.load(Ordering::Acquire)
                && ((row.ok && t.confirm_success())
                    || (!row.ok && !row.final_response && t.kind != "tgws"))
            {
                started(&t.key,true);
                if !row.ok {
                    for _ in 0..7 {
                        if stop.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
                if stop.load(Ordering::Acquire) {
                    return;
                }
                let repeated = measure_attempt(t, pid, stop, !row.ok);
                row = row.confirm(repeated);
            }
            if !stop.load(Ordering::Acquire) {
                notify(row)
            }
        };
        for _ in 1..list.len().min(6) {
            let _ = std::thread::Builder::new().spawn_scoped(scope, f);
        }
        f()
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_and_report_integrity() {
        let all = targets(false);
        assert_eq!(all.len(), 113);
        assert_eq!(targets(true).len(), 24);
        assert_eq!(all.iter().filter(|v| v.steam(1)).count(), 18);
        assert_eq!(all.iter().filter(|v| v.steam(2)).count(), 5);
        assert_eq!(all.iter().filter(|v| v.steam(3)).count(), 26);
        assert!(all.iter().all(|t| t.url.is_ascii() && !t.url.contains(' ')));
        assert_eq!(
            find("CloudS3").unwrap().url,
            "https://steamcloud-dub.s3.dualstack.eu-west-1.amazonaws.com/"
        );
        assert!(all.iter().all(|t| match t.kind.as_str() {
            "tgws" => t.url.starts_with("tgws://localhost/"),
            "stun" => t.url.starts_with("stun://"),
            "ping" => t.url.parse::<std::net::Ipv4Addr>().is_ok(),
            _ => t.url.starts_with("https://"),
        }));
        let mut r = Report {
            time: stamp(),
            quick: true,
            rows: targets(true)
                .iter()
                .map(|v| Row {
                    key: v.key.clone(),
                    ok: false,
                    detail: "Нет ответа".to_string(),
                    ms: 30,
                    recovered: false,
                    first: None,
                    final_response: false,
                    skipped: false,
                })
                .collect(),
            ..Default::default()
        };
        assert!(r.valid());
        r.rows[0] = r.rows[1].clone();
        assert!(!r.valid());
        run(&all, None, &AtomicBool::new(true), true, |_| {
            panic!("Cancelled run emitted a row")
        });
    }
    #[test]
    #[ignore = "Public service checks only in the isolated lab"]
    fn vm_services() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let root = store::root();
        std::fs::create_dir_all(&root).unwrap();
        let mut v = vec![];
        for quick in [true, false] {
            let list = targets(quick);
            let rows = std::sync::Mutex::new(vec![]);
            let progress=std::sync::Mutex::new(std::collections::BTreeMap::new());
            run_with_progress(&list, None, &AtomicBool::new(false), true, |key,repeat| {
                let previous=progress.lock().unwrap().insert(key.to_owned(),repeat);
                assert_eq!(previous,repeat.then_some(false));
            }, |row| {
                assert_eq!(progress.lock().unwrap().remove(&row.key),Some(row.first.is_some()));
                let target = row.target().unwrap();
                println!(
                    "{} {} | {} | {}",
                    if row.ok {
                        "ok"
                    } else if row.skipped {
                        "skip"
                    } else {
                        "-"
                    },
                    target.group,
                    target.title,
                    row.first.as_ref().map_or_else(||row.detail.clone(),|first|format!("{} -> {}",first.detail,row.detail))
                );
                rows.lock().unwrap().push(row);
            });
            let r = Report {
                time: stamp(),
                quick,
                rows: rows.into_inner().unwrap(),
                ..Default::default()
            };
            assert!(r.valid());
            let (ok, total) = r.counts();
            println!(
                "mode quick={quick}: {ok}/{total}, unstable={}, skipped={}, optional={}",
                r.unstable(),r.skipped(),r.optional_count()
            );
            assert!(progress.into_inner().unwrap().is_empty());
            assert_eq!(list.len(),total+r.skipped()+r.optional_count());
            assert!(ok+r.unstable()<=total && ok>0);
            assert!(r.rows.iter().all(|row| !row.detail.is_empty() && (!row.skipped ||
                row.target().unwrap().kind=="tgws")));
            v.push(r);
        }
        save_history(&root, &v).unwrap();
        assert_eq!(history(&root).unwrap(), v);
        assert!(
            !std::fs::read(root.join(FILE))
                .unwrap()
                .windows(5)
                .any(|s| s == b"quick")
        );
    }
}
