//! Translation of the shared WPF preferences. Never deserialize executable
//! actions, paths, account credentials, startup or Windows adapter state.
use super::{BAD, Res};
use crate::{dns, sounds, zapret};
use serde_json::{Value, json};
const BOOL: &[(&str, &str, bool)] = &[
    ("enableZapret", "enableZapret", true),
    ("enableTgWsProxy", "enableTgWsProxy", true),
    ("enableVpn", "enableVpn", true),
    ("tgWsProxySilentStart", "noTelegramWindow", true),
    ("tgWsProxyCheckUpdates", "tgWsProxyCheckUpdates", true),
    ("maxPerformance", "reduceMotion", false),
    ("performanceMode", "lowQuality", false),
    ("uiSoundsEnabled", "soundsEnabled", true),
    ("uiPanelsSwoosh", "panelsSwoosh", false),
    ("mouseTrail", "mouseTrail", false),
    ("newYearAtmosphere", "newYearAtmosphere", false),
    ("rememberWindowSize", "rememberWindow", false),
    ("showActivityFeed", "showActivityFeed", true),
    ("quickDnsInTray", "trayDns", false),
    ("showDnsBrowserHint", "showDnsBrowserHint", true),
    ("showHostsInfoDialog", "showHostsInfoDialog", true),
    ("showLongCheckDialog", "remindServices", false),
    ("showConflictWarning", "showConflictWarning", true),
    ("forceNetworkOk", "assumeNetwork", false),
    ("youtubeWsModeTouched", "youtubeWsModeTouched", false),
];
const EVENTS: [&str; 14] = [
    "Hover",
    "Click",
    "ToggleOn",
    "ToggleOff",
    "Expand",
    "Collapse",
    "Error",
    "Success",
    "PanelOpen",
    "PanelClose",
    "Disabled",
    "Typing",
    "Completion",
    "PowerOff",
];
fn sound_choice(s: &str) -> bool {
    s.len() <= 128
        && !s.contains(['/', '\\', ':'])
        && !s.contains("..")
        && !s.chars().any(char::is_control)
}
pub(super) fn export(c: &Value) -> Res<Value> {
    let mut out = json!({});
    for &(w, r, d) in BOOL {
        out[w] = c[r].as_bool().unwrap_or(d).into();
    }
    out["zapretGeneration"] = json!(if c["zapretGeneration"] == 2 { 2 } else { 1 });
    out["theme"] = json!(if c["followSystem"] == true {
        "System"
    } else if c["light"] == true {
        "Light"
    } else {
        "Dark"
    });
    out["uiSoundPack"] = json!(sounds::THEMES[sounds::theme(c)]);
    out["uiSoundsVolume"] = json!(sounds::volume(c) as f64 / 100.0);
    let mut map = json!({});
    for (i, k) in EVENTS.into_iter().enumerate() {
        if let Some(s) = c["soundChoices"][i].as_str().filter(|s| sound_choice(s)) {
            map[k] = s.into();
        }
    }
    out["uiSoundChoices"] = map;
    let mut custom = Vec::new();
    for x in c["customDns"].as_array().into_iter().flatten().take(40) {
        let item: dns::Preset = serde_json::from_value(x.clone()).map_err(|_| BAD)?;
        item.validate()?;
        custom.push(json!({"name":item.name,"primary":item.primary,"secondary":item.secondary.map(|v|v.to_string()).unwrap_or_default(),"dohTemplate":item.doh,"description":item.description}));
    }
    out["customDnsServers"] = Value::Array(custom);
    // Security-sensitive options stay local. Absence of the WPF Discord
    // property would turn it on by default for a fresh WPF profile.
    out["discordRpcEnabled"] = false.into();
    out["autoUpdates"] = c["checkAppUpdates"].as_bool().unwrap_or(false).into();
    if let Some(x) = c.get("trackHistory") {
        out["trackHistory"] = x.clone();
    }
    Ok(out)
}
pub(super) fn import(c: &mut Value, settings: &Value) -> Res<()> {
    if !settings.is_object() {
        return Err(BAD.into());
    }
    for &(w, r, _) in BOOL {
        if let Some(v) = settings.get(w) {
            c[r] = v.as_bool().ok_or(BAD)?.into();
        }
    }
    if let Some(n) = settings.get("zapretGeneration") {
        if n != 1 && n != 2 {
            return Err(BAD.into());
        }
        zapret::generation(c, n == 2);
    }
    if let Some(theme) = settings["theme"].as_str() {
        match theme {
            "System" => c["followSystem"] = true.into(),
            "Light" | "Dark" => {
                c["followSystem"] = false.into();
                c["light"] = (theme == "Light").into();
            }
            _ => return Err(BAD.into()),
        }
    }
    crate::selection::normalize_home(c);
    if let Some(i) = sounds::THEMES
        .iter()
        .position(|k| settings["uiSoundPack"] == *k)
    {
        c["soundTheme"] = i.into();
    }
    if let Some(level) = settings.get("uiSoundsVolume") {
        let level = level
            .as_f64()
            .filter(|n| (0.0..=1.0).contains(n))
            .ok_or(BAD)?;
        c["soundVolume"] = ((level * 100.0).round() as u64).into();
    }
    if let Some(map) = settings.get("uiSoundChoices") {
        if !map.is_object() {
            return Err(BAD.into());
        }
        c["soundChoices"] = Value::Array(
            EVENTS
                .map(|k| {
                    map[k]
                        .as_str()
                        .filter(|s| sound_choice(s))
                        .map_or(Value::Null, Value::from)
                })
                .to_vec(),
        );
    }
    if let Some(items) = settings.get("customDnsServers") {
        let items = items
            .as_array()
            .filter(|arr| arr.len() <= 40)
            .ok_or("Список DNS должен содержать не больше 40 записей")?;
        let mut custom = Vec::new();
        for x in items {
            let item:dns::Preset=serde_json::from_value(json!({"name":x["name"],"description":x["description"].as_str().unwrap_or(""),"primary":x["primary"],"secondary":x["secondary"],"doh":x["dohTemplate"].as_str().unwrap_or("")})).map_err(|_|"Проверьте записи в списке DNS")?;
            item.validate()?;
            if !custom
                .iter()
                .any(|i: &dns::Preset| i.primary == item.primary)
            {
                custom.push(item);
            }
        }
        c["customDns"] = json!(custom);
    }
    if let Some(history) = settings.get("trackHistory") {
        if history.to_string().len() > 256 * 1024 {
            return Err(BAD.into());
        }
        c["trackHistory"] = history.clone();
    }
    Ok(())
}
pub(super) fn proxy(config: &Value) -> Res<Value> {
    if !crate::tg::valid_secret(config) {
        return Err("Проверьте ключ TgWsProxy в файле экспорта".into());
    }
    let port = config["port"]
        .as_u64()
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or("Проверьте порт TgWsProxy")?;
    let mut out = json!({"host":"127.0.0.1","port":port,"secret":config["secret"]});
    for key in ["no_secure", "cfproxy", "h2", "check_updates"] {
        if let Some(value) = config.get(key) {
            out[key] = value.as_bool().ok_or(BAD)?.into();
        }
    }
    if let Some(rows) = config.get("dc_ip") {
        let items = rows
            .as_array()
            .filter(|items| items.len() <= 32)
            .ok_or(BAD)?;
        for row in items {
            let (id, ip) = row.as_str().and_then(|s| s.split_once(':')).ok_or(BAD)?;
            if !matches!(id.parse::<u8>(), Ok(1..=5)) || ip.parse::<std::net::IpAddr>().is_err() {
                return Err("Проверьте адреса центров данных в настройках TgWsProxy".into());
            }
        }
        out["dc_ip"] = rows.clone();
    }
    Ok(out)
}

#[test]
fn legacy_layout_is_ignored_when_exchange_settings_round_trip() {
    let source = json!({
        "classicHomeLayout":true, "homeBackground":"Heart", "hideGlobe":false,
        "theme":"Light", "mouseTrail":true, "enableVpn":false
    });
    let mut profile = json!({
        "classicHomeLayout":true, "homeBackground":2, "hideGlobe":false,
        "glassDensity":"dense", "pinX":488.5, "fullMode":true
    });
    import(&mut profile, &source).unwrap();
    let exported = export(&profile).unwrap();
    for key in ["classicHomeLayout", "homeBackground", "hideGlobe"] {
        assert!(profile.get(key).is_none());
        assert!(exported.get(key).is_none());
    }
    assert_eq!(profile["glassDensity"], "dense");
    assert_eq!(profile["pinX"], 488.5);
    assert_eq!(profile["fullMode"], true);
    assert_eq!(exported["enableVpn"], false);
    assert_eq!(exported["mouseTrail"], true);
    assert_eq!(exported["theme"], "Light");
}
