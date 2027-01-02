//! Shared representation and validation for the UI, snapshots and VPN starts.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Default, Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Mode {
    #[default]
    All,
    ExceptSelected,
    OnlySelected,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Plan {
    pub mode: Mode,
    pub applications: Vec<String>,
    pub protected_paths: Vec<String>,
    /// Learned only from this session's process tree. Never trust a profile
    /// value to claim independent executables as inherited processes.
    #[serde(skip)]
    pub(crate) learned: Vec<String>,
    pub alternate_applications: Vec<String>,
    pub direct_selected: bool,
    pub kill_switch: bool,
    pub sniff_domains: bool,
    pub low_mtu: bool,
    pub google_dns: bool,
    pub direct: Vec<String>,
    pub proxy: Vec<String>,
    pub block: Vec<String>,
}
impl Default for Plan {
    fn default() -> Self {
        Self {
            mode: Mode::All,
            applications: vec![],
            protected_paths: vec![],
            learned: vec![],
            alternate_applications: vec![],
            direct_selected: false,
            kill_switch: true,
            sniff_domains: true,
            low_mtu: false,
            google_dns: false,
            direct: vec![],
            proxy: vec![],
            block: vec![],
        }
    }
}
pub fn app_name(name: &str) -> bool {
    name.to_ascii_lowercase()
        .strip_suffix(".exe")
        .is_some_and(|s| {
            !s.trim_matches([' ', '.']).is_empty()
                && s.trim() == s
                && (1..=120).contains(&s.chars().count())
                && s.chars()
                    .all(|c| c.is_alphanumeric() || " _().+-".contains(c))
        })
}
impl Plan {
    /// Only UI rendering may use this empty template. A connection always
    /// uses connection_plan(), and cannot infer a mode from a missing field.
    pub fn initial() -> Self {
        Self {
            mode: Mode::OnlySelected,
            ..Self::default()
        }
    }
    pub fn from_settings(settings: &Value) -> Self {
        Self::read_settings(settings).unwrap_or_else(|_| Self::initial())
    }
    pub fn read_settings(settings: &Value) -> Result<Self, &'static str> {
        const INVALID: &str = "Проверьте режим и приложения в настройках туннеля";
        let routing = &settings["routing"];
        if !routing["mode"].is_string() {
            return Err(INVALID);
        }
        let plan: Self = serde_json::from_value(routing.clone()).map_err(|_| INVALID)?;
        // An omitted exclusion list would otherwise promote a previously
        // split connection to a system-wide tunnel. An explicit [] is valid.
        if plan.mode == Mode::ExceptSelected && routing.get("applications").is_none() {
            return Err(INVALID);
        }
        if plan.mode != Mode::All
            && (plan.applications.iter().any(|a| !app_name(a))
                || plan.applications.join(";").len() > 22000)
        {
            return Err(INVALID);
        }
        Ok(plan)
    }
    pub fn connection_plan(settings: &Value) -> Result<Self, &'static str> {
        let p = Self::read_settings(settings)?;
        if p.mode == Mode::OnlySelected && p.applications.is_empty() {
            return Err("Выберите хотя бы одно приложение");
        }
        Ok(p)
    }
    pub fn select(&mut self, mode: Mode) {
        if mode != Mode::All {
            let was_direct = self.mode == Mode::ExceptSelected
                || (self.mode == Mode::All && self.direct_selected);
            self.direct_selected = mode == Mode::ExceptSelected;
            if self.direct_selected != was_direct {
                std::mem::swap(&mut self.applications, &mut self.alternate_applications);
            }
        } else if self.mode != Mode::All {
            self.direct_selected = self.mode == Mode::ExceptSelected;
        }
        self.mode = mode;
    }
    pub fn protect_selected(&mut self) {
        self.select(Mode::OnlySelected);
        self.kill_switch = true;
    }
    pub fn guarded(&self) -> bool {
        self.mode == Mode::OnlySelected && self.kill_switch
    }
    pub fn relay(&self) -> bool {
        (self.mode == Mode::OnlySelected && !self.kill_switch)
            || (self.mode == Mode::ExceptSelected && !self.applications.is_empty())
    }
    pub(crate) fn names(&self) -> Vec<String> {
        let mut v = vec![];
        for name in self.applications.iter().filter(|n| app_name(n)) {
            for n in [
                name.clone(),
                name.to_lowercase(),
                name.to_uppercase().replace(".EXE", ".exe"),
            ] {
                if !v.contains(&n) {
                    v.push(n)
                }
            }
        }
        v
    }
}

// Files written by earlier Rust builds and imports from the WPF client
// can carry the retired layout. Normalize after parsing, never on disk read.
// Keep the original bytes intact for backup fingerprints and stale-write checks.
pub(crate) fn normalize_home(settings: &mut Value) {
    if let Some(fields) = settings.as_object_mut() {
        for key in ["classicHomeLayout", "homeBackground", "hideGlobe"] {
            fields.remove(key);
        }
    }
}

/// A missing file starts setup. Malformed or unreadable files are never
/// treated as a fresh profile or replaced by unrelated preference writes.
pub fn decode_settings(bytes: std::io::Result<Vec<u8>>) -> Result<Option<Value>, &'static str> {
    const DAMAGED: &str =
        "Не удалось прочитать настройки. Запуск VPN и запись настроек приостановлены";
    match bytes {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(DAMAGED),
        Ok(data) => serde_json::from_slice::<Value>(&data)
            .ok()
            .filter(Value::is_object)
            .map(|mut settings| {
                normalize_home(&mut settings);
                Some(settings)
            })
            .ok_or(DAMAGED),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn old_home_preferences_do_not_change_the_map_or_security_settings() {
        for enabled in [true, false] {
            for background in [json!(2), json!("Knot"), json!(null)] {
                let mut expected = json!({
                    "glassBackground":"wallpaper","glassDensity":"dense","light":true,
                    "pinX":123.5,"pinY":55.25,"cityLabel":"Прага",
                    "routing": Plan::initial(), "enableVpn":false,
                    "buttonScenario":{"start":[]},"fullMode":true,
                    "opaque":{"homeBackground":"keep nested value"}
                });
                let mut legacy = expected.clone();
                legacy["classicHomeLayout"] = json!(enabled);
                legacy["homeBackground"] = background;
                legacy["hideGlobe"] = json!(true);
                let bytes = serde_json::to_vec(&legacy).unwrap();
                let decoded = decode_settings(Ok(bytes.clone())).unwrap().unwrap();
                assert_eq!(decoded, expected);
                assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), legacy);
                normalize_home(&mut expected);
                assert_eq!(expected, decoded);
                assert!(Plan::read_settings(&decoded).unwrap().guarded());
            }
        }
    }
    #[test]
    fn new_and_unreadable_profiles_are_distinct() {
        use std::io::ErrorKind::*;
        assert_eq!(decode_settings(Err(NotFound.into())), Ok(None));
        assert!(decode_settings(Err(PermissionDenied.into())).is_err());
        for v in [
            b"null".to_vec(),
            b"[".to_vec(),
            b"0".to_vec(),
            b"[]".to_vec(),
        ] {
            assert!(decode_settings(Ok(v)).is_err())
        }
        let init = Plan::initial();
        assert!(init.guarded());
        assert!(!init.relay());
        assert!(Plan::connection_plan(&json!({"routing":init})).is_err());
    }
    #[test]
    fn switching_to_protected_is_a_single_durable_choice() {
        let mut p = Plan::initial();
        p.applications.push("private.exe".into());
        p.kill_switch = false;
        p.select(Mode::ExceptSelected);
        p.applications.push("chrome.exe".into());
        p.applications.push("Discord.exe".into());
        p.protect_selected();
        let stored = json!({"routing":p});
        let mut loaded = Plan::connection_plan(&stored).unwrap();
        assert!(loaded.guarded() && !loaded.relay());
        assert_eq!(loaded.applications, ["private.exe"]);
        loaded.select(Mode::ExceptSelected);
        assert_eq!(loaded.applications, ["chrome.exe", "Discord.exe"]);
        assert!(Plan::connection_plan(&json!({"routing":{"mode":"ExceptSelected"}})).is_err());
        assert!(
            Plan::connection_plan(&json!({"routing":{"mode":"ExceptSelected","applications":[]}}))
                .is_ok()
        );
    }
    #[test]
    fn damaged_routing_cannot_expand_to_all() {
        for value in [
            json!({}),
            json!({"routing":null}),
            json!({"routing":{}}),
            json!({"routing":{"applications":["one.exe"]}}),
            json!({"routing":{"mode":null,"applications":["one.exe"]}}),
            json!({"routing":{"mode":"invalid","applications":["one.exe"]}}),
            json!({"routing":{"mode":"OnlySelected","applications":"one.exe"}}),
            json!({"routing":{"mode":"OnlySelected","applications":["one.exe"],"killSwitch":"false"}}),
            json!({"routing":{"mode":"OnlySelected","applications":["..\\one.exe"]}}),
            json!({"routing":{"mode":"OnlySelected","applications":["one.exe",42]}}),
            json!({"routing":{"mode":"ExceptSelected","applications":false}}),
        ] {
            let original = value.clone();
            assert!(Plan::connection_plan(&value).is_err());
            let preview = Plan::from_settings(&value);
            assert!(preview.guarded() && preview.applications.is_empty());
            assert_eq!(value, original)
        }
    }
    #[test]
    fn valid_modes_survive_and_historical_only_selected_is_guarded() {
        for mode in [Mode::OnlySelected, Mode::ExceptSelected, Mode::All] {
            let value = json!({"routing":{"mode":mode,"applications":["app.exe"]}});
            let p = Plan::connection_plan(&value).unwrap();
            assert_eq!(p.mode, mode);
            assert_eq!(p.guarded(), mode == Mode::OnlySelected);
            assert_eq!(p.relay(), mode == Mode::ExceptSelected);
        }
        let direct =
            json!({"routing":{"mode":"OnlySelected","applications":["x.exe"],"killSwitch":false}});
        let p = Plan::connection_plan(&direct).unwrap();
        assert!(!p.guarded() && p.relay());
        let all = Plan::connection_plan(&json!({"routing":{"mode":"All"}})).unwrap();
        assert_eq!(all.mode, Mode::All)
    }
}
