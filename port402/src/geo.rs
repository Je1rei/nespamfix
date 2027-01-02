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
fn cache_key(r: &Routing, bundled: &Path) -> String {
    let data = format!(
        "{}\n{}\n{}",
        bundled.display(),
        r.geoip.as_deref().unwrap_or_default(),
        r.geosite.as_deref().unwrap_or_default()
    );
    crate::classic::sha(data.as_bytes())
}

// Match Classic's VpnGeoAssets key exactly. Never guess by filename, newest
// folder, or URL host: rules from another subscription can change routing.
fn classic_dirs(r: &Routing, app: &Path, vpn: &Path) -> Vec<PathBuf> {
    let geo = vpn.join("geo");
    if [vpn, &geo]
        .iter()
        .any(|p| crate::assets::ordinary(p, true).is_err())
    {
        return vec![];
    }
    let cores = vpn.join("cores");
    let mut candidates = vec![app.join(r"Vpn\Xray")];
    if crate::assets::ordinary(&cores, true).is_ok() {
        for item in fs::read_dir(&cores)
            .into_iter()
            .flatten()
            .flatten()
            .take(128)
        {
            let name = item.file_name();
            if name
                .to_str()
                .is_some_and(|s| s.split('.').all(|v| v.parse::<u32>().is_ok()))
            {
                candidates.push(item.path());
            }
        }
    }
    candidates
        .into_iter()
        .map(|p| geo.join(cache_key(r, &p)))
        .filter(|p| crate::assets::ordinary(p, true).is_ok())
        .collect()
}
fn seed(dirs: &[PathBuf], name: &str, path: &Path, temp: &Path) {
    use std::io::Read;
    let Some((modified, source)) = dirs
        .iter()
        .filter_map(|dir| {
            let p = dir.join(name);
            if !valid(&p) || crate::assets::ordinary(&p, false).is_err() {
                return None;
            }
            Some((p.metadata().ok()?.modified().ok()?, p))
        })
        .max_by_key(|x| x.0)
    else {
        return;
    };
    if valid(path)
        && path
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t >= modified)
    {
        return;
    }
    let Ok(input) = fs::File::open(source) else {
        return;
    };
    let Ok(mut file) = fs::File::create_new(temp) else {
        return;
    };
    let written = std::io::copy(&mut input.take(LIMIT + 1), &mut file);
    let ok = written.is_ok_and(|n| (1..=LIMIT).contains(&n)) && file.set_modified(modified).is_ok();
    drop(file);
    if !ok || fs::rename(temp, path).is_err() {
        let _ = fs::remove_file(temp);
    }
}
fn cache(r: &Routing, bundled: &Path, base: &Path) -> Result<PathBuf, String> {
    let dir = base.join(cache_key(r, bundled).to_ascii_lowercase());
    fs::create_dir_all(&dir).map_err(|_| ERROR)?;
    let sources = crate::classic::launcher_dir()
        .zip(std::env::var_os("APPDATA"))
        .map(|(app, root)| classic_dirs(r, app, &PathBuf::from(root).join(r"Nespamfix\Vpn")))
        .unwrap_or_default();
    for (name, url) in [("geoip.dat", &r.geoip), ("geosite.dat", &r.geosite)] {
        let path = dir.join(name);
        let temp = dir.join(format!("{name}.{}.tmp", std::process::id()));
        if url.is_some() {
            seed(&sources, name, &path, &temp);
        }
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
pub(crate) fn vm_fixture(r: &mut Routing) {
    let exe = std::env::current_exe().unwrap();
    let scratch = exe.with_file_name("Scratch409");
    assert_eq!(PathBuf::from(std::env::var_os("APPDATA").unwrap()), scratch);
    let launcher = scratch.join("Classic");
    r.geoip = Some("https://offline.invalid/ip.dat".into());
    r.geosite = Some("https://offline.invalid/site.dat".into());
    let dir = scratch.join(r"Nespamfix\Vpn\geo").join(cache_key(r, &launcher.join(r"Vpn\Xray")));
    assert!(!dir.exists());
    fs::create_dir_all(&dir).unwrap();
    for file in ["geoip.dat", "geosite.dat"] {
        fs::copy(exe.with_file_name("Vpn").join("Xray").join(file), dir.join(file)).unwrap();
    }
    crate::classic::vm_profile(&exe);
    crate::classic::TEST_LAUNCHER.set(launcher).unwrap();
    println!("Classic offline fixture ready");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_classic_geo_assets_seed_the_cache() {
        let root = std::env::temp_dir().join(format!("geo409-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let mut r = crate::vpn::parse_routing(
            r#"{"Geoipurl":"https://one.invalid/ip","Geositeurl":"https://two.invalid/site"}"#,
        ).unwrap().unwrap();
        let app = Path::new(r"C:\Program Files\Nespamfix");
        let key = cache_key(&r, &app.join(r"Vpn\Xray"));
        assert_eq!(key, "FBD800FE732B6DED8EA3D098445C966849AA239DAEE70F653E868A76FCAECA4F");
        let from = root.join("geo").join(key);
        fs::create_dir_all(&from).unwrap();
        let file = from.join("geoip.dat");
        fs::write(&file, b"Classic").unwrap();
        let sources = classic_dirs(&r, app, &root);
        assert_eq!(sources, [from]);
        let out = root.join("geoip.dat");
        let tmp = root.join("ip.tmp");
        seed(&sources, "geoip.dat", &out, &tmp);
        assert_eq!(fs::read(&out).unwrap(), b"Classic");
        assert_eq!(file.metadata().unwrap().modified().unwrap(), out.metadata().unwrap().modified().unwrap());
        fs::write(&out, b"Rust").unwrap();
        seed(&sources, "geoip.dat", &out, &tmp);
        assert_eq!(fs::read(&out).unwrap(), b"Rust");
        assert!(!tmp.exists());
        r.geosite = None;
        assert!(classic_dirs(&r, app, &root).is_empty());
        fs::remove_dir_all(root).unwrap();
    }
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
