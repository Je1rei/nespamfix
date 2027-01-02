// Only scores and non-identifying outcomes are recorded. The checked
// in-memory queue is the only resumable state. History never runs itself.
use super::recipes::{self, Verified};
use crate::{assets, servers};
use std::sync::{Arc, Mutex};
const REPORTS: &str = "generation-history.dat";
const CHANGED: &str = "Изменились сеть, версия Zapret или фильтры. Начните новый поиск.";
const HISTORY_ERROR: &str = "Не удалось прочитать историю автогенерации";
const MAX_ROWS: usize = 128;
pub fn visible_count(mode: u8) -> usize {
    PROBES
        + servers::catalog()
            .iter()
            .filter(|t| t.steam(mode))
            .map(|t| &t.group)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
}
fn context(c: &Choice) -> Res<String> {
    let mut normalized = c.clone();
    normalized.name = "general".into();
    normalized.custom = None;
    normalized.generated = None;
    normalized.testing = false;
    let hash = super::steam::fingerprint(&normalized)?;
    Ok(format!(
        "403-406-2-{}-{hash}",
        super::version(true).unwrap_or_default()
    ))
}
#[derive(Clone, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Reading {
    pub count: usize,
    pub success: usize,
    pub ms: u64,
    pub checks: [u8; 5],
    pub steam_failed: Vec<String>,
}
impl Reading {
    fn complete(&self) -> bool {
        self.count >= PROBES && self.count == self.success
    }
    fn valid(&self) -> bool {
        self.count >= PROBES
            && self.count <= PROBES + 26
            && self.success <= self.count
            && self.ms < 1000000
            && self.checks.iter().all(|n| *n <= 3)
            && self.steam_failed.len() <= 26
            && self
                .steam_failed
                .iter()
                .all(|s| servers::find(s).is_some_and(|t| t.mode != 0))
    }
    fn mask(&self) -> u8 {
        self.checks[1..]
            .iter()
            .enumerate()
            .fold(0, |bits, (i, hits)| bits | (((*hits != 3) as u8) << i))
    }
    fn retry(&self, v: &Verified) -> Option<Verified> {
        if self.checks.iter().any(|n| *n < 3) {
            return None;
        }
        let (mut media, mut cloud, mut community) = (false, false, false);
        for id in &self.steam_failed {
            match id.as_str() {
                "CommunityStyles" | "CommunityScript" => community = true,
                "CloudS3" | "S3Transfer" => cloud = true,
                _ if servers::find(id).is_some_and(|t| t.mode == 1) => media = true,
                _ => (),
            }
        }
        v.alternative(media, cloud, community)
    }
}
pub fn read_network(mode: u8, stop: &AtomicBool) -> Option<Reading> {
    let mut data = Reading {
        count: visible_count(mode),
        ..Default::default()
    };
    let mut latency = vec![];
    let steam = servers::catalog()
        .iter()
        .filter(|t| t.steam(mode))
        .collect::<Vec<_>>();
    let rows = Mutex::new(vec![]);
    let raw = std::thread::scope(|s| {
        let _ = std::thread::Builder::new().spawn_scoped(s, || {
            servers::run(&steam, None, stop, false, |r| rows.lock().unwrap().push(r))
        });
        for _ in 0..3 {
            if stop.load(Ordering::Acquire) {
                return None;
            }
            let mut probes = vec![];
            for i in 0..5 {
                let child = std::thread::Builder::new()
                    .spawn_scoped(s, move || servers::http::generation_probe(i, stop))
                    .ok()?;
                probes.push(child)
            }
            for (i, p) in probes.into_iter().enumerate() {
                let (ok, ms) = p.join().ok()??;
                if ok {
                    data.checks[i] += 1;
                    data.success += 1;
                    latency.push(ms)
                }
            }
        }
        Some(())
    });
    raw?;
    let rows = rows.into_inner().ok()?;
    if rows.len() != steam.len() || stop.load(Ordering::Acquire) {
        return None;
    }
    let mut groups = std::collections::BTreeMap::new();
    for r in rows {
        let t = r.target()?;
        *groups.entry(&t.group).or_insert(true) &= r.ok;
        if r.ok {
            latency.push(r.ms as u64)
        } else {
            data.steam_failed.push(t.key.clone())
        }
    }
    data.steam_failed.sort();
    data.success += groups.values().filter(|b| **b).count();
    latency.sort_unstable();
    if !latency.is_empty() {
        data.ms = (latency[(latency.len() - 1) / 2] + latency[latency.len() / 2]) / 2
    }
    Some(data)
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    Running,
    Paused,
    Finished,
    Stopped,
    Failed,
    RestoreError,
}
impl Phase {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Running => "Проверка",
            Self::Paused => "Пауза",
            Self::Finished => "Завершено",
            Self::Stopped => "Остановлено",
            Self::Failed => "Ошибка",
            Self::RestoreError => "Ошибка восстановления",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub id: u64,
    pub stamp: String,
    pub minutes: u8,
    pub steam: u8,
    pub games: u8,
    pub elapsed: u64,
    pub phase: Phase,
    pub summary: String,
    pub total: usize,
    pub skipped: usize,
    pub profile: String,
    pub prior: Option<Reading>,
    pub direct: Option<Reading>,
    pub scores: Vec<Score>,
    pub pending: Option<Reading>,
    #[serde(skip)]
    pub queue: Vec<Verified>,
    #[serde(skip)]
    pub previous: Option<Choice>,
}
impl Run {
    fn valid(&self) -> bool {
        self.id > 0
            && self.stamp.len() <= 80
            && self.profile.len() < 192
            && self.steam <= 3
            && self.games <= 3
            && matches!(self.minutes, 0 | 1 | 5 | 15)
            && self.elapsed <= 604800000
            && self.summary.len() < 2048
            && self.scores.len() <= self.total
            && self.total <= MAX_ROWS
            && self
                .scores
                .iter()
                .all(|v| v.valid() && v.profile == self.profile)
            && [&self.prior, &self.direct, &self.pending]
                .into_iter()
                .flatten()
                .all(Reading::valid)
    }
    pub fn can_resume(&self) -> bool {
        self.phase == Phase::Paused && self.scores.len() < self.queue.len()
    }
    pub fn time(&self) -> String {
        let s = self.elapsed / 1000;
        format!("{:02}:{:02}", s / 60, s % 60)
    }
    fn remaining(&self) -> Option<Duration> {
        (self.minutes > 0).then(|| {
            Duration::from_secs(u64::from(self.minutes) * 60)
                .saturating_sub(Duration::from_millis(self.elapsed))
        })
    }
    pub fn ready(&self) -> bool {
        self.phase != Phase::Running
            && self.phase != Phase::RestoreError
            && self.phase != Phase::Failed
    }
    fn done(&self) -> bool {
        self.scores.len() == self.queue.len()
            || self.remaining().is_some_and(|s| s.is_zero())
            || self.scores.iter().filter(|s| s.stable()).count()
                >= match self.minutes {
                    1 => 1,
                    5 => 3,
                    _ => usize::MAX,
                }
    }
    pub fn create(req: &Request, profile: String) -> Res<Self> {
        if let Some(session) = &req.resume {
            if !session.can_resume()
                || session.profile != profile
                || session.previous != req.previous
                || session.steam != req.choice.steam
            {
                return Err(CHANGED.into());
            }
            let mut session = session.clone();
            session.phase = Phase::Running;
            session.summary = "Продолжаем проверку".into();
            return Ok(session);
        }
        let now = now();
        let mut queue = recipes::queue(req.choice.steam);
        let recent = req
            .history
            .iter()
            .filter(|s| s.recent(now) && s.profile == profile)
            .collect::<Vec<_>>();
        let before = queue.len();
        if req.skip {
            queue.retain(|v| {
                let Ok(r) = v.render() else { return false };
                recent
                    .iter()
                    .find(|s| r.id() == s.name)
                    .is_none_or(|s| s.stable() || s.first == s.expected() && s.repeat.is_none())
            });
            for s in recent.iter().filter(|s| s.stable()).take(12) {
                if let Some(v) = &s.recipe
                    && v.mode() == req.choice.steam
                    && !queue.contains(v)
                    && v.check(&s.name).is_ok()
                {
                    queue.push(v.clone())
                }
            }
        }
        if queue.is_empty() {
            return Err("Все варианты уже проверены. Выключите учёт истории.".into());
        }
        Ok(Self {
            id: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            stamp: servers::stamp(),
            minutes: req.minutes,
            steam: req.choice.steam,
            games: req.choice.games,
            elapsed: 0,
            phase: Phase::Running,
            summary: "Проверяем соединение".into(),
            total: queue.len(),
            skipped: before.saturating_sub(queue.len()),
            profile,
            prior: None,
            direct: None,
            scores: vec![],
            pending: None,
            queue,
            previous: req.previous.clone(),
        })
    }
    fn accept(&mut self, reading: Reading) -> Res<bool> {
        let index = self.scores.len();
        let recipe = self.queue.get(index).ok_or(CHANGED)?.clone();
        let rendered = recipe.render()?;
        if reading.complete() && self.pending.is_none() {
            self.pending = Some(reading);
            return Ok(false);
        }
        let first = self.pending.take();
        let tested = first.as_ref().unwrap_or(&reading);
        let mut extra = reading.retry(&recipe);
        let mask = reading.mask();
        if extra.is_none()
            && recipe.plain()
            && mask != 0
            && mask != 15
            && self.queue.iter().filter(|v| v.split()).count() < 3
        {
            for prev in &self.scores {
                if prev.missing & mask == 0
                    && let Some(old) = &prev.recipe
                    && let Some(pair) = recipe.paired(old, mask)
                    && !self.queue.contains(&pair)
                {
                    extra = Some(pair);
                    break;
                }
            }
        }
        if let Some(v) = extra
            && self.queue.len() < MAX_ROWS
            && !self.queue.contains(&v)
        {
            self.queue.insert(index + 1, v);
            self.total = self.queue.len()
        }
        self.scores.push(Score {
            name: rendered.id(),
            when: now(),
            first: tested.success,
            repeat: first.as_ref().map(|_| reading.success),
            ms: tested.ms.max(reading.ms),
            expected: reading.count,
            recipe: Some(recipe),
            profile: self.profile.clone(),
            missing: mask,
            detail: Some(reading),
        });
        Ok(true)
    }
    pub fn summary_text(&self) -> String {
        let leaders = self.scores.iter().filter(|s| s.stable()).count();
        format!(
            "{} · {} из {} · подтверждено {leaders}",
            self.phase.label(),
            self.scores.len(),
            self.total
        )
    }
    pub fn export(&self) -> Res<String> {
        if !self.valid() || self.phase == Phase::Running {
            return Err("Дождитесь окончания замера".into());
        }
        let mut report = self.clone();
        // An exported report must not carry even a network fingerprint.
        report.profile.clear();
        for score in &mut report.scores {
            score.profile.clear()
        }
        let raw = serde_json::to_vec_pretty(&report).map_err(|_| HISTORY_ERROR)?;
        export_unique(&store::root(), self.id, &raw)
    }
}
fn export_unique(root: &std::path::Path, id: u64, raw: &[u8]) -> Res<String> {
    use std::io::Write;
    assets::ordinary(root, true)?;
    for i in 0..100 {
        let file = if i == 0 {
            format!("autogen2-{id}.json")
        } else {
            format!("autogen2-{id}-{i}.json")
        };
        let path = root.join(&file);
        match std::fs::File::create_new(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Не удалось создать файл отчёта".into()),
            Ok(mut f) => {
                let result = f.write_all(raw).and_then(|_| f.sync_all());
                drop(f);
                if result.is_err() {
                    let _ = std::fs::remove_file(&path);
                    return Err("Не удалось сохранить отчёт".into());
                }
                return Ok(file);
            }
        }
    }
    Err("Уже сохранено 100 копий отчёта".into())
}
pub fn history_runs(root: &std::path::Path) -> Res<Vec<Run>> {
    let path = root.join(REPORTS);
    if !path.try_exists().map_err(|_| HISTORY_ERROR)? {
        return Ok(vec![]);
    }
    assets::ordinary(root, true)?;
    assets::ordinary(&path, false)?;
    if path.metadata().map_err(|_| HISTORY_ERROR)?.len() > 8 * 1024 * 1024 {
        return Err(HISTORY_ERROR.into());
    }
    let b = store::dpapi(&std::fs::read(path).map_err(|_| HISTORY_ERROR)?, false)?;
    let mut list: Vec<Run> = serde_json::from_slice(&b).map_err(|_| HISTORY_ERROR)?;
    if list.len() > 30 || !list.iter().all(Run::valid) {
        return Err(HISTORY_ERROR.into());
    }
    for r in &mut list {
        if r.phase == Phase::Running {
            r.phase = Phase::Stopped;
            r.summary = "Проверка прервана".into()
        }
    }
    Ok(list)
}
fn save_run(root: &std::path::Path, run: &Run) -> Res<()> {
    if !run.valid() {
        return Err(HISTORY_ERROR.into());
    }
    let mut runs = history_runs(root)?;
    runs.retain(|r| r.id != run.id);
    runs.insert(0, run.clone());
    runs.truncate(30);
    let data = serde_json::to_vec(&runs).map_err(|_| HISTORY_ERROR)?;
    if data.len() > 8_000_000 {
        return Err(HISTORY_ERROR.into());
    }
    store::save(&root.join(REPORTS), &store::dpapi(&data, true)?)
}

#[cfg(test)]
mod session_tests {
    use super::*;
    fn req() -> Request {
        Request {
            choice: Choice::from(
                &serde_json::json!({"zapretGeneration":2,"gameFilter":3,"steam":2}),
            ),
            minutes: 5,
            skip: true,
            previous: None,
            history: vec![],
            resume: None,
            pause: Arc::default(),
        }
    }
    fn reading(ms: u64) -> Reading {
        let n = visible_count(2);
        Reading {
            count: n,
            success: n,
            ms,
            checks: [3; 5],
            steam_failed: vec![],
        }
    }
    fn fake() -> Run {
        Run::create(&req(), "only-for-testing".into()).unwrap()
    }
    #[test]
    fn pauses_between_success_and_new_confirmation() {
        let mut run = fake();
        assert!(!run.accept(reading(265)).unwrap());
        assert!(run.scores.is_empty());
        run.elapsed = 37000;
        run.phase = Phase::Paused;
        let mut request = req();
        request.resume = Some(run.clone());
        assert!(Run::create(&request, "another-network".into()).is_err());
        let mut resumed = Run::create(&request, "only-for-testing".into()).unwrap();
        assert_eq!(resumed.id, run.id);
        assert_eq!(resumed.remaining(), Some(Duration::from_secs(263)));
        assert!(resumed.accept(reading(172)).unwrap());
        assert_eq!(resumed.scores.len(), 1);
        let winner = &resumed.scores[0];
        assert!(winner.stable());
        assert_eq!(winner.ms, 265);
        assert_eq!(winner.expected(), 16);
        assert_eq!(winner.recipe.as_ref().unwrap(), &run.queue[0]);
        assert!(resumed.valid());
        assert_eq!(resumed.time(), "00:37");
        let mut old = resumed;
        old.phase = Phase::RestoreError;
        assert!(!old.ready());
        assert!(!old.can_resume());
    }
    #[test]
    fn rejection_is_scoped_to_network_filters_and_one_day() {
        let mut original = fake();
        let count = original.total;
        let mut bad = reading(331);
        bad.success -= 1;
        bad.checks[1] -= 1;
        let dropped = original.queue[0].clone();
        assert!(original.accept(bad).unwrap());
        let mut r = req();
        r.history = original.scores;
        let skipped = Run::create(&r, "only-for-testing".into()).unwrap();
        assert_eq!(skipped.total, count - 1);
        assert!(!skipped.queue.contains(&dropped));
        assert_eq!(Run::create(&r, "another".into()).unwrap().total, count);
        r.skip = false;
        assert_eq!(
            Run::create(&r, "only-for-testing".into()).unwrap().total,
            count
        );
        r.skip = true;
        r.history[0].when = now() - 86402;
        assert_eq!(
            Run::create(&r, "only-for-testing".into()).unwrap().total,
            count
        );
    }
    #[test]
    fn sessions_are_capped_and_atomic_on_resume() {
        let dir = std::env::temp_dir().join(format!("gen-history-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let first = export_unique(&dir, 9, b"existing").unwrap();
        let second = export_unique(&dir, 9, b"export").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(dir.join(first)).unwrap(), b"existing");
        let mut r = fake();
        r.phase = Phase::Paused;
        for i in 1..=31 {
            r.id = i;
            save_run(&dir, &r).unwrap()
        }
        r.phase = Phase::Finished;
        r.summary = "done".into();
        save_run(&dir, &r).unwrap();
        let old = history_runs(&dir).unwrap();
        assert_eq!(old.len(), 30);
        assert_eq!((old[0].id, old[29].id), (31, 2));
        assert_eq!(old[0].summary, "done");
        assert!(old.iter().all(|v| !v.can_resume()));
        let path = dir.join(REPORTS);
        let raw = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("only-for-testing"));
        std::fs::write(&path, &raw[..raw.len() / 2]).unwrap();
        assert!(history_runs(&dir).is_err());
        assert!(save_run(&dir, &r).is_err());
        std::fs::remove_dir_all(&dir).unwrap()
    }
    #[test]
    #[ignore = "Read-only measurements outside any Zapret trial"]
    fn vm_measures() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let stop = AtomicBool::new(false);
        let pids = crate::processes::winws_pids().unwrap();
        let r = read_network(2, &stop).unwrap();
        println!(
            "5 × 3 HTTPS plus grouped Steam Cloud, replies {:?}, details {:?}, {}/{} at {} ms",
            r.checks, r.steam_failed, r.success, r.count, r.ms
        );
        assert!(r.valid() && r.count == 16 && r.success > 0);
        stop.store(true, Ordering::Release);
        assert!(read_network(2, &stop).is_none());
        assert_eq!(crate::processes::winws_pids().unwrap(), pids);
    }
    #[test]
    #[ignore = "Creates synthetic displayed history in the dedicated VM sample folder"]
    fn vm_ui_fixture() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let dir = assets::base().unwrap();
        let root = store::root();
        assert_eq!(root.parent(), Some(dir.as_path()));
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesViewGeneration")
        );
        assert!(!root.join(REPORTS).exists());
        let mut run = fake();
        run.stamp = "29.12.2026 · тестовые данные".into();
        run.id = 406101;
        run.elapsed = 121000;
        run.prior = Some(reading(197));
        run.direct = Some(reading(187));
        for n in 0..8 {
            let mut r = reading(344 + n * 5);
            if n == 0 {
                run.accept(r.clone()).unwrap();
            } else {
                r.checks[1] = 0;
                r.success -= 3
            }
            run.accept(r).unwrap();
        }
        run.phase = Phase::Finished;
        run.summary = run.summary_text();
        save_run(&root, &run).unwrap();
    }
}
