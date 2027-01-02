//! Windows settings are opt-in, independent restore operations. A profile is
//! not authority to replace arbitrary hosts bytes or redirect another NIC.
//! Each verified local change adds a receipt. A gap, stale preview, unrelated
//! edit, different installation, or unknown adapter fails closed.
use super::{Res, assets, store};
use crate::{dns, hosts};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::Mutex;

#[cfg(test)]
#[path = "profile_network_fixture.rs"]
mod fixture;

const INVALID: &str = "История изменений сети недоступна";
const STALE: &str = "Состояние сети изменилось. Сравните копию ещё раз";
const BLOCKED: &str = "Есть изменения вне этой копии приложения";
const UNAVAILABLE: &str = "Данные недоступны на этом компьютере";
const MAX_LINKS: usize = 512;
static SERIAL: Mutex<()> = Mutex::new(());
type Hash = [u8; 32];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Cursor {
    epoch: u64,
    sequence: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Link {
    subject: String,
    before: Hash,
    after: Hash,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct History {
    cursor: Cursor,
    changes: Vec<Link>,
}

fn digest<T: Serialize>(v: &T) -> Res<Hash> {
    serde_json::to_vec(v)
        .map(|s| Sha256::digest(s).into())
        .map_err(|_| INVALID.into())
}
impl History {
    fn append(&mut self, subject: &str, before: Hash, after: Hash) -> Res<()> {
        if before == after {
            return Ok(());
        }
        self.cursor.sequence = self.cursor.sequence.checked_add(1).ok_or(INVALID)?;
        if self.changes.len() == MAX_LINKS {
            self.changes.remove(0);
        }
        self.changes.push(Link {
            subject: subject.into(),
            before,
            after,
        });
        Ok(())
    }
    fn proves(&self, from: &Cursor, to: &Cursor, subject: &str, before: Hash, after: Hash) -> bool {
        if from.epoch != self.cursor.epoch || to != &self.cursor || from.sequence >= to.sequence {
            return false;
        }
        let distance = to.sequence - from.sequence;
        if distance > self.changes.len() as u64 {
            return false;
        }
        let mut last = before;
        let mut linked = false;
        for link in &self.changes[self.changes.len() - distance as usize..] {
            if link.subject != subject {
                continue;
            }
            if link.before != last {
                return false;
            }
            linked = true;
            last = link.after;
        }
        linked && last == after
    }
    fn path(root: &Path, installation: &str) -> Res<std::path::PathBuf> {
        if installation.len() != 24 || !installation.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID.into());
        }
        assets::ordinary(root, true)?;
        Ok(root.join(format!("system-changes-{installation}.dat")))
    }
    fn load(root: &Path, slot: &str) -> Res<Self> {
        let file = Self::path(root, slot)?;
        assets::ordinary(&file, false)?;
        if std::fs::metadata(&file).map_err(|_| INVALID)?.len() > 512 * 1024 {
            return Err(INVALID.into());
        }
        let content = store::dpapi(&std::fs::read(file).map_err(|_| INVALID)?, false)?;
        let value: Self = serde_json::from_slice(&content).map_err(|_| INVALID)?;
        if value.cursor.epoch == 0
            || value.changes.len() > MAX_LINKS
            || value.changes.len() as u64 > value.cursor.sequence
        {
            return Err(INVALID.into());
        }
        Ok(value)
    }
    fn save(&self, root: &Path, slot: &str) -> Res<()> {
        let file = Self::path(root, slot)?;
        if file.try_exists().map_err(|_| INVALID)? {
            assets::ordinary(&file, false)?
        }
        store::save(
            &file,
            &store::dpapi(&serde_json::to_vec(self).map_err(|_| INVALID)?, true)?,
        )?;
        if &Self::load(root, slot)? != self {
            return Err(INVALID.into());
        }
        Ok(())
    }
    fn open(root: &Path, slot: &str) -> Res<Self> {
        if Self::path(root, slot)?.try_exists().map_err(|_| INVALID)? {
            return Self::load(root, slot);
        }
        let value = Self {
            cursor: Cursor {
                epoch: u64::try_from(super::timestamp()?).map_err(|_| INVALID)?,
                sequence: 0,
            },
            changes: vec![],
        };
        value.save(root, slot)?;
        Ok(value)
    }
}
/// Called only after the actual operation has completed and was read back.
/// If a receipt cannot be kept, older backups can no longer prove continuity.
pub(crate) fn record<T: Serialize>(subject: &str, before: &T, after: &T) -> Res<()> {
    if crate::updates::isolated_guest() {
        return Err(INVALID.into());
    }
    let _hold = SERIAL.lock().map_err(|_| INVALID)?;
    let root = store::root();
    let slot = crate::updates::runtime::slot()?;
    let mut history = History::open(&root, &slot)?;
    history.append(subject, digest(before)?, digest(after)?)?;
    history.save(&root, &slot)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Point {
    slot: String,
    cursor: Cursor,
    hosts: Option<hosts::SavedBlock>,
    active: Vec<String>,
    dns: Vec<dns::SavedDns>,
}
pub(super) fn capture(root: &Path, settings: &serde_json::Value) -> Option<Point> {
    if root != store::root() || crate::updates::isolated_guest() {
        return None;
    }
    let slot = crate::updates::runtime::slot().ok()?;
    let _hold = SERIAL.lock().ok()?;
    let cursor = History::open(root, &slot).ok()?.cursor;
    let active = crate::zapret::strings(settings, "activeHosts");
    let hosts = hosts::saved_block().ok();
    let dns = dns::saved_adapters();
    if hosts.is_none() && dns.is_empty() {
        return None;
    }
    let point = Point {
        slot,
        cursor,
        hosts,
        active,
        dns,
    };
    (serde_json::to_vec(&point).ok()?.len() <= 1024 * 1024).then_some(point)
}
impl Point {
    pub(super) fn summary(&self) -> String {
        match (self.dns.len(), self.hosts.is_some()) {
            (0, true) => "Блоки hosts".into(),
            (n, false) => format!("DNS · адаптеров {n}"),
            (n, true) => format!("Блоки hosts · DNS адаптеров {n}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Dns {
        from: dns::SavedDns,
        to: dns::SavedDns,
    },
    Hosts {
        from: hosts::SavedBlock,
        to: hosts::SavedBlock,
        active: Vec<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub label: String,
    pub detail: String,
    pub confirm: String,
    cursor: Cursor,
    action: Option<Action>,
}
impl Row {
    pub fn enabled(&self) -> bool {
        self.action.is_some()
    }
    pub fn hosts(&self) -> bool {
        matches!(&self.action, Some(Action::Hosts { .. }))
    }
    fn blocked(p: &Point, label: &str, reason: &str) -> Self {
        Self {
            label: label.into(),
            detail: reason.into(),
            confirm: String::new(),
            cursor: p.cursor.clone(),
            action: None,
        }
    }
}
fn allowed<T: Serialize>(
    history: Option<&History>,
    saved: &Point,
    current: &Point,
    id: &str,
    before: &T,
    after: &T,
) -> bool {
    let (Ok(a), Ok(b)) = (digest(before), digest(after)) else {
        return false;
    };
    saved.slot == current.slot
        && history.is_some_and(|history| history.proves(&saved.cursor, &current.cursor, id, a, b))
}
fn compare_inner(saved: &Point, current: &Point, history: Option<&History>) -> Vec<Row> {
    let mut rows = vec![];
    if let Some(to) = &saved.hosts {
        match current.hosts.as_ref() {
            None => rows.push(Row::blocked(saved, "Файл hosts", UNAVAILABLE)),
            Some(from) if to.same_blocks(from) => (),
            Some(from) if !allowed(history, saved, current, "hosts", to, from) => {
                rows.push(Row::blocked(saved, "Файл hosts", BLOCKED))
            }
            Some(from) => {
                let detail = to.description();
                rows.push(Row{label:"Блоки hosts".into(),detail:detail.clone(),
                    confirm:format!("Вернуть записи Nespamfix в системном hosts? {detail}. Изменение затронет все приложения. Другие строки останутся на месте. Сначала сохранится копия."),
                    cursor:current.cursor.clone(),
                    action:Some(Action::Hosts{from:from.clone(),to:to.clone(),active:saved.active.clone()})});
            }
        }
    }
    for to in &saved.dns {
        let label = format!("DNS · {}", to.label());
        match current.dns.iter().find(|f| f.id() == to.id()) {
            None => rows.push(Row::blocked(
                saved,
                &label,
                "Адаптер недоступен или управляется Windows",
            )),
            Some(from) if to.same_config(from) => (),
            Some(from)
                if !allowed(history, saved, current, to.id(), to.config(), from.config()) =>
            {
                rows.push(Row::blocked(saved, &label, BLOCKED))
            }
            Some(from) => {
                let detail = to.description();
                rows.push(Row{label:format!("DNS · {}",from.label()), detail:detail.clone(), cursor:current.cursor.clone(),
                    confirm:format!("Вернуть DNS адаптера «{}» из копии? {detail}. Это изменит DNS для всех программ на этом адаптере. Сначала сохранится копия.", from.label()),
                    action:Some(Action::Dns{from:from.clone(),to:to.clone()})});
            }
        }
    }
    rows
}
pub(super) fn compare(saved: Option<&Point>, current: Option<&Point>) -> Vec<Row> {
    let Some(saved) = saved else { return vec![] };
    let Some(current) = current else {
        return vec![Row::blocked(saved, "Сетевые настройки", UNAVAILABLE)];
    };
    let history = History::load(&store::root(), &current.slot).ok();
    compare_inner(saved, current, history.as_ref())
}

pub(super) fn bundle_hosts(
    s: &super::Snapshot,
    now: &super::Snapshot,
) -> Res<Option<(hosts::Entries, Vec<String>)>> {
    let Some(point) = &s.windows else {
        return Err(UNAVAILABLE.into());
    };
    let current = now.windows.as_ref().ok_or(UNAVAILABLE)?;
    if point.slot != current.slot {
        return Err(BLOCKED.into());
    }
    let Some(target) = point.hosts.as_ref() else {
        return Ok(None);
    };
    let from = current.hosts.as_ref().ok_or(UNAVAILABLE)?;
    // Parse exactly the saved mod payloads, never the active directory which
    // will be replaced later in the transaction.
    let entries = hosts::selected_entries(&point.active, |name| {
        let mut files = s.files.iter().filter(|(k, f, _)| *k == 2 && f == name);
        let one = files.next().ok_or(INVALID)?;
        if files.next().is_some() {
            return Err(INVALID.into());
        }
        Ok(one.2.clone())
    })?;
    if !target.matches_entries(&entries) {
        if from.owns_differ(target) || current.active != point.active {
            return Err(
                "Моды в копии не совпадают с её записями hosts. Верните разделы отдельно.".into(),
            );
        }
        return Ok(None);
    }
    Ok(Some((entries, point.active.clone())))
}

pub(super) fn with_all(
    rows: &[Row],
    before: &super::Snapshot,
    entries: Option<&hosts::Entries>,
    steps: &mut Vec<String>,
    finish: impl FnOnce() -> Res<()>,
) -> Res<()> {
    if crate::updates::isolated_guest()
        || !crate::tunnel::admin()
        || rows.is_empty()
        || rows.iter().any(|r| !r.enabled())
    {
        return Err(UNAVAILABLE.into());
    }
    if before.windows.is_none() || capture(&store::root(), &before.settings) != before.windows {
        return Err(STALE.into());
    }
    let mut dns = Vec::new();
    let mut host_change = None;
    for row in rows {
        match row.action.as_ref().ok_or(STALE)? {
            Action::Dns { from, to } => dns.push((from.clone(), to.clone())),
            Action::Hosts { from, to, .. } => {
                if host_change.is_some() {
                    return Err(INVALID.into());
                }
                host_change = Some((from, to))
            }
        }
    }
    let linked = dns::with_copies(&dns, || {
        if let Some((from, to)) = host_change {
            steps.push(hosts::apply_archived(from, to, entries, finish)?);
            Ok(())
        } else {
            finish()
        }
    })?;
    if !dns.is_empty() {
        steps.push(format!(
            "DNS восстановлен и проверен · адаптеров {}",
            dns.len()
        ));
        if !linked {
            steps.push("Не удалось дополнить историю DNS".into())
        }
    }
    Ok(())
}
pub(crate) struct RestoredSection {
    pub message: String,
    pub active: Option<Vec<String>>,
}
pub(crate) fn restore(
    entry: &super::Entry,
    row: &Row,
    settings: &serde_json::Value,
    account: Option<store::Account>,
) -> Res<RestoredSection> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Возврат системных настроек недоступен".into());
    }
    let _vpn = crate::tunnel::reserve_for_restore()?;
    let root = store::root();
    let saved = entry.read(&root)?;
    let before = super::capture(&root, settings, account)?;
    let current = compare(saved.windows.as_ref(), before.windows.as_ref());
    if !current.iter().any(|r| r == row && r.enabled()) {
        return Err(STALE.into());
    }
    super::snapshot_file(&root, before, super::Reason::Restore)?;
    match row.action.as_ref().ok_or(STALE)? {
        Action::Dns { from, to } => Ok(RestoredSection {
            message: dns::apply_copy(from, to)?,
            active: None,
        }),
        Action::Hosts { from, to, active } => {
            let changed = from.owns_differ(to);
            let mut next = settings.clone();
            if changed {
                next["activeHosts"] = serde_json::json!(active)
            }
            let file = root.join("settings.json");
            let prior = if changed {
                assets::ordinary(&file, false)?;
                let content = std::fs::read(&file).map_err(|_| STALE)?;
                if serde_json::from_slice::<serde_json::Value>(&content)
                    .ok()
                    .as_ref()
                    != Some(settings)
                {
                    return Err(STALE.into());
                }
                Some(content)
            } else {
                None
            };
            let message = hosts::apply_copy(from, to, active, || {
                if let Some(original) = &prior {
                    assets::ordinary(&file, false)?;
                    if &std::fs::read(&file).map_err(|_| STALE)? != original {
                        return Err(STALE.into());
                    }
                    store::save(&file, &serde_json::to_vec_pretty(&next).map_err(|_| STALE)?)?;
                }
                Ok(())
            })?;
            Ok(RestoredSection {
                message,
                active: changed.then(|| active.clone()),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn empty() -> History {
        History {
            cursor: Cursor {
                epoch: 1,
                sequence: 0,
            },
            changes: vec![],
        }
    }
    #[test]
    fn only_a_continuous_history_can_restore_network_settings() {
        let mut h = empty();
        let start = h.cursor.clone();
        let a = [1; 32];
        let b = [2; 32];
        let c = [3; 32];
        let d = [4; 32];
        h.append("hosts", a, b).unwrap();
        h.append("a-guid", a, c).unwrap();
        let middle = h.cursor.clone();
        h.append("hosts", b, c).unwrap();
        assert!(h.proves(&start, &h.cursor, "hosts", a, c));
        assert!(h.proves(&middle, &h.cursor, "hosts", b, c));
        assert!(!h.proves(&start, &middle, "hosts", a, b));
        assert!(!h.proves(&start, &h.cursor, "hosts", a, d));
        assert!(!h.proves(&start, &h.cursor, "b-guid", a, c));
        assert!(!h.proves(
            &Cursor {
                epoch: 2,
                sequence: 0
            },
            &h.cursor,
            "hosts",
            a,
            c
        ));
        h.append("hosts", d, a).unwrap();
        assert!(!h.proves(&middle, &h.cursor, "hosts", b, a));
        for _ in 0..MAX_LINKS {
            h.append("other", a, b).unwrap();
        }
        assert!(!h.proves(&start, &h.cursor, "a-guid", a, c));
        assert_eq!(h.changes.len(), MAX_LINKS);
    }
    #[test]
    fn protected_local_history_has_a_bound_and_a_distinct_epoch() {
        let root = std::env::temp_dir().join(format!("nf-network-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let id = "111111111111111111111111";
        let mut history = History::open(&root, id).unwrap();
        history
            .append("guid-private-identity", [1; 32], [2; 32])
            .unwrap();
        history.save(&root, id).unwrap();
        let file = History::path(&root, id).unwrap();
        assert!(
            !String::from_utf8_lossy(&std::fs::read(&file).unwrap())
                .contains("guid-private-identity")
        );
        assert_eq!(History::load(&root, id).unwrap(), history);
        assert!(History::path(&root, "relative/../path").is_err());
        std::fs::write(&file, b"broken").unwrap();
        assert!(History::open(&root, id).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"broken");
        std::fs::remove_file(file).unwrap();
        std::fs::remove_dir(root).unwrap()
    }
}
