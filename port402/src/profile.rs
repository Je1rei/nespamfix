//! Encrypted per-user snapshots. Restore builds a complete replacement
//! before switching entries. The old profile remains available for rollback.
#[path = "profile_bundle.rs"]
pub(crate) mod bundle;
#[path = "profile_network.rs"]
pub(crate) mod network;
#[path = "transfer.rs"]
#[cfg_attr(test, allow(dead_code))]
pub mod transfer;
use crate::{assets, mods, selection::Plan, store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
type Res<T> = Result<T, String>;
const ERROR: &str = "Не удалось сохранить профиль. Проверьте место и права на папку.";
const INVALID: &str = "Копия повреждена или создана в другой учётной записи";
const BACKUP: &str = "profile-404.dat";
const BASELINE: &str = "initial-406.dat";
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Reason {
    Initial,
    Restore,
    Earlier,
    Client,
    Components,
    Z1,
    Z2,
    Proxy,
    Reset,
    Import,
    Dns,
    DnsReset,
    Hosts,
    #[serde(other)]
    Other,
}
impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Initial => "Первый запуск",
            Self::Restore => "До восстановления",
            Self::Earlier => "До запуска старой версии",
            Self::Client => "До обновления клиента",
            Self::Components => "До обновления компонентов",
            Self::Z1 => "До замены Zapret 1",
            Self::Z2 => "До замены Zapret 2",
            Self::Proxy => "До замены TgWsProxy",
            Self::Reset => "До сброса настроек",
            Self::Import => "До импорта данных",
            Self::Dns => "До изменения DNS",
            Self::DnsReset => "До сброса DNS",
            Self::Hosts => "До изменения hosts",
            Self::Other => "Перед изменениями",
        }
    }
    pub fn component(kind: crate::updates::Kind) -> Self {
        use crate::updates::Kind;
        match kind {
            Kind::Tg => Self::Proxy,
            Kind::Z1 => Self::Z1,
            Kind::Z2 => Self::Z2,
            Kind::App => Self::Client,
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Snapshot {
    format: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<Reason>,
    settings: Value,
    account: Option<store::Account>,
    files: Vec<(usize, String, String)>,
    #[serde(default)]
    metadata: Vec<Value>,
    #[serde(default)]
    ip_list: Option<String>,
    #[serde(default)]
    ip_list_v1: Option<String>,
    #[serde(default)]
    personal: [Option<crate::zapret::UserLists>; 2],
    #[serde(default)]
    proxy_profile: Option<String>,
    #[serde(default)]
    components: crate::updates::SavedComponents,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows: Option<network::Point>,
}
pub fn defaults() -> Value {
    json!({"enableZapret":true,"enableTgWsProxy":true,"enableVpn":true,"useRouting":true,"zapretGeneration":2,"routing":Plan::initial(),"checkAppUpdates":true,"soundsEnabled":true,"noTelegramWindow":false})
}
fn snapshot(root: &Path, settings: Value, account: Option<store::Account>) -> Res<Snapshot> {
    assets::ordinary(root, true)?;
    let mut files = vec![];
    let mut metadata = vec![];
    let mut total = 0;
    for kind in 0..3 {
        for name in mods::list(root, kind) {
            let contents = mods::read(root, kind, &name)?;
            total += contents.len();
            if total > 14 * 1024 * 1024 {
                return Err("Моды превышают 14 МБ. Экспортируйте их отдельно.".into());
            }
            metadata.push(mods::metadata(root, kind, &name)?);
            files.push((kind, name, contents))
        }
    }
    Ok(Snapshot {
        format: 1,
        reason: None,
        settings,
        account,
        files,
        metadata,
        ip_list: Some(crate::ipsets::read(root, true)?.unwrap_or_default()),
        ip_list_v1: Some(crate::ipsets::read(root, false)?.unwrap_or_default()),
        personal: [
            Some(crate::zapret::personal(root, false)?),
            Some(crate::zapret::personal(root, true)?),
        ],
        proxy_profile: None,
        components: Default::default(),
        windows: None,
    })
}
fn write_to(root: &Path, s: &Snapshot, name: &str) -> Res<()> {
    let data = serde_json::to_vec(s).map_err(|_| ERROR)?;
    let encrypted = store::dpapi(&data, true)?;
    if encrypted.len() > 16 * 1024 * 1024 {
        return Err("Слишком большая копия профиля".into());
    }
    store::save(&root.join(name), &encrypted)
}
fn write(root: &Path, s: &Snapshot) -> Res<()> {
    write_to(root, s, BACKUP)
}
fn load(root: &Path) -> Res<Snapshot> {
    load_from(root, BACKUP)
}
fn load_from(root: &Path, name: &str) -> Res<Snapshot> {
    let file = root.join(name);
    if !file.exists() {
        return Err("Нет сохранённой копии профиля".into());
    }
    assets::ordinary(&file, false)?;
    if fs::metadata(&file).map_err(|_| INVALID)?.len() > 16 * 1024 * 1024 {
        return Err(INVALID.into());
    }
    let bytes = fs::read(file).map_err(|_| INVALID)?;
    let s: Snapshot = serde_json::from_slice(&store::dpapi(&bytes, false)?).map_err(|_| INVALID)?;
    if s.format != 1
        || !s.settings.is_object()
        || !s.metadata.is_empty() && s.metadata.len() != s.files.len()
        || s.account
            .as_ref()
            .is_some_and(|a| a.groups().any(|g| g.selected >= g.sub.profiles.len()))
    {
        return Err(INVALID.into());
    }
    Ok(s)
}
fn switch(root: &Path, s: &Snapshot) -> Res<()> {
    if s.settings.get(transfer::tracks::KEY).is_some() {
        transfer::tracks::load(root, &s.settings)?;
    }
    switch_parts(root, s, None)
}
/// Portable imports never replace the subscriptions database or existing
/// mod folders. Only the newly added mod directories join the transaction.
fn switch_parts(root: &Path, s: &Snapshot, append: Option<usize>) -> Res<()> {
    Plan::read_settings(&s.settings).map_err(|_| INVALID)?;
    assets::ordinary(root, true)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temp = root.join(format!("ProfileStage-{id}"));
    let old = root.join(format!("BeforeRestore-{id}"));
    fs::create_dir(&temp).map_err(|_| ERROR)?;
    store::save(
        &temp.join("settings.json"),
        &serde_json::to_vec_pretty(&s.settings).map_err(|_| ERROR)?,
    )?;
    if append.is_none() && (s.account.is_some() || crate::classic::root() == Some(root)) {
        let raw = serde_json::to_vec(&s.account).map_err(|_| ERROR)?;
        store::save(&temp.join("servers.dat"), &store::dpapi(&raw, true)?)?;
    }
    for (i, (id, name, text)) in s.files.iter().enumerate().skip(append.unwrap_or(0)) {
        mods::restore_file(&temp, *id, name, text, s.metadata.get(i).cloned())?;
    }
    if let Some(ip) = s.ip_list.as_ref().filter(|s| !s.is_empty()) {
        let checked = crate::ipsets::validate(ip.as_bytes())?;
        store::save(&temp.join(crate::ipsets::NAME), checked.as_bytes())?;
    }
    if let Some(ip) = s.ip_list_v1.as_ref().filter(|s| !s.is_empty()) {
        let checked = crate::ipsets::validate(ip.as_bytes())?;
        store::save(&temp.join(crate::ipsets::NAME_V1), checked.as_bytes())?;
    }
    let mut keys = vec!["settings.json"];
    if append.is_none() {
        keys.extend(["Mods", "servers.dat"])
    }
    for (i, personal) in s.personal.iter().enumerate() {
        if let Some(lists) = personal {
            let name = crate::zapret::personal_name(i == 1);
            let checked = crate::zapret::validate_personal(lists)?;
            if checked.iter().any(|s| !s.is_empty()) {
                let bytes = serde_json::to_vec(&checked).map_err(|_| INVALID)?;
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err(INVALID.into());
                }
                store::save(&temp.join(name), &bytes)?;
            }
            keys.push(name);
        }
    }
    fs::create_dir(&old).map_err(|_| ERROR)?;
    let mut moved = Vec::<(PathBuf, PathBuf)>::new();
    let result = (|| -> Res<()> {
        for name in keys
            .into_iter()
            .chain(s.ip_list.as_ref().map(|_| crate::ipsets::NAME))
            .chain(s.ip_list_v1.as_ref().map(|_| crate::ipsets::NAME_V1))
        {
            let original = root.join(name);
            let staged = temp.join(name);
            let saved = old.join(name);
            if original.try_exists().map_err(|_| ERROR)? {
                assets::ordinary(&original, name == "Mods")?;
                fs::rename(&original, &saved).map_err(|_| ERROR)?;
                moved.push((original.clone(), saved));
            }
            if staged.try_exists().map_err(|_| ERROR)? {
                fs::rename(&staged, &original).map_err(|_| ERROR)?;
                moved.push((staged, original))
            }
        }
        if let Some(start) = append {
            for (id, name, _) in &s.files[start..] {
                let target = mods::location(root, *id, None)?.join(name);
                let staged = mods::location(&temp, *id, Some(name))?;
                if target.try_exists().map_err(|_| ERROR)? {
                    return Err("Мод уже существует. Обновите список.".into());
                }
                fs::rename(&staged, &target).map_err(|_| ERROR)?;
                moved.push((staged, target));
            }
        }
        // This is the last operation: cross-volume replacement of the
        // portable config is atomic within its own directory.
        if let Some(text) = &s.proxy_profile {
            if root != store::root() {
                return Err(INVALID.into());
            }
            crate::tg::save_config(&crate::updates::runtime::active()?, text)?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        let mut complete = true;
        for (src, dst) in moved.into_iter().rev() {
            complete &= fs::rename(dst, src).is_ok()
        }
        return if complete {
            Err(e)
        } else {
            Err("Откат прерван. Предыдущие файлы в папке BeforeRestore.".into())
        };
    }
    if append.is_some() {
        for name in ["hosts", "lists", "strategies"] {
            let _ = fs::remove_dir(temp.join("Mods").join(name));
        }
        let _ = fs::remove_dir(temp.join("Mods"));
    }
    let _ = fs::remove_dir(temp);
    Ok(())
}
fn capture(root: &Path, settings: &Value, account: Option<store::Account>) -> Res<Snapshot> {
    let mut data = snapshot(root, settings.clone(), account)?;
    if root == store::root() {
        let base = crate::updates::runtime::active()?;
        if base.join("Components").join("TgWsProxy").is_dir() {
            data.proxy_profile = Some(crate::tg::read_config(&base)?);
        }
    }
    data.components = crate::updates::saved_components();
    if root == store::root() {
        data.windows = network::capture(root, settings);
        // Missing network information never blocks a profile checkpoint.
        if data.windows.is_some()
            && serde_json::to_vec(&data).is_ok_and(|bytes| bytes.len() > 16 * 1024 * 1024 - 65536)
        {
            data.windows = None;
        }
    }
    Ok(data)
}
fn timestamp() -> Res<u128> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ERROR)?
        .as_nanos())
}
fn snapshot_file(root: &Path, mut data: Snapshot, reason: Reason) -> Res<String> {
    let file = if reason == Reason::Initial {
        BASELINE.to_owned()
    } else {
        format!("before-switch-{}.dat", timestamp()?)
    };
    data.reason = Some(reason);
    if root.join(&file).try_exists().map_err(|_| ERROR)? {
        return Err("Копия уже существует".into());
    }
    write_to(root, &data, &file)?;
    if !same(&data, &load_from(root, &file)?) {
        return Err(INVALID.into());
    }
    Ok(file)
}
pub fn checkpoint(
    settings: &Value,
    account: Option<store::Account>,
    reason: Reason,
) -> Res<String> {
    let root = store::root();
    snapshot_file(&root, capture(&root, settings, account)?, reason)
}
/// The immutable first-run copy has its own identity. A corrupt file is
/// retained for inspection and is never replaced with the current profile.
pub fn ensure_baseline(settings: &Value, account: Option<store::Account>) -> Res<bool> {
    let root = store::root();
    if root.join(BASELINE).try_exists().map_err(|_| ERROR)? {
        return Ok(false);
    }
    Plan::read_settings(settings)?;
    if account.is_none() && root.join("servers.dat").try_exists().map_err(|_| ERROR)?
        && (crate::classic::root().is_none() || store::Account::load()?.is_some())
    {
        return Err("Сначала проверьте данные VPN. Исходная копия отложена.".into());
    }
    checkpoint(settings, account, Reason::Initial)?;
    Ok(true)
}
#[derive(Clone, Debug)]
pub struct Entry {
    name: String,
    digest: String,
    pub date: String,
    pub size: u64,
    pub automatic: bool,
    pub baseline: bool,
    pub title: &'static str,
    pub contents: Vec<String>,
    pub readable: bool,
}
fn allowed_name(name: &str) -> bool {
    name == BACKUP
        || name == BASELINE
        || ["backup-", "before-switch-"].iter().any(|prefix| {
            name.strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(".dat"))
                .is_some_and(|s| {
                    (10..=30).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit())
                })
        })
}
fn history_at(root: &Path) -> Vec<Entry> {
    let mut entries = vec![];
    if assets::ordinary(root, true).is_err() {
        return entries;
    }
    let Ok(items) = fs::read_dir(root) else {
        return entries;
    };
    let mut files = items
        .flatten()
        .filter_map(|file| {
            let name = file.file_name().into_string().ok()?;
            if !allowed_name(&name) || assets::ordinary(&file.path(), false).is_err() {
                return None;
            }
            let m = file.metadata().ok()?;
            if m.len() > 16 * 1024 * 1024 {
                return None;
            }
            Some((m.modified().ok()?, name, m))
        })
        .collect::<Vec<_>>();
    files.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (_, name, meta) in files {
        if let Ok(digest) = assets::digest(&root.join(&name)) {
            let baseline = name == BASELINE;
            let automatic = name.starts_with("before-switch-");
            let mut item = Entry {
                date: assets::local_stamp(&meta, true),
                size: meta.len(),
                automatic,
                baseline,
                name,
                digest,
                title: "Копия недоступна",
                contents: Vec::new(),
                readable: false,
            };
            // Only display section names, numeric counts and validated versions.
            // Account URLs, keys, file names and paths never reach the history list.
            if let Ok(data) = item.read(root) {
                item.readable = true;
                item.title = if baseline {
                    Reason::Initial.label()
                } else if automatic {
                    data.reason.unwrap_or(Reason::Other).label()
                } else {
                    "Копия профиля"
                };
                let servers = data.account.as_ref().map_or(0, |a| {
                    a.groups().map(|g| g.sub.profiles.len()).sum::<usize>()
                });
                let mut summary = vec!["Настройки".to_string()];
                if servers > 0 {
                    summary.push(format!("Серверов VPN {servers}"));
                }
                if !data.files.is_empty() {
                    summary.push(format!("Модов {}", data.files.len()));
                }
                item.contents.push(summary.join(" · "));
                let mut parts = Vec::new();
                for (i, key) in ["Zapret 1", "Zapret 2", "TgWsProxy"].iter().enumerate() {
                    if let Some(component) = &data.components[i] {
                        parts.push(if let Some(version) = component.version_label() {
                            format!("{key} {version}")
                        } else {
                            key.to_string()
                        });
                    } else if i == 2 && data.proxy_profile.is_some() {
                        parts.push(key.to_string());
                    }
                }
                if !parts.is_empty() {
                    item.contents.push(parts.join(" · "));
                }
                let mut lists = Vec::new();
                if data.ip_list.is_some() || data.ip_list_v1.is_some() {
                    lists.push("Списки IP");
                }
                if data.personal.iter().any(Option::is_some) {
                    lists.push("Личные списки");
                }
                if data.settings.get(transfer::tracks::KEY).is_some() {
                    lists.push("Свои треки");
                }
                if !lists.is_empty() {
                    item.contents.push(lists.join(" · "));
                }
                if let Some(point) = &data.windows {
                    item.contents.push(point.summary());
                }
            } else {
                item.contents
                    .push("Ошибка чтения или другая учётная запись".into());
            }
            entries.push(item);
        }
    }
    entries
}
pub fn history() -> Vec<Entry> {
    history_at(&store::root())
}
impl Entry {
    pub(crate) fn selection_key(&self) -> impl std::hash::Hash + '_ {
        (&self.name, &self.digest)
    }
    fn checked(&self, root: &Path) -> Res<PathBuf> {
        assets::ordinary(root, true)?;
        if !allowed_name(&self.name) {
            return Err(INVALID.into());
        }
        let file = root.join(&self.name);
        assets::check(&file, &self.digest)
            .map_err(|_| "Копия изменилась. Откройте список заново.")?;
        Ok(file)
    }
    fn read(&self, root: &Path) -> Res<Snapshot> {
        self.checked(root)?;
        let data = load_from(root, &self.name)?;
        self.checked(root)?;
        Ok(data)
    }
    fn delete_at(&self, root: &Path) -> Res<()> {
        std::fs::remove_file(self.checked(root)?).map_err(|_| "Не удалось удалить копию".into())
    }
    pub fn delete(&self) -> Res<()> {
        self.delete_at(&store::root())
    }
}
fn same<T: Serialize>(a: &T, b: &T) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}
fn manual(root: &Path, data: &Snapshot) -> Res<String> {
    let file = root.join(BACKUP);
    if file.try_exists().map_err(|_| ERROR)? {
        assets::ordinary(&file, false)?;
        if load(root).is_ok_and(|a| same(&a, data)) {
            return Ok("Изменений нет. Копия уже сохранена.".into());
        }
        // Retain unrecognised or damaged old data rather than overwrite it.
        let prior = root.join(format!("backup-{}.dat", timestamp()?));
        let hash = assets::digest(&file)?;
        fs::copy(&file, &prior).map_err(|_| ERROR)?;
        assets::check(&prior, &hash)?;
    }
    write(root, data)?;
    if !same(&load(root)?, data) {
        return Err(INVALID.into());
    }
    Ok(format!("Копия проверена · модов {}", data.files.len()))
}
pub fn backup(
    settings: &Value,
    account: Option<store::Account>,
    steps: &mut Vec<String>,
) -> Res<String> {
    Plan::read_settings(settings)?;
    steps.push("Настройки туннеля проверены".into());
    let root = store::root();
    let data = capture(&root, settings, account)?;
    steps.push(format!("Собраны настройки и моды · {}", data.files.len()));
    steps.push(format!(
        "В составе копии версий компонентов · {}",
        data.components.iter().flatten().count()
    ));
    let result = manual(&root, &data)?;
    steps.push("Копия расшифрована и сверена с профилем".into());
    Ok(result)
}
fn preserve(s: &mut Snapshot, current: &Value) -> Res<()> {
    crate::selection::normalize_home(&mut s.settings);
    if s.settings.get("routing").is_none() {
        s.settings["routing"] = json!(Plan::initial());
    }
    Plan::read_settings(&s.settings).map_err(|_| INVALID)?;
    // Don't opt the current account into public presence, startup or automation.
    for key in [
        "discordRpc",
        "startVpn",
        "startZapret",
        "startTelegram",
        "startHidden",
        "activeHosts",
        "checkAppUpdates",
        "buttonScenario",
        "serviceScenarios",
        "watchStrategy",
        "fullModeConfirmed",
    ] {
        if let Some(v) = current.get(key) {
            s.settings[key] = v.clone();
        } else if let Some(map) = s.settings.as_object_mut() {
            map.remove(key);
        }
    }
    Ok(())
}
pub struct Preview {
    pub lines: Vec<String>,
    pub packages: Vec<String>,
    pub windows: Vec<network::Row>,
    pub with_windows: bool,
    pub(crate) local_settings: Option<bundle::SettingsReview>,
    pub bundle: Option<bundle::Review>,
    pub bundle_warning: Option<String>,
}
pub fn compare(entry: &Entry, settings: &Value, account: Option<store::Account>) -> Res<Preview> {
    let root = store::root();
    let mut saved = entry.read(&root)?;
    preserve(&mut saved, settings)?;
    let current = capture(&root, settings, account)?;
    let mut result = differences(&saved, &current);
    result.local_settings = bundle::review_settings(entry, &saved, &current).ok();
    if !result.windows.is_empty() {
        if result.windows.iter().all(network::Row::enabled) {
            match bundle::review(entry, &saved, &current, &result.windows) {
                Ok(token) => result.bundle = Some(token),
                Err(message) => result.bundle_warning = Some(message),
            }
        }
    }
    Ok(result)
}
fn differences(saved: &Snapshot, current: &Snapshot) -> Preview {
    let mut lines = vec![];
    let mut packages = vec![];
    if saved.settings != current.settings {
        lines.push("Настройки приложения".into());
    }
    if !same(&saved.account, &current.account) {
        let size = |s: &Snapshot| {
            s.account.as_ref().map_or(0, |a| {
                a.groups().map(|g| g.sub.profiles.len()).sum::<usize>()
            })
        };
        lines.push(format!("Серверы VPN · {} → {}", size(current), size(saved)));
    }
    if saved.files != current.files
        || !saved.metadata.is_empty() && saved.metadata != current.metadata
    {
        lines.push(format!(
            "Моды · {} → {}",
            current.files.len(),
            saved.files.len()
        ));
    }
    if saved.ip_list.is_some() && saved.ip_list != current.ip_list
        || saved.ip_list_v1.is_some() && saved.ip_list_v1 != current.ip_list_v1
    {
        lines.push("Список IP-адресов".into());
    }
    if saved.proxy_profile.is_some() && saved.proxy_profile != current.proxy_profile {
        lines.push("Конфигурация и ключ TgWsProxy".into());
    }
    if saved.settings[transfer::tracks::KEY] != current.settings[transfer::tracks::KEY] {
        lines.push("Свои треки".into());
    }
    if saved
        .personal
        .iter()
        .zip(&current.personal)
        .any(|(a, b)| a.is_some() && a != b)
    {
        lines.push("Пользовательские списки Zapret".into());
    }
    for (i, label) in ["Zapret 1", "Zapret 2", "TgWsProxy"].iter().enumerate() {
        if saved.components[i] != current.components[i]
            && let Some(s) = &saved.components[i]
        {
            let before = current.components[i]
                .as_ref()
                .map_or("нет", |r| r.version.as_str());
            packages.push(format!(
                "{label} · {before} → {}{}",
                s.version,
                if s.pinned {
                    " · закрепить"
                } else {
                    ""
                }
            ));
        }
    }
    let windows = network::compare(saved.windows.as_ref(), current.windows.as_ref());
    Preview {
        lines,
        packages,
        windows,
        with_windows: saved.windows.is_some(),
        local_settings: None,
        bundle: None,
        bundle_warning: None,
    }
}
pub type Restored = (Value, Option<store::Account>);
pub fn restore_entry(
    entry: &Entry,
    current: &Value,
    account: Option<store::Account>,
    components: bool,
    steps: &mut Vec<String>,
) -> Res<Restored> {
    let root = store::root();
    let mut s = entry.read(&root)?;
    steps.push("Файл копии проверен и расшифрован".into());
    preserve(&mut s, current)?;
    steps.push("Сохранены ограничения запуска".into());
    let before = capture(&root, current, account)?;
    let diff = differences(&s, &before);
    if diff.lines.is_empty() && (!components || diff.packages.is_empty()) {
        return Err("Профиль уже совпадает с копией".into());
    }
    snapshot_file(&root, before, Reason::Restore)?;
    steps.push("Создана копия для возврата".into());
    if components {
        crate::updates::with_components(&s.components, || switch(&root, &s))?;
    } else {
        switch(&root, &s)?;
    }
    steps.push(format!("Разделов профиля изменено · {}", diff.lines.len()));
    if components && !diff.packages.is_empty() {
        steps.push(format!(
            "Версий компонентов изменено · {}",
            diff.packages.len()
        ));
    }
    Ok((s.settings, s.account))
}
/// Only invoked after explicit confirmation. Preserve the exact bytes
/// (even for malformed JSON) without saving any unencrypted settings copies.
pub fn preserve_settings() -> Res<()> {
    let root = store::root();
    let path = root.join("settings.json");
    assets::ordinary(&root, true)?;
    assets::ordinary(&path, false)?;
    let raw = fs::read(&path).map_err(|_| ERROR)?;
    let protected = store::dpapi(&raw, true)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| ERROR)?
        .as_nanos();
    let file = root.join(format!("before-repair-{stamp}.dat"));
    store::save(&file, &protected)?;
    if store::dpapi(&fs::read(file).map_err(|_| ERROR)?, false)? != raw {
        return Err(ERROR.into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_reuses_unchanged_keeps_old_and_checks_identity() {
        let root = std::env::temp_dir().join(format!("history406-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        mods::restore_file(
            &root,
            1,
            "Sites",
            "example.test",
            Some(json!({"name":"Sites","author":"Lab","description":"Example","type":"list"})),
        )
        .unwrap();
        store::save(&root.join(crate::ipsets::NAME), b"192.0.2.1\n").unwrap();
        let data = snapshot(&root, defaults(), None).unwrap();
        manual(&root, &data).unwrap();
        let first = history_at(&root).remove(0);
        manual(&root, &data).unwrap();
        assert_eq!(history_at(&root).len(), 1);
        let mut settings = defaults();
        settings["light"] = json!(true);
        let changed = snapshot(&root, settings, None).unwrap();
        assert_eq!(differences(&data, &changed).lines.len(), 1);
        manual(&root, &changed).unwrap();
        assert_eq!(history_at(&root).len(), 2);
        assert!(first.delete_at(&root).is_err());
        let old = history_at(&root)
            .into_iter()
            .find(|e| e.name != BACKUP)
            .unwrap();
        assert!(same(&old.read(&root).unwrap(), &data));
        snapshot_file(&root, changed, Reason::Components).unwrap();
        assert_eq!(history_at(&root).len(), 3);
        let receipt = history_at(&root).into_iter().find(|e| e.automatic).unwrap();
        assert_eq!(receipt.title, Reason::Components.label());
        assert!(receipt.readable && !receipt.contents.is_empty());
        assert!(!receipt.contents.join(" ").contains("example.org"));
        old.delete_at(&root).unwrap();
        assert_eq!(history_at(&root).len(), 2);
        assert!(old.delete_at(&root).is_err());
        snapshot_file(&root, data.clone(), Reason::Initial).unwrap();
        let initial = history_at(&root).into_iter().find(|e| e.baseline).unwrap();
        assert!(initial.readable && !initial.automatic);
        assert!(snapshot_file(&root, data.clone(), Reason::Initial).is_err());
        initial.checked(&root).unwrap();
        fs::write(root.join(BASELINE), b"unreadable").unwrap();
        let damaged = history_at(&root).into_iter().find(|e| e.baseline).unwrap();
        assert!(!damaged.readable && damaged.read(&root).is_err());
        assert!(initial.delete_at(&root).is_err());
        switch(&root, &data).unwrap();
        assert_eq!(
            mods::description(&root, 1, "Sites").unwrap(),
            "Lab · Example"
        );
        assert_eq!(
            crate::ipsets::read(&root, true).unwrap().unwrap(),
            "192.0.2.1\n"
        );
        assert!(!allowed_name("backup-../settings.json"));
        assert!(!allowed_name("before-repair-123456789012.dat"));
        assert!(!allowed_name("servers.dat"));
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn encrypted_profile_restore_has_rollback() {
        let root = std::env::temp_dir().join(format!("profile404-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        mods::save(&root, 1, "sites", "example.org").unwrap();
        let data = snapshot(&root, defaults(), None).unwrap();
        write(&root, &data).unwrap();
        let raw = fs::read(root.join(BACKUP)).unwrap();
        assert!(!raw.windows(11).any(|s| s == b"example.org"));
        mods::save(&root, 1, "sites", "changed.test").unwrap();
        let mut damaged = load(&root).unwrap();
        damaged.settings["routing"] = json!({"applications":["example.exe"]});
        assert!(switch(&root, &damaged).is_err());
        assert_eq!(mods::read(&root, 1, "sites").unwrap(), "changed.test");
        switch(&root, &load(&root).unwrap()).unwrap();
        assert_eq!(mods::read(&root, 1, "sites").unwrap(), "example.org");
        let old = fs::read_dir(&root)
            .unwrap()
            .flatten()
            .find(|f| {
                f.file_name()
                    .to_string_lossy()
                    .starts_with("BeforeRestore-")
            })
            .unwrap()
            .path();
        assert_eq!(mods::read(&old, 1, "sites").unwrap(), "changed.test");
        fs::write(root.join(BACKUP), b"broken").unwrap();
        assert!(load(&root).is_err());
        assert_eq!(mods::read(&root, 1, "sites").unwrap(), "example.org");
        fs::remove_dir_all(&root).unwrap();
    }
}
