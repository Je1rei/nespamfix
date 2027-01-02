//! Translate the DPAPI payload locally. Retain the source object to preserve
//! unrecognised metadata and the exact spelling of unchanged server links.
use super::{BAD, Res};
use crate::{
    selection::{Mode, Plan},
    store::{Account, Group},
    vpn::{Details, Profile, Routing, Subscription},
};
use serde_json::{Value, json};
fn strings(v: &Value) -> Res<Vec<String>> {
    if v.is_null() {
        return Ok(vec![]);
    }
    serde_json::from_value(v.clone()).map_err(|_| BAD.into())
}
fn flag(v: &Value, k: &str, d: bool) -> Res<bool> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x.as_bool().ok_or_else(|| BAD.into()),
    }
}
fn num(v: &Value, k: &str, d: u64) -> Res<u64> {
    match v.get(k) {
        None => Ok(d),
        Some(x) => x.as_u64().ok_or_else(|| BAD.into()),
    }
}
fn string(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned)
}
fn routes(v: &Value) -> Res<Option<Routing>> {
    if v.is_null() {
        return Ok(None);
    }
    if !v.is_object() {
        return Err(BAD.into());
    }
    let mut order = strings(&v["Order"])?;
    if order.is_empty() {
        order = vec!["block".into(), "direct".into(), "proxy".into()]
    }
    for item in &mut order {
        item.make_ascii_lowercase();
        if !matches!(item.as_str(), "direct" | "proxy" | "block") {
            return Err(BAD.into());
        }
    }
    let r = Routing {
        geoip: string(&v["GeoIp"]),
        geosite: string(&v["GeoSite"]),
        name: string(&v["Name"]).unwrap_or_default(),
        strategy: string(&v["DomainStrategy"]).unwrap_or_else(|| "IPIfNonMatch".into()),
        order,
        direct: strings(&v["Direct"])?,
        proxy: strings(&v["Proxy"])?,
        block: strings(&v["Block"])?,
        global_proxy: flag(v, "GlobalProxy", true)?,
    };
    crate::vpn::route_rules(&r)?;
    Ok(Some(r))
}
fn routing(r: Option<&Routing>, prior: &Value) -> Value {
    let Some(r) = r else { return Value::Null };
    let mut v = if prior.is_object() {
        prior.clone()
    } else {
        json!({})
    };
    let common = json!({"Name":r.name,"DomainStrategy":r.strategy,"Order":r.order,"Direct":r.direct,"Proxy":r.proxy,"Block":r.block,
        "GlobalProxy":r.global_proxy,"GeoIp":r.geoip,"GeoSite":r.geosite});
    for (k, x) in common.as_object().unwrap() {
        v[k] = x.clone()
    }
    v
}
pub(super) fn take(v: &Value, c: &mut Value) -> Res<Option<Account>> {
    if !v.is_object() {
        return Err(BAD.into());
    }
    let mode = match num(v, "AppMode", 0)? {
        0 => Mode::All,
        1 => Mode::OnlySelected,
        2 => Mode::ExceptSelected,
        _ => return Err(BAD.into()),
    };
    let direct = mode == Mode::ExceptSelected
        || (mode == Mode::All && flag(v, "DirectSelectedWhenDisabled", false)?);
    let other = &v["OtherSelection"];
    let apps = strings(&v["Applications"])?;
    let alternate = strings(&other["Applications"])?;
    if apps
        .iter()
        .chain(&alternate)
        .any(|s| !crate::selection::app_name(s))
    {
        return Err(BAD.into());
    }
    let paths = if direct {
        &other["Files"]
    } else {
        &v["ApplicationFiles"]
    };
    let mut saved = vec![];
    if !paths.is_null() {
        for (k, p) in paths.as_object().ok_or(BAD)? {
            let path = p.as_str().ok_or(BAD)?;
            if !std::path::Path::new(path)
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case(k))
            {
                return Err(BAD.into());
            }
            if (if direct { &alternate } else { &apps })
                .iter()
                .any(|a| a.eq_ignore_ascii_case(k))
            {
                saved.push(path.to_owned())
            }
        }
    }
    let p = Plan {
        mode,
        applications: apps,
        alternate_applications: alternate,
        direct_selected: direct,
        protected_paths: saved,
        kill_switch: flag(v, "KillSwitchEnabled", true)?,
        sniff_domains: flag(v, "SniffDomains", true)?,
        google_dns: match num(v, "DnsProvider", 0)? {
            0 => false,
            1 => true,
            _ => return Err(BAD.into()),
        },
        low_mtu: match num(v, "TunnelMtu", 1500)? {
            1280 => true,
            1500 => false,
            _ => return Err(BAD.into()),
        },
        direct: strings(&v["Direct"])?,
        proxy: strings(&v["Proxy"])?,
        block: strings(&v["Block"])?,
        ..Default::default()
    };
    c["routing"] = json!(p);
    Plan::read_settings(c)?;
    c["useRouting"] = json!(flag(v, "UseSubscriptionRules", true)?);
    c["autoUpdateSubscriptions"] = json!(flag(v, "AutoUpdateSubscriptions", true)?);
    c["subscriptionUpdateHours"] = json!(num(v, "SubscriptionUpdateHours", 6)?);
    let mut groups = Vec::new();
    let mut chosen = None;
    let active = v["ActiveServer"].as_str().ok_or(BAD)?;
    for item in v["Subscriptions"].as_array().ok_or(BAD)? {
        let links = strings(&item["Servers"])?;
        if links.is_empty() {
            return Err(BAD.into());
        }
        let mut selected = 0;
        if let Some(i) = links.iter().position(|s| s == active)
            && chosen.is_none()
        {
            chosen = Some(groups.len());
            selected = i;
        }
        let profiles = links
            .iter()
            .map(|s| Profile::from_link(s))
            .collect::<Res<Vec<_>>>()?;
        let source = string(&item["Source"]).filter(|s| !s.is_empty());
        if source
            .as_deref()
            .is_some_and(|s| !s.starts_with("https://") || crate::vpn::website(s).is_none())
        {
            return Err(BAD.into());
        }
        let details = Details {
            announcement: string(&item["Announcement"]),
            website: string(&item["Website"]),
            used: item["TrafficUsed"].as_u64(),
            total: item["TrafficLimit"].as_u64(),
            update_hours: item["UpdateHours"].as_u64().and_then(|n| n.try_into().ok()),
            ..Default::default()
        };
        let mut routing = routes(&item["Routing"])?;
        if routing.is_none()
            && ["Direct", "Proxy", "Block"]
                .iter()
                .any(|k| item[*k].as_array().is_some_and(|a| !a.is_empty()))
        {
            routing = routes(item)?;
        }
        let sub = Subscription {
            profiles,
            title: string(&item["Title"]),
            details,
            routing,
        };
        groups.push(Group {
            source,
            sub,
            selected,
            updated: crate::store::now(),
        });
    }
    if groups.is_empty() && active.is_empty() {
        return Ok(None);
    }
    let i = chosen.ok_or(BAD)?;
    Ok(Some(Account {
        current: groups.remove(i),
        others: groups,
        imported: routes(&v["ImportedRouting"])?,
    }))
}
fn group_value(g: &Group, old: &Value) -> Res<Value> {
    let mut item = if old.is_object() {
        old.clone()
    } else {
        json!({})
    };
    let raw = strings(&old["Servers"])?;
    let mut servers = vec![];
    for p in &g.sub.profiles {
        let saved = raw
            .iter()
            .find(|s| Profile::from_link(s).is_ok_and(|v| v == *p));
        servers.push(if let Some(s) = saved {
            s.clone()
        } else {
            p.classic_uri()?
        });
    }
    item["Servers"] = json!(servers);
    item["Source"] = json!(g.source.as_deref().unwrap_or(""));
    item["Title"] = json!(g.sub.title);
    let d = &g.sub.details;
    item["TrafficUsed"] = json!(d.used);
    item["TrafficLimit"] = json!(d.total);
    item["UpdateHours"] = json!(d.update_hours);
    item["Website"] = json!(d.website);
    item["Announcement"] = json!(d.announcement);
    let rt = routing(g.sub.routing.as_ref(), &old["Routing"]);
    for key in ["Direct", "Proxy", "Block"] {
        item[key] = rt.get(key).cloned().unwrap_or_else(|| json!([]))
    }
    item["Routing"] = rt;
    Ok(item)
}
pub(super) fn project(before: &Value, c: &Value, account: Option<&Account>) -> Res<Value> {
    let p = Plan::read_settings(c)?;
    let mut v = if before.is_object() {
        before.clone()
    } else {
        json!({})
    };
    let direct = p.mode == Mode::ExceptSelected || (p.mode == Mode::All && p.direct_selected);
    let was = before["AppMode"] == 2
        || (before["AppMode"] == 0 && before["DirectSelectedWhenDisabled"] == true);
    let old_active = json!({"Applications":before["Applications"],"Files":before["ApplicationFiles"],"Previews":before["AppPreviews"]});
    let old_other = &before["OtherSelection"];
    let selection = |names: &[String], old: &Value, guarded: bool| {
        let mut x = if old.is_object() {
            old.clone()
        } else {
            json!({})
        };
        x["Applications"] = json!(names);
        for k in ["Files", "Previews"] {
            if !x[k].is_object() {
                x[k] = json!({})
            }
            x[k].as_object_mut()
                .unwrap()
                .retain(|key, _| names.iter().any(|n| n.eq_ignore_ascii_case(key)));
        }
        if guarded {
            for path in &p.protected_paths {
                if let Some(name) = std::path::Path::new(path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    && let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(name))
                {
                    x["Files"]
                        .as_object_mut()
                        .unwrap()
                        .retain(|k, _| !n.eq_ignore_ascii_case(k));
                    x["Files"][n] = json!(path);
                }
            }
        }
        x
    };
    let a = selection(
        &p.applications,
        if was == direct {
            &old_active
        } else {
            old_other
        },
        !direct,
    );
    let b = selection(
        &p.alternate_applications,
        if was == direct {
            old_other
        } else {
            &old_active
        },
        direct,
    );
    v["Applications"] = a["Applications"].clone();
    v["ApplicationFiles"] = a["Files"].clone();
    v["AppPreviews"] = a["Previews"].clone();
    v["OtherSelection"] = b;
    v["DirectSelectedWhenDisabled"] = json!(direct);
    v["AppMode"] = json!(match p.mode {
        Mode::All => 0,
        Mode::OnlySelected => 1,
        Mode::ExceptSelected => 2,
    });
    v["KillSwitchEnabled"] = json!(p.kill_switch);
    v["SniffDomains"] = json!(p.sniff_domains);
    v["DnsProvider"] = json!(u8::from(p.google_dns));
    v["TunnelMtu"] = json!(if p.low_mtu { 1280 } else { 1500 });
    v["Direct"] = json!(p.direct);
    v["Proxy"] = json!(p.proxy);
    v["Block"] = json!(p.block);
    for (w, r, d) in [
        ("UseSubscriptionRules", "useRouting", json!(true)),
        (
            "AutoUpdateSubscriptions",
            "autoUpdateSubscriptions",
            json!(true),
        ),
        (
            "SubscriptionUpdateHours",
            "subscriptionUpdateHours",
            json!(6),
        ),
    ] {
        v[w] = c.get(r).cloned().unwrap_or(d)
    }
    let mut subscriptions = vec![];
    v["ActiveServer"] = json!("");
    if let Some(acc) = account {
        v["ImportedRouting"] = routing(acc.imported.as_ref(), &before["ImportedRouting"]);
        let prior = before["Subscriptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut taken = vec![false; prior.len()];
        for (i, g) in acc.groups().enumerate() {
            let index = prior.iter().enumerate().position(|(idx, it)| {
                !taken[idx]
                    && if let Some(url) = &g.source {
                        it["Source"] == *url
                    } else {
                        it["Source"].as_str().unwrap_or("").is_empty()
                            && it["Servers"].as_array().is_some_and(|links| {
                                links.iter().any(|s| {
                                    s.as_str()
                                        .and_then(|s| Profile::from_link(s).ok())
                                        .is_some_and(|p| g.sub.profiles.contains(&p))
                                })
                            })
                    }
            });
            let item = group_value(g, index.map(|j| &prior[j]).unwrap_or(&Value::Null))?;
            if i == 0 {
                v["ActiveServer"] = item["Servers"].get(g.selected).ok_or(BAD)?.clone()
            }
            if let Some(j) = index {
                taken[j] = true;
            }
            subscriptions.push((index.unwrap_or(prior.len() + i), item));
        }
        subscriptions.sort_by_key(|s| s.0);
    } else if before["Subscriptions"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        v["ImportedRouting"] = Value::Null
    }
    v["Subscriptions"] = Value::Array(subscriptions.into_iter().map(|(_, x)| x).collect());
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_empty_and_inverse_selection() {
        let v = json!({"ActiveServer":"","Subscriptions":[],"AppMode":2,
            "Applications":["direct.exe"],"ApplicationFiles":{"direct.exe":r"C:\QA\direct.exe"},
            "OtherSelection":{"Applications":["vpn.exe"],"Files":{"vpn.exe":r"C:\QA\vpn.exe"}}});
        let mut c = crate::profile::defaults();
        assert!(take(&v, &mut c).unwrap().is_none());
        let plan = Plan::read_settings(&c).unwrap();
        assert_eq!(plan.protected_paths, [r"C:\QA\vpn.exe"]);
        let out = project(&v, &c, None).unwrap();
        assert_eq!(out["ApplicationFiles"], v["ApplicationFiles"]);
        assert_eq!(out["OtherSelection"]["Files"], v["OtherSelection"]["Files"]);
        assert_eq!(out["AppMode"], 2);
    }
    #[test]
    fn classic_new_link_preserves_escaped_characters() {
        let p=Profile::from_link("vless://00000000-0000-4000-8000-000000000001@127.0.0.1:20001?type=ws&path=%2Fa%2Bb#AB%2B%20%2520").unwrap();
        assert!(Profile::from_link(&p.classic_uri().unwrap()).unwrap() == p);
    }
    #[test]
    fn classic_invalid_route_never_becomes_all() {
        let mut c = crate::profile::defaults();
        assert!(
            take(
                &json!({"AppMode":10,"ActiveServer":"","Subscriptions":[]}),
                &mut c
            )
            .is_err()
        );
        assert!(take(&json!({"AppMode":1,"Applications":["a.exe"],"ApplicationFiles":{"a.exe":r"C:\QA\b.exe"},"ActiveServer":"","Subscriptions":[]}),&mut c).is_err());
    }
}
