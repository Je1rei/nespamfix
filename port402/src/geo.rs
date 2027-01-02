//! Optional HAPP geography files. URLs stay in the encrypted profile and
//! curl's stdin. The cache key includes both source URLs and the core path.
use crate::vpn::Routing;
use std::{
    fs,
    io::Write,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
const ERROR: &str = "Не удалось подготовить геобазы подписки";
const LIMIT: u64 = 64 * 1024 * 1024;
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub fn link(text: &str) -> Option<String> {
    if text.len() > 8192
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '\\'))
    {
        return None;
    }
    let u = url::Url::parse(text.trim()).ok()?;
    (u.scheme() == "https"
        && u.host().is_some()
        && u.username().is_empty()
        && u.password().is_none())
    .then(|| u.to_string())
}
fn fetch(url: &str, dest: &Path) -> Result<(), String> {
    let url = link(url).ok_or(ERROR)?;
    let file = fs::File::create_new(dest).map_err(|_| ERROR)?;
    let mut curl = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(ERROR)?).join("System32/curl.exe"),
    )
    .args([
        "-q",
        "--silent",
        "--fail",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--max-redirs",
        "3",
        "--max-time",
        "45",
        "--max-filesize",
        "67108864",
        "--config",
        "-",
    ])
    .creation_flags(0x08000000)
    .stdin(Stdio::piped())
    .stderr(Stdio::null())
    .stdout(file)
    .spawn()
    .map_err(|_| ERROR)?;
    let sent = writeln!(curl.stdin.take().ok_or(ERROR)?, "url = \"{url}\"").is_ok();
    if curl.wait().map_err(|_| ERROR)?.success() && sent && valid(dest) {
        Ok(())
    } else {
        Err(ERROR.into())
    }
}
fn valid(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && (1..=LIMIT).contains(&m.len()))
}
#[cfg(test)]
pub fn prepare(routing: Option<&Routing>) -> Result<PathBuf, String> {
    let bundled = std::env::current_exe()
        .map_err(|_| ERROR)?
        .with_file_name("Vpn")
        .join("Xray");
    prepare_for(routing, &bundled)
}
pub fn prepare_for(routing: Option<&Routing>, bundled: &Path) -> Result<PathBuf, String> {
    let Some(r) = routing.filter(|r| r.geoip.is_some() || r.geosite.is_some()) else {
        return Ok(bundled.to_path_buf());
    };
    let _job = LOCK.lock().map_err(|_| ERROR)?;
    cache(r, bundled, &crate::store::root().join("Vpn/geo"))
}
fn cache(r: &Routing, bundled: &Path, base: &Path) -> Result<PathBuf, String> {
    let data = format!(
        "{}\n{}\n{}",
        bundled.display(),
        r.geoip.as_deref().unwrap_or_default(),
        r.geosite.as_deref().unwrap_or_default()
    );
    let mut digest = [0u8; 32];
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            data.len() as u32,
            digest.as_mut_ptr(),
            32,
        )
    };
    if status != 0 {
        return Err(ERROR.into());
    }
    let key: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let dir = base.join(key);
    fs::create_dir_all(&dir).map_err(|_| ERROR)?;
    for (name, url) in [("geoip.dat", &r.geoip), ("geosite.dat", &r.geosite)] {
        let path = dir.join(name);
        let temp = dir.join(format!("{name}.{}.tmp", std::process::id()));
        let cached = valid(&path);
        if cached
            && path
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age < Duration::from_secs(604800))
        {
            continue;
        }
        let result = if let Some(source) = url {
            fetch(source, &temp)
        } else {
            fs::copy(bundled.join(name), &temp)
                .map(|_| ())
                .map_err(|_| ERROR.into())
        }
        .and_then(|_| fs::rename(&temp, &path).map_err(|_| ERROR.into()));
        if let Err(e) = result {
            let _ = fs::remove_file(&temp);
            if !cached {
                return Err(format!("{e} ({name})"));
            }
        }
    }
    Ok(dir)
}
#[cfg(test)]
mod tests {
    #[test]
    fn subscription_geo_urls_and_bundled_fallback() {
        assert!(super::link("http://example.org/geoip.dat").is_none());
        assert!(super::link("https://a.example/abc\nxyz").is_none());
        let r = crate::vpn::parse_routing(
            r#"{"Geoipurl":"https://example.test/a","Geositeurl":"file:///x"}"#,
        )
        .unwrap()
        .unwrap();
        assert_eq!(r.geoip.as_deref(), Some("https://example.test/a"));
        assert_eq!(r.geosite, None);
        let bundled = super::prepare(None).unwrap();
        assert!(super::valid(&bundled.join("geosite.dat")));
        assert!(super::valid(&bundled.join("geoip.dat")));
    }
}
