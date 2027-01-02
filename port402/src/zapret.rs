//! Isolated Zapret controller. The catalog is generated from content-pinned
//! offline archives. Shells, external batch programs and user Lua never run.
#[path = "zapret_boot.rs"]
mod boot;
pub(crate) use boot::legacy;
#[cfg(not(test))]
pub(crate) use boot::programs;
#[path = "zapret_exceptions.rs"]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod exceptions;
#[path = "zapret_matches.rs"]
#[cfg_attr(test, allow(dead_code))]
pub(crate) mod matches;
#[path = "recipes.rs"]
pub mod recipes;
#[path = "zapret_repair.rs"]
pub mod repair;
#[path = "strategy_search.rs"]
#[cfg_attr(test, allow(dead_code))]
pub mod search;
#[path = "service_catalog.rs"]
mod service_catalog;
#[path = "steam_trial.rs"]
#[cfg_attr(test, allow(dead_code))]
pub mod steam;
#[path = "strategy_tests.rs"]
mod tests_live;
use crate::{assets, diagnostics, mods, processes, store, traffic};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::windows::{
        io::{AsRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::{
    JobObjects::AssignProcessToJobObject, Threading::CREATE_NO_WINDOW,
};
type Res<T> = Result<T, String>;
const UNKNOWN: &str = "Стратегия не входит в каталог выбранной версии";
const INVALID: &str =
    "Неподдерживаемая команда в моде. Используйте параметры штатных стратегий этой версии.";
pub(crate) const USER_FILES: [&str; 3] = [
    "list-general-user.txt",
    "list-exclude-user.txt",
    "ipset-exclude-user.txt",
];
static NEXT: AtomicU64 = AtomicU64::new(0);
#[path = "zapret_modes.rs"]
pub(crate) mod modes;

#[derive(Deserialize, Default)]
pub(crate) struct Catalog {
    pub files: BTreeMap<String, String>,
    pub hashes: BTreeMap<String, String>,
    pub strategies: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    pub video_mask: u8,
    #[serde(skip)]
    pub video_display: modes::DisplayModes,
    #[serde(skip)]
    pub root: Option<PathBuf>,
    #[serde(skip)]
    pub version: Option<String>,
}
fn stock(v2: bool) -> Arc<Catalog> {
    static FIRST: OnceLock<Arc<Catalog>> = OnceLock::new();
    static SECOND: OnceLock<Arc<Catalog>> = OnceLock::new();
    let (slot, source) = if v2 {
        (&SECOND, include_bytes!("../data/zapret2.json").as_slice())
    } else {
        (&FIRST, include_bytes!("../data/zapret1.json").as_slice())
    };
    slot.get_or_init(|| {
        Arc::new(serde_json::from_slice(source).expect("checked release catalogue"))
    })
    .clone()
}
fn slot(v2: bool) -> &'static RwLock<Arc<Catalog>> {
    static FIRST: OnceLock<RwLock<Arc<Catalog>>> = OnceLock::new();
    static SECOND: OnceLock<RwLock<Arc<Catalog>>> = OnceLock::new();
    (if v2 { &SECOND } else { &FIRST }).get_or_init(|| RwLock::new(stock(v2)))
}
pub(crate) fn stock_selection(v2: bool) {
    *slot(v2).write().unwrap_or_else(|e| e.into_inner()) = stock(v2)
}
fn catalog(v2: bool) -> Arc<Catalog> {
    slot(v2).read().unwrap_or_else(|e| e.into_inner()).clone()
}
pub(crate) fn activate(v2: bool, cat: Catalog) {
    *slot(v2).write().unwrap_or_else(|e| e.into_inner()) = Arc::new(cat);
}
pub(crate) fn version(v2: bool) -> Option<String> {
    catalog(v2).version.clone()
}
pub(crate) fn stock_digest(v2: bool, name: &str) -> Option<String> {
    catalog(v2).hashes.get(name).cloned()
}
pub fn names(v2: bool) -> impl Iterator<Item = String> {
    catalog(v2)
        .strategies
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
}
pub(crate) fn selected_path(v2: bool) -> Option<PathBuf> {
    let cat = catalog(v2);
    let path = cat.root.as_ref()?;
    if path.parent() != Some(crate::updates::versions_dir(false).ok()?.as_path()) {
        return None;
    }
    Some(path.join(if v2 {
        "bin/winws2.exe"
    } else {
        "bin/winws.exe"
    }))
}
pub(crate) fn present(v2: bool) -> bool {
    let cat = catalog(v2);
    if cat.strategies.is_empty() {
        return false;
    }
    let Some(dir) = cat.root.clone().or_else(|| {
        assets::base().ok().map(|base| {
            base.join(if v2 {
                "Components/Zapret/v2"
            } else {
                "Components/Zapret"
            })
        })
    }) else {
        return false;
    };
    assets::ordinary(&dir, true).is_ok()
        && assets::ordinary(&dir.join("bin"), true).is_ok()
        && assets::ordinary(
            &dir.join(if v2 {
                "bin/winws2.exe"
            } else {
                "bin/winws.exe"
            }),
            false,
        )
        .is_ok()
}
pub fn verify(v2: bool) -> Res<PathBuf> {
    let cat = catalog(v2);
    let mut root = assets::base()?.join("Components");
    assets::ordinary(&root, true)?;
    if let Some(selected) = &cat.root {
        let dir = crate::updates::versions_dir(false)?;
        assets::ordinary(&dir, true)?;
        if selected.parent() != Some(dir.as_path()) {
            return Err(UNKNOWN.into());
        }
        root = selected.clone();
    } else {
        root.push("Zapret");
        assets::ordinary(&root, true)?;
        if v2 {
            root.push("v2")
        }
    }
    verify_catalog(&root, v2, &cat)?;
    Ok(root)
}
pub(crate) fn verify_catalog(root: &Path, v2: bool, cat: &Catalog) -> Res<()> {
    assets::ordinary(root, true)?;
    if cat.strategies.is_empty() {
        return Err("Переустановите выбранную версию Zapret".into());
    }
    for folder in ["bin", "lists"].into_iter().chain(v2.then_some("lua")) {
        let dir = root.join(folder);
        assets::ordinary(&dir, true)?;
        for entry in fs::read_dir(dir).map_err(|_| "Не удалось прочитать каталог Zapret")?
        {
            let name = entry.map_err(|_| "Недоступен файл Zapret")?.file_name();
            if !cat
                .files
                .contains_key(&format!("{folder}/{}", name.to_string_lossy()))
            {
                return Err("Посторонние файлы в папке Zapret. Распакуйте чистую сборку.".into());
            }
        }
    }
    for (rel, hash) in &cat.files {
        assets::check(&root.join(rel), hash)?;
    }
    Ok(())
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub v2: bool,
    pub name: String,
    pub games: u8,
    pub ports: [String; 2],
    pub full: bool,
    pub any: bool,
    pub steam: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) steam_presets: Vec<steam::Saved>,
    /// 0 = off, 1 = Fake, 2 = Disorder, 3 = Disorder 2, 4 = 4K.
    pub video: u8,
    pub lists: Vec<String>,
    pub exclude: Vec<String>,
    pub custom: Option<String>,
    pub generated: Option<recipes::Verified>,
    testing: bool,
}
pub fn strings(conf: &Value, key: &str) -> Vec<String> {
    conf[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
// These flags are files under separate v1 and v2 directories in WPF.
// Keep the original root keys for 405 and mirror only the inactive set.
pub fn generation(conf: &mut Value, v2: bool) {
    let current = conf["zapretGeneration"] == 2;
    if current != v2 {
        let other = if current { "v2Options" } else { "v1Options" };
        let next = if v2 { "v2Options" } else { "v1Options" };
        let c = Choice::from(conf);
        conf[other] = serde_json::json!({"gameFilter":c.games,"fullIps":c.full,"allIps":c.any});
        let target = Choice::from(&conf[next]);
        conf["gameFilter"] = target.games.into();
        conf["fullIps"] = target.full.into();
        conf["allIps"] = target.any.into();
    }
    conf["zapretGeneration"] = if v2 { 2.into() } else { 1.into() };
}
impl Choice {
    pub fn from(conf: &Value) -> Self {
        let v2 = conf["zapretGeneration"] == 2;
        let key = if v2 { "strategyV2" } else { "strategy" };
        Self {
            v2,
            testing: false,
            steam_presets: if v2 { steam::saved(conf) } else { Vec::new() },
            generated: if v2 && conf["customV2"].as_str().is_none() {
                conf[key].as_str().and_then(|id| recipes::saved(conf, id))
            } else {
                None
            },
            name: conf[key].as_str().unwrap_or("general").into(),
            ports: modes::ranges(conf, v2),
            games: conf["gameFilter"].as_u64().unwrap_or(0).min(3) as u8,
            full: conf["fullIps"] == true && conf["allIps"] != true,
            any: conf["allIps"] == true,
            steam: if v2 {
                conf["steam"].as_u64().filter(|n| *n <= 3).unwrap_or(0) as u8
            } else {
                0
            },
            video: modes::selected(conf, v2),
            lists: strings(conf, "domainMods"),
            exclude: strings(conf, "excludeMods"),
            custom: conf[if v2 { "customV2" } else { "customV1" }]
                .as_str()
                .map(str::to_owned),
        }
    }
    pub fn steam_label(&self) -> &'static str {
        ["выключен", "медиа", "облако", "медиа и облако"][self.steam as usize]
    }
    pub fn copy_options(&self, conf: &mut Value) {
        conf["gameFilter"] = self.games.into();
        conf["fullIps"] = self.full.into();
        conf["allIps"] = self.any.into();
        if self.v2 {
            conf["gameTcpPortsV2"] = self.ports[0].clone().into();
            conf["gameUdpPortsV2"] = self.ports[1].clone().into();
            conf["steam"] = self.steam.into();
            if !self.steam_presets.is_empty() || conf.get("steamPresetsV3").is_some() {
                conf["steamPresetsV3"] = serde_json::json!(&self.steam_presets)
            }
            conf["youtubeWs"] = (self.video != 0).into();
            if self.video != 0 {
                conf["youtubeWsMode"] = self.video.into();
            }
        }
    }
    pub fn with_options(&self, selected: &Self) -> Self {
        Self {
            games: selected.games,
            ports: selected.ports.clone(),
            full: selected.full,
            any: selected.any,
            steam: selected.steam,
            steam_presets: selected.steam_presets.clone(),
            video: selected.video,
            ..self.clone()
        }
    }
    pub fn label(&self) -> String {
        format!(
            "Zapret {} · {}",
            if self.v2 { 2 } else { 1 },
            self.display_name()
        )
    }
    pub fn display_name(&self) -> String {
        self.custom
            .clone()
            .or_else(|| {
                self.generated
                    .as_ref()?
                    .check(&self.name)
                    .ok()
                    .map(|r| r.title)
            })
            .unwrap_or_else(|| self.name.clone())
    }
    #[cfg(test)]
    fn template(&self, profile: &Path) -> Res<Vec<String>> {
        self.template_in(profile, &catalog(self.v2))
    }
    fn template_in(&self, profile: &Path, source: &Catalog) -> Res<Vec<String>> {
        if let Some(r) = &self.generated {
            if !self.v2 || self.custom.is_some() {
                return Err(UNKNOWN.into());
            }
            return r.arguments(&self.name);
        }
        if let Some(name) = &self.custom {
            return imported_from(self.v2, &mods::read(profile, 0, name)?, source);
        }
        source
            .strategies
            .get(&self.name)
            .cloned()
            .ok_or_else(|| UNKNOWN.into())
    }
}
/// Import is declarative. Only exact options already in this generation's
/// catalog are allowed. Unknown directives, inline Lua and command chaining
/// cannot be smuggled in via a batch header, redirects or response files.
pub fn mod_generation(source: &str, prefer_v2: bool) -> Res<bool> {
    if imported(prefer_v2, source).is_ok() {
        return Ok(prefer_v2);
    }
    imported(!prefer_v2, source).map(|_| !prefer_v2)
}
pub fn check_lists(c: &Value) -> Res<()> {
    merged(&store::root(), &Choice::from(c)).map(|_| ())
}
fn imported(v2: bool, source: &str) -> Res<Vec<String>> {
    imported_from(v2, source, &catalog(v2))
}
fn imported_from(v2: bool, source: &str, current: &Catalog) -> Res<Vec<String>> {
    if source.len() > 65536 {
        return Err(INVALID.into());
    }
    // These six *exact* embedded strategy texts were checked independently.
    // Edited copies take the ordinary catalogue-only path, including every flag.
    let standard = mods::standard::known_generation(source) == Some(v2);
    let marker = if v2 {
        r#""%BIN%winws2.exe""#
    } else {
        r#""%BIN%winws.exe""#
    };
    let begin = source
        .lines()
        .find(|line| line.trim_start().to_ascii_lowercase().starts_with("start "));
    let args = if let Some(header) = begin {
        if !header.contains(marker) {
            return Err(INVALID.into());
        }
        source.split_once(marker).ok_or(INVALID)?.1
    } else {
        source
    };
    let allowed: BTreeSet<_> = current
        .strategies
        .values()
        .flatten()
        .map(String::as_str)
        .collect();
    let mut tokens = Vec::new();
    let mut buf = String::new();
    let mut quoted = false;
    for ch in args
        .replace("^!", "!")
        .replace('^', " ")
        .chars()
        .chain([' '])
    {
        if ch == '"' {
            quoted = !quoted;
            continue;
        }
        if ch.is_whitespace() && !quoted {
            if !buf.is_empty() {
                if !standard && !allowed.contains(buf.as_str()) {
                    return Err(INVALID.into());
                }
                tokens.push(std::mem::take(&mut buf));
            }
        } else {
            buf.push(ch)
        }
    }
    if quoted
        || !tokens.iter().any(|a| a.starts_with("--wf-tcp"))
        || !tokens.iter().any(|a| a.starts_with("--filter-"))
    {
        return Err(INVALID.into());
    }
    Ok(tokens)
}
pub fn strategy_text(choice: &Choice) -> Res<String> {
    let current = catalog(choice.v2);
    let generated;
    let args = if let Some(r) = &choice.generated {
        generated = r.arguments(&choice.name)?;
        &generated
    } else {
        current.strategies.get(&choice.name).ok_or(UNKNOWN)?
    };
    Ok(args
        .iter()
        .map(|arg| {
            if arg.contains(' ') {
                format!("\"{arg}\"")
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n"))
}
pub fn domain(input: &str) -> Res<String> {
    let text = input.trim().trim_end_matches('.').to_ascii_lowercase();
    if text.len() > 253
        || !text.contains('.')
        || text.parse::<std::net::IpAddr>().is_ok()
        || text.split('.').any(|p| {
            p.is_empty()
                || p.len() > 63
                || p.starts_with('-')
                || p.ends_with('-')
                || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err("В списке ожидаются домены без протокола и пути".into());
    }
    Ok(text)
}
pub const fn personal_name(v2: bool) -> &'static str {
    if v2 {
        "zapret-user-v2.json"
    } else {
        "zapret-user-v1.json"
    }
}
pub type UserLists = [String; 3];
pub fn personal(profile: &Path, v2: bool) -> Res<UserLists> {
    let path = profile.join(personal_name(v2));
    let err = "Не удалось прочитать пользовательские списки Zapret";
    if !path.try_exists().map_err(|_| err)? {
        return Ok(UserLists::default());
    }
    assets::ordinary(profile, true)?;
    assets::ordinary(&path, false)?;
    if fs::metadata(&path).map_err(|_| err)?.len() > 8 * 1024 * 1024 {
        return Err(err.into());
    }
    let texts: UserLists =
        serde_json::from_slice(&fs::read(path).map_err(|_| err)?).map_err(|_| err)?;
    validate_personal(&texts)
}
#[derive(Default)]
struct Lines {
    domains: BTreeSet<String>,
    ips: BTreeSet<String>,
    size: usize,
}
impl Lines {
    fn add(&mut self, text: &str, name: &str, allow_ip: bool, only_ips: bool) -> Res<()> {
        self.size = self.size.checked_add(text.len()).ok_or(INVALID)?;
        if self.size > 8 * 1024 * 1024 {
            return Err("Объём активных списков превышает 8 МБ".into());
        }
        for line in text.trim_start_matches('\u{feff}').lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if allow_ip {
                let (ip, cidr) = line
                    .split_once('/')
                    .map_or((line, None), |(a, b)| (a, Some(b)));
                if let Ok(addr) = ip.parse::<std::net::IpAddr>() {
                    if cidr.is_some_and(|s| {
                        s.parse::<u8>()
                            .map_or(true, |n| n > if addr.is_ipv4() { 32 } else { 128 })
                    }) {
                        return Err("Проверьте длину сети CIDR".into());
                    }
                    self.ips.insert(line.to_owned());
                    continue;
                }
            }
            if only_ips {
                return Err(format!("{name} · ожидался IP или сеть CIDR"));
            }
            self.domains
                .insert(domain(line).map_err(|e| format!("{name} · {e}"))?);
        }
        Ok(())
    }
    fn text(items: BTreeSet<String>) -> String {
        let mut out = items.into_iter().collect::<Vec<_>>().join("\r\n");
        if !out.is_empty() {
            out.push_str("\r\n")
        }
        out
    }
}
pub fn validate_personal(texts: &UserLists) -> Res<UserLists> {
    let mut inc = Lines::default();
    let mut exc = Lines::default();
    inc.add(&texts[0], USER_FILES[0], false, false)?;
    exc.add(&texts[1], USER_FILES[1], true, false)?;
    exc.add(&texts[2], USER_FILES[2], true, true)?;
    // Preserve user comments, order and casing in .netfix round-trips. The
    // short-lived run directory receives normalized, deduplicated values.
    Ok(texts.clone())
}
fn merged(profile: &Path, c: &Choice) -> Res<[String; 4]> {
    merged_for(profile, c, false)
}
fn merged_for(profile: &Path, c: &Choice, clear_personal: bool) -> Res<[String; 4]> {
    let texts = if clear_personal {
        UserLists::default()
    } else {
        personal(profile, c.v2)?
    };
    let mut inc = Lines::default();
    let mut exc = Lines::default();
    inc.add(&texts[0], USER_FILES[0], false, false)?;
    exc.add(&texts[1], USER_FILES[1], true, false)?;
    exc.add(&texts[2], USER_FILES[2], true, true)?;
    for name in &c.lists {
        let meta = mods::metadata(profile, 1, name)?;
        let target = meta["targetFile"].as_str().unwrap_or_default();
        let subnet = target.eq_ignore_ascii_case("ipset-all.txt");
        let text = mods::read(profile, 1, name)?;
        if target.eq_ignore_ascii_case("list-exclude-user.txt")
            || target.eq_ignore_ascii_case("ipset-exclude-user.txt")
        {
            exc.add(&text, name, true, target.starts_with("ipset"))?;
        } else {
            inc.add(&text, name, subnet, subnet)?;
        }
    }
    for name in &c.exclude {
        exc.add(&mods::read(profile, 1, name)?, name, true, false)?;
    }
    Ok([
        Lines::text(inc.domains),
        Lines::text(exc.domains),
        Lines::text(exc.ips),
        Lines::text(inc.ips),
    ])
}
struct Work(PathBuf, bool);
impl Drop for Work {
    fn drop(&mut self) {
        if self.1 && assets::ordinary(&self.0, true).is_ok() {
            for name in USER_FILES.into_iter().chain(["ipset-all.txt"]) {
                let _ = fs::remove_file(self.0.join(name));
            }
            let _ = fs::remove_dir(&self.0);
        }
    }
}
impl Work {
    #[cfg(test)]
    fn new(profile: &Path, c: &Choice) -> Res<Self> {
        Self::for_package(profile, c, None, false)
    }
    fn for_package(
        profile: &Path,
        c: &Choice,
        root: Option<&Path>,
        clear_personal: bool,
    ) -> Res<Self> {
        let [include, exclude, ips, subnets] = merged_for(profile, c, clear_personal)?;
        let folder = profile.join("Zapret");
        fs::create_dir_all(&folder).map_err(|_| "Не удалось создать каталог списков")?;
        assets::ordinary(profile, true)?;
        assets::ordinary(&folder, true)?;
        let path = folder.join(format!(
            "run-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).map_err(|_| "Не удалось создать отдельный профиль стратегии")?;
        let work = Work(path, true);
        for (file, text) in USER_FILES.into_iter().zip([include, exclude, ips]) {
            store::save(&work.0.join(file), text.as_bytes())?;
        }
        if c.any {
            store::save(&work.0.join("ipset-all.txt"), b"")?;
        } else {
            let local = if c.full {
                crate::ipsets::read(profile, c.v2)?
            } else {
                None
            };
            if !subnets.is_empty() {
                let base = if let Some(value) = local {
                    value
                } else {
                    let dir = if let Some(root) = root {
                        root.join("lists")
                    } else {
                        verify(c.v2)?.join("lists")
                    };
                    let path = dir.join(if c.full {
                        "ipset-all.txt.backup"
                    } else {
                        "ipset-all.txt"
                    });
                    assets::ordinary(&path, false)?;
                    fs::read_to_string(path).map_err(|_| INVALID)?
                };
                store::save(
                    &work.0.join("ipset-all.txt"),
                    format!("{}\r\n{}", base.trim_end(), subnets).as_bytes(),
                )?;
            } else if let Some(data) = local {
                store::save(&work.0.join("ipset-all.txt"), data.as_bytes())?;
            }
        }
        Ok(work)
    }
}

// The same five selections as ZapretYoutubeWs and the bundled v2 service.
// Resolve known switches directly, never execute a service script.
fn video_args(mode: u8, options: bool) -> Vec<String> {
    let fake = matches!(mode, 1 | 4);
    let mut args = Vec::new();
    let mut add = |line: &str| args.extend(line.split_ascii_whitespace().map(str::to_owned));
    if options {
        add(
            "--wf-tcp-empty=1 --ipcache-hostname=1 --lua-init=@../lua/wssize-compensate.lua --lua-init=@../lua/wssize-retry.lua",
        );
        if fake {
            add("--blob=gz:0x00000000");
        }
    } else {
        add(
            "--name=GooglevideoWS --filter-tcp=443 --hostlist-domains=googlevideo.com --hostlist-exclude-domains=redirector.googlevideo.com --payload=all --in-range=-s1 --lua-desync=wssize_first_retry",
        );
        if mode == 4 {
            add("--in-range=x --lua-desync=wssize:wsize=1");
        } else {
            add("--lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1");
        }
        add("--payload=tls_client_hello");
        add(match mode {
            1 | 4 => {
                "--lua-desync=fake:blob=gz:tcp_seq=-10000:tcp_ack=-66000:ip_id=zero:repeats=5 --lua-desync=multidisorder:pos=1,midsld:ip_id=zero"
            }
            3 => "--lua-desync=multidisorder:pos=1,sld+2,midsld+2,endhost-3:ip_id=zero",
            _ => "--lua-desync=multidisorder:pos=1,midsld-1:ip_id=zero",
        });
        add("--new");
    }
    args
}
fn steam_profiles(
    args: &mut Vec<String>,
    mode: u8,
    alt: u8,
    community: u8,
    testing: bool,
) -> Res<()> {
    if mode == 0 {
        return Ok(());
    }
    let err = "Для правил Steam нужен конфиг Zapret 2 с TLS на порту 443.";
    if !args.iter().any(|a| a.ends_with("zapret-antidpi.lua"))
        || !args.iter().any(|a| {
            a.strip_prefix("--wf-tcp-out=")
                .or_else(|| a.strip_prefix("--wf-tcp="))
                .is_some_and(|p| p.split(',').any(|n| n == "443"))
        })
    {
        return Err(err.into());
    }
    let at = args
        .iter()
        .position(|a| a == "--name=Domain TLS")
        .or_else(|| {
            let at = args.iter().position(|a| a.starts_with("--filter-tcp="))?;
            (!args[..at]
                .iter()
                .any(|s| s == "--new" || s.starts_with("--name=")))
            .then_some(at)
        })
        .ok_or(err)?;
    let template = |key: &str| args[..at].iter().any(|a| a == key);
    let mut rules = Vec::new();
    let mut current = "";
    // These profiles are emitted by the original WPF serializer, including
    // the specific community CDN entry that must precede SteamImages.
    let profiles = recipes::launch_profiles(mode, alt, community, testing)?;
    for token in profiles.split_ascii_whitespace() {
        if let Some(n) = token.strip_prefix("--name=") {
            current = n
        }
        let already = match current {
            "SteamCloudDUB" => args.iter().any(|a| a == "--name=SteamCloudDUB"),
            "SteamCommunityFastly" => args.iter().any(|a| a == "--name=SteamCommunityFastly"),
            "SteamImages" => args.iter().any(|a| a == "--name=SteamImages"),
            _ => return Err(err.into()),
        };
        if already {
            continue;
        }
        rules.push(token.to_owned());
        if token.starts_with("--hostlist-domains=") {
            let t = if current == "SteamCloudDUB" { "h" } else { "i" };
            if template(&format!("--template={t}")) {
                rules.push(format!("--import={t}"))
            }
        }
    }
    args.splice(at..at, rules);
    if mode & 2 != 0 {
        let exclude = "--hostlist-exclude-domains=steamcloudsweden.blob.core.windows.net";
        if let Some(h) = args.iter().position(|s| s == "--template=h") {
            args.insert(h + 1, exclude.into());
        } else {
            for i in (0..args.len()).rev() {
                if args[i]
                    .strip_prefix("--filter-tcp=")
                    .is_some_and(|p| p.split(',').any(|n| n == "443"))
                {
                    args.insert(i + 1, exclude.into());
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
fn render(choice: &Choice, args: Vec<String>, work: &Path, physical: &[u32]) -> Res<Vec<String>> {
    render_selected(choice, args, work, physical, &steam::options(choice)?)
}
fn render_selected(
    choice: &Choice,
    args: Vec<String>,
    work: &Path,
    physical: &[u32],
    options: &steam::Options,
) -> Res<Vec<String>> {
    if choice.v2 && physical.is_empty() {
        return Err("Нет активного физического интерфейса для Zapret 2".into());
    }
    let mut result = vec![];
    let ports = |mask| {
        if choice.games & mask != 0 {
            choice.ports[usize::from(mask == 2)].as_str()
        } else {
            "12"
        }
    };
    let private_set = choice.any || work.join("ipset-all.txt").is_file();
    for item in args {
        if item == "%YoutubeWSOptions%" || item == "%YoutubeWSProfile%" {
            if choice.video != 0 {
                result.extend(video_args(choice.video, item == "%YoutubeWSOptions%"));
            }
            continue;
        }
        let mut s = item
            .replace("%GameFilterTCP%", ports(1))
            .replace("%GameFilterUDP%", ports(2))
            .replace("%BIN%", "./")
            .replace("%LUA%", "../lua/");
        if choice.full && !private_set {
            s = s.replace("%LISTS%ipset-all.txt", "%LISTS%ipset-all.txt.backup")
        }
        if let Some((prefix, name)) = s.split_once("%LISTS%") {
            s = if USER_FILES.contains(&name) || private_set && name == "ipset-all.txt" {
                format!(
                    "{prefix}{}",
                    work.join(name).display().to_string().replace('\\', "/")
                )
            } else {
                format!("{prefix}../lists/{name}")
            };
        }
        if !s.starts_with("--") || s.contains(['\0', '"', '\r', '\n']) {
            return Err(INVALID.into());
        }
        result.push(s);
    }
    if choice.v2 {
        steam_profiles(
            &mut result,
            choice.steam,
            options.alt,
            options.community,
            options.transfer,
        )?;
        service_catalog::insert(&mut result, options.sites)?;
        if choice.generated.is_some() {
            let at = result
                .iter()
                .position(|v| v.starts_with("--filter-tcp=") || v.starts_with("--name="))
                .ok_or(INVALID)?;
            let mut add = vec![];
            if choice.video != 0 {
                add.extend(video_args(choice.video, true))
            }
            let redirect = if choice.video != 0 {
                "--name=YouTubeRedirect --filter-tcp=443 --hostlist-domains=redirector.googlevideo.com"
            } else {
                "--name=YouTubeCDN --filter-tcp=443 --hostlist-domains=googlevideo.com"
            };
            add.extend(redirect.split_ascii_whitespace().map(str::to_owned));
            add.extend(
                "--payload=tls_client_hello --lua-desync=multidisorder:pos=1,midsld --new"
                    .split_ascii_whitespace()
                    .map(str::to_owned),
            );
            if choice.video != 0 {
                add.extend(video_args(choice.video, false))
            }
            result.splice(at..at, add);
        }
        let restrict = physical
            .iter()
            .map(|idx| format!("ifIdx == {idx}"))
            .collect::<Vec<_>>()
            .join(" or ");
        result.push(format!("--wf-raw-filter={restrict}"))
    }
    if result
        .iter()
        .map(|s| s.encode_utf16().count() + 3)
        .sum::<usize>()
        > 30000
    {
        return Err("Слишком длинная команда стратегии".into());
    }
    Ok(result)
}
// Resolve references before launching either a local copy or a service.
// Cygwin's virtual root and the working directory vary between packages.
fn absolute_options(root: &Path, args: Vec<String>) -> Vec<String> {
    let base = root.to_string_lossy().replace('\\', "/");
    args.into_iter()
        .map(|arg| {
            arg.replace("../lists/", &format!("{base}/lists/"))
                .replace("../lua/", &format!("{base}/lua/"))
                .replace("=./", &format!("={base}/bin/"))
                .replace(":./", &format!(":{base}/bin/"))
        })
        .collect()
}
struct Prepared {
    // The fallback is compiled from the same authorized package without any
    // network override. Only it can be staged before Windows logon.
    scoped: Option<(String, Vec<String>)>,
    exe: PathBuf,
    args: Vec<String>,
    _work: Work,
    choice: Choice,
    hashes: BTreeMap<String, String>,
    service: Option<boot::Revision>,
}
impl Prepared {
    fn new(root: &Path, profile: &Path, choice: Choice) -> Res<Self> {
        let source = catalog(choice.v2);
        Self::for_package(root, profile, choice, &source, false)
    }
    fn for_package(
        root: &Path,
        profile: &Path,
        choice: Choice,
        source: &Catalog,
        clear_personal: bool,
    ) -> Res<Self> {
        let options = steam::options(&choice)?;
        Self::with_options(root, profile, choice, source, clear_personal, options)
    }
    fn with_options(
        root: &Path,
        profile: &Path,
        choice: Choice,
        source: &Catalog,
        clear_personal: bool,
        options: steam::Options,
    ) -> Res<Self> {
        let args = choice.template_in(profile, source)?;
        let work = Work::for_package(profile, &choice, Some(root), clear_personal)?;
        let ids = traffic::uplinks()
            .into_iter()
            .map(|p| p.0)
            .collect::<Vec<_>>();
        let scoped = if let Some(key) = &options.scope {
            let plain = render_selected(
                &choice,
                args.clone(),
                &work.0,
                &ids,
                &steam::Options::default(),
            )?;
            Some((key.clone(), absolute_options(root, plain)))
        } else {
            None
        };
        let args = absolute_options(
            root,
            render_selected(&choice, args, &work.0, &ids, &options)?,
        );
        if args
            .iter()
            .map(|s| s.encode_utf16().count() + 3)
            .sum::<usize>()
            > 30000
        {
            return Err(
                "Слишком длинная команда. Выберите более короткий путь при распаковке.".into(),
            );
        }
        let exe = root
            .join("bin")
            .join(if choice.v2 { "winws2.exe" } else { "winws.exe" });
        Ok(Self {
            scoped,
            exe,
            args,
            _work: work,
            choice,
            hashes: source.files.clone(),
            service: None,
        })
    }
    fn scope_matches(&self) -> bool {
        self.scoped
            .as_ref()
            .is_none_or(|(key, _)| steam::slot(&self.choice).ok().as_ref() == Some(key))
    }
    fn for_service(mut self) -> Res<Self> {
        if let Some((_, base)) = self.scoped.take() {
            self.args = base;
            self.validate()?;
        }
        Ok(self)
    }
    fn launch(&self, dry: bool) -> Res<Owned> {
        // Only a live launch holds this reservation. A concurrent Rust
        // process must not also observe a free service slot while we start.
        let _reservation = if dry {
            None
        } else {
            if crate::updates::isolated_guest() {
                return Err("Проверка интерфейса не запускает фильтрацию".into());
            }
            let lease = repair::reserve()?;
            available(None)?;
            Some(lease)
        };
        if !dry && self.service.is_some() {
            return boot::start(self).map(Owned::Service);
        }
        // On this guest repeated dry runs sometimes fail in Windows loader
        // initialization, before winws accepts or rejects its arguments.
        // Retry only that specific status, with a new process and job.
        for delay in [0, 160, 480] {
            if delay > 0 {
                thread::sleep(Duration::from_millis(delay));
                if !dry {
                    available(None)?;
                }
            }
            if let Some(task) = self.try_launch(dry)? {
                return Ok(Owned::Process(task));
            }
            #[cfg(test)]
            println!(
                "{} · STATUS_DLL_INIT_FAILED · retry delay {delay}",
                self.choice.label()
            );
        }
        Err(format!(
            "{} · Windows не смогла инициализировать библиотеку Zapret (0xC0000142) после трёх попыток",
            self.choice.label()
        ))
    }
    fn try_launch(&self, dry: bool) -> Res<Option<LocalProcess>> {
        let job =
            crate::engine::new_job().map_err(|_| "Не удалось создать группу процессов Zapret")?;
        let mut command = Command::new(&self.exe);
        command
            .current_dir(self.exe.parent().unwrap())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if dry {
            command.arg("--dry-run");
        }
        let args = match &self.scoped {
            Some((_, base)) if !dry && !self.scope_matches() => base,
            _ => &self.args,
        };
        if let Some(rev) = &self.service {
            // Live services always go through boot::start. Before replacing
            // the active strategy, dry-run the same pinned file passed to SCM.
            if !dry {
                return Err(INVALID.into());
            }
            command.raw_arg(rev.response_arg()?);
        } else {
            command.args(args);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("Ошибка запуска Zapret · {e}"))?;
        // SAFETY: both handles remain exclusively owned by this controller.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Не удалось привязать процесс к окну".into());
        }
        let mut task = LocalProcess { child, _job: job };
        let deadline = Instant::now()
            + if dry {
                Duration::from_secs(8)
            } else {
                Duration::from_millis(1150)
            };
        while Instant::now() < deadline {
            if let Some(status) = task
                .child
                .try_wait()
                .map_err(|_| "Не удалось проверить процесс")?
            {
                if status.code() == Some(windows_sys::Win32::Foundation::STATUS_DLL_INIT_FAILED) {
                    return Ok(None);
                }
                if dry && status.success() {
                    return Ok(Some(task));
                }
                return Err(format!(
                    "{} · процесс завершился с кодом {}",
                    self.choice.label(),
                    status.code().unwrap_or(-1)
                ));
            }
            thread::sleep(Duration::from_millis(35))
        }
        if dry {
            Err("Истекло время проверки стратегии".into())
        } else {
            available(Some(task.child.id()))?;
            Ok(Some(task))
        }
    }
    fn validate(&self) -> Res<()> {
        self.launch(true).map(drop)
    }
}
enum Owned {
    Process(LocalProcess),
    Service(boot::Instance),
    Classic(boot::classic::Existing),
}
impl Owned {
    fn id(&self) -> u32 {
        match self {
            Self::Process(p) => p.child.id(),
            Self::Service(s) => s.pid,
            Self::Classic(s) => s.pid,
        }
    }
    fn live(&mut self) -> bool {
        match self {
            Self::Process(p) => matches!(p.child.try_wait(), Ok(None)),
            Self::Service(s) => s.live(),
            Self::Classic(s) => s.live(),
        }
    }
    fn stop_service(&self) -> Res<()> {
        match self {
            Self::Service(s) => s.stop(),
            Self::Classic(s) => s.stop(),
            Self::Process(_) => Ok(()),
        }
    }
}
struct LocalProcess {
    child: Child,
    _job: OwnedHandle,
}
impl Drop for LocalProcess {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
#[cfg(not(test))]
pub(crate) fn classic_pid() -> Option<u32> {
    boot::classic::Existing::attach().map(|s| s.pid)
}
pub fn available(own: Option<u32>) -> Res<()> {
    repair::check(diagnostics::services(), &processes::winws_pids()?, own)
}
/// An update must accept the exact choice in its own catalogue, while
/// the old process and its private work files still exist.
pub(crate) struct Replacement(Prepared);
pub(crate) struct Suspended(Prepared);
pub(crate) fn prepare_replacement(
    c: &Choice,
    cat: &Catalog,
    clear_personal: bool,
) -> Res<Replacement> {
    let root = cat.root.as_deref().ok_or(UNKNOWN)?;
    verify_catalog(root, c.v2, cat)?;
    let next = Prepared::for_package(root, &store::root(), c.clone(), cat, clear_personal)?;
    next.validate()?;
    Ok(Replacement(next))
}
#[derive(Default)]
pub struct Controller(Option<(Owned, Prepared)>, bool);
impl Controller {
    pub(crate) fn local_process(&self)->bool {
        matches!(self.0,Some((Owned::Process(_),_)))
    }
    pub(crate) fn pid(&self) -> Option<u32> {
        self.0.as_ref().map(|(p, _)| p.id())
    }
    pub fn state(&mut self) -> Option<Choice> {
        if self.0.as_mut().is_some_and(|(task, _)| !task.live()) {
            self.0 = None
        }
        self.0.as_ref().map(|(_, prepared)| prepared.choice.clone())
    }
    pub(crate) fn boot_enabled(&self) -> bool {
        self.1
    }
    pub(crate) fn attach_boot(&mut self) -> Res<()> {
        if crate::updates::isolated_guest() {
            return Ok(());
        }
        if self.0.is_some() {
            return Err("Zapret уже запущен".into());
        }
        self.1 = boot::allowed()?;
        if let Some((owner, plan)) = boot::attach()? {
            self.0 = Some((Owned::Service(owner), plan));
            self.1 = true;
        } else if let Some(owner) = boot::classic::Existing::attach() {
            let root = store::root();
            let conf = crate::selection::decode_settings(fs::read(root.join("settings.json")))?
                .ok_or(UNKNOWN)?;
            let mut choice = Choice::from(&conf);
            if choice.v2 != owner.v2() {
                let mut saved = conf;
                generation(&mut saved, owner.v2());
                choice = Choice::from(&saved);
            }
            let plan = Prepared::new(&verify(choice.v2)?, &root, choice)?;
            if owner.live() {
                self.0 = Some((Owned::Classic(owner), plan));
            }
        }
        Ok(())
    }
    pub(crate) fn set_boot(&mut self, expected: Option<u32>, enable: bool) -> Res<String> {
        let active = self.state();
        if self.pid() != expected
            || self.1 == enable
            || !crate::tunnel::admin()
            || crate::updates::isolated_guest()
        {
            return Err(
                "Состояние Zapret изменилось. Повторите действие с правами администратора.".into(),
            );
        }
        if active.is_none() {
            boot::remove_inactive()?
        }
        if enable {
            boot::consent(true)?;
            self.1 = true;
            if let Some(c) = active {
                if let Err(e) = self.apply(c) {
                    boot::consent(false)
                        .map_err(|why| format!("{e} Не удалось отменить автозапуск. {why}"))?;
                    self.1 = false;
                    return Err(e);
                }
                Ok("Zapret работает как служба Windows. Автозапуск включён.".into())
            } else {
                Ok(
                    "Автозапуск разрешён. Служба будет создана при следующем запуске Zapret."
                        .into(),
                )
            }
        } else {
            // Keep the previous permission until a replacement succeeds, so
            // that a failed transition can still restore the service.
            self.1 = false;
            if let Some(c) = active
                && let Err(e) = self.apply(c)
            {
                self.1 = true;
                return Err(e);
            }
            if let Err(e) = boot::consent(false) {
                self.1 = true;
                return Err(format!(
                    "Служба остановлена, но разрешение на автозапуск осталось. {e}"
                ));
            }
            Ok("Автозапуск службы Zapret отключён.".into())
        }
    }
    fn for_live(&self, prepared: Prepared) -> Res<Prepared> {
        if self.1 {
            boot::stage(prepared.for_service()?)
        } else {
            Ok(prepared)
        }
    }
    fn take_current(&mut self) -> Res<Option<(Owned, Prepared)>> {
        if let Some((owner, _)) = &self.0 {
            owner.stop_service()?;
        }
        Ok(self.0.take())
    }
    pub(crate) fn suspend(&mut self) -> Res<Suspended> {
        let (owner, previous) = self.take_current()?.ok_or(UNKNOWN)?;
        drop(owner);
        Ok(Suspended(previous))
    }
    pub(crate) fn resume(&mut self, saved: Suspended) -> Res<()> {
        if self.state().is_some() {
            return Err("Уже работает другая стратегия".into());
        }
        let plan = saved.0;
        if plan.service.is_none() {
            verify(plan.choice.v2)?;
        }
        let task = plan.launch(false)?;
        self.0 = Some((task, plan));
        Ok(())
    }
    pub fn stop(&mut self) -> Res<()> {
        drop(self.take_current()?);
        Ok(())
    }
    pub(crate) fn replace_running(
        &mut self,
        pid: u32,
        next: Replacement,
        commit: impl FnOnce() -> Res<()>,
    ) -> Res<()> {
        let Replacement(next) = next;
        if self.state().as_ref() != Some(&next.choice) || self.pid() != Some(pid) {
            return Err("Запущенная стратегия изменилась. Установка отменена.".into());
        }
        if !crate::tunnel::admin() {
            return Err("Права запуска Zapret изменились".into());
        }
        available(Some(pid))?;
        let next = self.for_live(next)?;
        let (old_process, old) = self.take_current()?.ok_or(UNKNOWN)?;
        drop(old_process);
        let switch = (|| {
            let running = next.launch(false)?;
            if let Err(e) = commit() {
                running
                    .stop_service()
                    .map_err(|why| format!("{e} Не удалось остановить новую службу. {why}"))?;
                return Err(e);
            }
            self.0 = Some((running, next));
            Ok::<_, String>(())
        })();
        if let Err(e) = switch {
            // The previous selector and directory are retained until commit.
            if let Ok(child) = verify(old.choice.v2).and_then(|_| old.launch(false)) {
                self.0 = Some((child, old));
                return Err(format!("{e} Возвращена прежняя стратегия."));
            }
            return Err(format!("{e} Не удалось снова запустить прежнюю стратегию."));
        }
        Ok(())
    }
    pub fn apply(&mut self, c: Choice) -> Res<()> {
        available(self.pid())?;
        if !crate::tunnel::admin() {
            return Err("Для запуска Zapret нужны права администратора".into());
        }
        let prepared = Prepared::new(&verify(c.v2)?, &store::root(), c)?;
        prepared.validate()?;
        available(self.pid())?;
        let prepared = self.for_live(prepared)?;
        let previous = self.take_current()?.map(|(p, c)| {
            drop(p);
            c
        });
        match available(None).and_then(|_| prepared.launch(false)) {
            Ok(child) => {
                self.0 = Some((child, prepared));
                Ok(())
            }
            Err(error) => {
                if let Some(prior) = previous {
                    if let Ok(child) = available(None).and_then(|_| prior.launch(false)) {
                        self.0 = Some((child, prior));
                        return Err(format!("{error}. Возвращена прошлая стратегия"));
                    }
                    return Err(format!("{error}. Запустить прошлую стратегию не удалось"));
                }
                Err(error)
            }
        }
    }
}
pub fn validate(c: Choice) -> Res<()> {
    Prepared::new(&verify(c.v2)?, &store::root(), c)?.validate()
}
#[cfg(test)]
pub fn scan(
    c: Choice,
    live: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(String, bool),
) -> Res<Option<String>> {
    scan_selected(c, live, None, cancel, progress, |_| {})
}
pub fn scan_selected(
    mut c: Choice,
    live: bool,
    selected: Option<Vec<crate::share::Item>>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(String, bool),
    mut record: impl FnMut(Value),
) -> Res<Option<String>> {
    let base = verify(c.v2)?;
    let choices: Vec<Choice> = if let Some(items) = selected {
        if items.len() > 64 {
            return Err(UNKNOWN.into());
        }
        items
            .into_iter()
            .map(|item| {
                let mut next = c.clone();
                item.update(&mut next)?;
                Ok(next)
            })
            .collect::<Res<_>>()?
    } else {
        c.custom = None;
        c.generated = None;
        names(c.v2)
            .map(|name| Choice { name, ..c.clone() })
            .collect()
    };
    if choices.is_empty() {
        return Err(UNKNOWN.into());
    }
    if live {
        available(None)?;
        if !crate::tunnel::admin() {
            return Err("Для подбора нужны права администратора".into());
        }
    }
    let mut best = None;
    let mut passed = 0;
    let mut max = 0;
    for choice in &choices {
        let mut c = choice.clone();
        c.testing = live;
        let name = c.display_name();
        if cancel.load(Ordering::Acquire) {
            return Err("Проверка остановлена".into());
        }
        let prepared = Prepared::new(&base, &store::root(), c.clone())?;
        if let Err(e) = prepared.validate() {
            progress(e, false);
            continue;
        }
        passed += 1;
        if !live {
            progress(format!("{name} · параметры приняты"), true);
            continue;
        }
        available(None)?;
        let Ok(mut trial) = prepared.launch(false) else {
            progress(format!("{name} · не запущена"), false);
            continue;
        };
        let Some(result) = tests_live::measure(&c, cancel) else {
            return Err("Проверка прервана".into());
        };
        let count = result.passed;
        let alive = trial.live();
        drop(trial);
        if alive && !cancel.load(Ordering::Acquire) {
            record(result.data)
        }
        progress(
            format!("{name} · {count} из {}", result.count),
            alive && count == result.count,
        );
        if alive && count > max {
            max = count;
            best = Some(c.name.clone())
        }
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Проверка остановлена".into());
    }
    if (!live && passed != choices.len()) || passed == 0 {
        return Err(format!(
            "Проверку прошли {passed} из {} стратегий",
            choices.len()
        ));
    }
    if live && best.is_none() {
        return Err("Подходящую стратегию найти не удалось".into());
    }
    Ok(best)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn advanced_preferences_match_wpf() {
        let old = Choice::from(&json!({"zapretGeneration":2}));
        assert_eq!(old.video, 2);
        for v2 in [false, true] {
            for mode in 0..=4 {
                for steam in 0..=3 {
                    let mut conf = json!({"zapretGeneration": if v2 {2} else {1}, "steam":steam, "youtubeWsMode":mode, "youtubeWs":mode!=0,"gameFilter":3,"allIps":true});
                    let c = Choice::from(&conf);
                    assert_eq!(c.video, if v2 { mode } else { 0 });
                    assert_eq!(c.steam, if v2 { steam } else { 0 });
                    let saved = Choice::from(&json!({"zapretGeneration": if v2 {2} else {1}}));
                    let changed = saved.with_options(&c);
                    assert_eq!(changed, c);
                    saved.copy_options(&mut conf);
                    assert_eq!(Choice::from(&conf), saved);
                    for name in names(v2) {
                        let c = Choice { name, ..c.clone() };
                        let args = render(
                            &c,
                            c.template(Path::new(".")).unwrap(),
                            Path::new("."),
                            &[3],
                        )
                        .unwrap();
                        let has = |item: &str| args.iter().any(|s| s == item);
                        assert_eq!(has("--name=SteamImages"), v2 && steam & 1 != 0);
                        assert_eq!(has("--name=SteamCloudDUB"), v2 && steam & 2 != 0);
                        assert_eq!(has("--name=GooglevideoWS"), v2 && mode != 0);
                        if v2 && mode != 0 {
                            assert_eq!(has("--blob=gz:0x00000000"), matches!(mode, 1 | 4));
                            assert_eq!(has("--lua-desync=wssize_compensate"), mode != 4);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn catalog_and_user_templates() {
        for v2 in [false, true] {
            let mut c = Choice::from(
                &json!({"zapretGeneration":if v2{2}else{1},"gameFilter":3,"fullIps":true}),
            );
            assert_eq!(names(v2).count(), if v2 { 24 } else { 22 });
            for n in names(v2) {
                c.name = n.into();
                let parsed = imported(v2, &strategy_text(&c).unwrap()).unwrap();
                assert_eq!(parsed, c.template(Path::new(".")).unwrap());
                let args = render(&c, parsed, Path::new("C:/тест папка"), &[6, 25]).unwrap();
                assert!(args.iter().all(|s| s.starts_with("--") && !s.contains('%')));
                assert!(args.iter().any(|s| s.contains("ipset-all.txt.backup")));
                assert_eq!(
                    args.iter()
                        .any(|s| s == "--wf-raw-filter=ifIdx == 6 or ifIdx == 25"),
                    v2
                );
                assert!(args.iter().any(|s| s.contains("1024-65535")));
            }
            for bad in [
                "--lua-init=@C:/temp/file.lua",
                "& calc.exe",
                "--hostlist=//host/file",
                "--lua-init=return",
                "--debug=@log",
                "@config",
            ] {
                assert!(imported(v2, &format!("{}\n{bad}", strategy_text(&c).unwrap())).is_err());
            }
        }
    }
    #[test]
    fn all_ips_uses_a_private_empty_list_and_cleans_up() {
        let dir = std::env::temp_dir().join(format!("ipset404-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let c = Choice::from(&json!({"allIps":true,"fullIps":true}));
        assert!(c.any && !c.full);
        let work = Work::new(&dir, &c).unwrap();
        let inputs = render(&c, c.template(&dir).unwrap(), &work.0, &[2]).unwrap();
        assert!(
            inputs
                .iter()
                .any(|a| a.contains("/run-") && a.ends_with("/ipset-all.txt"))
        );
        assert!(fs::read(work.0.join("ipset-all.txt")).unwrap().is_empty());
        let copy = work.0.clone();
        drop(work);
        assert!(!copy.exists());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn merge_exclusions() {
        let dir = std::env::temp_dir().join(format!("rust404-lists-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        mods::save(&dir, 1, "sites", "Site.test\r\nsite.test\n# skip\n").unwrap();
        mods::save(&dir, 1, "exclude", "192.0.2.0/24\nservice.test").unwrap();
        let c = Choice::from(&json!({"domainMods":["sites"],"excludeMods":["exclude"]}));
        let w = Work::new(&dir, &c).unwrap();
        assert_eq!(
            fs::read_to_string(w.0.join(USER_FILES[0])).unwrap(),
            "site.test\r\n"
        );
        assert!(
            fs::read_to_string(w.0.join(USER_FILES[2]))
                .unwrap()
                .contains("192.0.2.0/24")
        );
        drop(w);
        assert!(domain("a.test/api").is_err());
        assert!(domain("x&x.com").is_err());
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    #[ignore = "packaged Windows VM only: invokes signed-off winws in dry-run mode"]
    fn vm_validate_catalog() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let pids = processes::winws_pids().unwrap();
        let was_running = diagnostics::service_running();
        if was_running || !pids.is_empty() {
            assert!(available(None).is_err());
        }
        for v in [1, 2] {
            let c = Choice::from(&json!({"zapretGeneration":v}));
            boot::check_packaged_response(
                Prepared::new(&verify(c.v2).unwrap(), &store::root(), c).unwrap(),
            );
            let mut failures = vec![];
            let result = scan(
                Choice::from(&json!({"zapretGeneration":v})),
                false,
                &AtomicBool::new(false),
                |line, ok| {
                    if !ok {
                        failures.push(line)
                    }
                },
            );
            assert!(result.is_ok(), "{result:?} {failures:?}");
        }
        for mode in 0..=4 {
            let c = Choice::from(
                &json!({"zapretGeneration":2,"gameFilter":3,"steam":3,"youtubeWsMode":mode,"youtubeWs":mode!=0}),
            );
            validate(c).unwrap_or_else(|e| panic!("mode={mode}: {e}"));
        }
        for (i, (_, v)) in recipes::builtins(3).into_iter().enumerate() {
            let mut c = Choice::from(
                &json!({"zapretGeneration":2,"steam":3,"youtubeWsMode":i%5,"youtubeWs":i%5!=0}),
            );
            c.name = v.render().unwrap().id();
            c.generated = Some(v);
            validate(c).unwrap_or_else(|e| panic!("generated {i}: {e}"));
        }
        println!(
            "Dry-run: 46 stock, all 23 WPF generator templates and v2 Steam All with all five YouTube modes. SCM response files v1 and v2 accepted, malformed options rejected."
        );
        assert_eq!(pids, processes::winws_pids().unwrap());
        assert_eq!(was_running, diagnostics::service_running());
    }

    #[test]
    fn generations_keep_separate_flags_and_lists() {
        let mut c = json!({"zapretGeneration":2,"gameFilter":3,"fullIps":true,"steam":2});
        generation(&mut c, false);
        let v1 = Choice::from(&c);
        assert_eq!(v1.games, 0);
        assert!(!v1.full && !v1.any);
        c["gameFilter"] = 1.into();
        c["allIps"] = true.into();
        generation(&mut c, true);
        let v2 = Choice::from(&c);
        assert!(v2.full && !v2.any && v2.games == 3 && v2.steam == 2);
        generation(&mut c, false);
        let v1 = Choice::from(&c);
        assert!(v1.any && !v1.full && v1.games == 1 && v1.steam == 0);
    }
}
