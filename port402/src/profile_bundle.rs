//! A single reviewed operation may cover profile, component versions and
//! previously recorded network changes. Standalone actions remain available.
use super::*;
use sha2::{Digest, Sha256};
use std::sync::Mutex;
static RESTORING: Mutex<()> = Mutex::new(());
const STALE: &str =
    "Содержимое профиля, копии или сетевые настройки изменились. Сравните копию ещё раз.";
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Review {
    fingerprint: [u8; 32],
    rows: Vec<network::Row>,
}
fn source_files(root: &Path) -> Res<[Option<String>; 2]> {
    let mut versions = [None, None];
    for (slot, file) in versions.iter_mut().zip(["settings.json", "servers.dat"]) {
        let path = root.join(file);
        if path.try_exists().map_err(|_| ERROR)? {
            *slot = Some(assets::digest(&path)?);
        }
    }
    Ok(versions)
}
fn fingerprint(
    entry: &str,
    now: &Snapshot,
    files: &[Option<String>; 2],
    selectors: &[Option<String>],
) -> Res<[u8; 32]> {
    let data = serde_json::to_vec(&(entry, now, files, selectors)).map_err(|_| INVALID)?;
    Ok(Sha256::digest(data).into())
}
pub(super) fn review(
    entry: &Entry,
    saved: &Snapshot,
    now: &Snapshot,
    rows: &[network::Row],
) -> Res<Review> {
    if rows.is_empty() || rows.iter().any(|r| !r.enabled()) {
        return Err(STALE.into());
    }
    network::bundle_hosts(saved, now)?;
    let root = store::root();
    let files = source_files(&root)?;
    if !same(&store::Account::load()?, &now.account) {
        return Err(STALE.into());
    }
    let fingerprint = fingerprint(
        &entry.digest,
        now,
        &files,
        &crate::updates::selector_hashes()?,
    )?;
    Ok(Review {
        fingerprint,
        rows: rows.to_owned(),
    })
}
/// A settings-only review authorizes exactly one local JSON replacement.
/// It cannot be upgraded to a package, service or Windows rollback after preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SettingsReview([u8; 32]);

fn settings_only(saved: &Snapshot, live: &Snapshot) -> bool {
    saved.settings != live.settings
        && saved.settings["routing"] == live.settings["routing"]
        && saved.settings[transfer::tracks::KEY] == live.settings[transfer::tracks::KEY]
        && saved.files == live.files
        && saved.metadata == live.metadata
        && saved.ip_list == live.ip_list
        && saved.ip_list_v1 == live.ip_list_v1
        && saved.personal == live.personal
        && saved.proxy_profile == live.proxy_profile
        && saved.components == live.components
        && same(&saved.account, &live.account)
}

fn settings_review_at(
    root: &Path,
    entry: &Entry,
    saved: &Snapshot,
    live: &Snapshot,
    selectors: &[Option<String>],
) -> Res<SettingsReview> {
    if !settings_only(saved, live) {
        return Err(STALE.into());
    }
    let file = root.join("settings.json");
    assets::ordinary(&file, false)?;
    let inputs = source_files(root)?;
    if crate::selection::decode_settings(fs::read(file))?.as_ref() != Some(&live.settings) {
        return Err(STALE.into());
    }
    Ok(SettingsReview(fingerprint(&entry.digest, live, &inputs, selectors)?))
}

pub(super) fn review_settings(
    entry: &Entry,
    saved: &Snapshot,
    live: &Snapshot,
) -> Res<SettingsReview> {
    if !settings_only(saved, live) || !same(&store::Account::load()?, &live.account) {
        return Err(STALE.into());
    }
    settings_review_at(&store::root(), entry, saved, live, &crate::updates::selector_hashes()?)
}

pub(crate) fn restore_settings(
    entry: &Entry,
    accepted: &SettingsReview,
    settings: &Value,
    account: Option<store::Account>,
    steps: &mut Vec<String>,
) -> Res<Restored> {
    let _hold = RESTORING
        .try_lock()
        .map_err(|_| "Восстановление уже выполняется")?;
    let root = store::root();
    let mut saved = entry.read(&root)?;
    preserve(&mut saved, settings)?;
    let now = capture(&root, settings, account.clone())?;
    if review_settings(entry, &saved, &now)? != *accepted {
        return Err(STALE.into());
    }
    let bytes = serde_json::to_vec_pretty(&saved.settings).map_err(|_| ERROR)?;
    let undo = snapshot_file(&root, now, Reason::Restore)?;
    steps.push(format!("Копия для возврата · {undo}"));
    // Recheck after the encrypted checkpoint, with both service owners still
    // locked. No configuration or data directories get renamed by this path.
    let latest = capture(&root, settings, account.clone())?;
    entry.checked(&root)?;
    if review_settings(entry, &saved, &latest)? != *accepted {
        return Err(STALE.into());
    }
    store::save(&root.join("settings.json"), &bytes)?;
    steps.push("Восстановлены только настройки приложения".into());
    Ok((saved.settings, account))
}

pub(crate) fn restore(
    entry: &Entry,
    accepted: &Review,
    settings: &Value,
    account: Option<store::Account>,
    steps: &mut Vec<String>,
) -> Res<Restored> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Нет доступа к сетевым настройкам Windows".into());
    }
    let _vpn = crate::tunnel::reserve_for_restore()?;
    let _hold = RESTORING
        .try_lock()
        .map_err(|_| "Восстановление уже выполняется")?;
    let root = store::root();
    let mut saved = entry.read(&root)?;
    preserve(&mut saved, settings)?;
    let now = capture(&root, settings, account)?;
    let rows = network::compare(saved.windows.as_ref(), now.windows.as_ref());
    let check = review(entry, &saved, &now, &rows)?;
    if &check != accepted {
        return Err(STALE.into());
    }
    let hosts = network::bundle_hosts(&saved, &now)?;
    if let Some((_, active)) = &hosts
        && crate::zapret::strings(&saved.settings, "activeHosts") != *active
    {
        saved.settings["activeHosts"] = json!(active);
    }
    let diff = differences(&saved, &now);
    let inputs = source_files(&root)?;
    let undo = snapshot_file(&root, now.clone(), Reason::Restore)?;
    steps.push(format!("Копия для возврата · {undo}"));
    entry.checked(&root)?;
    if review(entry, &saved, &now, &rows)? != check {
        return Err(STALE.into());
    }
    let result = crate::updates::with_components(&saved.components, || {
        network::with_all(
            &rows,
            &now,
            hosts.as_ref().map(|(entries, _)| entries),
            steps,
            || {
                if source_files(&root)? != inputs {
                    return Err(STALE.into());
                }
                if !diff.lines.is_empty() {
                    // Re-read local inputs once more after any component staging.
                    // Exclude the component selectors and network changes of this transaction.
                    let mut live = snapshot(&root, settings.clone(), store::Account::load()?)?;
                    let mut source = now.clone();
                    source.windows = None;
                    source.components = Default::default();
                    if source.proxy_profile.is_some() {
                        live.proxy_profile =
                            Some(crate::tg::read_config(&crate::updates::runtime::active()?)?);
                    }
                    if !same(&source, &live) {
                        return Err(STALE.into());
                    }
                    switch(&root, &saved)?;
                }
                Ok(())
            },
        )
    });
    if let Err(e) = result {
        return Err(format!("{e} Копия для возврата · {undo}"));
    }
    if !diff.packages.is_empty() {
        steps.push(format!(
            "Версий компонентов изменено · {}",
            diff.packages.len()
        ))
    }
    steps.push(format!("Разделов профиля изменено · {}", diff.lines.len()));
    Ok((saved.settings, saved.account))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restoring_legacy_settings_discards_only_retired_visual_keys() {
        let root = std::env::temp_dir().join(format!("legacy-map406-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut current = defaults();
        current["fullMode"] = json!(true);
        current["buttonScenario"] = json!({"start":[]});
        current["glassBackground"] = json!("live");
        let mut old = current.clone();
        old["classicHomeLayout"] = json!(true);
        old["hideGlobe"] = json!(true);
        old["homeBackground"] = json!(4);
        let mut saved = snapshot(&root, old.clone(), None).unwrap();
        manual(&root, &saved).unwrap();
        let entry = history_at(&root).remove(0);
        let file = root.join("settings.json");
        old["steam"] = json!(2);
        let bytes = serde_json::to_vec_pretty(&old).unwrap();
        store::save(&file, &bytes).unwrap();
        let now = snapshot(&root, crate::selection::decode_settings(fs::read(&file)).unwrap().unwrap(), None).unwrap();
        preserve(&mut saved, &now.settings).unwrap();
        assert_eq!(saved.settings, current);
        let token = settings_review_at(&root, &entry, &saved, &now, &[]).unwrap();
        assert_eq!(fs::read(&file).unwrap(), bytes);
        old["classicHomeLayout"] = json!(false);
        store::save(&file, &serde_json::to_vec_pretty(&old).unwrap()).unwrap();
        assert_ne!(token, settings_review_at(&root, &entry, &saved, &now, &[]).unwrap());
        assert_eq!(entry.read(&root).unwrap().settings["classicHomeLayout"], true);
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn settings_only_review_rejects_stale_files_or_a_wider_restore() {
        let root = std::env::temp_dir().join(format!("local-settings406-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let file = root.join("settings.json");
        let saved = snapshot(&root, defaults(), None).unwrap();
        manual(&root, &saved).unwrap();
        let entry = history_at(&root).remove(0);
        let mut now = saved.clone();
        now.settings["steam"] = json!(2);
        store::save(&file, &serde_json::to_vec_pretty(&now.settings).unwrap()).unwrap();
        let token = settings_review_at(&root, &entry, &saved, &now, &[]).unwrap();
        let selectors = [Some("new component".to_owned())];
        assert_ne!(token, settings_review_at(&root, &entry, &saved, &now, &selectors).unwrap());
        for key in ["routing", transfer::tracks::KEY] {
            let mut wider = saved.clone();
            wider.settings[key] = json!("new");
            assert!(!settings_only(&wider, &now));
        }
        let mut wider = saved.clone();
        wider.proxy_profile = Some("different".into());
        assert!(!settings_only(&wider, &now));
        let mut wider = saved.clone();
        wider.files.push((1, "list".into(), "edited".into()));
        assert!(!settings_only(&wider, &now));
        store::save(&file, &serde_json::to_vec(&now.settings).unwrap()).unwrap();
        assert_ne!(token, settings_review_at(&root, &entry, &saved, &now, &[]).unwrap());
        store::save(&file, b"{\"steam\":1}").unwrap();
        assert!(settings_review_at(&root, &entry, &saved, &now, &[]).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"{\"steam\":1}");
        assert_eq!(history_at(&root).len(), 1);
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn same_totals_do_not_authorize_a_different_restore() {
        let mut now = Snapshot {
            format: 1,
            reason: None,
            settings: json!({"theme":"dark"}),
            account: None,
            files: vec![(2, "hosts".into(), "data A".into())],
            metadata: vec![],
            ip_list: None,
            ip_list_v1: None,
            personal: [None, None],
            proxy_profile: None,
            components: Default::default(),
            windows: None,
        };
        let empty = [None, None];
        let first = fingerprint("backup", &now, &empty, &empty).unwrap();
        assert_ne!(first, fingerprint("other", &now, &empty, &empty).unwrap());
        assert_ne!(
            first,
            fingerprint("backup", &now, &[Some("edited".into()), None], &empty).unwrap()
        );
        assert_ne!(
            first,
            fingerprint("backup", &now, &empty, &[Some("edited".into()), None]).unwrap()
        );
        now.files[0].2 = "data B".into();
        assert_ne!(first, fingerprint("backup", &now, &empty, &empty).unwrap())
    }
}
