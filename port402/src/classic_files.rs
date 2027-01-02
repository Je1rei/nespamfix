#![cfg_attr(test, allow(dead_code))]
//! Trusted local bridge only. The public .netfix importer keeps its stricter
//! security boundary. Do not copy executable consent or system mutations.
use super::*;
use crate::{
    classic::{seal, sha, unseal},
    profile,
    scenario::{Scenario, Start, Stop, Watch},
    selection::Plan,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
#[path = "classic_vpn.rs"]
mod vpn;
const VPN: &str = "appdata/Vpn/profiles.dpapi";
const BASE: &str = "classic-baseline.dat";
const PREFS: &[(&str, &str)] = &[
    ("rustGlassBackground", "glassBackground"),
    ("rustGlassDensity", "glassDensity"),
    ("discordRpcEnabled", "discordRpc"),
    ("autostartApp", "classicStartup"),
    ("autostartTgWsProxy", "startTelegram"),
    ("autostartVpn", "startVpn"),
    ("autostartZapret", "startZapret"),
    ("startMinimizedToTray", "startHidden"),
    ("autoUpdates", "checkAppUpdates"),
    ("fullModeConfirmed", "fullModeConfirmed"),
    ("autoRepair", "watchStrategy"),
    ("recommendedModsOffered", "recommendedModsOffered"),
    ("activeListMods", "domainMods"),
    ("activeHostsMods", "activeHosts"),
    ("acknowledgedConflicts", "acknowledgedConflicts"),
    ("pinnedZapretVersion", "pinnedZapretVersion"),
];
fn read_entry(doc: &Value, name: &str) -> Res<Vec<u8>> {
    B64.decode(doc["Files"][name].as_str().ok_or(BAD)?)
        .map_err(|_| BAD.into())
}
fn original_vpn(doc: &Value) -> Res<Value> {
    if doc["Files"].get(VPN).is_none() {
        return Ok(Value::Null);
    }
    object(&store::dpapi(&read_entry(doc, VPN)?, false)?)
}
fn selected_watch(s: &str) -> Watch {
    match s.to_ascii_lowercase().as_str() {
        "discord" | "discord.exe" => Watch::Discord,
        "telegram" | "telegram.exe" => Watch::Telegram,
        _ => Watch::Path(s.to_owned()),
    }
}
fn preferences(c: &mut Value, old: &Value) -> Res<()> {
    for &(w, r) in PREFS {
        if let Some(v) = old.get(w) {
            c[r] = v.clone()
        }
    }
    if let Some(mode) = old.get("mode") {
        c["fullMode"] = match mode.as_u64() {
            Some(0) => json!(true),
            Some(1) => json!(false),
            _ => return Err(BAD.into()),
        };
    }
    if let Some(names) = old.get("activeStrategyMods") {
        c[if old["zapretGeneration"] == 2 {
            "strategyModsV2"
        } else {
            "strategyModsV1"
        }] = names.clone();
    }
    if ["windowLeft", "windowTop", "windowWidth", "windowHeight"]
        .iter()
        .all(|n| old[*n].is_number())
    {
        c["windowBounds"] = json!([
            old["windowLeft"],
            old["windowTop"],
            old["windowWidth"],
            old["windowHeight"]
        ]);
    }
    let mut sc = Scenario::default();
    for key in ["postStartActions", "postStopActions", "autoStartPrograms"] {
        for action in old[key].as_array().into_iter().flatten() {
            let t = action["target"].as_str().unwrap_or("");
            match (key, action["kind"].as_u64()) {
                ("postStartActions", Some(0)) => sc.start.push(Start::Site(t.to_owned())),
                ("postStartActions", Some(1)) => sc.start.push(Start::Program(t.to_owned())),
                ("postStartActions", Some(2)) => sc.start.push(Start::Telegram),
                ("postStopActions", Some(3)) => sc.stop.push(Stop::Telegram),
                ("postStopActions", Some(4)) => sc.stop.push(Stop::Zapret),
                ("postStopActions", Some(5)) => sc.stop.push(Stop::Close(selected_watch(t))),
                ("autoStartPrograms", Some(6)) => sc.watch.push(selected_watch(t)),
                _ => return Err("Проверьте действия сценария в Classic".into()),
            }
        }
    }
    if Scenario::load(&json!(sc)) != sc {
        return Err("Не удалось перенести сценарий целиком".into());
    }
    c["buttonScenario"] = json!(sc);
    Ok(())
}
fn watch_name(w: &Watch) -> String {
    match w {
        Watch::Telegram => "Telegram.exe".into(),
        Watch::Discord => "Discord.exe".into(),
        Watch::Path(p) => p.clone(),
    }
}
fn project_prefs(c: &Value, old: &Value, out: &mut Value) -> Res<()> {
    for &(w, r) in PREFS {
        if let Some(v) = c.get(r) {
            out[w] = v.clone()
        }
    }
    out["mode"] = json!(if c["fullMode"] == true { 0 } else { 1 });
    let key = if c["zapretGeneration"] == 2 {
        "strategyModsV2"
    } else {
        "strategyModsV1"
    };
    out["activeStrategyMods"] = c.get(key).cloned().unwrap_or_else(|| json!([]));
    if let Some(a) = c["windowBounds"].as_array().filter(|a| a.len() == 4) {
        for (k, v) in ["windowLeft", "windowTop", "windowWidth", "windowHeight"]
            .into_iter()
            .zip(a)
        {
            out[k] = v.clone()
        }
    }
    let sc = Scenario::load(&c["buttonScenario"]);
    let step = |key: &str, k: u8, t: &str| {
        old[key]
            .as_array()
            .into_iter()
            .flatten()
            .find(|a| a["kind"] == k && a["target"] == t)
            .cloned()
            .unwrap_or_else(|| json!({"kind":k,"target":t,"title":""}))
    };
    let mut start = vec![];
    let mut stop = vec![];
    for a in &sc.start {
        start.push(match a {
            Start::Site(s) => step("postStartActions", 0, s),
            Start::Program(s) => step("postStartActions", 1, s),
            Start::Telegram => step("postStartActions", 2, ""),
            Start::Vpn|Start::Zapret=>continue,
        });
    }
    for a in &sc.stop {
        stop.push(match a {
            Stop::Telegram => step("postStopActions", 3, ""),
            Stop::Zapret => step("postStopActions", 4, ""),
            Stop::Close(w) => step("postStopActions", 5, &watch_name(w)),
            Stop::Program(p) => step("postStopActions", 5, p),
            Stop::Vpn => continue,
        })
    }
    out["postStartActions"] = json!(start);
    out["postStopActions"] = json!(stop);
    out["autoStartPrograms"] = Value::Array(
        sc.watch
            .iter()
            .map(|w| step("autoStartPrograms", 6, &watch_name(w)))
            .collect(),
    );
    Ok(())
}
fn local() -> Res<(Value, Option<store::Account>)> {
    let path = store::root().join("settings.json");
    assets::ordinary(&path, false)?;
    let c = crate::selection::decode_settings(fs::read(path))?.ok_or(BAD)?;
    Plan::read_settings(&c)?;
    Ok((c, store::Account::load()?))
}
fn projection(doc: &Value) -> Res<(Files, Value, Value)> {
    let (c, account) = local()?;
    let bundle = Bundle::export(&c)?;
    let mut files = Files::new();
    for group in bundle.files {
        files.extend(group)
    }
    let mut prefs = object(&files.remove(SETTINGS).ok_or(BAD)?)?;
    let old = object(&read_entry(doc, SETTINGS)?)?;
    project_prefs(&c, &old, &mut prefs)?;
    let vpn = vpn::project(&original_vpn(doc)?, &c, account.as_ref())?;
    Ok((files, prefs, vpn))
}
fn fingerprints(files: &Files) -> Value {
    let mut map = json!({});
    for (name, data) in files {
        map[name] = json!(sha(data))
    }
    map
}
pub(crate) fn import(doc: &Value, stage: &mut &'static str) -> Res<()> {
    *stage = "FILES";
    let root = store::root();
    let mut bundle = Bundle {
        importing: true,
        ..Default::default()
    };
    let raw = doc["Files"].as_object().ok_or(BAD)?;
    if raw.len() > 16384 {
        return Err(LARGE.into());
    }
    for key in raw.keys() {
        if key == VPN {
            continue;
        }
        let b = read_entry(doc, key)?;
        let part = if let Some(i) = classify(key) {
            i
        } else if tracks::supported(key, &b) {
            5
        } else {
            continue;
        };
        bundle.files[part].insert(key.to_owned(), b);
        bundle.selected[part] = true;
    }
    *stage = "SETTINGS";
    let old = object(bundle.files[0].get(SETTINGS).ok_or(BAD)?)?;
    let mut c = profile::defaults();
    preferences(&mut c, &old)?;
    *stage = "VPN_READ";
    let raw_vpn = original_vpn(doc)?;
    *stage = "VPN_PROFILE";
    let account = if raw_vpn.is_null() {
        None
    } else {
        vpn::take(&raw_vpn, &mut c)?
    };
    let original_account = serde_json::to_value(&account).map_err(|_| BAD)?;
    *stage = "PROFILE";
    let before = profile::snapshot(&root, c, account)?;
    let (mut data, note) = bundle.prepare_traced(&before, stage)?;
    if note.contains("Неизвестные стратегии") {
        *stage = "STRATEGY_UNKNOWN";
        return Err("В профиле есть недоступная стратегия".into());
    }
    *stage = "SETTINGS";
    preferences(&mut data.settings, &old)?;
    data.settings["configured"] = json!(true);
    if bundle.selected[5] {
        *stage = "TRACKS";
        tracks::merge(&root, &mut data.settings, &bundle.files[5])?
    }
    *stage = "SAVE";
    profile::switch(&root, &data)?;
    *stage = "READBACK";
    let (c, account) = local()?;
    if c != data.settings || serde_json::to_value(&account).map_err(|_| BAD)? != original_account {
        return Err(BAD.into());
    }
    *stage = "REVERSE";
    let (files, prefs, vpn) = projection(doc)?;
    *stage = "BASELINE";
    let base = json!({"id":doc["Id"],"files":fingerprints(&files),"prefs":prefs,"vpn":vpn});
    let path = root.join(BASE);
    store::save(&path, &seal(&base)?)?;
    if baseline(doc)? != base {
        return Err(BAD.into());
    }
    Ok(())
}
fn baseline(doc: &Value) -> Res<Value> {
    let path = store::root().join(BASE);
    assets::ordinary(&path, false)?;
    let base = unseal(&fs::read(path).map_err(|_| BAD)?)?;
    if base["id"] != doc["Id"]
        || !base["files"].is_object()
        || !base["prefs"].is_object()
        || !base["vpn"].is_object()
    {
        return Err(BAD.into());
    }
    Ok(base)
}
pub(crate) fn validate(doc: &Value) -> Res<()> {
    baseline(doc)?;
    assets::ordinary(&store::root().join("servers.dat"), false)?;
    local()?;
    Ok(())
}
pub(crate) fn checkpoint() -> Res<()> {
    let (c, a) = local()?;
    profile::checkpoint(&c, a, profile::Reason::Client)?;
    Ok(())
}
pub(crate) fn export(doc: &Value, nonce: &str) -> Res<Value> {
    let base = baseline(doc)?;
    let (files, prefs, vpn) = projection(doc)?;
    let mut changed = json!({});
    let mut removed = vec![];
    let mut settings = json!({});
    for (k, v) in prefs.as_object().ok_or(BAD)? {
        if base["prefs"].get(k) != Some(v) {
            settings[k] = v.clone()
        }
    }
    if settings != json!({}) {
        changed[SETTINGS] = json!(B64.encode(bytes(&settings)?))
    }
    if vpn != base["vpn"] {
        let mut dest = original_vpn(doc)?;
        if dest.is_null() {
            dest = vpn.clone()
        } else {
            for (k, v) in vpn.as_object().ok_or(BAD)? {
                if base["vpn"].get(k) != Some(v) {
                    dest[k] = v.clone()
                }
            }
        }
        let mut check = profile::defaults();
        vpn::take(&dest, &mut check)?;
        changed[VPN] = json!(B64.encode(store::dpapi(&bytes(&dest)?, true)?));
    }
    for (name, data) in &files {
        if base["files"][name] != sha(data) {
            let mut out = data.clone();
            if (name == TG || strategies::PATHS.contains(&name.as_str()))
                && doc["Files"].get(name).is_some()
            {
                let mut orig = object(&read_entry(doc, name)?)?;
                for (k, v) in object(data)?.as_object().ok_or(BAD)? {
                    orig[k] = v.clone()
                }
                out = bytes(&orig)?;
            }
            changed[name] = json!(B64.encode(out))
        }
    }
    for name in base["files"].as_object().ok_or(BAD)?.keys() {
        if !files.contains_key(name)
            && doc["Files"].get(name).is_some()
            && name != "appdata/.onboarded"
        {
            removed.push(name)
        }
    }
    Ok(json!({"Protocol":1,"Id":nonce,"Files":changed,"Removed":removed}))
}
