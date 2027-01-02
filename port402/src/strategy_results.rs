//! View of WPF's ZapretConfigCache. Filtering changes a projection only.
//! Never discard service measurements when a Steam switch is unchecked.
use super::{cache, clean, favorite, labels};
use crate::{servers, zapret};
use serde_json::{Value, json};
use std::cmp::Reverse;
use std::collections::BTreeMap;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Display {
    pub ok: u64,
    pub count: u64,
    pub ping: u64,
    pub valid: bool,
    pub steam: Option<usize>,
}
fn named(item: &Value, name: &str) -> bool {
    item["Name"]
        .as_str()
        .is_some_and(|s| s.trim_end_matches(".bat").eq_ignore_ascii_case(name))
}
pub fn find<'a>(c: &'a Value, v2: bool, name: &str) -> Option<&'a Value> {
    ["ValidConfigs", "PartialConfigs"]
        .into_iter()
        .flat_map(|key| c[cache(v2)][key].as_array().into_iter().flatten())
        .find(|v| named(v, name))
}
pub fn display(c: &Value, v2: bool, name: &str, mode: u8) -> Option<Display> {
    let item = find(c, v2, name)?;
    let mut ok = item["SuccessCount"].as_u64().unwrap_or_default();
    let mut count = ok.saturating_add(item["ErrorCount"].as_u64().unwrap_or(0));
    let ping = item["AveragePing"].as_u64().unwrap_or(0);
    let tests = item["Tests"].as_object();
    // A twice-confirmed generator run counts each Steam group once, not
    // individual transfers. Only project a proven subset of that same run.
    if v2
        && item["IsGenerated"] == true
        && item["IsValid"] == true
        && ok == count
        && tests.is_none_or(|rows| rows.is_empty())
        && let Some(recipe) = zapret::recipes::saved(c, name)
        && count == zapret::search::visible_count(recipe.mode()) as u64
        && mode <= 3
    {
        let covered = mode & recipe.mode();
        let measured = zapret::search::visible_count(covered);
        let full = covered == mode;
        return Some(Display {
            ok: measured as u64,
            count: measured as u64,
            ping,
            valid: full,
            steam: (full && mode != 0).then_some(measured - zapret::search::PROBES),
        });
    }
    let mut has_steam = false;
    if let Some(tests) = tests.filter(|m| !m.is_empty()) {
        count = tests.len() as u64;
        for row in tests.values() {
            if let Some(success) = row["TransferOk"].as_bool() {
                has_steam = true;
                count = count.saturating_sub(1);
                ok = ok.saturating_sub(success as u64);
            }
        }
    }
    let mut groups = BTreeMap::<&str, (usize, usize, usize)>::new();
    for t in servers::catalog().iter().filter(|v| v.steam(mode)) {
        let tuple = groups.entry(&t.group).or_default();
        tuple.0 += 1;
        if let Some(pass) = tests
            .and_then(|m| m.get(&format!("Steam{}", t.key)))
            .and_then(|row| row["TransferOk"].as_bool())
        {
            tuple.1 += 1;
            tuple.2 += pass as usize;
        }
    }
    let complete = mode != 0 && groups.values().all(|(expected, n, _)| expected == n);
    let mut passed = 0;
    for &(expected, n, good) in groups.values() {
        if n == 0 {
            continue;
        }
        count = count.saturating_add(1);
        if good == expected {
            ok = ok.saturating_add(1);
            passed += 1
        }
    }
    let valid = if !has_steam && mode == 0 {
        item["IsValid"]
            .as_bool()
            .unwrap_or(count > 0 && ok == count)
    } else {
        (mode == 0 || complete) && count > 0 && ok == count
    };
    Some(Display {
        ok,
        count,
        ping,
        valid,
        steam: complete.then_some(passed),
    })
}
pub fn partial(c: &Value, v2: bool, mode: u8) -> bool {
    zapret::names(v2).any(|s| {
        !labels::hidden(c, v2, &s)
            && display(c, v2, &s, mode).is_some_and(|v| v.count > 0 && !v.valid)
    })
}
pub fn visible(c: &Value, v2: bool, mode: u8, filter: usize, order: usize) -> Vec<String> {
    let mut rows = zapret::names(v2)
        .filter(|n| !labels::hidden(c, v2, n))
        .map(|name| (name, false))
        .chain(
            if v2 { zapret::recipes::all(c) } else { vec![] }
                .into_iter()
                .map(|name| (name, true)),
        )
        .filter_map(|(name, generated)| {
            let star = favorite(c, v2, &name);
            let result = display(c, v2, &name, mode);
            if filter == 1 && !star
                || filter == 2 && (generated || !result.is_some_and(|v| v.count > 0 && !v.valid))
            {
                return None;
            }
            let passed = result.map(|v| v.ok);
            let ping = result
                .map(|v| v.ping)
                .filter(|n| *n != 0)
                .unwrap_or(u64::MAX);
            let key = match order {
                1 => (
                    result.is_none_or(|v| !v.valid),
                    Reverse(None),
                    Reverse(None),
                    ping,
                ),
                2 => (false, Reverse(None), Reverse(None), 0),
                3 if mode != 0 => (
                    false,
                    Reverse(result.and_then(|v| v.steam)),
                    Reverse(passed),
                    ping,
                ),
                _ => (false, Reverse(None), Reverse(passed), ping),
            };
            let fallback = if order == 2 {
                (false, 0)
            } else {
                (name != "general", name.len())
            };
            let label = labels::Row::catalog(v2, &name, generated)
                .alias(c)
                .unwrap_or(&name)
                .to_lowercase();
            Some(((!star, key, fallback, label, name.to_lowercase()), name))
        })
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, n)| n).collect()
}
pub fn forget(c: &mut Value, v2: bool, name: &str) {
    for k in ["ValidConfigs", "PartialConfigs"] {
        if let Some(list) = c
            .get_mut(cache(v2))
            .and_then(|v| v.get_mut(k))
            .and_then(Value::as_array_mut)
        {
            list.retain(|v| !named(v, name))
        }
    }
}
pub fn save(c: &mut Value, v2: bool, rows: &[Value]) -> Result<(), String> {
    let mut next = c.clone();
    if next[cache(v2)].is_null() {
        next[cache(v2)] = json!({"ValidConfigs":[],"PartialConfigs":[],"FavoriteConfigs":[]});
    } else if !next[cache(v2)].is_object() {
        return Err("Не удалось прочитать список конфигов".into());
    }
    for raw in rows {
        let Some(name) = raw["Name"].as_str().and_then(|s| s.strip_suffix(".bat")) else {
            return Err("Неверное имя стратегии".into());
        };
        if !zapret::names(v2).any(|s| s == name)
            && !(v2 && zapret::recipes::saved(c, name).is_some())
        {
            return Err("Каталог изменился. Повторите проверку.".into());
        }
        let mut item = raw.clone();
        if let Some(old) = find(&next, v2, name) {
            for k in ["CustomName", "ModName", "IsFromMod", "IsGenerated"] {
                if let Some(v) = old.get(k) {
                    item[k] = v.clone()
                }
            }
        }
        let row = labels::Row::catalog(v2, name, v2 && zapret::recipes::saved(c, name).is_some());
        if let Some(alias) = row.alias(c) {
            row.rename(&mut next, alias)?;
            item["CustomName"] = json!(alias);
        }
        forget(&mut next, v2, name);
        if item["SuccessCount"].as_u64().unwrap_or(0) > 0 {
            let dest = if item["IsValid"] == true {
                "ValidConfigs"
            } else {
                "PartialConfigs"
            };
            let data = &mut next[cache(v2)][dest];
            if data.is_null() {
                *data = json!([])
            }
            data.as_array_mut()
                .ok_or("Проверьте список конфигов")?
                .push(item);
        }
    }
    next[cache(v2)]["LastTested"] = json!(servers::stamp());
    c[cache(v2)] = clean(&next[cache(v2)], false)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generator_success_does_not_imply_other_steam_groups() {
        let mut c = json!({});
        let v = zapret::recipes::queue(2).into_iter().next().unwrap();
        let id = v.render().unwrap().id();
        zapret::recipes::add(&mut c, &id, &v).unwrap();
        save(
            &mut c,
            true,
            &[json!({"Name":format!("{id}.bat"),"IsGenerated":true,
        "SuccessCount":16,"IsValid":true,"ErrorCount":0,"Tests":{},"AveragePing":341})],
        )
        .unwrap();
        let cloud = display(&c, true, &id, 2).unwrap();
        assert_eq!(
            (cloud.ok, cloud.count, cloud.steam, cloud.valid),
            (16, 16, Some(1), true)
        );
        let base = display(&c, true, &id, 0).unwrap();
        assert_eq!(
            (base.ok, base.count, base.steam, base.valid),
            (15, 15, None, true)
        );
        assert!(!display(&c, true, &id, 1).unwrap().valid);
        assert!(!display(&c, true, &id, 3).unwrap().valid);
    }
    #[test]
    fn first_measurement_preserves_only_existing_result_lists() {
        for valid in [true, false] {
            let mut c = json!({"strategyCacheV2":{"FavoriteConfigs":["general.bat"]}});
            let sample = json!({"Name":"general.bat","SuccessCount":1,"ErrorCount":if valid{0}else{1},"Tests":{},"IsValid":valid});
            save(&mut c, true, &[sample]).unwrap();
            assert!(favorite(&c, true, "general"));
            assert_eq!(
                c["strategyCacheV2"]["ValidConfigs"]
                    .as_array()
                    .unwrap()
                    .len(),
                valid as usize
            );
            assert_eq!(
                c["strategyCacheV2"]["PartialConfigs"]
                    .as_array()
                    .unwrap()
                    .len(),
                (!valid) as usize
            );
        }
    }
    #[test]
    fn steam_groups_are_display_only_and_favorites_survive_rescore() {
        let mut c = json!({});
        let mut tests = json!({"Example":{"HttpStatus":"OK","Tls12Status":"OK","Ping":35}});
        for t in servers::catalog().iter().filter(|t| t.steam(2)) {
            tests[format!("Steam{}", t.key)] = json!({"TransferOk":t.key!="CloudS3"});
        }
        let row = json!({"Name":"general.bat","SuccessCount":5,"ErrorCount":1,"AveragePing":35,"Tests":tests,"IsValid":false});
        save(&mut c, true, &[row]).unwrap();
        let snapshot = c.clone();
        let filtered = display(&c, true, "general", 0).unwrap();
        assert_eq!((filtered.ok, filtered.count, filtered.valid), (1, 1, true));
        let cloud = display(&c, true, "general", 2).unwrap();
        assert_eq!(
            (cloud.ok, cloud.count, cloud.valid, cloud.steam),
            (1, 2, false, Some(0))
        );
        assert_eq!(visible(&c, true, 2, 2, 0), vec!["general"]);
        assert!(visible(&c, true, 0, 2, 0).is_empty());
        assert_eq!(c, snapshot);
        super::super::toggle(&mut c, true, "general");
        forget(&mut c, true, "general");
        assert_eq!(visible(&c, true, 0, 1, 1), vec!["general"]);
        assert!(display(&c, true, "general", 0).is_none());
    }
}
