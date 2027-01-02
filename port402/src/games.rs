//! Local game diagnostics. Only a selected executable and its descendants
//! are sampled. No address, command line, payload or full path is recorded.
use crate::{
    assets, connections,
    processes::{self, Entry},
    store,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File},
    io::Write,
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
pub const DEFAULT: &str = "Dead by Daylight";
const RECORD_LIMIT: u64 = 7200;
const MAX_LOG: usize = 8 * 1024 * 1024;

fn stem(input: &str) -> String {
    let name = input.trim().to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}
fn family(name: &str, entries: &[Entry]) -> BTreeMap<u32, String> {
    let target = stem(name);
    let mut ids = BTreeMap::new();
    if target.is_empty() {
        return ids;
    }
    let mut descendants = BTreeMap::<u32, Vec<&Entry>>::new();
    let mut queue = VecDeque::new();
    for entry in entries.iter().filter(|e| e.pid != 0) {
        let n = stem(&entry.name);
        if n == target
            || (target == "dead by daylight"
                && matches!(
                    n.as_str(),
                    "deadbydaylight"
                        | "deadbydaylight-win64-shipping"
                        | "deadbydaylight-egs-shipping"
                        | "deadbydaylight-wingdk-shipping"
                ))
        {
            queue.push_back(entry)
        }
        descendants.entry(entry.parent).or_default().push(entry)
    }
    while let Some(entry) = queue.pop_front() {
        if ids.contains_key(&entry.pid) {
            continue;
        }
        ids.insert(
            entry.pid,
            entry
                .name
                .chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect(),
        );
        if let Some(children) = descendants.remove(&entry.pid) {
            queue.extend(children)
        }
    }
    ids
}

#[derive(Default, PartialEq, Eq)]
pub struct Sample {
    pub processes: usize,
    pub tcp: usize,
    pub udp: usize,
    detail: BTreeSet<String>,
}
pub fn sample(name: &str) -> Result<Sample, String> {
    let members = family(name, &processes::snapshot()?);
    let mut current = Sample {
        processes: members.len(),
        ..Default::default()
    };
    if members.is_empty() {
        return Ok(current);
    }
    for process in members.values() {
        current.detail.insert(process.clone());
    }
    if !connections::ports(|pid, local, peer| {
        let Some(process) = members.get(&pid) else {
            return;
        };
        if peer.is_some() {
            current.tcp += 1
        } else {
            current.udp += 1
        }
        if current.detail.len() < 512 {
            current
                .detail
                .insert(if let Some((remote, loopback)) = peer {
                    format!(
                        "{process} TCP {local} → {} {remote}",
                        if loopback {
                            "локально"
                        } else {
                            "порт"
                        }
                    )
                } else {
                    format!("{process} UDP {local}")
                });
        }
    }) {
        return Err("Не удалось прочитать таблицу подключений".into());
    }
    Ok(current)
}
pub fn elapsed(n: u64) -> String {
    format!("{:02}:{:02}", n / 60, n % 60)
}
pub fn folder() -> Result<PathBuf, String> {
    let dir = store::root().join("GameReports");
    if !dir.is_dir() {
        fs::create_dir(&dir).map_err(|_| "Не удалось создать папку отчётов")?;
    }
    assets::ordinary(&dir, true)?;
    Ok(dir)
}
#[derive(Default)]
pub struct Recording {
    pub started: Option<Instant>,
    pub elapsed: u64,
    pub target: String,
    pub path: Option<PathBuf>,
    pub last: Option<Sample>,
    pub events: VecDeque<String>,
    pub failure: Option<u64>,
    pub status: String,
    file: Option<File>,
    bytes: usize,
}
impl Recording {
    pub fn start(&mut self, input: &str) -> Result<(), String> {
        let name = input.trim();
        if stem(name).is_empty()
            || name.len() > 256
            || name
                .chars()
                .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        {
            return Err("Укажите имя процесса или выберите файл .exe".into());
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = folder()?.join(format!("Game-{ts}.txt"));
        let file = File::create_new(&path).map_err(|_| "Не удалось создать отчёт")?;
        *self = Self::default();
        self.started = Some(Instant::now());
        self.target = name.into();
        self.path = Some(path);
        self.file = Some(file);
        self.mark(&format!("Начата запись • {name}"));
        Ok(())
    }
    fn write(&mut self, text: &str) {
        self.bytes += text.len() + 2;
        if self.bytes > MAX_LOG
            || self
                .file
                .as_mut()
                .is_none_or(|file| write!(file, "{text}\r\n").is_err())
        {
            self.file = None;
            self.started = None;
            self.status = if self.bytes > MAX_LOG {
                "Отчёт достиг 8 МБ, запись завершена"
            } else {
                "Сбой записи отчёта, проверьте свободное место"
            }
            .into();
        }
    }
    pub fn mark(&mut self, text: &str) {
        if self.started.is_none() {
            return;
        }
        let event = format!("{}   {text}", elapsed(self.elapsed));
        self.write(&event);
        self.events.push_front(event);
        self.events.truncate(6);
    }
    pub fn stop(&mut self) {
        self.mark("Запись остановлена");
        self.started = None;
        self.file = None;
        self.failure = None;
    }
    pub fn record(&mut self, sample: Result<Sample, String>) {
        let Some(start) = self.started else { return };
        self.elapsed = start.elapsed().as_secs();
        if self.elapsed >= RECORD_LIMIT
            || self
                .failure
                .is_some_and(|t| self.elapsed.saturating_sub(t) >= 30)
        {
            self.stop();
            return;
        }
        let current = match sample {
            Err(e) => {
                if self.status != e {
                    self.mark(&e);
                    self.status = e;
                }
                return;
            }
            Ok(v) => v,
        };
        self.status.clear();
        if self.last.as_ref() == Some(&current) {
            return;
        }
        self.mark(&if current.processes == 0 {
            "Ожидание запуска игры".into()
        } else {
            format!(
                "Процессов {}   ·   TCP {}   ·   UDP {}",
                current.processes, current.tcp, current.udp
            )
        });
        if self.started.is_some() && !current.detail.is_empty() {
            self.write(
                &current
                    .detail
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\r\n"),
            );
        }
        self.last = Some(current);
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        self.stop()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entry(pid: u32, parent: u32, name: &str) -> Entry {
        Entry {
            pid,
            parent,
            name: name.into(),
        }
    }
    #[test]
    fn exact_process_and_descendants_only() {
        let list = [
            entry(51, 50, "Renderer.exe"),
            entry(52, 51, "worker.exe"),
            entry(50, 9, "Game.EXE"),
            entry(60, 9, "otherGame.exe"),
            entry(62, 60, "Renderer.exe"),
            entry(65, 0, "GameHelper.exe"),
        ];
        assert_eq!(
            family("game", &list).into_keys().collect::<Vec<_>>(),
            [50, 51, 52]
        );
        assert_eq!(family(" GAME.exe ", &list).len(), 3);
        assert!(family("", &list).is_empty());
        assert_eq!(
            family(
                DEFAULT,
                &[entry(92, 0, "DeadByDaylight-Win64-Shipping.exe")]
            )
            .len(),
            1
        );
    }
    #[test]
    fn game_report_does_not_accept_paths_or_multiline_input() {
        let mut r = Recording::default();
        for bad in [
            "",
            "  ",
            r"C:\Games\game.exe",
            "name\nvalue",
            "*.exe",
            ".exe",
        ] {
            assert!(r.start(bad).is_err());
        }
        assert!(r.path.is_none());
        assert_eq!(elapsed(3602), "60:02");
    }
}
