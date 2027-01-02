use super::*;
pub(super) type Feed = (Res<Vec<Release>>, Option<String>);

// Only transport failures qualify. A cancelled operation, rejected metadata,
// an HTTP error or a size violation must never be retried through another stack.
pub(super) fn try_alternate(exit: Option<i32>, http: u16) -> bool {
    http < 400 && matches!(exit, Some(5 | 6 | 7 | 16 | 18 | 28 | 35 | 51 | 52 | 55 | 56 | 58 | 60 | 77 | 92))
}
pub(super) fn reason(exit: Option<i32>, http: u16) -> String {
    if http >= 400 || http >= 300 && exit == Some(0) {
        return match http {
            429 => "HTTP 429 · лимит запросов".into(),
            403 => "HTTP 403 · доступ ограничен".into(),
            _ => format!("HTTP {http}"),
        };
    }
    let c = exit.unwrap_or(-1);
    let msg = match c {
        5 | 6 => "Ошибка DNS",
        7 => "Нет соединения",
        28 => "Время ожидания истекло",
        35 | 51 | 58 | 60 | 77 => "Ошибка TLS",
        63 => "Превышен размер файла",
        _ => "Ошибка загрузки",
    };
    format!("{msg} (curl {c})")
}

// An Atom entry can confirm a tag but cannot supply trusted hashes or sizes.
// The newest numeric tag of each generation must match an embedded release.
// Do not label an older pinned package as current when a newer tag is unknown.
fn atom(repo: &str, data: &[u8]) -> Res<Vec<Release>> {
    let bad = "Лента релизов не распознана";
    let text = std::str::from_utf8(data).map_err(|_| bad)?;
    let doc = roxmltree::Document::parse(text).map_err(|_| bad)?;
    let ns = "http://www.w3.org/2005/Atom";
    let root = doc.root_element();
    if !root.has_tag_name((ns, "feed")) {
        return Err(bad.into());
    }
    let prefix = format!("https://github.com/{repo}/releases/tag/");
    let mut newest = BTreeMap::<Kind, ([u32; 4], &str)>::new();
    for link in root
        .children()
        .filter(|n| n.has_tag_name((ns, "entry")))
        .flat_map(|e| e.children())
        .filter(|n| n.has_tag_name((ns, "link")) && n.attribute("rel") == Some("alternate"))
    {
        let Some(tag) = link.attribute("href").and_then(|s| s.strip_prefix(&prefix)) else {
            continue;
        };
        let version = tag.strip_prefix('v').unwrap_or(tag);
        let Some(num) = numbers(version) else {
            continue;
        };
        let kind = match (repo, num[0]) {
            (Z_REPO, 1) => Z1,
            (Z_REPO, 2) => Z2,
            (TG_REPO, _) => Tg,
            _ => continue,
        };
        if newest.get(&kind).is_none_or(|(v, _)| *v < num) {
            newest.insert(kind, (num, tag));
        }
    }
    if newest.is_empty() {
        return Err(bad.into());
    }
    let rows = newest
        .into_iter()
        .filter_map(|(kind, (_, tag))| {
            pins()
                .iter()
                .find(|r| r.kind == kind && r.tag == tag)
                .cloned()
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return Err("Нет подтверждённых пакетов в ленте".into());
    }
    Ok(rows)
}

pub(super) fn check(repo: &str, stop: &AtomicBool) -> Feed {
    if ![APP_REPO, Z_REPO, TG_REPO].contains(&repo) {
        return (Err(BAD.into()), None);
    }
    let path = format!("/repos/{repo}/releases?per_page=40");
    let url = format!("https://api.github.com{path}");
    let read = |bytes: Vec<u8>| {
        parse(repo, &bytes).map_err(|e| {
            if e == FETCH {
                "Некорректный ответ API".to_owned()
            } else {
                e
            }
        })
    };
    let error = match fetch(&url, MAX_FEED, false, stop, |_| {}).and_then(read) {
        Ok(items) => return (Ok(items), None),
        Err(e) if e == BAD || e == CANCEL => return (Err(e), None),
        Err(e) => e,
    };
    if stop.load(Ordering::Acquire) {
        return (Err(CANCEL.into()), None);
    }
    // A rate-limited endpoint should not receive another request immediately.
    if !error.starts_with("HTTP ") {
        match crate::diagnostics::release_metadata("api.github.com", &path, stop, MAX_FEED)
            .and_then(read)
        {
            Ok(items) => {
                return (
                    Ok(items),
                    Some(format!("WinHTTP · первая попытка: {error}")),
                );
            }
            Err(e) if e == BAD => return (Err(e), None),
            Err(_) => {}
        }
    }
    if stop.load(Ordering::Acquire) {
        return (Err(CANCEL.into()), None);
    }
    if repo == APP_REPO {
        return (Err(error), None);
    }
    let path = format!("/{repo}/releases.atom");
    let result = crate::diagnostics::release_metadata("github.com", &path, stop, 2 * 1024 * 1024)
        .and_then(|bytes| atom(repo, &bytes));
    if stop.load(Ordering::Acquire) {
        return (Err(CANCEL.into()), None);
    }
    match result {
        Ok(rows) => (Ok(rows), Some(format!("Atom · GitHub API: {error}"))),
        Err(e) => (Err(format!("API: {error} · Atom: {e}")), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn asset_transport_fallback_is_bounded() {
        for code in [6,7,28,35,60] {
            assert!(try_alternate(Some(code),0));
        }
        assert!(try_alternate(Some(35),302));
        for (code,http) in [(63,0),(22,429),(22,403),(35,429),(0,302),(47,301),(3,0)] {
            assert!(!try_alternate(Some(code),http));
        }
    }
    #[test]
    fn atom_pins_only_and_distinct_errors() {
        let xml = |repo: &str, tags: &[&str]| {
            format!(
            "<feed xmlns=\"http://www.w3.org/2005/Atom\">{}</feed>",
            tags.iter().map(|t|format!("<entry><link rel=\"alternate\" href=\"https://github.com/{repo}/releases/tag/{t}\"/></entry>")).collect::<String>()
        )
        };
        assert_eq!(
            atom(Z_REPO, xml(Z_REPO, &["1.10.4", "2.0.0"]).as_bytes())
                .unwrap()
                .len(),
            2
        );
        assert!(atom(Z_REPO, xml(Z_REPO, &["1.10.4", "1.99.0"]).as_bytes()).is_err());
        assert!(atom(TG_REPO, xml("other/repo", &["v1.12.0"]).as_bytes()).is_err());
        assert_eq!(
            atom(TG_REPO, xml(TG_REPO, &["v1.12.0"]).as_bytes()).unwrap()[0].kind,
            Tg
        );
        assert!(reason(Some(22), 429).contains("429"));
        assert!(reason(Some(60), 0).contains("TLS"));
        assert!(reason(Some(6), 0).contains("DNS"));
    }
    #[test]
    #[ignore = "VM only: public metadata, no installation"]
    fn vm_component_sources() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let stop = AtomicBool::new(false);
        for repo in [Z_REPO, TG_REPO] {
            let (api, note) = check(repo, &stop);
            let api = api.unwrap();
            let xml = crate::diagnostics::release_metadata(
                "github.com",
                &format!("/{repo}/releases.atom"),
                &stop,
                2 * 1024 * 1024,
            )
            .unwrap();
            let alt = atom(repo, &xml).unwrap();
            for kind in KINDS.into_iter().filter(|k| k.repo() == repo) {
                let live = api.iter().find(|r| r.kind == kind).unwrap();
                let pinned = alt.iter().find(|r| r.kind == kind).unwrap();
                assert_eq!(live.digest, pinned.digest);
                println!(
                    "{} {} verified via API and Atom; recovery={:?}",
                    kind.name(),
                    live.version,
                    note
                );
            }
        }
    }
}
