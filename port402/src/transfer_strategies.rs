//! WPF test results are display data. Imported paths and commands are never
//! resolved. Only a name in the installed, verified catalog may be selected.
use super::{BAD, Res};
#[path = "strategy_labels.rs"]
pub mod labels;
#[path = "strategy_results.rs"]
pub mod results;
use crate::zapret;
use serde_json::{Value, json};
pub const PATHS: [&str; 2] = [
    "appdata/zapret_configs.json",
    "appdata/zapret_configs_v2.json",
];
fn cache(v2: bool) -> &'static str {
    if v2 {
        "strategyCacheV2"
    } else {
        "strategyCacheV1"
    }
}
pub fn favorite(c: &Value, v2: bool, name: &str) -> bool {
    c[cache(v2)]["FavoriteConfigs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|s| s.trim_end_matches(".bat").eq_ignore_ascii_case(name))
}
pub fn toggle(c: &mut Value, v2: bool, name: &str) {
    if !zapret::names(v2).any(|s| s == name) && !(v2 && zapret::recipes::saved(c, name).is_some()) {
        return;
    }
    let mut keys = zapret::strings(&c[cache(v2)], "FavoriteConfigs");
    let previous = keys.len();
    keys.retain(|s| !s.trim_end_matches(".bat").eq_ignore_ascii_case(name));
    if keys.len() == previous {
        keys.push(format!("{name}.bat"));
    }
    c[cache(v2)]["FavoriteConfigs"] = json!(keys);
}
#[cfg(test)]
pub fn score(c: &Value, v2: bool, name: &str) -> Option<(u64, u64, u64)> {
    for key in ["ValidConfigs", "PartialConfigs"] {
        for item in c[cache(v2)][key].as_array().into_iter().flatten() {
            if item["Name"]
                .as_str()
                .is_some_and(|s| s.trim_end_matches(".bat").eq_ignore_ascii_case(name))
            {
                let ok = item["SuccessCount"].as_u64().unwrap_or(0);
                return Some((
                    ok,
                    ok.saturating_add(item["ErrorCount"].as_u64().unwrap_or(0)),
                    item["AveragePing"].as_u64().unwrap_or(0),
                ));
            }
        }
    }
    None
}
fn checked_name(name: &str) -> Res<&str> {
    if name.trim().is_empty()
        || name.len() > 200
        || name.contains("..")
        || name
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|&%!"#.contains(c))
    {
        return Err(BAD.into());
    }
    Ok(name)
}
fn copy(src: &Value, dst: &mut Value, txt: &[&str], num: &[&str], flags: &[&str]) -> Res<()> {
    if !src.is_object() {
        return Err(BAD.into());
    }
    for &k in txt {
        if !src[k].is_null() {
            let v = src[k]
                .as_str()
                .filter(|s| s.len() <= 1024 && !s.contains('\0'))
                .ok_or(BAD)?;
            dst[k] = v.into();
        }
    }
    for &k in num {
        if !src[k].is_null() {
            dst[k] = src[k]
                .as_u64()
                .filter(|n| *n <= 1_000_000)
                .ok_or(BAD)?
                .into();
        }
    }
    for &k in flags {
        if !src[k].is_null() {
            dst[k] = src[k].as_bool().ok_or(BAD)?.into();
        }
    }
    Ok(())
}
pub(super) fn clean(raw: &Value, legacy: bool) -> Res<Value> {
    if !raw.is_object()
        || [
            "LastTested",
            "CurrentConfig",
            "FavoriteConfigs",
            "PartialConfigs",
            "ValidConfigs",
        ]
        .iter()
        .all(|k| raw.get(*k).is_none())
    {
        return Err("В файле нет результатов проверки стратегий".into());
    }
    let mut out = json!({});
    copy(raw, &mut out, &["LastTested", "CurrentConfig"], &[], &[])?;
    if let Some(name) = out["CurrentConfig"].as_str().filter(|s| !s.is_empty()) {
        checked_name(name)?;
    }
    let mut favorites = Vec::new();
    if let Some(list) = raw["FavoriteConfigs"].as_array() {
        if list.len() > 500 {
            return Err(BAD.into());
        }
        for v in list {
            let name = checked_name(v.as_str().ok_or(BAD)?)?;
            if !favorites.contains(&name) {
                favorites.push(name);
            }
        }
    }
    out["FavoriteConfigs"] = json!(favorites);
    let mut count = 0;
    for key in ["ValidConfigs", "PartialConfigs"] {
        let mut results = Vec::new();
        if let Some(list) = raw.get(key) {
            let rows = list.as_array().filter(|r| r.len() <= 500).ok_or(BAD)?;
            for item in rows {
                let name = checked_name(item["Name"].as_str().ok_or(BAD)?)?;
                let mut saved = json!({"Name":name,"Tests":{}});
                copy(
                    item,
                    &mut saved,
                    &["CustomName", "ModName", "SteamRulesTested"],
                    &["SuccessCount", "ErrorCount", "AveragePing"],
                    &["IsValid", "IsFromMod", "IsGenerated"],
                )?;
                if let Some(tests) = item["Tests"].as_object() {
                    if tests.len() > 128 {
                        return Err(BAD.into());
                    }
                    for (id, test) in tests {
                        if id.len() > 128 || id.chars().any(char::is_control) {
                            return Err(BAD.into());
                        }
                        let mut t = json!({});
                        copy(
                            test,
                            &mut t,
                            &[
                                "ServiceName",
                                "HttpStatus",
                                "Tls12Status",
                                "Tls13Status",
                                "TransferDetails",
                            ],
                            &["Ping"],
                            &["TransferOk"],
                        )?;
                        saved["Tests"][id] = t;
                    }
                }
                results.push(saved);
                count += 1;
            }
        }
        out[key] = Value::Array(results);
    }
    if legacy && count == 0 {
        return Err("В JSON нет результатов проверки стратегий".into());
    }
    if out.to_string().len() > 1024 * 1024 {
        return Err(BAD.into());
    }
    Ok(out)
}
pub(super) fn export(c: &Value, v2: bool) -> Res<Value> {
    let mut out = c[cache(v2)].clone();
    if !out.is_object() {
        out = json!({});
    }
    let current = c[if v2 { "strategyV2" } else { "strategy" }]
        .as_str()
        .unwrap_or("general");
    out["CurrentConfig"] = format!("{current}.bat").into();
    clean(&out, false)
}
pub(super) fn import(c: &mut Value, v2: bool, raw: &Value, restore_choice: bool) -> Res<bool> {
    let saved = clean(raw, false)?;
    let mut missing = false;
    if restore_choice
        && let Some(current) = saved["CurrentConfig"].as_str().filter(|s| !s.is_empty())
    {
        let name = current.strip_suffix(".bat").unwrap_or(current);
        if let Some(stock) = zapret::names(v2).find(|s| s.eq_ignore_ascii_case(name)) {
            c[if v2 { "strategyV2" } else { "strategy" }] = stock.into();
            c[if v2 { "customV2" } else { "customV1" }] = Value::Null;
        } else {
            missing = true;
        }
    }
    c[cache(v2)] = saved;
    labels::incoming(c, v2)?;
    Ok(missing)
}
