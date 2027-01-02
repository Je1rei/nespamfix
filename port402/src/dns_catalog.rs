//! Same signed envelope and pinned SPKI as WPF DnsCatalogService. A network
//! response is never interpreted as a server list before CNG verifies it.
use super::{Preset, Res, assets, store, system};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock, RwLock},
    time::Duration,
};
use windows_sys::Win32::Security::Cryptography::*;
const KEY: &str = "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE7Svi6r+f641Vxy90bbwg5+lseukwB0SmFXJ21UOFT0lhyc+3NaWXn6GBRYOLYe+Sq/XstSAxA0wYkeCYe3YMTQ==";
const BUILTIN: &[u8] = include_bytes!("../data/dns-presets-wpf403.json");
const FEEDS: [&str; 2] = [
    "https://cdn.jsdelivr.net/gh/Je1rei/nespamfix@main/dns-presets.json",
    "https://raw.githubusercontent.com/Je1rei/nespamfix/main/dns-presets.json",
];
const BAD: &str = "Неверный формат или подпись каталога DNS";
#[derive(Deserialize)]
struct Envelope {
    payload: String,
    signature: String,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    schema_version: u32,
    revision: u32,
    presets: Vec<Preset>,
}
// Convert the two DER INTEGERs returned by .NET's Rfc3279DerSequence
// to the fixed-width byte order accepted by BCryptVerifySignature.
fn wire_signature(bytes: &[u8]) -> Option<[u8; 64]> {
    if !(8..=72).contains(&bytes.len()) || bytes[0] != 0x30 || bytes[1] as usize != bytes.len() - 2
    {
        return None;
    }
    let mut sig = [0u8; 64];
    let mut input = &bytes[2..];
    for slot in sig.chunks_exact_mut(32) {
        let [2, len, tail @ ..] = input else {
            return None;
        };
        let (part, rest) = tail.split_at_checked(*len as usize)?;
        input = rest;
        let part = match part {
            [0, next, ..] if next & 0x80 != 0 => &part[1..],
            [first, ..] if (1..=0x7f).contains(first) => part,
            _ => return None,
        };
        if part.len() > 32 {
            return None;
        }
        slot[32 - part.len()..].copy_from_slice(part);
    }
    input.is_empty().then_some(sig)
}
fn verify(data: &[u8], sig: &[u8; 64]) -> bool {
    let Ok(key) = STANDARD.decode(KEY) else {
        return false;
    };
    if key.len() != 91 || key[26] != 4 {
        return false;
    }
    let mut blob = [0u8; 72];
    blob[..4].copy_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob[4..8].copy_from_slice(&32u32.to_le_bytes());
    blob[8..].copy_from_slice(&key[27..]);
    let hash = Sha256::digest(data);
    let mut provider = null_mut();
    let mut public = null_mut();
    // SAFETY: all buffers and handles remain live until the synchronous calls
    // finish. No handle is shared, and every acquired handle is released here.
    unsafe {
        if BCryptOpenAlgorithmProvider(&mut provider, BCRYPT_ECDSA_P256_ALGORITHM, null(), 0) != 0 {
            return false;
        }
        let mut ok = false;
        if BCryptImportKeyPair(
            provider,
            null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut public,
            blob.as_ptr(),
            blob.len() as _,
            0,
        ) == 0
        {
            ok = BCryptVerifySignature(public, null(), hash.as_ptr(), 32, sig.as_ptr(), 64, 0) == 0;
            BCryptDestroyKey(public);
        }
        BCryptCloseAlgorithmProvider(provider, 0);
        ok
    }
}
fn decode(bytes: &[u8]) -> Res<List> {
    if bytes.is_empty() || bytes.len() > 131072 {
        return Err(BAD.into());
    }
    let env: Envelope = serde_json::from_slice(bytes).map_err(|_| BAD)?;
    let data = STANDARD.decode(env.payload).map_err(|_| BAD)?;
    let signature = STANDARD.decode(env.signature).map_err(|_| BAD)?;
    if data.len() > 65536 || !verify(&data, &wire_signature(&signature).ok_or(BAD)?) {
        return Err(BAD.into());
    }
    let mut list: List = serde_json::from_slice(&data).map_err(|_| BAD)?;
    if list.schema_version != 1 || list.revision == 0 || !(1..=40).contains(&list.presets.len()) {
        return Err(BAD.into());
    }
    let mut names = std::collections::HashSet::new();
    for p in &mut list.presets {
        if !names.insert(p.name.to_lowercase()) {
            return Err(BAD.into());
        }
        p.tags.retain(|t| {
            matches!(
                t.as_str(),
                "ai" | "family" | "adblock" | "fast" | "private" | "doh" | "unstable"
            )
        });
        p.validate()?;
    }
    Ok(list)
}
fn path() -> PathBuf {
    store::root().join("dns-presets.signed.json")
}
fn cached() -> Option<List> {
    use std::io::Read;
    let file = path();
    assets::ordinary(&file, false).ok()?;
    let mut bytes = Vec::new();
    std::fs::File::open(file)
        .ok()?
        .take(131073)
        .read_to_end(&mut bytes)
        .ok()?;
    decode(&bytes).ok()
}
fn current() -> &'static RwLock<List> {
    static ALL: OnceLock<RwLock<List>> = OnceLock::new();
    ALL.get_or_init(|| {
        let embedded = decode(BUILTIN).unwrap_or_else(|_| List {
            schema_version: 1,
            revision: 0,
            presets: vec![],
        });
        RwLock::new(
            cached()
                .filter(|v| v.revision >= embedded.revision)
                .unwrap_or(embedded),
        )
    })
}
pub fn items() -> Vec<Preset> {
    current()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .presets
        .clone()
}
pub fn revision() -> u32 {
    current().read().unwrap_or_else(|e| e.into_inner()).revision
}
pub fn due() -> bool {
    std::fs::metadata(path())
        .and_then(|v| v.modified())
        .ok()
        .and_then(|v| v.elapsed().ok())
        .is_none_or(|d| d >= Duration::from_secs(86400))
        || cached().is_none()
}
fn download(url: &str) -> Res<Vec<u8>> {
    let fail = "Каталог DNS недоступен. Сохранён прежний список";
    let out = system("curl.exe")?
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--max-filesize",
            "131072",
            "--connect-timeout",
            "4",
            "--max-time",
            "8",
            url,
        ])
        .output()
        .map_err(|_| fail)?;
    if !out.status.success() {
        return Err(fail.into());
    }
    Ok(out.stdout)
}
fn choose(current: &List, next: &List) -> Res<()> {
    if next.revision < current.revision
        || next.revision == current.revision && next.presets != current.presets
    {
        return Err("Ревизия DNS устарела или не совпадает. Сохранён прежний список".into());
    }
    Ok(())
}
pub fn refresh() -> Res<String> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.try_lock().map_err(|_| "Каталог DNS уже обновляется")?;
    let mut issue = BAD.to_owned();
    let mut best = None::<(List, Vec<u8>)>;
    for url in FEEDS {
        let bytes = match download(url) {
            Ok(b) => b,
            Err(e) => {
                issue = e;
                continue;
            }
        };
        let new = match decode(&bytes) {
            Ok(l) => l,
            Err(e) => {
                issue = e;
                continue;
            }
        };
        if let Err(e) = choose(&current().read().unwrap_or_else(|e| e.into_inner()), &new) {
            issue = e;
            continue;
        }
        if best.as_ref().is_none_or(|(v, _)| new.revision > v.revision) {
            best = Some((new, bytes))
        }
    }
    let Some((new, bytes)) = best else {
        return Err(issue);
    };
    if let Some(other) = cached() {
        choose(&other, &new)?;
    }
    store::save(&path(), &bytes)?;
    let count = new.presets.len();
    let version = new.revision;
    *current().write().unwrap_or_else(|e| e.into_inner()) = new;
    Ok(format!(
        "Подпись проверена · {count} DNS · ревизия {version}"
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authentic_wpf_and_tamper_checks() {
        let list = decode(BUILTIN).unwrap();
        assert_eq!((list.revision, list.presets.len()), (3, 16));
        assert_eq!(
            list.presets.iter().filter(|p| p.primary6.is_some()).count(),
            7
        );
        let mut old = list.clone();
        old.revision -= 1;
        assert!(choose(&list, &old).is_err());
        let mut edited = list.clone();
        edited.presets.swap(0, 1);
        assert!(choose(&list, &edited).is_err());
        for key in ["payload", "signature"] {
            let mut env: serde_json::Value = serde_json::from_slice(BUILTIN).unwrap();
            let mut b = STANDARD.decode(env[key].as_str().unwrap()).unwrap();
            let i = b.len() - 1;
            b[i] ^= 1;
            env[key] = STANDARD.encode(b).into();
            assert!(decode(&serde_json::to_vec(&env).unwrap()).is_err())
        }
        for b in [
            &[][..],
            &[48, 6, 2, 1, 1, 2, 1, 0x80],
            &[48, 6, 2, 1, 0, 2, 1, 1],
            &[48, 7, 2, 2, 0, 1, 2, 1, 1],
            &[48, 6, 2, 64, 1, 2, 1, 1],
        ] {
            assert!(wire_signature(b).is_none())
        }
    }
    #[test]
    #[ignore = "Live signed catalog in guest only"]
    fn vm_catalog() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        assert!(path().to_string_lossy().contains("Rust406UpdatesEngine"));
        std::fs::create_dir_all(store::root()).unwrap();
        let initial = revision();
        println!("{}", refresh().unwrap());
        assert!(revision() >= initial && revision() >= 3);
        assert_eq!(cached().unwrap().presets, items());
        assert!(!due());
        let authentic = std::fs::read(path()).unwrap();
        store::save(&path(), b"{}").unwrap();
        assert!(cached().is_none() && due());
        store::save(&path(), &authentic).unwrap();
    }
}
