//! Snapshot of this product's *effective* persistent WFP rules. A saved
//! routing preference is never evidence about the current Windows policy.
use super::{ADMIN, GUARD, Res, Stdio, Write, admin, guard};
use crate::selection::{Plan, app_name};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const UNREADABLE: &str =
    "Не удалось восстановить список защищённых приложений. Блокировка сохранена.";
const CHANGED: &str =
    "Правила защиты изменились. Блокировка сохранена. Проверьте приложения ещё раз.";
const MAX_VIEW: usize = 4 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    wire: Vec<u8>,
    names: BTreeSet<String>,
    native: BTreeSet<String>,
    helpers: BTreeSet<String>,
}
fn take<'a>(input: &mut &'a [u8], count: usize) -> Res<&'a [u8]> {
    let (a, b) = input.split_at_checked(count).ok_or(UNREADABLE)?;
    *input = b;
    Ok(a)
}
impl Snapshot {
    pub(crate) fn decode(wire: Vec<u8>) -> Res<Self> {
        if wire.len() > MAX_VIEW {
            return Err(UNREADABLE.into());
        }
        let mut data = wire.strip_prefix(b"NFGL1").ok_or(UNREADABLE)?;
        let mut groups = BTreeMap::<(bool, String), [usize; 4]>::new();
        let mut last = 0;
        for _ in 0..16384 {
            if data.is_empty() {
                break;
            }
            let id = u64::from_le_bytes(take(&mut data, 8)?.try_into().unwrap());
            if id <= last {
                return Err(UNREADABLE.into());
            }
            last = id;
            take(&mut data, 16)?; // the original filterKey is retained in wire
            let layer = take(&mut data, 1)?[0] as usize;
            let name = take(&mut data, 1)?[0];
            let length = u32::from_le_bytes(take(&mut data, 4)?.try_into().unwrap()) as usize;
            if layer >= 4 || name > 1 || !(4..=65536).contains(&length) || length % 2 != 0 {
                return Err(UNREADABLE.into());
            }
            let raw = take(&mut data, length)?
                .strip_suffix(&[0, 0])
                .ok_or(UNREADABLE)?;
            let units = raw
                .chunks_exact(2)
                .map(|p| u16::from_le_bytes([p[0], p[1]]))
                .collect::<Vec<_>>();
            let text = String::from_utf16(&units).map_err(|_| UNREADABLE)?;
            if text.contains('\0') || !text.starts_with('\\') {
                return Err(UNREADABLE.into());
            }
            groups.entry((name == 1, text)).or_default()[layer] += 1;
        }
        if !data.is_empty() {
            return Err(UNREADABLE.into());
        }
        let mut state = Self {
            wire,
            names: BTreeSet::new(),
            native: BTreeSet::new(),
            helpers: BTreeSet::new(),
        };
        for ((name, text), counts) in groups {
            if counts[0] == 0 || counts.iter().any(|&v| v != counts[0]) {
                return Err(UNREADABLE.into());
            }
            if name {
                if !app_name(&text[1..]) {
                    return Err(UNREADABLE.into());
                }
                state.names.insert(text[1..].to_lowercase());
            } else {
                let key = text.to_lowercase();
                let (parent, exe) = key.rsplit_once('\\').ok_or(UNREADABLE)?;
                if parent.is_empty() || !app_name(exe) {
                    return Err(UNREADABLE.into());
                }
                state.helpers.insert(exe.to_owned());
                state.native.insert(key);
            }
        }
        if !state.native.is_empty() && state.names.is_empty() {
            return Err(UNREADABLE.into());
        }
        Ok(state)
    }
    pub(crate) fn read() -> Res<Self> {
        if !admin() {
            return Err(ADMIN.into());
        }
        let out = guard()?.arg("snapshot").output().map_err(|_| GUARD)?;
        if !out.status.success() {
            return Err(UNREADABLE.into());
        }
        Self::decode(out.stdout)
    }
    pub(crate) fn held(&self) -> bool {
        !self.names.is_empty()
    }
    pub(crate) fn named(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }
    pub(crate) fn possible_helper(&self, name: &str) -> bool {
        self.helpers.contains(&name.to_lowercase())
    }
    pub(crate) fn covers_native(&self, path: &str) -> bool {
        self.native.contains(&path.to_lowercase())
    }
    pub(crate) fn accepts(&self, draft: &Plan) -> bool {
        !self.held()
            || draft.guarded()
                && self
                    .names
                    .iter()
                    .all(|n| draft.applications.iter().any(|a| a.to_lowercase() == *n))
    }
    pub(crate) fn review_plan(&self, active: Option<&Plan>) -> Res<Option<Plan>> {
        if !self.held() {
            return Ok(active.cloned());
        }
        if active.is_some_and(|p| !p.guarded()) {
            return Err(CHANGED.into());
        }
        let mut policy = active.cloned().unwrap_or_else(Plan::initial);
        // Keep the live supervisor's paths even if Windows reports a reduced
        // set. On a cold start all names and exact helpers come from WFP.
        for n in &self.names {
            if !policy.applications.iter().any(|a| a.to_lowercase() == *n) {
                policy.applications.push(n.clone());
            }
        }
        Ok(Some(policy))
    }
    pub(crate) fn release_reviewed(self) -> Res<()> {
        if !self.held() {
            return Err(UNREADABLE.into());
        }
        let mut c = guard()?
            .arg("release-if")
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|_| GUARD)?;
        let written = c.stdin.take().ok_or(GUARD)?.write_all(&self.wire);
        let done = c.wait().map_err(|_| GUARD)?;
        if written.is_err() || !done.success() || super::armed()? {
            return Err(CHANGED.into());
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn example(first: u64, name: &str, helper: &str) -> Vec<u8> {
    let mut wire = b"NFGL1".to_vec();
    let mut id = first;
    for (is_name, path) in [(true, name), (false, helper)] {
        if path.is_empty() {
            continue;
        }
        let bin = path
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        for layer in 0..4 {
            wire.extend(id.to_le_bytes());
            wire.extend([layer; 16]);
            wire.extend([layer, u8::from(is_name)]);
            wire.extend((bin.len() as u32).to_le_bytes());
            wire.extend(&bin);
            id += 1;
        }
    }
    wire
}
#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &str = r"\пример.exe";
    const PEER: &str = r"\Device\HarddiskVolume12\Работа\Node.exe";
    #[test]
    fn cold_start_uses_windows_identities_even_when_draft_changes() {
        let view = Snapshot::decode(example(1, ROOT, PEER)).unwrap();
        let mut draft = Plan::initial();
        draft.applications.push("Browser.exe".into());
        assert!(!view.accepts(&draft));
        let p = view.review_plan(None).unwrap().unwrap();
        assert_eq!(p.applications, vec!["пример.exe"]);
        assert!(p.guarded());
        assert!(view.possible_helper("Node.exe"));
        assert!(!view.named("Node.exe"));
        assert!(view.covers_native(r"\device\harddiskvolume12\работа\node.exe"));
        assert!(!view.covers_native(r"\Device\HarddiskVolume12\Другой\Node.exe"));
        draft.applications.push("ПРИМЕР.exe".into());
        assert!(view.accepts(&draft));
        draft.kill_switch = false;
        assert!(!view.accepts(&draft));
        assert!(view.review_plan(Some(&draft)).is_err());
        let empty = Snapshot::decode(b"NFGL1".to_vec()).unwrap();
        assert!(!empty.held() && empty.accepts(&draft));
    }
    #[test]
    fn reject_unknown_or_truncated_policy_before_any_review() {
        let good = example(1, ROOT, PEER);
        for n in 0..good.len() {
            if n != 5 && n != example(1, ROOT, "").len() {
                assert!(
                    Snapshot::decode(good[..n].to_vec()).is_err(),
                    "boundary {}",
                    n
                );
            }
        }
        for (index, value) in [
            (2, 0),
            (5, 0),
            (29, 4),
            (30, 2),
            (31, 255),
            (35, 0),
            (36, 0xdf),
        ] {
            let mut bad = good.clone();
            bad[index] = value;
            assert!(Snapshot::decode(bad).is_err(), "offset {}", index);
        }
        for wire in [
            example(1, "", PEER),
            example(1, r"\..\mixed.exe", PEER),
            example(1, ROOT, r"\short.exe"),
            example(1, r"\nested\file.exe", ""),
            example(1, "\\embedded\0name.exe", ""),
        ] {
            assert!(Snapshot::decode(wire).is_err());
        }
    }
    #[test]
    #[ignore = "Read-only view and abort-only WFP interoperability fixture in the test VM"]
    fn vm_guard_snapshot() {
        assert!(crate::updates::isolated_guest());
        let dir = std::env::current_dir().unwrap();
        assert!(
            dir.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngineGuard")
        );
        let live = Snapshot::read().unwrap();
        assert_eq!(live.held(), super::super::armed().unwrap());
        println!("Read-only snapshot agrees with Windows guard status. No policy written.");
        let s = Snapshot::decode(std::fs::read("guard-fixture.bin").unwrap()).unwrap();
        assert!(s.named("Rust406GuardNonexistentA.exe") && s.possible_helper("tests.exe"));
        let id = std::process::id();
        let current = crate::processes::snapshot()
            .unwrap()
            .into_iter()
            .find(|r| r.pid == id)
            .unwrap();
        let (img, exact) = crate::processes::review::identify(&current, &s).unwrap();
        assert!(exact && std::path::Path::new(&img.path) == dir.join("tests.exe"));
        println!(
            "The exact Windows AppID matches the native image name on the pinned test process."
        );
    }
}
