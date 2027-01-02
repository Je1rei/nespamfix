//! RustLab release manager. Only releases from the specific project may provide
//! a digest. A local file name, tag, preference or self-written checksum never can.
#[path = "update_sources.rs"]
mod sources;
#[path = "home_update.rs"]
pub(crate) mod home;
#[path = "update_edition.rs"]
mod edition;
#[path = "update_handoff.rs"]
pub mod handoff;
#[path = "update_runtime.rs"]
pub(crate) mod runtime;
#[path = "update_services.rs"]
pub(crate) mod services;
#[path = "core_update.rs"]
pub mod xray;
use crate::{assets, store, zapret};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::{
        OnceLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, SystemTime},
};
type Res<T> = Result<T, String>;
pub const VERSION: &str = "1.2.1.416";
const APP_REPO: &str = "Je1rei/nespamfix";
const Z_REPO: &str = "Flowseal/zapret-discord-youtube";
const TG_REPO: &str = "Flowseal/tg-ws-proxy";
const BAD: &str = "Состав или контрольная сумма пакета не совпадает. Установка отменена.";
const FETCH: &str = "Нет ответа GitHub. Проверьте подключение и повторите.";
const IO: &str = "Не удалось записать файлы. Проверьте место, права и занятые файлы.";
const UNSAFE_DIR: &str = "Проверьте папку компонентов. Ссылки не поддерживаются.";
pub(crate) const CANCEL: &str = "Загрузка отменена";
const MAX_FEED: u64 = 8 * 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Kind {
    App,
    Z2,
    Z1,
    Tg,
}
use Kind::*;
pub const KINDS: [Kind; 4] = [App, Z2, Z1, Tg];
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            App => "Nespamfix",
            Z1 => "Zapret 1",
            Z2 => "Zapret 2",
            Tg => "TgWsProxy",
        }
    }
    pub fn bundled(self) -> &'static str {
        match self {
            App => VERSION,
            Z1 => "1.10.4",
            Z2 => "2.0.0",
            Tg => "1.12.0",
        }
    }
    fn repo(self) -> &'static str {
        match self {
            App => APP_REPO,
            Z1 | Z2 => Z_REPO,
            Tg => TG_REPO,
        }
    }
    fn limit(self) -> u64 {
        (match self {
            App => 180,
            Z1 | Z2 => 32,
            Tg => 96,
        }) * 1024
            * 1024
    }
    fn key(self) -> &'static str {
        match self {
            App => "app",
            Z1 => "zapret1",
            Z2 => "zapret2",
            Tg => "telegram",
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Release {
    pub kind: Kind,
    pub version: String,
    pub date: String,
    tag: String,
    name: String,
    digest: String,
    size: u64,
}
impl Release {
    pub fn notes_url(&self) -> String {
        format!(
            "https://github.com/{}/releases/tag/{}",
            self.kind.repo(),
            self.tag
        )
    }
    fn url(&self) -> String {
        format!(
            "https://github.com/{}/releases/download/{}/{}",
            self.kind.repo(),
            self.tag,
            self.name
        )
    }
    pub fn bundled(&self) -> bool {
        self.kind != App && self.version == self.kind.bundled()
    }
}
fn numbers(s: &str) -> Option<[u32; 4]> {
    let mut nums = [0; 4];
    let count = s.split('.').count();
    if !(2..=4).contains(&count) {
        return None;
    }
    for (i, p) in s.split('.').enumerate() {
        if p.is_empty()
            || p.len() > 6
            || (p.len() > 1 && p.starts_with('0'))
            || !p.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        nums[i] = p.parse().ok()?;
    }
    Some(nums)
}
pub fn newer(a: &str, b: &str) -> bool {
    matches!((numbers(a),numbers(b)),(Some(x),Some(y)) if x>y)
}
fn build(
    repo: &str,
    tag: &str,
    name: &str,
    digest: &str,
    size: u64,
    date: &str,
) -> Option<Release> {
    let public = repo == APP_REPO && tag.starts_with('v') && tag.ends_with("rust");
    let s = if public { tag.strip_suffix("rust")? } else if repo == APP_REPO {
        tag.strip_prefix("rust-").unwrap_or(tag)
    } else {
        tag
    };
    let version = s.strip_prefix('v').unwrap_or(s);
    let num = numbers(version)?;
    let kind = match repo {
        APP_REPO => {
            if version.split('.').count() != 4 {
                return None;
            }
            if public {
                if tag!=format!("v{version}rust") || name!=format!("Nespamfix-{version}rust-win-x64.zip") {return None;}
            } else {
            let prefix = format!("Nespamfix-RustLab-{version}-win-x64");
            let rest = name.strip_prefix(&prefix)?.strip_suffix(".zip")?;
            if !rest.is_empty()
                && !(rest.len() == 19
                    && rest.bytes().enumerate().all(|(i, b)| {
                        if i == 0 || i == 9 {
                            b == b'-'
                        } else {
                            b.is_ascii_digit()
                        }
                    }))
            {
                return None;
            }
            }
            App
        }
        TG_REPO if matches!(name, "TgWsProxy_windows.exe" | "TgWsProxy.exe") => Tg,
        Z_REPO if name == format!("zapret-discord-youtube-{tag}.zip") => match num[0] {
            1 => Z1,
            2 => Z2,
            _ => return None,
        },
        _ => return None,
    };
    if size == 0
        || size > kind.limit()
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(Release {
        kind,
        version: version.into(),
        tag: tag.into(),
        name: name.into(),
        digest: digest.to_ascii_lowercase(),
        size,
        date: date
            .get(..10)
            .filter(|v| v.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
            .unwrap_or("")
            .to_string(),
    })
}
fn pins() -> &'static [Release] {
    static DATA: OnceLock<Vec<Release>> = OnceLock::new();
    DATA.get_or_init(|| {
        let rows: Vec<(String, String, String, u64, String)> =
            serde_json::from_slice(include_bytes!("../data/release-pins.json"))
                .expect("checked release index");
        rows.into_iter()
            .map(|(tag, name, digest, size, date)| {
                let repo = if name.ends_with(".zip") {
                    Z_REPO
                } else {
                    TG_REPO
                };
                build(repo, &tag, &name, &digest, size, &date).expect("checked release pin")
            })
            .collect()
    })
}
fn pin(kind: Kind, version: &str) -> Option<&'static Release> {
    pins()
        .iter()
        .find(|r| r.kind == kind && r.version == version)
}
pub(crate) fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
#[derive(Deserialize)]
struct Row {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    digest: Option<String>,
    size: u64,
    browser_download_url: String,
}
fn parse(repo: &str, bytes: &[u8]) -> Res<Vec<Release>> {
    parse_for(repo,bytes,crate::classic::root().is_some())
}
fn parse_for(repo:&str,bytes:&[u8],public:bool)->Res<Vec<Release>> {
    if bytes.len() as u64 > MAX_FEED {
        return Err(FETCH.into());
    }
    let rows: Vec<Row> = serde_json::from_slice(bytes).map_err(|_| FETCH)?;
    let mut items = BTreeMap::new();
    for row in rows.into_iter().filter(|r| !r.draft && (!r.prerelease || repo==APP_REPO && r.tag_name.ends_with("rust"))) {
        for file in row.assets {
            if file.state != "uploaded" {
                continue;
            }
            let Some(sum) = file
                .digest
                .as_deref()
                .and_then(|d| d.strip_prefix("sha256:"))
            else {
                continue;
            };
            let Some(r) = build(
                repo,
                &row.tag_name,
                &file.name,
                sum,
                file.size,
                row.published_at.as_deref().unwrap_or(""),
            ) else {
                continue;
            };
            if r.kind==App && (r.tag.ends_with("rust") != public) {continue;}
            if r.url() != file.browser_download_url {
                continue;
            }
            if let Some(trusted) = pin(r.kind, &r.version)
                && trusted.digest != r.digest
            {
                return Err(BAD.into());
            }
            let key = (r.kind, numbers(&r.version).unwrap());
            if let Some(first) = items.insert(key, r.clone())
                && first.digest != r.digest
            {
                return Err(BAD.into());
            }
        }
    }
    Ok(items.into_values().rev().collect())
}
#[derive(Debug)]
enum FetchError {
    Transport(String),
    Rejected(String),
}
impl FetchError {
    fn message(self) -> String {
        match self { Self::Transport(e) | Self::Rejected(e) => e }
    }
    fn status(exit: Option<i32>, http: u16) -> Self {
        let message = sources::reason(exit, http);
        if sources::try_alternate(exit, http) {
            Self::Transport(message)
        } else {
            Self::Rejected(message)
        }
    }
}
impl From<&'static str> for FetchError {
    fn from(error: &'static str) -> Self {
        if error == FETCH { Self::Transport(error.into()) } else { Self::Rejected(error.into()) }
    }
}
fn fetch(
    url: &str, limit: u64, download: bool, cancel: &AtomicBool, mut progress: impl FnMut(u64),
) -> Res<Vec<u8>> {
    let first = curl_fetch(url, limit, download, cancel, &mut progress);
    if !download { return first.map_err(FetchError::message); }
    finish_download(first, url, limit, cancel, progress)
}
fn finish_download(
    first: Result<Vec<u8>, FetchError>, url: &str, limit: u64,
    cancel: &AtomicBool, mut progress: impl FnMut(u64),
) -> Res<Vec<u8>> {
    if cancel.load(Ordering::Acquire) { return Err(CANCEL.into()); }
    match first {
        Err(FetchError::Transport(e)) => {
            progress(0);
            crate::diagnostics::release_download::get(url, limit, cancel, progress)
                .map_err(|why| if cancel.load(Ordering::Acquire) { CANCEL.into() } else { format!("{e} · {why}") })
        }
        result => result.map_err(FetchError::message),
    }
}
fn curl_fetch(
    url: &str,
    limit: u64,
    download: bool,
    cancel: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<Vec<u8>, FetchError> {
    if cancel.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let mut cmd = crate::dns::system("curl.exe").map_err(FetchError::Transport)?;
    cmd.args([
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--silent",
        "--fail",
        "--connect-timeout",
        "7",
        "--max-time",
        if download { "90" } else { "14" },
        "--max-filesize",
        &limit.to_string(),
        "--user-agent",
        "Nespamfix-Rust/1.2.1.416",
    ]);
    if download {
        cmd.args(["--location", "--max-redirs", "4"]);
    } else {
        cmd.args(["-H", "Accept: application/vnd.github+json"]);
    }
    // Only the three digit status is emitted on stderr. Never log URLs,
    // error pages, tokens, response headers, or the user's curl configuration.
    cmd.args(["--write-out", "%{stderr}%{http_code}"])
        .stderr(std::process::Stdio::piped()).arg(url);
    read_job(cmd, limit, cancel, progress)
}
/// Curl may be waiting in a TLS handshake, with a completely silent stdout.
/// The owner thread observes cancellation even then. The single pipe reader
/// owns only our child's output, and is joined before returning.
fn read_job(
    mut cmd: std::process::Command,
    limit: u64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>, FetchError> {
    use std::sync::atomic::AtomicU64;
    if cancel.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|_| FETCH)?;
    let Some(mut pipe) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(FETCH.into());
    };
    let bytes = AtomicU64::new(0);
    let result = thread::scope(|scope| {
        let count = &bytes;
        let reader = thread::Builder::new()
            .name("release-body".into())
            .spawn_scoped(scope, move || -> Result<Vec<u8>, FetchError> {
                let mut data = Vec::new();
                let mut buf = [0; 65536];
                loop {
                    let n = pipe.read(&mut buf).map_err(|_| FETCH)?;
                    if n == 0 {
                        break;
                    }
                    if (data.len() + n) as u64 > limit {
                        return Err(BAD.into());
                    }
                    data.extend_from_slice(&buf[..n]);
                    count.store(data.len() as u64, Ordering::Release);
                    if cancel.load(Ordering::Acquire) {
                        return Err(CANCEL.into());
                    }
                }
                Ok(data)
            })
            .map_err(|_| FETCH)?;
        let mut last = 0;
        loop {
            let n = bytes.load(Ordering::Acquire);
            if n > last {
                last = n;
                progress(n)
            }
            if cancel.load(Ordering::Acquire) {
                let _ = child.kill();
                break;
            }
            if reader.is_finished() {
                break;
            }
            thread::sleep(Duration::from_millis(32));
        }
        let data = reader.join().map_err(|_| FETCH)??;
        if data.len() as u64 > last {
            progress(data.len() as u64)
        }
        Ok::<_, FetchError>(data)
    });
    if result.is_err() || cancel.load(Ordering::Acquire) {
        let _ = child.kill();
    }
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCEL.into());
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FETCH.into());
            }
        }
    };
    let bytes = result?;
    let mut status_text = String::new();
    if let Some(stderr) = child.stderr.take() {
        let _ = stderr.take(3).read_to_string(&mut status_text);
    }
    let http = status_text.parse::<u16>().ok().unwrap_or(0);
    if !status.success() || (http != 0 && http != 200) {
        return Err(FetchError::status(status.code(), http));
    }
    Ok(bytes)
}
fn feed(repo: &str) -> sources::Feed {
    sources::check(repo, &AtomicBool::new(false))
}
fn load_feed(repo: &str, stop: &AtomicBool) -> Res<Vec<Release>> {
    sources::check(repo, stop).0
}
fn confirm_app_release(accepted: &Release, fresh: &[Release]) -> Res<()> {
    let Some(now) = fresh.iter().find(|r| r.kind == App) else {
        return Err("Версия снята с публикации. Проверьте обновления ещё раз.".into());
    };
    if accepted.kind != App
        || accepted.version != now.version
        || accepted.name != now.name
        || accepted.tag != now.tag
        || accepted.digest != now.digest
        || accepted.size != now.size
    {
        return Err(
            "Публикация изменилась. Проверьте обновления и подтвердите новую версию.".into(),
        );
    }
    Ok(())
}
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub installed: Option<String>,
    pub pinned: bool,
    pub error: Option<String>,
    pub source_note: Option<String>,
    pub versions: Vec<Release>,
    pub latest: Option<Release>,
}
impl Status {
    pub fn older(&self, r: &Release) -> bool {
        self.latest
            .as_ref()
            .is_some_and(|v| newer(&v.version, &r.version))
            || self
                .installed
                .as_ref()
                .is_some_and(|v| newer(v, &r.version))
            || (self.pinned && self.latest.is_none() && self.installed.as_ref() == Some(&r.version))
    }
    /// Match the WPF picker. The next step always asks before installing, including a downgrade.
    pub fn suggested(&self) -> Option<usize> {
        self.versions
            .iter()
            .position(|v| self.installed.as_ref() != Some(&v.version))
            .or_else(|| (!self.versions.is_empty()).then_some(0))
    }
    pub fn available(&self) -> bool {
        self.latest
            .as_ref()
            .is_some_and(|r| self.installed.as_ref().is_none_or(|v| newer(&r.version, v)))
    }
    fn found(&mut self, kind: Kind, reply: &Res<Vec<Release>>) {
        match reply {
            Ok(rows) => {
                self.versions = rows.iter().filter(|r| r.kind == kind).cloned().collect();
                self.latest = self.versions.first().cloned();
                if self.latest.is_none() && (kind != App || crate::classic::root().is_some()) {
                    self.error = Some("Нет проверяемых пакетов".into());
                }
            }
            Err(reason) => self.error = Some(reason.clone()),
        }
        // A public API outage must not remove the version picker. Only
        // live data above can set "latest". Baked digests still authenticate
        // the packaged, previously downloaded and manually selected versions.
        for r in pins().iter().filter(|r| r.kind == kind) {
            if self.versions.iter().all(|v| v.version != r.version) {
                self.versions.push(r.clone())
            }
        }
        self.versions
            .sort_by_key(|r| std::cmp::Reverse(numbers(&r.version)));
    }
}
pub type Report = [Status; 4];
pub fn scan() -> Report {
    let (a, z, t) = thread::scope(|s| {
        let a = s.spawn(|| feed(APP_REPO));
        let z = s.spawn(|| feed(Z_REPO));
        let t = s.spawn(|| feed(TG_REPO));
        let join = |h: std::thread::ScopedJoinHandle<'_, sources::Feed>| {
            h.join().unwrap_or_else(|_| (Err(FETCH.into()),None))
        };
        (join(a), join(z), join(t))
    });
    for r in z.0.iter().chain(t.0.iter()).flatten() {
        if pin(r.kind, &r.version).is_none() {
            remember(r)
        }
    }
    for k in [Z1, Z2] {
        if zapret::names(k == Z2).next().is_none() {
            hydrate(k)
        }
    }
    KINDS.map(|k| {
        let mut status = Status {
            installed: installed(k).ok(),
            pinned: is_pinned(k),
            ..Default::default()
        };
        let source = match k { App => &a, Z1 | Z2 => &z, Tg => &t };
        status.found(k, &source.0);
        status.source_note = source.1.clone();
        status
    })
}

fn normalized(name: &str) -> Res<String> {
    if name.len() > 210 || name.starts_with('/') || name.contains(['\\', ':', '\0']) {
        return Err(BAD.into());
    }
    let s = name.trim_end_matches('/');
    for part in s.split('/') {
        let device = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        if part.is_empty()
            || part.ends_with(['.', ' '])
            || part
                .chars()
                .any(|c| c.is_control() || "<>\"|?*".contains(c))
            || matches!(
                device.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || (device.len() == 4 && (device.starts_with("COM") || device.starts_with("LPT")))
        {
            return Err(BAD.into());
        }
    }
    Ok(s.into())
}
pub(crate) fn unpack(
    bytes: &[u8],
    limit: u64,
    mut visit: impl FnMut(&str, &[u8]) -> Res<()>,
) -> Res<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| BAD)?;
    if zip.len() > 2048 || zip.is_empty() {
        return Err(BAD.into());
    }
    let mut paths = BTreeSet::new();
    let mut remaining = limit;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|_| BAD)?;
        let name = normalized(f.name())?;
        if f.enclosed_name().is_none()
            || !paths.insert(name.to_lowercase())
            || f.unix_mode()
                .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o040000 | 0o100000))
        {
            return Err(BAD.into());
        }
        if f.is_dir() {
            continue;
        }
        let n = f.size();
        remaining = remaining.checked_sub(n).ok_or(BAD)?;
        let mut buf = Vec::new();
        (&mut f)
            .take(n + 1)
            .read_to_end(&mut buf)
            .map_err(|_| BAD)?;
        if buf.len() as u64 != n {
            return Err(BAD.into());
        }
        visit(&name, &buf)?;
    }
    Ok(())
}
fn arguments(bytes: &[u8], v2: bool) -> Res<Vec<String>> {
    // Match components.ps1. Read the one winws start line as data only.
    // No command interpreter, scripts, installers or downloaded helper EXEs.
    let text = std::str::from_utf8(bytes).map_err(|_| BAD)?;
    let marker = if v2 {
        r#"/min "%BIN%winws2.exe""#
    } else {
        r#"/min "%BIN%winws.exe""#
    };
    let mut starts = text
        .lines()
        .filter(|l| l.starts_with("start ") && l.contains(marker));
    let line = starts.next().ok_or(BAD)?;
    if starts.next().is_some() {
        return Err(BAD.into());
    }
    let (_, tail) = text.split_once(line).ok_or(BAD)?;
    let begin = line.split_once(marker).ok_or(BAD)?.1;
    let cmd = format!("{begin}{tail}")
        .replace("^!", "!")
        .replace('^', " ");
    let mut out = Vec::new();
    let mut quote = false;
    let mut s = String::new();
    for c in cmd.chars().chain([' ']) {
        if c == '"' {
            quote = !quote
        } else if !quote && c.is_whitespace() {
            if !s.is_empty() {
                let key = s.split('=').next().unwrap_or("");
                if !matches!(s.as_str(), "%YoutubeWSOptions%" | "%YoutubeWSProfile%")
                    && (!key.starts_with("--")
                        || key.len() < 3
                        || !key[2..]
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
                {
                    return Err(BAD.into());
                }
                out.push(std::mem::take(&mut s))
            }
        } else {
            s.push(c)
        }
    }
    if quote || out.is_empty() || out.len() > 4000 {
        return Err(BAD.into());
    }
    Ok(out)
}
fn catalog(r: &Release, bytes: &[u8], root: &Path, write: bool) -> Res<zapret::Catalog> {
    let v2 = r.kind == Z2;
    let mut cat = zapret::Catalog {
        root: Some(root.to_owned()),
        version: Some(r.version.clone()),
        ..Default::default()
    };
    let prefix = format!("zapret-discord-youtube-{}/", r.version);
    unpack(bytes, 72 * 1024 * 1024, |name, data| {
        let rel = name.strip_prefix(&prefix).unwrap_or(name);
        if v2 && rel.eq_ignore_ascii_case("service.bat") {
            cat.video_mask = zapret::modes::descriptor(data);
            cat.video_display=zapret::modes::choices(data,cat.video_mask);
        } else if !rel.contains('/') && rel.starts_with("general") && rel.ends_with(".bat") {
            let name = rel.strip_suffix(".bat").ok_or(BAD)?;
            if cat
                .strategies
                .insert(name.to_string(), arguments(data, v2)?)
                .is_some()
            {
                return Err(BAD.into());
            }
            cat.hashes
                .insert(name.to_string(), sha(data).to_ascii_uppercase());
        } else if let Some((folder, file)) = rel.split_once('/')
            && matches!(folder, "bin" | "lists" | "lua")
        {
            if !file
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
                || file.contains("..")
                || cat.files.insert(rel.to_string(), sha(data)).is_some()
            {
                return Err(BAD.into());
            }
            if write {
                fs::create_dir_all(root.join(folder)).map_err(|_| IO)?;
                fs::write(root.join(rel), data).map_err(|_| IO)?;
            }
        }
        Ok(())
    })?;
    if !cat.strategies.contains_key("general")
        || !cat.files.contains_key(if v2 {
            "bin/winws2.exe"
        } else {
            "bin/winws.exe"
        })
    {
        return Err(BAD.into());
    }
    zapret::verify_catalog(root, v2, &cat)?;
    Ok(cat)
}
fn components() -> Res<PathBuf> {
    let path = assets::base()?.join("Components");
    assets::ordinary(&path, true)?;
    Ok(path)
}
pub(crate) fn versions_dir(create: bool) -> Res<PathBuf> {
    let path = runtime::components()?.join("Versions");
    if create && !path.exists() {
        fs::create_dir(&path).map_err(|_| IO)?
    }
    assets::ordinary(&path, true).map_err(|_| UNSAFE_DIR)?;
    Ok(path)
}
pub(crate) fn tg_exe() -> Res<PathBuf> {
    let dir = runtime::components()?.join("TgWsProxy");
    assets::ordinary(&dir, true)?;
    Ok(dir.join("TgWsProxy.exe"))
}
fn online() -> &'static RwLock<Vec<Release>> {
    static ONLINE: OnceLock<RwLock<Vec<Release>>> = OnceLock::new();
    ONLINE.get_or_init(Default::default)
}
fn remember(r: &Release) {
    let mut list = online().write().unwrap_or_else(|e| e.into_inner());
    if !list.contains(r) {
        list.push(r.clone())
    }
}
fn by_digest(kind: Kind, digest: &str) -> Option<Release> {
    let list = online().read().unwrap_or_else(|e| e.into_inner());
    pins()
        .iter()
        .chain(list.iter())
        .find(|r| r.kind == kind && r.digest == digest)
        .cloned()
}
pub fn telegram_version(exe: &Path) -> Res<String> {
    let hash = assets::digest(exe)?;
    if hash == assets::TG {
        return Ok(Tg.bundled().to_string());
    }
    by_digest(Tg, &hash)
        .map(|r| r.version)
        .ok_or_else(|| "Неизвестная версия TgWsProxy. Проверьте обновления.".into())
}
pub(crate) fn installed(kind: Kind) -> Res<String> {
    match kind {
        App => Ok(VERSION.into()),
        Tg => {
            let path = tg_exe()?;
            assets::telegram_directory(path.parent().ok_or(IO)?)?;
            telegram_version(&path)
        }
        Z1 | Z2 => {
            zapret::verify(kind == Z2)?;
            Ok(zapret::version(kind == Z2).unwrap_or_else(|| kind.bundled().into()))
        }
    }
}
fn state_file(dir: &Path, kind: Kind) -> PathBuf {
    dir.join(format!("{}.json", kind.key()))
}
#[derive(Deserialize, serde::Serialize, PartialEq, Eq)]
struct Selection {
    digest: String,
    folder: String,
    pinned: bool,
}
fn selection(dir: &Path, k: Kind) -> Res<Selection> {
    let path = state_file(dir, k);
    assets::ordinary(&path, false)?;
    if fs::metadata(&path).map_err(|_| BAD)?.len() > 1024 {
        return Err(BAD.into());
    }
    serde_json::from_slice(&fs::read(path).map_err(|_| BAD)?).map_err(|_| BAD.into())
}
pub(crate) fn selector_hashes() -> Res<Vec<Option<String>>> {
    fn read(path: &Path) -> Res<Option<String>> {
        if path.try_exists().map_err(|_| IO)? {
            assets::ordinary(path, false)?;
            return assets::digest(path).map(Some);
        }
        Ok(None)
    }
    let base = runtime::components()?;
    let dir = base.join("Versions");
    let proxy = base.join("TgWsProxy");
    for folder in [&dir, &proxy] {
        if folder.try_exists().map_err(|_| IO)? {
            assets::ordinary(folder, true)?;
        }
    }
    Ok(vec![
        read(&state_file(&dir, Z1))?,
        read(&state_file(&dir, Z2))?,
        read(&proxy.join("TgWsProxy.exe"))?,
    ])
}
fn is_pinned(k: Kind) -> bool {
    matches!(k, Z1 | Z2)
        && versions_dir(false)
            .and_then(|d| selection(&d, k))
            .is_ok_and(|s| s.pinned)
}
pub fn unpin(kind: Kind) -> Res<()> {
    if !matches!(kind, Z1 | Z2) {
        return Err(BAD.into());
    }
    let dir = versions_dir(false)?;
    let mut sel = selection(&dir, kind)?;
    sel.pinned = false;
    store::save(
        &state_file(&dir, kind),
        &serde_json::to_vec(&sel).map_err(|_| BAD)?,
    )
}
fn restore(dir: &Path, k: Kind) -> Res<zapret::Catalog> {
    let s = selection(dir, k)?;
    let r = by_digest(k, &s.digest).ok_or(BAD)?;
    let selected = selected_folder(dir, k, &s)?;
    let bytes = checked_file(&selected.join("package.zip"), &r)?;
    catalog(&r, &bytes, &selected, false)
}
fn selected_folder(dir: &Path, k: Kind, s: &Selection) -> Res<PathBuf> {
    let prefix = format!("{}-", k.key());
    if !s.folder.strip_prefix(&prefix).is_some_and(|tail| {
        !tail.is_empty() && tail.len() <= 30 && tail.bytes().all(|b| b.is_ascii_digit())
    }) {
        return Err(BAD.into());
    }
    let selected = dir.join(&s.folder);
    assets::ordinary(&selected, true)?;
    Ok(selected)
}
fn hydrate(k: Kind) {
    if !matches!(k, Z1 | Z2) {
        return;
    }
    // Distinguish a known empty slot from an inaccessible or malformed
    // selector. In the latter case the user can repair the affected branch
    // from Updates. Never execute a different build silently.
    match versions_dir(false) {
        Ok(dir) => match state_file(&dir, k).try_exists() {
            Ok(false) => zapret::stock_selection(k == Z2),
            Ok(true) => zapret::activate(k == Z2, restore(&dir, k).unwrap_or_default()),
            Err(_) => zapret::activate(k == Z2, Default::default()),
        },
        Err(_) => zapret::activate(k == Z2, Default::default()),
    }
}
pub fn initialize() {
    // Newly published hashes not in the distribution are reconfirmed from
    // the original HTTPS endpoint on explicit refresh, never from mutable JSON.
    hydrate(Z1);
    hydrate(Z2);
}
fn checked_file(path: &Path, r: &Release) -> Res<Vec<u8>> {
    assets::ordinary(path, false)?;
    if fs::metadata(path).map_err(|_| BAD)?.len() != r.size {
        return Err(BAD.into());
    }
    let b = fs::read(path).map_err(|_| BAD)?;
    if sha(&b) != r.digest {
        return Err(BAD.into());
    }
    Ok(b)
}
fn tick() -> u128 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}
struct Stage(Option<PathBuf>);
impl Stage {
    fn new(parent: &Path, name: &str) -> Res<Self> {
        assets::ordinary(parent, true)?;
        let dir = parent.join(format!("{name}-{}", tick()));
        fs::create_dir(&dir).map_err(|_| IO)?;
        Ok(Self(Some(dir)))
    }
    fn path(&self) -> &Path {
        self.0.as_deref().expect("active staging directory")
    }
    fn commit(&mut self) {
        self.0 = None;
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take()
            && assets::ordinary(&dir, true).is_ok()
        {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub(crate) fn binary_version(path: &Path) -> Res<[u32; 4]> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let text: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: NUL terminated path and root query, with data kept alive for the
    // duration of the query. Read the fixed resource, never load the executable.
    unsafe {
        let n = GetFileVersionInfoSizeW(text.as_ptr(), ptr::null_mut());
        if n == 0 || n > 4 * 1024 * 1024 {
            return Err(BAD.into());
        }
        let mut bytes = vec![0u8; n as usize];
        if GetFileVersionInfoW(text.as_ptr(), 0, n, bytes.as_mut_ptr().cast()) == 0 {
            return Err(BAD.into());
        }
        let mut v = ptr::null_mut();
        let mut size = 0;
        if VerQueryValueW(
            bytes.as_ptr().cast(),
            windows_sys::core::w!("\\"),
            &mut v,
            &mut size,
        ) == 0
            || v.is_null()
            || (size as usize) < size_of::<VS_FIXEDFILEINFO>()
        {
            return Err(BAD.into());
        }
        let f = ptr::read_unaligned(v.cast::<VS_FIXEDFILEINFO>());
        if f.dwSignature != 0xfeef04bd {
            return Err(BAD.into());
        }
        Ok([
            f.dwFileVersionMS >> 16,
            f.dwFileVersionMS & 65535,
            f.dwFileVersionLS >> 16,
            f.dwFileVersionLS & 65535,
        ])
    }
}
#[derive(Debug, Clone)]
pub struct Candidate {
    dir: PathBuf,
    digest: String,
    manifest: String,
    version: String,
}
impl Candidate {
    fn checked(&self) -> Res<PathBuf> {
        let exe = crate::versions::verify_hashes(&self.dir, &self.manifest, &self.digest)?;
        if Some(binary_version(&exe)?) != numbers(&self.version) {
            return Err(BAD.into());
        }
        Ok(exe)
    }
}
fn stage_client(parent: &Path, r: &Release, data: &[u8], stop: &AtomicBool) -> Res<Candidate> {
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    if r.kind != App || sha(data) != r.digest || data.len() as u64 != r.size {
        return Err(BAD.into());
    }
    let mut stage = Stage::new(parent, "RustLab-stage")?;
    let root = stage.path();
    unpack(data, 512 * 1024 * 1024, |name, bytes| {
        if stop.load(Ordering::Acquire) {
            return Err(CANCEL.into());
        }
        let dest = root.join(name);
        if matches!(
            name.to_lowercase().as_str(),
            "settings.json" | "servers.dat" | "tests.exe"
        ) {
            return Err(BAD.into());
        }
        fs::create_dir_all(dest.parent().ok_or(BAD)?).map_err(|_| IO)?;
        fs::write(dest, bytes).map_err(|_| IO.into())
    })?;
    for file in [
        "Vpn/Rust402Guard.exe",
        "Vpn/Rust402Binding.exe",
        "Vpn/Rust402Relay.exe",
        "Components/TgWsProxy/TgWsProxy.exe",
        "Components/Zapret/bin/winws.exe",
        "Components/Zapret/v2/bin/winws2.exe",
        "LICENSE",
    ] {
        assets::ordinary(&root.join(file), false)?;
    }
    let mut target = Candidate {
        dir: root.to_owned(),
        digest: assets::digest(&root.join("nespam402.exe"))?,
        manifest: assets::digest(&root.join("SHA256SUMS.txt"))?,
        version: r.version.clone(),
    };
    target.checked()?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let dest = parent.join(format!("Nespamfix-RustLab-{}-{}", r.version, tick()));
    fs::rename(root, &dest).map_err(|_| IO)?;
    stage.commit();
    target.dir = dest;
    Ok(target)
}
fn bundled_zip(kind: Kind) -> Res<PathBuf> {
    let d = components()?.join("Reserve");
    assets::ordinary(&d, true)?;
    Ok(d.join(if kind == Z1 {
        "zapret-fallback.zip"
    } else {
        "zapret2-fallback.zip"
    }))
}
fn cached(r: &Release) -> Res<Vec<u8>> {
    if r.bundled()
        && matches!(r.kind, Z1 | Z2)
        && let Ok(path) = bundled_zip(r.kind)
        && let Ok(bytes) = checked_file(&path, r)
    {
        return Ok(bytes);
    }
    if r.kind != App
        && let Ok(path) = runtime::cache(&r.digest)
        && let Ok(data) = checked_file(&path, r)
    {
        return Ok(data);
    }
    if r.kind != App
        && let Ok(dir) = versions_dir(false)
    {
        let f = dir.join(format!("{}.pkg", r.digest));
        if let Ok(bytes) = checked_file(&f, r) {
            return Ok(bytes);
        }
    }
    if r.kind == Tg {
        if r.digest == assets::TG
            && let Ok(root) = components()
        {
            let folder = root.join("TgWsProxy");
            if assets::ordinary(&folder, true).is_ok()
                && let Ok(data) = checked_file(&folder.join("TgWsProxy.exe"), r)
            {
                return Ok(data);
            }
        }
        return checked_file(&tg_exe()?, r);
    }
    Err(FETCH.into())
}
fn replace_telegram(r: &Release, data: &[u8]) -> Res<()> {
    if r.kind != Tg
        || r.size != data.len() as u64
        || sha(data) != r.digest
        || !data.starts_with(b"MZ")
    {
        return Err(BAD.into());
    }
    let base = runtime::components()?;
    let folder = base.join("TgWsProxy");
    if !folder.try_exists().map_err(|_| IO)? {
        fs::create_dir(&folder).map_err(|_| IO)?
    }
    let dest = tg_exe()?;
    assets::telegram_directory(dest.parent().ok_or(IO)?)?;
    if dest.exists() {
        assets::ordinary(&dest, false)?;
        if let Ok(cur) = assets::digest(&dest)
            && let Some(old) = by_digest(Tg, &cur)
        {
            // Preserve a byte-for-byte rollback copy before the atomic EXE swap.
            let bytes = checked_file(&dest, &old)?;
            store::save(&runtime::cache(&old.digest)?, &bytes)?;
        }
    }
    store::save(&dest, data).map_err(
        |_| "Не удалось заменить TgWsProxy. Закройте прокси и проверьте доступ к папке.",
    )?;
    remember(r);
    assets::verify_telegram()
}
// Keep one copy of each previously selected ZIP. Remove only files we can
// attribute to that exact archive, and never recurse into unrecognised folders.
fn retire_catalog(path: &Path, release: &Release, bytes: &[u8]) -> Res<()> {
    let cat = catalog(release, bytes, path, false)?;
    zapret::verify_catalog(path, release.kind == Z2, &cat)?;
    let mut verified = vec![path.join("package.zip")];
    let dirs = if release.kind == Z2 {
        &["bin", "lists", "lua"][..]
    } else {
        &["bin", "lists"][..]
    };
    for item in fs::read_dir(path).map_err(|_| IO)? {
        let item = item.map_err(|_| IO)?;
        let name = item.file_name();
        let name = name.to_str().ok_or(BAD)?;
        if name != "package.zip" && !dirs.contains(&name) {
            return Err(BAD.into());
        }
    }
    for key in cat.files.keys() {
        verified.push(path.join(key));
    }
    for file in verified {
        fs::remove_file(file).map_err(|_| IO)?;
    }
    for dir in dirs {
        fs::remove_dir(path.join(dir)).map_err(|_| IO)?;
    }
    fs::remove_dir(path).map_err(|_| IO.into())
}
fn unpack_zapret(
    r: &Release,
    data: &[u8],
    dir: &Path,
    pinned: bool,
) -> Res<(Stage, Selection, zapret::Catalog)> {
    let stage = Stage::new(dir, r.kind.key())?;
    let root = stage.path();
    let cat = catalog(r, data, root, true)?;
    store::save(&root.join("package.zip"), data)?;
    let choice = Selection {
        digest: r.digest.clone(),
        folder: root
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or(BAD)?
            .to_string(),
        pinned,
    };
    Ok((stage, choice, cat))
}
fn stage_zapret(
    r: &Release,
    data: &[u8],
    dir: &Path,
    pinned: bool,
) -> Res<(Selection, zapret::Catalog)> {
    let (mut stage, choice, cat) = unpack_zapret(r, data, dir, pinned)?;
    let file = state_file(dir, r.kind);
    // Activation is one same-volume rename; nothing selected until all checks pass.
    store::save(&file, &serde_json::to_vec(&choice).map_err(|_| IO)?)?;
    stage.commit();
    Ok((choice, cat))
}
fn replace_zapret(r: &Release, data: &[u8], dir: &Path, pinned: bool) -> Res<()> {
    let old = selection(dir, r.kind).ok();
    let (choice, cat) = stage_zapret(r, data, dir, pinned)?;
    remember(r);
    zapret::activate(r.kind == Z2, cat);
    archive_replaced_zapret(dir, r, &choice, old);
    Ok(())
}
fn archive_replaced_zapret(dir: &Path, r: &Release, choice: &Selection, old: Option<Selection>) {
    if let Some(old) = old
        && let Some(prev) = by_digest(r.kind, &old.digest)
        && old
            .folder
            .strip_prefix(&format!("{}-", r.kind.key()))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        && old.folder != choice.folder
    {
        let prev_root = dir.join(old.folder);
        if assets::ordinary(&prev_root, true).is_ok()
            && let Ok(original) = checked_file(&prev_root.join("package.zip"), &prev)
        {
            // Only cache verified packages. Never delete an old folder that can
            // contain user-added files, or a folder from an unverified path.
            if let Ok(cache) = runtime::cache(&prev.digest)
                && store::save(&cache, &original).is_ok()
                && checked_file(&cache, &prev).is_ok()
            {
                let _ = retire_catalog(&prev_root, &prev, &original);
            }
        }
    }
}
/// A backup records only version identities. Files are always checked against
/// the compiled catalogue or a verified release feed, never a backup's hash.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Saved {
    pub version: String,
    pub pinned: bool,
}
impl Saved {
    pub fn version_label(&self) -> Option<&str> {
        numbers(&self.version).map(|_| self.version.as_str())
    }
}
pub type SavedComponents = [Option<Saved>; 3];
const COMPONENTS: [Kind; 3] = [Z1, Z2, Tg];
pub fn saved_components() -> SavedComponents {
    COMPONENTS.map(|kind| {
        installed(kind).ok().map(|version| Saved {
            version,
            pinned: is_pinned(kind),
        })
    })
}
fn known_release(kind: Kind, version: &str) -> Res<Release> {
    pin(kind, version)
        .cloned()
        .or_else(|| {
            online()
                .read()
                .ok()?
                .iter()
                .find(|r| r.kind == kind && r.version == version)
                .cloned()
        })
        .ok_or_else(|| {
            format!(
                "Для восстановления {} {version} сначала проверьте обновления.",
                kind.name()
            )
        })
}
struct LocalRelease {
    release: Release,
    bytes: Vec<u8>,
    pin: bool,
}
impl LocalRelease {
    fn prepare(kind: Kind, s: &Saved) -> Res<Self> {
        let r = known_release(kind, &s.version)?;
        let bytes=cached(&r).or_else(|_|{
            if kind==Tg{return Err(FETCH.into());}
            let path=zapret::verify(kind==Z2)?;
            checked_file(&path.join("package.zip"),&r)
        }).map_err(|_:String|format!("Нет проверенной локальной копии {} {}. Сначала установите эту версию или восстановите только профиль.",kind.name(),s.version))?;
        Ok(Self {
            release: r,
            bytes,
            pin: s.pinned,
        })
    }
    fn apply(&self, dir: &Path) -> Res<()> {
        match self.release.kind {
            Tg => replace_telegram(&self.release, &self.bytes),
            Z1 | Z2 => replace_zapret(&self.release, &self.bytes, dir, self.pin),
            App => Err(BAD.into()),
        }
    }
}
/// Preflight both directions before the first change. If a later copy or
/// the profile switch fails, put the original, already verified bytes back.
pub fn with_components(wanted: &SavedComponents, commit: impl FnOnce() -> Res<()>) -> Res<()> {
    if wanted.iter().all(Option::is_none) {
        return commit();
    }
    let current = saved_components();
    let mut plans = vec![];
    for (i, k) in COMPONENTS.iter().enumerate() {
        if current[i] == wanted[i] {
            continue;
        }
        let Some(target) = &wanted[i] else { continue };
        let original = current[i]
            .as_ref()
            .ok_or_else(|| format!("Проверьте установку {} перед восстановлением", k.name()))?;
        plans.push((
            LocalRelease::prepare(*k, original)?,
            LocalRelease::prepare(*k, target)?,
        ));
    }
    activate_group(plans, commit)
}
fn activate_group(
    plans: Vec<(LocalRelease, LocalRelease)>,
    commit: impl FnOnce() -> Res<()>,
) -> Res<()> {
    if plans.is_empty() {
        return commit();
    }
    let dir = versions_dir(true)?;
    let mut changed = 0;
    let result = (|| {
        for (old, next) in &plans {
            // Telegram's EXE can be replaced before its last post-write check.
            // Include the current pair in recovery if the active image did change.
            if let Err(e) = next.apply(&dir) {
                if next.release.kind == Tg
                    && tg_exe()
                        .and_then(|path| assets::digest(&path))
                        .is_ok_and(|hash| hash == next.release.digest && hash != old.release.digest)
                {
                    changed += 1;
                }
                return Err(e);
            }
            changed += 1;
        }
        commit()
    })();
    if let Err(e) = result {
        let mut complete = true;
        for (old, _) in plans[..changed].iter().rev() {
            complete &= old.apply(&dir).is_ok();
        }
        if !complete {
            return Err(
                "Не удалось вернуть все компоненты. Сохранена копия перед восстановлением.".into(),
            );
        }
        return Err(e);
    }
    Ok(())
}
pub struct Job {
    pub release: Release,
    pub pin: bool,
}
#[derive(Debug)]
pub enum Done {
    Component(Kind, String, bool),
    Client(Candidate),
}
pub enum Progress {
    Step(String),
    Transfer {
        kind: Kind,
        bytes: u64,
        total: u64,
        speed: f64,
    },
    Applying,
    Running(Box<services::Running>),
}
impl From<&str> for Progress {
    fn from(value: &str) -> Self {
        Self::Step(value.to_owned())
    }
}
#[cfg(test)]
fn install(job: &Job, stop: &AtomicBool, notify: impl FnMut(Progress)) -> Res<Done> {
    install_checked(job, stop, notify, None, || Ok(()))
}
fn load_release(r: &Release, stop: &AtomicBool, mut notify: impl FnMut(Progress)) -> Res<Vec<u8>> {
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    let data = if let Ok(bytes) = cached(r) {
        bytes
    } else {
        let mut result = Err(FETCH.to_owned());
        for attempt in 1..=2 {
            let mut last = 0;
            notify(Progress::Step(format!(
                "Загрузка {} {} · {attempt}/2",
                r.kind.name(),
                r.version
            )));
            let started = std::time::Instant::now();
            result = fetch(&r.url(), r.size, true, stop, |n| {
                if n==0 {
                    last=0;
                    notify(Progress::Step(format!("Загрузка {} через WinHTTP",r.kind.name())));
                    return;
                }
                let pct = n.saturating_mul(100) / r.size.max(1);
                if pct >= last + 3 || (pct == 100 && last < 100) {
                    last = pct;
                    let elapsed = started.elapsed().as_secs_f64().max(0.1);
                    let speed = n as f64 / 1048576. / elapsed;
                    notify(Progress::Transfer {
                        kind: r.kind,
                        bytes: n,
                        total: r.size,
                        speed,
                    });
                }
            });
            if result.is_ok()
                || stop.load(Ordering::Acquire)
                || result.as_ref().is_err_and(|e| e != FETCH)
            {
                break;
            }
            if attempt == 1 {
                for _ in 0..13 {
                    if stop.load(Ordering::Acquire) {
                        return Err(CANCEL.into());
                    }
                    thread::sleep(Duration::from_millis(50))
                }
            }
        }
        result?
    };
    notify("Проверяю контрольную сумму и файлы…".into());
    if data.len() as u64 != r.size || sha(&data) != r.digest {
        return Err(BAD.into());
    }
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    Ok(data)
}
pub fn install_checked(
    job: &Job,
    stop: &AtomicBool,
    mut notify: impl FnMut(Progress),
    running: Option<services::Request>,
    before: impl FnOnce() -> Res<()>,
) -> Res<Done> {
    let r = &job.release;
    if r.kind == App && (!newer(&r.version, VERSION) || (crate::classic::root().is_none() && crate::tunnel::admin())
        || r.tag.ends_with("rust") != crate::classic::root().is_some()) {
        return Err("Для смены версии откройте клиент без повышения прав.".into());
    }
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    if r.kind == App {
        notify("Сверяю версию с публикацией…".into());
        let published = load_feed(APP_REPO, stop)?;
        confirm_app_release(r, &published)?;
    }
    let data = load_release(r, stop, &mut notify)?;
    if r.kind == App {
        let here = assets::base()?;
        notify("Распаковываю и проверяю файлы…".into());
        if r.tag.ends_with("rust") {return edition::stage(r,&data,stop).map(Done::Client)}
        return stage_client(here.parent().ok_or(IO)?, r, &data, stop).map(Done::Client);
    }
    notify("Сохраняю копию перед обновлением…".into());
    before()?;
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    if let Some(request) = running {
        let saved = saved_components();
        let idx = COMPONENTS.iter().position(|k| *k == r.kind).ok_or(BAD)?;
        let prior = LocalRelease::prepare(r.kind, saved[idx].as_ref().ok_or(BAD)?)?;
        let next = LocalRelease {
            release: r.clone(),
            bytes: data,
            pin: job.pin,
        };
        request.commit(&[(prior, next)], &None, stop, &mut notify)?;
        return Ok(Done::Component(r.kind, r.version.clone(), job.pin));
    }
    let dir = versions_dir(true)?;
    notify(Progress::Applying);
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    match r.kind {
        Tg => replace_telegram(r, &data)?,
        Z1 | Z2 => replace_zapret(r, &data, &dir, job.pin)?,
        App => unreachable!(),
    }
    Ok(Done::Component(r.kind, r.version.clone(), job.pin))
}

// Dedicated guest-only UI check, never signal an already-running user's window.
pub fn isolated_guest() -> bool {
    if std::env::var("COMPUTERNAME").as_deref() != Ok("DESKTOP-BEKIN16")
        || std::env::var("RUST406_UI_CHECK").as_deref() != Ok("updates-only")
    {
        return false;
    }
    let Some(base) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else {
        return false;
    };
    if !base
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|s| s.starts_with("Rust406Updates"))
        || !base
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|s| s == "NespamfixRustLab")
    {
        return false;
    }
    assets::base().is_ok_and(|d| {
        d == base
            || d.parent() == Some(base.as_path())
                && d.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.starts_with("Nespamfix-RustLab-"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picker_prefers_a_different_version_without_installing_it() {
        let mut row = Status::default();
        assert_eq!(row.suggested(), None);
        row.found(Z1, &Err(FETCH.to_owned()));
        assert!(row.versions.len() > 1);
        assert_eq!(row.suggested(), Some(0));
        row.installed = Some(row.versions[0].version.clone());
        assert_eq!(row.suggested(), Some(1));
        row.installed = Some(row.versions[1].version.clone());
        assert_eq!(row.suggested(), Some(0));
        row.versions.truncate(1);
        row.installed = Some(row.versions[0].version.clone());
        assert_eq!(row.suggested(), Some(0));
    }
    #[test]
    fn selecting_a_tag_canceling_and_switching_components_cannot_reuse_the_last_job() {
        let mut state = crate::update_panel::UpdatePanel::default();
        for k in [Z1, Tg] {
            let row = &mut state.data[k as usize];
            row.found(k, &Err(FETCH.to_owned()));
            row.installed = Some(k.bundled().to_string());
        }
        state.open_picker(Z1);
        assert_eq!(state.selected, Some(1));
        assert!(state.select_release(2));
        let z = state.selected_release().unwrap().clone();
        assert_eq!(z.kind, Z1);
        assert!(state.install_selection(true).is_none());
        assert_eq!(state.install_selection(false), Some(&z));
        let row = &mut state.data[Z1 as usize];
        row.installed = Some(z.version.clone());
        row.pinned = true;
        assert!(row.older(&z));
        row.pinned = false;
        assert!(!row.older(&z));
        assert!(
            Saved {
                version: "sensitive.invalid".into(),
                pinned: false
            }
            .version_label()
            .is_none()
        );
        assert!(!state.select_release(usize::MAX));
        assert_eq!(state.selected_release(), Some(&z));
        assert!(state.install_selection(false).is_none());
        assert_eq!(state.install_selection(true), Some(&z));
        state.request = Some(Job {
            release: z.clone(),
            pin: true,
        });
        state.cancel_confirmation();
        assert!(state.request.is_none());
        assert_eq!(state.selected_release(), Some(&z));
        state.open_picker(Tg);
        assert_eq!(state.selected_release().unwrap().kind, Tg);
        assert_ne!(state.selected_release().unwrap().notes_url(), z.notes_url());
        state.close_picker();
        assert_eq!(state.picker, None);
        assert_eq!(state.selected, None);
        assert!(!state.select_release(0));
    }
    #[test]
    #[ignore = "Read-only public release download in isolated guest"]
    fn vm_winhttp_archive() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let mut last = None;
        let data=finish_download(Err(FetchError::status(Some(35),302)), "https://github.com/Je1rei/nespamfix/releases/download/v1.2.1.414rust/Nespamfix-1.2.1.414rust-win-x64.zip",
            69_860_993,&AtomicBool::new(false),|n|{assert!(last.map_or(n==0,|v|n>v));last=Some(n)}).unwrap();
        assert_eq!(last, Some(69_860_993));
        assert_eq!(
            crate::updates::sha(&data),
            "d578c46098ade0091f16f3e5110d3605eb5e45b475b6fcdc122af743f7209d60"
        );
    }
    #[test]
    fn rejected_download_never_uses_an_alternate_transport() {
        for error in [FetchError::status(Some(63), 200), FetchError::status(Some(22), 403), BAD.into(), CANCEL.into()] {
            let expected = match &error { FetchError::Rejected(s) => s.clone(), _ => panic!() };
            assert_eq!(finish_download(Err(error), "", 1, &AtomicBool::new(false), |_| panic!()).unwrap_err(), expected);
        }
        assert_eq!(finish_download(Err(FetchError::status(Some(35), 302)), "", 1, &AtomicBool::new(true), |_| panic!()).unwrap_err(), CANCEL);
    }
    #[test]
    fn pre_cancel_avoids_process_start() {
        assert_eq!(
            read_job(
                std::process::Command::new("not-a-real-executable"),
                15,
                &AtomicBool::new(true),
                |_| panic!()
            )
            .unwrap_err().message(),
            CANCEL
        )
    }
    #[test]
    #[ignore = "Only the isolated VM may run this child"]
    fn vm_delayed_body() {
        assert!(isolated_guest());
        if std::env::var("NF_406_DELAY").as_deref() == Ok("pipe") {
            thread::sleep(Duration::from_secs(8));
            return;
        }
        let make = || {
            let mut c = std::process::Command::new(std::env::current_exe().unwrap());
            c.args([
                "--ignored",
                "--exact",
                "updates::tests::vm_delayed_body",
                "--nocapture",
            ])
            .env("NF_406_DELAY", "pipe");
            c
        };
        let flag = AtomicBool::new(false);
        let start = std::time::Instant::now();
        let err = thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(350));
                flag.store(true, Ordering::Release);
            });
            read_job(make(), 4096, &flag, |_| {}).unwrap_err().message()
        });
        println!(
            "cancelled stalled provider in {} ms",
            start.elapsed().as_millis()
        );
        assert_eq!(err, CANCEL);
        assert!(start.elapsed() < Duration::from_secs(3));
        assert_eq!(
            read_job(make(), 3, &AtomicBool::new(false), |_| {}).unwrap_err().message(),
            BAD
        );
        assert!(start.elapsed() < Duration::from_secs(5))
    }
    #[test]
    fn offline_picker_keeps_pins_but_never_invents_latest() {
        for k in [Z1, Z2, Tg] {
            let mut s = Status::default();
            s.found(k, &Err("offline".into()));
            assert!(!s.available() && s.latest.is_none() && s.error.is_some());
            assert!(s.versions.iter().any(|r| r.bundled()));
            assert_eq!(
                s.versions.len(),
                pins().iter().filter(|r| r.kind == k).count()
            );
            assert!(
                s.versions
                    .windows(2)
                    .all(|p| newer(&p[0].version, &p[1].version))
            );
        }
    }
    #[test]
    fn public_channel_matches_only_verified_rust_packages() {
        let row=|tag:&str,name:&str|serde_json::json!({"draft":false,"prerelease":true,"tag_name":tag,
            "assets":[{"state":"uploaded","size":345,"name":name,"digest":format!("sha256:{}","ab".repeat(32)),
            "browser_download_url":format!("https://github.com/{APP_REPO}/releases/download/{tag}/{name}")}]});
        let good=row("v1.2.1.417rust","Nespamfix-1.2.1.417rust-win-x64.zip");
        let mut bad=good.clone();
        bad["assets"][0]["browser_download_url"]=serde_json::json!("https://example.invalid/other");
        let mut draft=good.clone(); draft["draft"]=serde_json::json!(true);
        let mut unsigned=good.clone(); unsigned["assets"][0]["digest"]=serde_json::Value::Null;
        let mut stable=row("v1.2.1.999","Nespamfix-1.2.1.999-win-x64.zip");
        stable["prerelease"]=serde_json::json!(false);
        for b in [bad,draft,unsigned,stable,row("v1.2.1.417rust","Nespamfix-1.2.1.416rust-win-x64.zip")] {
            assert!(parse_for(APP_REPO,serde_json::json!([b]).to_string().as_bytes(),true).unwrap().is_empty());
        }
        let bytes=serde_json::json!([good]).to_string();
        let list=parse_for(APP_REPO,bytes.as_bytes(),true).unwrap();
        assert_eq!(list.len(),1);
        assert_eq!(list[0].version,"1.2.1.417");
        assert!(parse_for(APP_REPO,bytes.as_bytes(),false).unwrap().is_empty());
    }
    #[test]
    fn app_update_requires_same_newest_release_before_staging() {
        let digest = "ab".repeat(32);
        let release = |n: u16| {
            build(
                APP_REPO,
                &format!("rust-v0.2.0.{n}"),
                &format!("Nespamfix-RustLab-0.2.0.{n}-win-x64.zip"),
                &digest,
                200,
                "2026-12-29",
            )
            .unwrap()
        };
        let wanted = release(407);
        confirm_app_release(&wanted, std::slice::from_ref(&wanted)).unwrap();
        assert!(confirm_app_release(&wanted, &[]).is_err());
        assert!(confirm_app_release(&wanted, &[release(408), wanted.clone()]).is_err());
        for i in 0..4 {
            let mut r = wanted.clone();
            match i {
                0 => r.digest = "01".repeat(32),
                1 => r.size += 1,
                2 => r.name.push_str(".old"),
                _ => r.tag = "v0.2.0.407".to_owned(),
            }
            assert!(confirm_app_release(&wanted, &[r]).is_err());
        }
    }
    #[test]
    fn version_and_asset_rules() {
        assert!(newer("1.10.1", "1.9.9"));
        assert!(!newer("1.1.0", "1.1"));
        for bad in ["v2.8", "beta", "1.0-rc", "1.2.3.4.5", "2.03.1", "1/2", ".."] {
            assert!(numbers(bad).is_none())
        }
        let hash = "a".repeat(64);
        assert!(
            build(
                APP_REPO,
                "v1.2.1.403",
                "Nespamfix-1.2.1.403-win-x64.zip",
                &hash,
                4,
                ""
            )
            .is_none()
        );
        assert!(
            build(
                APP_REPO,
                "rust-v0.2.0.407",
                "Nespamfix-RustLab-0.2.0.407-win-x64-20261229-080826669.zip",
                &hash,
                4,
                ""
            )
            .is_some()
        );
        assert!(
            build(
                TG_REPO,
                "v1.1.0",
                "TgWsProxy_windows_arm64.exe",
                &hash,
                10,
                ""
            )
            .is_none()
        );
        for k in [Z1, Z2, Tg] {
            assert!(pin(k, k.bundled()).unwrap().bundled());
        }
        assert_eq!(pin(Tg, Tg.bundled()).unwrap().digest, assets::TG);
    }
    #[test]
    fn reject_unsafe_names_and_unverified_releases() {
        for n in [
            "../exe",
            "/bad",
            "bad\\back",
            "./bin",
            ".. /x",
            "NUL",
            "bin/aux.dll",
            "bin/zero:alt",
            "C:/win",
            "dev/COM1.txt",
            "f.",
        ] {
            assert!(normalized(n).is_err(), "{n}")
        }
        let release = pin(Z1, "1.10.4").unwrap();
        let mut row = serde_json::json!([{"tag_name":release.tag,"prerelease":false,"draft":false,"assets":[{
            "name":release.name,"size":release.size,"digest":format!("sha256:{}",release.digest),
            "browser_download_url":release.url(),"state":"uploaded"}]}]);
        let run = |obj: &serde_json::Value| parse(Z_REPO, obj.to_string().as_bytes());
        assert_eq!(run(&row).unwrap().len(), 1);
        row[0]["draft"] = true.into();
        assert!(run(&row).unwrap().is_empty());
        row[0]["draft"] = false.into();
        row[0]["assets"][0]["digest"] = format!("sha256:{}", "1".repeat(64)).into();
        assert!(run(&row).is_err());
        row[0]["assets"][0]["browser_download_url"] = "https://example.org/a.zip".into();
        assert!(run(&row).unwrap().is_empty());
        assert!(unpack(b"not zip", 100, |_, _| Ok(())).is_err());
    }
    #[test]
    #[ignore = "requires isolated package and public GitHub access in test VM"]
    fn vm_roundtrip() {
        assert!(isolated_guest());
        let root = assets::base().unwrap();
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngine")
        );
        let report = scan();
        for kind in KINDS {
            let s = &report[kind as usize];
            println!(
                "{} installed={:?} latest={:?} versions={} error={:?}",
                kind.name(),
                s.installed,
                s.latest.as_ref().map(|r| &r.version),
                s.versions.len(),
                s.error
            );
            assert_eq!(s.installed.as_deref(), Some(kind.bundled()));
            assert!(s.error.is_none());
        }
        let run = |k: Kind, v: &str, pin: bool| {
            let release = report[k as usize]
                .versions
                .iter()
                .find(|r| r.version == v)
                .expect("live release")
                .clone();
            let job = Job { release, pin };
            install(&job, &AtomicBool::new(true), |_| {}).expect_err("cancel");
            install(&job, &AtomicBool::new(false), |_| {}).unwrap();
            initialize();
            assert_eq!(installed(k).unwrap(), v);
            assert_eq!(is_pinned(k), pin);
            println!("{} verified {} pinned={pin}", k.name(), v);
        };
        run(Z1, "1.10.3", true);
        let old = zapret::verify(false).unwrap();
        let old_state = fs::read(state_file(&versions_dir(false).unwrap(), Z1)).unwrap();
        assert!(catalog(pin(Z1, "1.10.3").unwrap(), b"invalid", &old, false).is_err());
        let mut wrong = pin(Z1, "1.10.3").unwrap().clone();
        wrong.digest = "0".repeat(64);
        assert!(checked_file(&old.join("package.zip"), &wrong).is_err());
        assert_eq!(
            old_state,
            fs::read(state_file(&versions_dir(false).unwrap(), Z1)).unwrap()
        );
        println!("Rejected corrupted archive, previous activation intact");
        unpin(Z1).unwrap();
        assert!(!is_pinned(Z1));
        run(Z1, "1.10.4", false);
        assert!(!old.exists(), "verified old stage should retire");
        let mut offline = Status::default();
        offline.found(Z1, &Err("offline".into()));
        let older = offline
            .versions
            .iter()
            .find(|r| r.version == "1.10.3")
            .unwrap();
        assert!(cached(older).is_ok());
        let next = zapret::verify(false).unwrap();
        fs::write(next.join("owner-file.txt"), b"keep").unwrap();
        run(Z1, "1.10.3", true);
        assert_eq!(fs::read(next.join("owner-file.txt")).unwrap(), b"keep");
        run(Z1, "1.10.4", false);
        println!(
            "Offline cache, clean stage retirement and preservation of foreign files verified"
        );
        run(Z2, "2.0.0", false);
        assert_eq!(zapret::modes::video(true), 31);
        for v2 in [false, true] {
            let expected: zapret::Catalog = serde_json::from_slice(if v2 {
                include_bytes!("../data/zapret2.json").as_slice()
            } else {
                include_bytes!("../data/zapret1.json").as_slice()
            })
            .unwrap();
            assert_eq!(zapret::names(v2).count(), expected.strategies.len());
            for (name, tokens) in expected.strategies {
                let mut c =
                    zapret::Choice::from(&serde_json::json!({"zapretGeneration":if v2{2}else{1}}));
                c.name = name.clone();
                assert_eq!(
                    zapret::stock_digest(v2, &name).unwrap(),
                    expected.hashes[&name]
                );
                assert_eq!(
                    zapret::strategy_text(&c)
                        .unwrap()
                        .lines()
                        .map(|x| x.trim_matches('"').to_owned())
                        .collect::<Vec<_>>(),
                    tokens
                );
            }
        }
        println!("46 strategies matched original catalogues");
        let profile = tg_exe().unwrap().parent().unwrap().join("TgWsProxy_data");
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("config.json"), b"{\"port\":51443}").unwrap();
        run(Tg, "1.11.4", false);
        let mut saved = saved_components();
        saved[0] = Some(Saved {
            version: "1.10.3".into(),
            pinned: true,
        });
        run(Tg, "1.12.0", false);
        let current = saved_components();
        assert_ne!(saved, current);
        let aborted = with_components(&saved, || Err("simulated write error".into()));
        assert_eq!(aborted, Err("simulated write error".into()));
        assert_eq!(saved_components(), current);
        with_components(&saved, || Ok(())).unwrap();
        assert_eq!(saved_components(), saved);
        with_components(&current, || Ok(())).unwrap();
        assert_eq!(saved_components(), current);
        println!(
            "Component restore verified, including automatic rollback after simulated profile write error"
        );
        assert_eq!(
            fs::read(profile.join("config.json")).unwrap(),
            b"{\"port\":51443}"
        );
        println!("TgWsProxy configuration preserved");
        let bytes = fs::read(root.join("previous.zip")).unwrap();
        let mut historical = build(
            APP_REPO,
            "rust-v0.2.0.405",
            "Nespamfix-RustLab-0.2.0.405-win-x64.zip",
            "8a9b7ee760ec67cef8305d1ea267fa949f08e73c74adae299f746a5779198b46",
            bytes.len() as u64,
            "",
        )
        .unwrap();
        assert_eq!(
            stage_client(&root, &historical, &bytes, &AtomicBool::new(true))
                .err()
                .as_deref(),
            Some(CANCEL)
        );
        let target = stage_client(&root, &historical, &bytes, &AtomicBool::new(false)).unwrap();
        target.checked().unwrap();
        historical.version = "0.2.0.407".into();
        assert!(stage_client(&root, &historical, &bytes, &AtomicBool::new(false)).is_err());
        println!("Client ZIP verified without launching. Wrong version rejected");
    }
}

/// Reinstall the active branch and/or Telegram in one transaction. Both the
/// new packages and rollback bytes must be available before anything changes.
pub fn install_group(
    releases: &[Release],
    preserve: bool,
    stop: &AtomicBool,
    mut notify: impl FnMut(Progress),
    running: Option<services::Request>,
    before: impl FnOnce() -> Res<()>,
) -> Res<()> {
    if releases.is_empty() || releases.len() > 2 {
        return Err(BAD.into());
    }
    let current = saved_components();
    let mut plans = vec![];
    let mut zap = None;
    let mut tg = false;
    for r in releases {
        match r.kind {
            Z1 | Z2 if zap.is_none() => zap = Some(r.kind == Z2),
            Tg if !tg => tg = true,
            _ => return Err(BAD.into()),
        }
        let idx = COMPONENTS.iter().position(|k| *k == r.kind).ok_or(BAD)?;
        let old = current[idx]
            .as_ref()
            .ok_or_else(|| format!("Сначала восстановите {} отдельно", r.kind.name()))?;
        if old.pinned || newer(&old.version, &r.version) {
            return Err(
                "Для закреплённой версии или отката используйте выбор версий компонента.".into(),
            );
        }
        let prior = LocalRelease::prepare(r.kind, old)?;
        let bytes = load_release(r, stop, &mut notify)?;
        plans.push((
            prior,
            LocalRelease {
                release: r.clone(),
                bytes,
                pin: false,
            },
        ));
    }
    let clear = if let Some(v2) = zap.filter(|_| !preserve) {
        let root = store::root();
        let path = root.join(zapret::personal_name(v2));
        if path.try_exists().map_err(|_| IO)? {
            let _ = zapret::personal(&root, v2)?;
            Some((path.clone(), fs::read(path).map_err(|_| IO)?))
        } else {
            None
        }
    } else {
        None
    };
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    notify("Сохраняю копию перед обновлением…".into());
    before()?;
    if current != saved_components() {
        return Err("Состояние компонентов изменилось. Проверьте версии повторно.".into());
    }
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    if let Some(request) = running {
        return request.commit(&plans, &clear, stop, &mut notify);
    }
    notify(Progress::Applying);
    if stop.load(Ordering::Acquire) {
        return Err(CANCEL.into());
    }
    activate_group(plans, || {
        if let Some((path, prior)) = clear {
            assets::ordinary(&path, false)?;
            if fs::read(&path).map_err(|_| IO)? != prior {
                return Err("Списки изменились. Обновление отменено.".into());
            }
            store::save(
                &path,
                &serde_json::to_vec(&zapret::UserLists::default()).map_err(|_| IO)?,
            )?;
        }
        Ok(())
    })
}
