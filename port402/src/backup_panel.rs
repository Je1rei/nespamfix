//! The history list and its asynchronously computed comparison have separate lifetimes.
use crate::profile;
#[derive(Default)]
pub(crate) struct BackupPanel {
    pub items: Vec<profile::Entry>,
    pub preview: Option<(profile::Entry, profile::Preview)>,
    pub pending: Option<profile::Entry>,
    pub restart: Option<(String, crate::updates::services::Restart)>,
    pub busy: bool,
    pub note: String,
    pub steps: Vec<String>,
    pub expanded: bool,
    pub list_epoch: u64,
    preview_epoch: u64,
    comparing: bool,
    initial: bool,
}
impl BackupPanel {
    pub fn start_initial(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.initial = true;
        self.busy = true;
        true
    }
    pub fn initializing(&self) -> bool {
        self.initial
    }
    pub fn finish_initial(&mut self) -> bool {
        if !self.initial {
            return false;
        }
        self.initial = false;
        self.busy = false;
        true
    }
    // The automatic snapshot starts behind an already visible home screen.
    // Allow navigation only. Don't queue a press that could run a service,
    // modify settings, or be replayed after its window has lost focus.
    pub fn blocks_click(&self, action: &str) -> bool {
        if !self.busy || matches!(action, "close" | "min" | "back") {
            return false;
        }
        !self.initial
            || !matches!(
                action,
                "services"
                    | "OpenServices"
                    | "home"
                    | "settings"
                    | "OpenSettings"
                    | "faq"
                    | "diag"
                    | "mods"
                    | "open-log"
                    | "log"
                    | "OpenLog"
                    | "vpn"
                    | "tg"
                    | "zapret"
            )
    }
    pub fn start_preview(&mut self) -> u64 {
        self.preview_epoch = self.preview_epoch.wrapping_add(1);
        self.comparing = true;
        self.busy = true;
        self.note = "Сравниваю с текущими данными…".into();
        self.preview_epoch
    }
    pub fn finish_preview(&mut self, epoch: u64) -> bool {
        if self.comparing && self.preview_epoch == epoch {
            self.comparing = false;
            self.busy = false;
            true
        } else {
            false
        }
    }
    pub fn cancel_preview(&mut self) {
        if self.comparing {
            self.comparing = false;
            self.busy = false;
            self.note.clear();
            self.preview_epoch = self.preview_epoch.wrapping_add(1);
        }
    }
}
#[cfg(test)]
#[test]
fn canceling_a_comparison_retires_only_the_active_read() {
    let mut b = BackupPanel {
        busy: true,
        ..Default::default()
    };
    b.cancel_preview();
    assert!(b.busy);
    b.busy = false;
    let late = b.start_preview();
    b.cancel_preview();
    assert!(!b.busy && !b.comparing && b.note.is_empty());
    let latest = b.start_preview();
    assert!(!b.finish_preview(late));
    assert!(b.comparing && b.busy);
    assert!(b.finish_preview(latest));
    assert!(!b.finish_preview(latest));
    assert!(!b.comparing && !b.busy);
}

#[cfg(test)]
#[test]
fn first_snapshot_allows_navigation_but_keeps_writes_locked() {
    let mut panel = BackupPanel::default();
    assert!(panel.start_initial());
    assert!(!panel.start_initial());
    panel.cancel_preview();
    assert!(panel.busy && panel.initializing());
    for name in [
        "services",
        "OpenServices",
        "home",
        "settings",
        "OpenSettings",
        "faq",
        "diag",
        "mods",
        "open-log",
        "log",
        "OpenLog",
        "vpn",
        "tg",
        "zapret",
        "back",
        "close",
        "min",
    ] {
        assert!(!panel.blocks_click(name), "{name}");
    }
    for name in [
        "service-run",
        "runtg",
        "update-batch",
        "backup-create",
        "backup-restore-accepted",
        "set-pref:mtu",
        "flag:light",
        "clear",
        "unknown",
    ] {
        assert!(panel.blocks_click(name), "{name}");
    }
    assert!(panel.finish_initial());
    assert!(!panel.busy && !panel.initializing() && !panel.blocks_click("service-run"));
}

#[cfg(test)]
#[test]
fn initial_completion_cannot_unlock_a_later_manual_operation() {
    let mut panel = BackupPanel::default();
    assert!(panel.start_initial());
    assert!(panel.finish_initial());
    let preview = panel.start_preview();
    assert!(!panel.start_initial() && !panel.finish_initial());
    assert!(panel.busy && panel.blocks_click("services"));
    assert!(panel.finish_preview(preview));
    panel.busy = true;
    assert!(!panel.finish_initial());
    for name in [
        "services",
        "settings",
        "OpenServices",
        "mods",
        "vpn",
        "open-log",
    ] {
        assert!(panel.blocks_click(name), "{name}");
    }
    assert!(panel.busy && !panel.blocks_click("back"));
}
