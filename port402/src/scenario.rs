//! The local service scenario. No command lines, registry actions,
//! shell verbs, or ownership inferred from another program's file name.
use crate::processes::local_image;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Start {
    Site(String),
    Program(String),
    Telegram,
    Vpn,
    Zapret,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Stop {
    Close(Watch),
    Zapret,
    Telegram,
    Vpn,
    Program(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Watch {
    Discord,
    Telegram,
    Path(String),
}
#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Scenario {
    pub start: Vec<Start>,
    pub stop: Vec<Stop>,
    pub watch: Vec<Watch>,
}
pub const MAX: usize = 10;
#[path = "scenario_apps.rs"]
pub(crate) mod apps;

/// Shared is the original Classic-compatible plan. The three component
/// plans never inherit its stop steps or its local application approvals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
    #[default]
    Shared,
    Vpn,
    Zapret,
    Telegram,
}
impl Channel {
    pub const ALL: [Self; 4] = [Self::Vpn, Self::Zapret, Self::Telegram, Self::Shared];
    pub fn label(self) -> &'static str {
        match self {
            Self::Vpn => "VPN",
            Self::Zapret => "Zapret",
            Self::Telegram => "TgWsProxy",
            Self::Shared => "Вместе",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Vpn => "vpn",
            Self::Zapret => "zapret",
            Self::Telegram => "telegram",
            Self::Shared => "shared",
        }
    }
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap()
    }
    pub fn value(self, conf: &serde_json::Value) -> &serde_json::Value {
        if self == Self::Shared { &conf["buttonScenario"] } else { &conf["serviceScenarios"][self.key()] }
    }
    pub fn plan(self, conf: &serde_json::Value) -> Scenario {
        let mut plan=Scenario::load(self.value(conf));
        plan.start.retain(|step|self.accepts_start(step));
        plan.stop.retain(|step|self.accepts_stop(step));
        plan
    }
    pub fn write(self, conf: &mut serde_json::Value, plan: &Scenario) -> Result<(), String> {
        let v = serde_json::to_value(plan).map_err(|_| "Не удалось записать сценарий")?;
        if self == Self::Shared {
            conf["buttonScenario"] = v;
        } else {
            if !conf["serviceScenarios"].is_null() && !conf["serviceScenarios"].is_object() {
                return Err("Не удалось прочитать сценарии компонентов".into());
            }
            conf["serviceScenarios"][self.key()] = v;
        }
        Ok(())
    }
    pub fn accepts_stop(self, step: &Stop) -> bool {
        !matches!((self, step), (Self::Vpn, Stop::Vpn) | (Self::Zapret, Stop::Zapret)
            | (Self::Telegram, Stop::Telegram))
    }
    pub fn accepts_start(self, step: &Start) -> bool {
        !matches!((self, step), (Self::Telegram, Start::Telegram)
            | (Self::Vpn|Self::Shared,Start::Vpn)
            | (Self::Zapret|Self::Shared,Start::Zapret))
    }
}

#[path = "scenario_approval.rs"]
pub(crate) mod approval;
#[path = "scenario_shell.rs"]
pub(crate) mod shell;
#[cfg(not(test))]
pub(crate) use shell::{open, pick};
pub fn site(text: &str) -> Result<String, String> {
    let s = text.trim().trim_matches('"');
    let fail = "Введите адрес без пробелов, например web.telegram.org";
    if s.is_empty()
        || s.len() > 512
        || s.chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '"')
        || s.starts_with('/')
    {
        return Err(fail.into());
    }
    let full = if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    };
    let parsed = url::Url::parse(&full).map_err(|_| fail)?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed
            .host_str()
            .is_some_and(|h| h.contains('.') && !h.starts_with('.'))
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.as_str().len() > 512
    {
        return Err(fail.into());
    }
    Ok(parsed.to_string())
}
fn ordinary_chain(file: &Path) -> Result<(), String> {
    crate::assets::ordinary(file, false)?;
    for folder in file
        .ancestors()
        .skip(1)
        .take_while(|p| p.parent().is_some())
    {
        crate::assets::ordinary(folder, true)?;
    }
    Ok(())
}
pub fn program(text: &str) -> Result<&str, String> {
    if text.len() > 512 || text.chars().any(char::is_control) || local_image(text).is_none() {
        return Err("Выберите локальный файл .exe без аргументов".into());
    }
    ordinary_chain(Path::new(text))?;
    Ok(text)
}
impl Watch {
    pub fn file(&self) -> &str {
        match self {
            Self::Discord => "Discord.exe",
            Self::Telegram => "Telegram.exe",
            Self::Path(p) => local_image(p).unwrap_or(""),
        }
    }
    pub fn matches(&self, path: &str) -> bool {
        match self {
            Self::Path(text) => text.to_lowercase() == path.to_lowercase(),
            _ => local_image(path).is_some_and(|s| s.eq_ignore_ascii_case(self.file())),
        }
    }
}
impl Scenario {
    pub fn load(v: &serde_json::Value) -> Self {
        let mut plan: Self = serde_json::from_value(v.clone()).unwrap_or_default();
        plan.start.truncate(MAX);
        plan.stop.truncate(MAX);
        plan.watch.truncate(MAX);
        plan.start.retain(|a| match a {
            Start::Site(s) => site(s).is_ok(),
            Start::Program(s) => s.len() <= 512 && local_image(s).is_some(),
            Start::Telegram|Start::Vpn|Start::Zapret => true,
        });
        plan.watch
            .retain(|a| !a.file().is_empty() && !matches!(a,Watch::Path(p) if p.len()>512));
        plan.stop.retain(|a| match a {
            Stop::Program(s) => plan.start.contains(&Start::Program(s.clone())),
            Stop::Close(w) => !w.file().is_empty() && !matches!(w,Watch::Path(p) if p.len()>512),
            _ => true,
        });
        plan
    }
    pub fn selected(&self, which: Stop) -> bool {
        if self.stop.is_empty() {
            !matches!(which, Stop::Program(_))
        } else {
            self.stop.contains(&which)
        }
    }
    pub fn remove(&mut self, section: usize, index: usize) {
        match section {
            0 if index < self.start.len() => {
                if let Start::Program(s) = self.start.remove(index) {
                    self.stop
                        .retain(|step| !matches!(step,Stop::Program(path) if path==&s));
                }
            }
            1 if index < self.stop.len() => {
                self.stop.remove(index);
            }
            2 if index < self.watch.len() => {
                self.watch.remove(index);
            }
            _ => {}
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    pub zap: bool,
    pub tg: bool,
    pub vpn: bool,
}
impl Targets {
    pub fn any(self) -> bool {
        self.zap || self.tg || self.vpn
    }
    /// Only the portable local proxy can run as a standard user. It never
    /// reads or edits WFP filters or the system routing table.
    pub fn can_trigger(self, guard: Option<bool>) -> bool {
        self.any() && (guard == Some(false) || guard.is_none() && self.tg && !self.zap && !self.vpn)
    }
    pub fn reached(self, live: Self) -> bool {
        (!self.zap || live.zap) && (!self.tg || live.tg) && (!self.vpn || live.vpn)
    }
    pub fn remaining(self, done: Self) -> Self {
        Self {
            zap: self.zap && !done.zap,
            tg: self.tg && !done.tg,
            vpn: self.vpn && !done.vpn,
        }
    }
}
/// Service panel and tray operations act on the two services as a group.
/// Windows logon preferences are not a request to change a live tunnel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub zap: bool,
    pub tg: bool,
}
impl Group {
    pub fn any(self) -> bool {
        self.zap || self.tg
    }
    pub fn missing(self, running: Self) -> Self {
        Self {
            zap: self.zap && !running.zap,
            tg: self.tg && !running.tg,
        }
    }
    pub fn connected(self, running: Self) -> bool {
        self.any() && !self.missing(running).any()
    }
    pub fn stop(self, scenario: &Scenario, restarting: bool) -> Self {
        Self {
            zap: self.zap && (restarting || scenario.selected(Stop::Zapret)),
            tg: self.tg && (restarting || scenario.selected(Stop::Telegram)),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainAction {
    Connect(Group),
    Stop,
    Vpn,
    Settings,
}
pub fn main_action(enabled: Group, running: Group, vpn_only: bool) -> MainAction {
    if enabled.connected(running) {
        MainAction::Stop
    } else if enabled.any() {
        MainAction::Connect(enabled.missing(running))
    } else if running.any() {
        MainAction::Stop
    } else if vpn_only {
        MainAction::Vpn
    } else {
        MainAction::Settings
    }
}
/// Stop and restart must not act on a successor that reused a previous slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InstanceIds {
    pub zap: Option<u32>,
    pub tg: Option<u32>,
}
impl InstanceIds {
    pub fn group(self) -> Group {
        Group {
            zap: self.zap.is_some(),
            tg: self.tg.is_some(),
        }
    }
    pub fn still_same(self, selected: Group, now: Self) -> bool {
        (!selected.zap || self.zap.is_some() && self.zap == now.zap)
            && (!selected.tg || self.tg.is_some() && self.tg == now.tg)
    }
    pub fn just_started(self, requested: Targets, now: Self) -> Self {
        Self {
            zap: now.zap.filter(|_| requested.zap && self.zap.is_none()),
            tg: now.tg.filter(|_| requested.tg && self.tg.is_none()),
        }
    }
    pub fn stopped(self, selected: Group, now: Self) -> bool {
        (!selected.zap || now.zap.is_none()) && (!selected.tg || now.tg.is_none())
    }
}
/// One highlight for both input methods. A delayed leave from an old row
/// must not erase the selection made by the keyboard or by a newer row.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuFocus {
    #[default]
    None,
    Mouse(usize),
    Keyboard(usize),
}
impl MenuFocus {
    pub fn index(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Mouse(i) | Self::Keyboard(i) => Some(i),
        }
    }
    pub fn pointer(&mut self, i: usize, over: bool) -> bool {
        let old = *self;
        if over {
            *self = Self::Mouse(i);
        } else if old == Self::Mouse(i) {
            *self = Self::None;
        }
        old != *self
    }
    pub fn step(self, forward: bool, count: usize, enabled: impl Fn(usize) -> bool) -> Self {
        if count == 0 {
            return Self::None;
        }
        let idx = self.index().unwrap_or(if forward { count - 1 } else { 0 });
        for distance in 1..=count {
            let i = if forward {
                (idx + distance) % count
            } else {
                (idx + count - distance) % count
            };
            if enabled(i) {
                return Self::Keyboard(i);
            }
        }
        Self::None
    }
}

pub fn menu_origin(p: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    (
        p.0.clamp(8., (window.0 - 284.).max(8.)),
        p.1.clamp(8., (window.1 - 292.).max(8.)),
    )
}
#[derive(Default)]
pub struct Edges {
    seen: Option<Vec<bool>>,
}
impl Edges {
    // Do not launch on startup, after editing the watched list, or because
    // the snapshot failed. A second instance is still the same open app.
    pub fn rising(&mut self, now: Option<Vec<bool>>) -> Vec<usize> {
        let last = std::mem::replace(&mut self.seen, now);
        match (last, &self.seen) {
            (Some(old), Some(cur)) if old.len() == cur.len() => old.iter().zip(cur)
                .enumerate().filter_map(|(i, (x, y))| (!*x && *y).then_some(i)).collect(),
            _ => Vec::new(),
        }
    }
    #[cfg(test)]
    pub fn update(&mut self, now: Option<Vec<bool>>) -> bool {
        !self.rising(now).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_menu_keeps_one_highlight_across_pointer_and_keyboard() {
        let enabled = |i| i == 1 || i == 4 || i == 6;
        let mut focus = MenuFocus::None;
        assert_eq!(focus.index(), None);
        assert_eq!(focus.step(false, 8, enabled).index(), Some(6));
        focus = focus.step(true, 8, enabled);
        assert_eq!(focus.index(), Some(1));
        assert!(focus.pointer(4, true));
        assert!(!focus.pointer(4, true));
        assert_eq!(focus.index(), Some(4));
        focus = focus.step(true, 8, enabled);
        assert!(!focus.pointer(4, false));
        assert_eq!(focus.index(), Some(6));
        focus = focus.step(true, 8, enabled);
        assert_eq!(focus.index(), Some(1));
        assert!(focus.pointer(6, true));
        assert!(focus.pointer(1, true));
        assert!(!focus.pointer(6, false));
        assert!(focus.pointer(1, false));
        assert_eq!(focus.index(), None);
        assert_eq!(focus.step(true, 8, |_| false).index(), None);
        assert_eq!(focus.step(false, 0, |_| true).index(), None);
    }
    #[test]
    #[ignore = "guest-only short-lived marker for the service scenario"]
    fn watched_program() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        assert_eq!(std::env::var("RUST404_TRIGGER").as_deref(), Ok("lab-only"));
        std::thread::sleep(std::time::Duration::from_secs(10));
    }
    #[test]
    fn retired_socks_rules_are_ignored_and_shared_stays_independent() {
        let settings = serde_json::json!({
            "serviceScenarios":{"socks":{"start":["Telegram"],"stop":["Zapret"],"watch":["Discord"]}}
        });
        assert_eq!(Channel::ALL, [Channel::Vpn,Channel::Zapret,Channel::Telegram,Channel::Shared]);
        for channel in Channel::ALL {
            assert_eq!(channel.plan(&settings),Scenario::default());
        }
    }
    #[test]
    fn service_plans_survive_roundtrip_and_do_not_inherit_other_stops() {
        let old = serde_json::json!({"start":["Telegram"],"stop":["Vpn"],"watch":["Discord"]});
        let mut settings = serde_json::json!({"buttonScenario":old});
        let mut plan = Channel::Vpn.plan(&settings);
        assert!(plan.stop.is_empty() && plan.start.is_empty() && plan.watch.is_empty());
        plan.start.push(Start::Site("https://example.org/".into()));
        plan.stop.push(Stop::Telegram);
        plan.watch.push(Watch::Discord);
        Channel::Vpn.write(&mut settings, &plan).unwrap();
        let copy = serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        assert_eq!(Channel::Vpn.plan(&copy), plan);
        assert_eq!(Channel::Zapret.plan(&copy), Scenario::default());
        assert_eq!(Channel::Telegram.plan(&copy), Scenario::default());
        assert_eq!(copy["buttonScenario"], old);
        assert!(!Channel::Vpn.accepts_stop(&Stop::Vpn));
        assert!(!Channel::Zapret.accepts_stop(&Stop::Zapret));
        assert!(!Channel::Telegram.accepts_start(&Start::Telegram));
        assert!(Channel::Telegram.accepts_start(&Start::Vpn));
        assert!(Channel::Vpn.accepts_start(&Start::Zapret));
    }
    #[test]
    fn rising_edges_identify_only_the_apps_just_opened() {
        let mut edges = Edges::default();
        assert!(edges.rising(Some(vec![true,false,false])).is_empty());
        assert_eq!(edges.rising(Some(vec![true,true,true])), [1,2]);
        assert!(edges.rising(Some(vec![true,true,true])).is_empty());
        assert!(edges.rising(None).is_empty());
        assert!(edges.rising(Some(vec![true,true,true])).is_empty());
    }
    #[test]
    fn no_command_or_credentials_in_site() {
        for value in [
            "javascript:alert(1)",
            "file:///c:/test.exe",
            r"https://one.example\@host",
            "https://u:pw@example.org",
            "ftp://example.org",
            "http://localhost",
            "chrome://settings",
            "https://one",
            "web. telegram.org",
            "https://foo:secret@example.org",
            "https://foo\n.example",
        ] {
            assert!(site(value).is_err(), "{value}")
        }
        assert_eq!(site("https://example.org").unwrap(), "https://example.org/");
        assert_eq!(
            site("  \"web.telegram.org\" ").unwrap(),
            "https://web.telegram.org/"
        );
        assert_eq!(
            site("http://example.org:8080/a").unwrap(),
            "http://example.org:8080/a"
        );
        assert_eq!(
            site("example.org/x?a=2").unwrap(),
            "https://example.org/x?a=2"
        );
    }
    #[test]
    fn watch_only_after_a_new_launch() {
        let mut edges = Edges::default();
        for (now, fire) in [
            (Some(vec![true, false]), false),
            (Some(vec![true, true]), true),
            (Some(vec![true, true]), false),
            (Some(vec![false, true]), false),
            (None, false),
            (Some(vec![true, true]), false),
        ] {
            assert_eq!(edges.update(now), fire)
        }
        let custom = Watch::Path(r"C:\Games\Player.exe".into());
        assert!(custom.matches(r"c:\games\PLAYER.EXE"));
        assert!(!custom.matches(r"C:\Else\Player.exe"));
        assert!(!Watch::Discord.matches(r"C:\Apps\DiscordHelper.exe"));
    }
    #[test]
    fn stop_only_selected_components_and_drop_dangling_programs() {
        let mut s = Scenario::default();
        assert!(s.selected(Stop::Vpn) && s.selected(Stop::Telegram));
        s.stop.push(Stop::Telegram);
        assert!(s.selected(Stop::Telegram) && !s.selected(Stop::Vpn) && !s.selected(Stop::Zapret));
        let p = r"C:\Example\App.exe".to_string();
        s.start.push(Start::Program(p.clone()));
        s.stop.push(Stop::Program(p));
        s.remove(0, 0);
        assert_eq!(s.stop, vec![Stop::Telegram]);
        let bad = serde_json::json!({"start":[{"Site":"file:///x"},{"Program":"relative.exe"}]});
        assert!(Scenario::load(&bad).start.is_empty());
    }
    #[test]
    fn unknown_guard_never_permits_automatic_tunnel_or_filter() {
        let tg = Targets {
            tg: true,
            ..Default::default()
        };
        assert!(tg.can_trigger(None));
        assert!(!tg.can_trigger(Some(true)));
        for mixed in [Targets { vpn: true, ..tg }, Targets { zap: true, ..tg }] {
            assert!(!mixed.can_trigger(None));
            assert!(!mixed.can_trigger(Some(true)));
            assert!(mixed.can_trigger(Some(false)));
        }
        assert!(!Targets::default().can_trigger(None));
    }
    #[test]
    fn service_launch_finishes_partial_starts_and_never_uses_vpn_logon_as_a_service() {
        let none = Group::default();
        for zap in [false, true] {
            for tg in [false, true] {
                let enabled = Group { zap, tg };
                for x in [false, true] {
                    for y in [false, true] {
                        let running = Group { zap: x, tg: y };
                        let a = main_action(enabled, running, true);
                        if enabled.any() && (zap && !x || tg && !y) {
                            assert_eq!(
                                a,
                                MainAction::Connect(Group {
                                    zap: zap && !x,
                                    tg: tg && !y
                                })
                            );
                        } else if running.any() {
                            assert_eq!(a, MainAction::Stop)
                        } else {
                            assert_eq!(a, MainAction::Vpn)
                        }
                    }
                }
            }
        }
        assert_eq!(main_action(none, none, false), MainAction::Settings);
    }

    #[test]
    fn cancelling_partial_start_never_stops_the_original_service() {
        let before = InstanceIds {
            zap: Some(10),
            tg: None,
        };
        let now = InstanceIds {
            zap: Some(10),
            tg: Some(25),
        };
        let requested = Targets {
            zap: false,
            tg: true,
            vpn: false,
        };
        assert_eq!(
            before.just_started(requested, now),
            InstanceIds {
                zap: None,
                tg: Some(25)
            }
        );
        assert_eq!(
            before.just_started(requested, before),
            InstanceIds::default()
        );
        let required = Targets {
            zap: true,
            ..requested
        };
        let lost = Targets {
            zap: false,
            tg: true,
            vpn: false,
        };
        assert!(requested.reached(lost));
        assert!(!required.reached(lost));
    }
    #[test]
    fn group_restart_ignores_stop_scheme_but_refuses_a_replaced_pid() {
        let ids = InstanceIds {
            zap: Some(21),
            tg: Some(42),
        };
        let other = InstanceIds {
            zap: Some(21),
            tg: Some(43),
        };
        let scheme = Scenario {
            stop: vec![Stop::Telegram],
            ..Default::default()
        };
        let stop = ids.group().stop(&scheme, false);
        assert_eq!(
            stop,
            Group {
                zap: false,
                tg: true
            }
        );
        assert_eq!(ids.group().stop(&scheme, true), ids.group());
        assert!(ids.still_same(stop, ids));
        assert!(!ids.still_same(stop, other));
        assert!(!ids.stopped(stop, other));
        assert!(ids.stopped(
            stop,
            InstanceIds {
                zap: Some(21),
                tg: None
            }
        ));
        assert_eq!(menu_origin((860., 675.), (880., 680.)), (596., 388.));
        assert_eq!(menu_origin((-20., 0.), (880., 680.)), (8., 8.));
    }

    #[test]
    fn partial_start_is_never_success() {
        let all = Targets {
            zap: true,
            tg: true,
            vpn: true,
        };
        let tg = Targets {
            tg: true,
            ..Default::default()
        };
        assert!(!all.reached(tg));
        assert!(all.reached(all));
        assert_eq!(
            all.remaining(tg),
            Targets {
                zap: true,
                tg: false,
                vpn: true
            }
        );
    }
}
