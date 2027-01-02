//! UI-independent state of the main and batch component update panels.
use crate::updates::{self, Kind as Package};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Download {
    pub bytes: u64,
    pub total: u64,
    pub speed: f64,
}
impl Download {
    pub fn percent(self) -> u64 {
        self.bytes.saturating_mul(100) / self.total.max(1)
    }
}
#[derive(Default)]
pub(crate) struct UpdatePanel {
    pub data: updates::Report,
    pub checked: bool,
    pub startup_scan: bool,
    pub offer: Option<updates::Release>,
    pub checking: bool,
    pub picker: Option<Package>,
    pub selected: Option<usize>,
    pub staged: Option<updates::Candidate>,
    pub switch: Option<Box<updates::handoff::Transfer>>,
    pub inline_app: Option<updates::Release>,
    pub request: Option<updates::Job>,
    pub restart: updates::services::Restart,
    pub stop: Option<Arc<AtomicBool>>,
    pub note: String,
    pub download: Option<Download>,
    pub applying: bool,
    pub failed: bool,
    pub dns: String,
    pub reading: bool,
    pub when: Option<Instant>,
    pub read_id: u64,
    pub scan_id: u64,
    pub batch: Option<GroupSelection>,
}
impl UpdatePanel {
    pub fn close_picker(&mut self) {
        self.picker = None;
        self.selected = None;
    }
    pub fn open_picker(&mut self, kind: Package) {
        self.picker = Some(kind);
        self.selected = self.data[kind as usize].suggested();
    }
    pub fn select_release(&mut self, index: usize) -> bool {
        if self
            .picker
            .is_some_and(|k| index < self.data[k as usize].versions.len())
        {
            self.selected = Some(index);
            true
        } else {
            false
        }
    }
    pub fn selected_release(&self) -> Option<&updates::Release> {
        self.data[self.picker? as usize]
            .versions
            .get(self.selected?)
    }
    pub fn install_selection(&self, reinstall: bool) -> Option<&updates::Release> {
        let r = self.selected_release()?;
        let current = self.data[r.kind as usize].installed.as_ref() == Some(&r.version);
        (current == reinstall && self.stop.is_none() && !self.checking && self.batch.is_none())
            .then_some(r)
    }
    // Declining a confirmation must drop the job and the restart snapshot.
    // The user's choice is still visible when returning to the picker.
    pub fn cancel_confirmation(&mut self) {
        self.inline_app=None;
        self.request = None;
        self.restart = Default::default();
        if let Some(group) = self.batch.as_mut() {
            group.pending.clear();
        }
    }
    pub fn begin(&mut self, flag: Arc<AtomicBool>, message: &str) {
        self.stop = Some(flag);
        self.download = None;
        self.applying = false;
        self.note = message.into();
        self.failed = false;
    }
    pub fn finish(&mut self) {
        self.stop = None;
        self.download = None;
        self.applying = false;
    }
    pub fn cancel(&mut self) {
        if let Some(flag) = &self.stop
            && !self.applying
        {
            flag.store(true, Ordering::Release);
            self.download = None;
            self.note = "Отменяю операцию…".into();
        }
    }
    pub fn receive_progress(&mut self, event: updates::Progress) {
        if self.stop.as_ref().is_none_or(|f| f.load(Ordering::Acquire)) || self.applying {
            return;
        }
        self.download = None;
        self.note = match event {
            updates::Progress::Running(_) => return,
            updates::Progress::Step(msg) => msg,
            updates::Progress::Applying => {
                self.applying = true;
                "Применяю проверенные компоненты…".into()
            }
            updates::Progress::Transfer {
                kind,
                bytes,
                total,
                speed,
            } => {
                let d = Download {
                    bytes: bytes.min(total),
                    total,
                    speed,
                };
                self.download = Some(d);
                format!("{} · {} %", kind.name(), d.percent())
            }
        };
    }
    // A slow service-card refresh must never supersede a newer verified
    // installation or an online scan. Keep just one version per component.
    pub fn invalidate_local(&mut self) {
        self.read_id = self.read_id.wrapping_add(1);
        self.when = None;
        self.reading = false;
    }
    pub fn invalidate_profile(&mut self) {
        self.invalidate_local();
        self.scan_id = self.scan_id.wrapping_add(1);
        self.checked = false;
        self.startup_scan = false;
        self.offer = None;
        self.checking = false;
        self.data = Default::default();
        self.close_picker();
        self.cancel_confirmation();
        self.batch = None;
        self.dns.clear();
        self.download = None;
        self.applying = false;
        self.note.clear();
        self.failed = false;
    }
    pub fn receive_local(
        &mut self,
        seq: u64,
        dns: String,
        v: [Option<String>; 3],
    ) -> Option<[bool; 3]> {
        if seq != self.read_id {
            return None;
        }
        self.reading = false;
        self.dns = dns;
        if self.checking || self.stop.is_some() {
            return None;
        }
        self.when = Some(Instant::now());
        let installed = v.each_ref().map(Option::is_some);
        for (k, current) in [Package::Z1, Package::Z2, Package::Tg].into_iter().zip(v) {
            self.data[k as usize].installed = current;
        }
        Some(installed)
    }
    pub fn finish_startup_scan(&mut self) {
        if !std::mem::take(&mut self.startup_scan) {
            return;
        }
        let app = &self.data[Package::App as usize];
        self.offer = app.latest.clone().filter(|r| {
            r.kind == Package::App
                && app.error.is_none()
                && app.available()
                && !app.pinned
                && self.staged.is_none()
                && updates::newer(&r.version, updates::VERSION)
        });
    }
    pub fn available_count(&self) -> usize {
        self.data
            .iter()
            .filter(|s| s.available() && !s.pinned)
            .count()
    }
    pub fn summary(&self) -> String {
        if self.checking {
            return "Проверяю версии…".into();
        }
        if self.stop.is_some() {
            return self.note.clone();
        }
        if !self.checked {
            return "Nespamfix, Zapret и TgWsProxy".into();
        }
        let count = self.available_count();
        if count > 0 {
            format!("Доступно обновлений · {count}")
        } else if self.data.iter().any(|s| s.error.is_some()) {
            "Проверка завершена с ошибками".into()
        } else if self.data.iter().any(|s| s.pinned && s.available()) {
            "Есть закреплённые версии".into()
        } else if self.data[0].latest.is_none() {
            "Компоненты актуальны".into()
        } else {
            "Всё обновлено".into()
        }
    }
}
pub(crate) struct GroupSelection {
    pub rows: [Package; 2],
    pub selected: [bool; 2],
    pub preserve: bool,
    pub pending: Vec<updates::Release>,
}
impl GroupSelection {
    pub fn candidate<'a>(s: &'a UpdatePanel, k: Package) -> Option<&'a updates::Release> {
        let row = &s.data[k as usize];
        let current = row.installed.as_ref()?;
        row.latest
            .as_ref()
            .filter(|r| !row.pinned && !updates::newer(current, &r.version))
    }
    pub fn targets(&self, s: &UpdatePanel) -> Vec<updates::Release> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(i, _)| self.selected[*i])
            .filter_map(|(_, &k)| Self::candidate(s, k).cloned())
            .collect()
    }
}
#[cfg(test)]
mod local_version_tests {
    use super::*;
    #[test]
    fn progress_is_scoped_to_the_active_operation_and_cannot_undo_cancel() {
        let mut s = UpdatePanel::default();
        let event = || updates::Progress::Transfer {
            kind: Package::Z2,
            bytes: 15,
            total: 25,
            speed: 1.75,
        };
        let flag = Arc::new(AtomicBool::new(false));
        s.receive_progress(event());
        assert!(s.download.is_none());
        s.begin(flag.clone(), "Старт");
        s.receive_progress(event());
        assert_eq!(s.download.unwrap().percent(), 60);
        assert!(s.note.contains("Zapret 2"));
        s.receive_progress("Повтор…".into());
        assert!(s.download.is_none());
        s.receive_progress(event());
        s.cancel();
        s.receive_progress("Проверяю…".into());
        s.receive_progress(event());
        assert_eq!(s.note, "Отменяю операцию…");
        assert!(s.download.is_none() && flag.load(Ordering::Acquire));
        s.finish();
        let second = Arc::new(AtomicBool::new(false));
        s.begin(second.clone(), "Старт");
        s.receive_progress(updates::Progress::Transfer {
            kind: Package::App,
            bytes: 125,
            total: 100,
            speed: 0.,
        });
        assert_eq!(s.download.unwrap().percent(), 100);
        s.receive_progress(updates::Progress::Applying);
        assert!(s.download.is_none() && s.applying);
        s.cancel();
        assert!(!second.load(Ordering::Acquire));
        s.finish();
        assert!(!s.applying && s.stop.is_none());
    }
    #[test]
    fn old_service_response_cannot_restore_an_old_version_or_dns() {
        let mut state = UpdatePanel::default();
        state.reading = true;
        let old = state.read_id;
        state.invalidate_local();
        let new = state.read_id;
        state.reading = true;
        assert!(
            state
                .receive_local(old, "old".into(), [None, None, None])
                .is_none()
        );
        assert!(state.reading);
        let installed = state.receive_local(
            new,
            "now".into(),
            [Some("1.10.4".into()), None, Some("1.12.0".into())],
        );
        assert_eq!(installed, Some([true, false, true]));
        assert!(
            state
                .receive_local(old, "old".into(), [None, None, None])
                .is_none()
        );
        assert_eq!(state.dns, "now");
        assert_eq!(
            state.data[Package::Z1 as usize].installed.as_deref(),
            Some("1.10.4")
        );
        assert_eq!(
            state.data[Package::Tg as usize].installed.as_deref(),
            Some("1.12.0")
        );
        let scan = state.scan_id;
        state.invalidate_profile();
        assert_ne!(state.scan_id, scan);
        assert!(state.data.iter().all(|d| d.installed.is_none()));
        assert!(
            state
                .receive_local(new, "old".into(), [None, None, None])
                .is_none()
        );
    }
    #[test]
    fn local_versions_do_not_interleave_with_an_install_or_scan() {
        let mut s = UpdatePanel::default();
        s.data[Package::Tg as usize].installed = Some("1.12.0".into());
        s.checking = true;
        assert!(
            s.receive_local(s.read_id, "ok".into(), [None, None, None])
                .is_none()
        );
        s.checking = false;
        s.stop = Some(Arc::new(AtomicBool::new(false)));
        assert!(
            s.receive_local(s.read_id, "ok".into(), [None, None, None])
                .is_none()
        );
        assert_eq!(
            s.data[Package::Tg as usize].installed.as_deref(),
            Some("1.12.0")
        );
        assert!(s.when.is_none());
    }
}
