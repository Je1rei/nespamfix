//! WPF 403 adapter for the existing compiled catalog. Neither host names
//! nor argument text are deserialized from a profile. No command interpreter.
use super::{Res, recipes};
use crate::servers::sites::{METHODS, Selection};

const BAD: &str = "В выбранной конфигурации нет подходящего профиля для этого сайта.";

fn template(method: u8) -> Res<Vec<&'static str>> {
    if !(1..=METHODS).contains(&method) {
        return Err(BAD.into());
    }
    let raw = recipes::launch_profiles(1, 0, method - 1, false)?;
    let (entry, _) = raw.split_once("--new ").ok_or(BAD)?;
    let row: Vec<_> = entry.split_ascii_whitespace().collect();
    if row.len() < 5
        || row[0] != "--name=SteamCommunityFastly"
        || !row[1].starts_with("--filter-tcp=")
        || !row[2].starts_with("--hostlist-domains=")
        || !row[3].starts_with("--payload=")
        || !row[4..].iter().all(|v| v.starts_with("--lua-desync="))
    {
        return Err(BAD.into());
    }
    Ok(row)
}

pub(super) fn insert(args: &mut Vec<String>, sites: Selection) -> Res<()> {
    if sites.empty() {
        return Ok(());
    }
    let (video, groups) = sites.grouped();
    if !args.iter().any(|a| a.ends_with("zapret-antidpi.lua")) {
        return Err(BAD.into());
    }
    let at = args
        .iter()
        .position(|v| {
            matches!(v.as_str(), "--name=Youtube" | "--name=Domain TLS")
                || video != 0 && v == "--name=GooglevideoWS"
        })
        .ok_or(BAD)?;
    let import = args[..at].iter().any(|v| v == "--template=i");
    let mut extra = Vec::new();
    let mut add = |name: &str, domains: &[&str], method: u8| -> Res<()> {
        let row = template(method)?;
        extra.push(format!("--name={name}"));
        extra.push(row[1].to_owned());
        extra.push(format!("--hostlist-domains={}", domains.join(",")));
        if import {
            extra.push("--import=i".into())
        }
        extra.extend(row[3..].iter().map(|s| s.to_string()));
        extra.push("--new".to_owned());
        Ok(())
    };
    if video != 0 {
        add("YouTubeRedirect", &[Selection::video_host()], video)?
    }
    for (n, names) in groups {
        add(&format!("ServiceTLS{n}"), &names, n)?
    }
    args.splice(at..at, extra);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_public_variants_come_from_the_compiled_catalog() {
        let mut distinct = std::collections::BTreeSet::new();
        for method in 1..=METHODS {
            assert!(distinct.insert(template(method).unwrap()))
        }
        assert!(template(0).is_err() && template(METHODS + 1).is_err());
        let base = vec![
            "../lua/zapret-antidpi.lua".into(),
            "--template=i".into(),
            "--name=GooglevideoWS".into(),
            "--name=Domain TLS".into(),
        ];
        let mut args = base.clone();
        insert(&mut args, Selection::default()).unwrap();
        assert_eq!(args, base);
        let s: Selection = serde_json::from_str("[[0,2],[5,4],[12,4]]").unwrap();
        insert(&mut args, s).unwrap();
        assert_eq!(args[2], "--name=YouTubeRedirect");
        assert_eq!(
            args.iter()
                .filter(|v| v.starts_with("--name=ServiceTLS"))
                .count(),
            1
        );
        assert_eq!(args.iter().filter(|v| *v == "--import=i").count(), 2);
        assert_eq!(args[args.len() - 2..], base[2..]);
        assert!(insert(&mut base[..2].to_vec(), s).is_err());
    }
}
