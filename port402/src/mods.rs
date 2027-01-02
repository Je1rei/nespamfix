//! Local 402 mod folders. The editor never runs a strategy or changes Windows hosts.
#[path = "mod_package.rs"]
pub mod package;
#[path = "mod_standard.rs"]
pub mod standard;
use flate2::{Crc, read::DeflateDecoder};
use serde_json::{Value, json};
use std::{
    fs::{self, File, Metadata},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const LIMIT: usize = 8 * 1024 * 1024;
const INVALID: &str = "Недопустимое имя файла мода";
const FORMAT: &str = "Повреждённый или неподдерживаемый архив .netfix-mod";
const SIZE: &str = "Размер файла превышает 8 МБ";
const DUPLICATE: &str = "Мод с таким именем уже установлен";
type Result<T> = std::result::Result<T, String>;

struct Kind {
    folder: &'static str,
    tag: &'static str,
    payload: &'static str,
}

fn kind(id: usize) -> Result<Kind> {
    let (folder, tag, payload) = match id {
        0 => ("strategies", "strategy", "strategy.bat"),
        1 => ("lists", "list", "list.txt"),
        2 => ("hosts", "hosts", "list.txt"),
        _ => return Err("Неизвестный тип мода".into()),
    };
    Ok(Kind {
        folder,
        tag,
        payload,
    })
}

pub(crate) fn valid(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].into_iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
    });
    if device
        || stem.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.encode_utf16().count() > 180
        || name
            .chars()
            .any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c))
    {
        return Err(INVALID.into());
    }
    Ok(())
}

fn io_error(e: std::io::Error) -> String {
    format!("Ошибка доступа к файлу мода. {e}")
}

fn plain(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject NTFS junctions and all other reparse points as well as symlinks.
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink()
}

fn folder(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if !plain(&meta) || !meta.is_dir() {
        return Err(INVALID.into());
    }
    Ok(())
}

fn base(root: &Path, k: &Kind, create: bool) -> Result<PathBuf> {
    if create {
        fs::create_dir_all(root).map_err(io_error)?;
    }
    folder(root)?;
    let mut path = root.to_owned();
    for sub in ["Mods", k.folder] {
        path.push(sub);
        if create && !path.try_exists().map_err(io_error)? {
            fs::create_dir(&path).map_err(io_error)?;
        }
        folder(&path)?;
    }
    Ok(path)
}

fn bytes(path: &Path) -> Result<Vec<u8>> {
    bytes_limited(path, LIMIT)
}
fn bytes_limited(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path).map_err(io_error)?;
    if !plain(&meta) || !meta.is_file() {
        return Err(INVALID.into());
    }
    if meta.len() > limit as u64 {
        return Err(SIZE.into());
    }
    let mut data = Vec::new();
    File::open(path)
        .map_err(io_error)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)
        .map_err(io_error)?;
    if data.len() > limit {
        return Err(SIZE.into());
    }
    Ok(data)
}

fn utf8(data: &[u8]) -> Result<&str> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    if data.contains(&0) {
        return Err("Файл должен быть текстовым".into());
    }
    std::str::from_utf8(data).map_err(|_| "Сохраните файл в UTF-8".into())
}

pub fn list(root: &Path, id: usize) -> Vec<String> {
    let Ok(k) = kind(id) else { return vec![] };
    let Ok(path) = base(root, &k, false) else {
        return vec![];
    };
    let Ok(entries) = fs::read_dir(path) else {
        return vec![];
    };
    let mut names: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            valid(&name).ok()?;
            let dir = entry.path();
            folder(&dir).ok()?;
            for file in ["mod.json", k.payload] {
                let m = fs::symlink_metadata(dir.join(file)).ok()?;
                if !plain(&m) || !m.is_file() {
                    return None;
                }
            }
            Some(name)
        })
        .collect();
    names.sort_by_cached_key(|s| s.to_lowercase());
    names
}

pub fn location(root: &Path, id: usize, name: Option<&str>) -> Result<PathBuf> {
    let k = kind(id)?;
    let dir = base(root, &k, true)?;
    let Some(name) = name else {
        return Ok(dir);
    };
    valid(name)?;
    let file = dir.join(name);
    folder(&file)?;
    Ok(file)
}

pub fn read(root: &Path, id: usize, name: &str) -> Result<String> {
    valid(name)?;
    let k = kind(id)?;
    let dir = base(root, &k, false)?.join(name);
    folder(&dir)?;
    Ok(utf8(&bytes(&dir.join(k.payload))?)?.to_owned())
}

static NEXT: AtomicU64 = AtomicU64::new(0);
fn temp(parent: &Path) -> PathBuf {
    parent.join(format!(
        ".edit-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn write_new(path: &Path, content: &[u8]) -> Result<()> {
    let mut f = File::create_new(path).map_err(io_error)?;
    f.write_all(content)
        .and_then(|_| f.sync_all())
        .map_err(io_error)
}

fn install(
    root: &Path,
    k: &Kind,
    name: &str,
    data: &[u8],
    meta: Option<Value>,
    replace: bool,
) -> Result<()> {
    valid(name)?;
    if data.len() > LIMIT {
        return Err(SIZE.into());
    }
    utf8(data)?;
    let parent = base(root, k, true)?;
    let dest = parent.join(name);
    if dest.try_exists().map_err(io_error)? {
        if !replace {
            return Err(DUPLICATE.into());
        }
        folder(&dest)?;
        let target = dest.join(k.payload);
        let current = fs::symlink_metadata(&target).map_err(io_error)?;
        if !plain(&current) || !current.is_file() {
            return Err(INVALID.into());
        }
        // Replace the directory entry, never truncate a possibly hard-linked file.
        let tmp = temp(&dest);
        write_new(&tmp, data)?;
        if let Err(e) = fs::rename(&tmp, target) {
            let _ = fs::remove_file(tmp);
            return Err(io_error(e));
        }
        return Ok(());
    }
    let meta = meta.unwrap_or_else(|| {
        json!({
            "name": name, "author": "", "description": "", "version": "1.0", "type": k.tag,
            "sourceFileName": name, "requiredBuild": "",
            "targetFile": (k.tag == "list").then_some("list-general.txt")
        })
    });
    let tmp = temp(&parent);
    fs::create_dir(&tmp).map_err(io_error)?;
    let result = write_new(&tmp.join(k.payload), data)
        .and_then(|_| write_new(&tmp.join("mod.json"), meta.to_string().as_bytes()))
        .and_then(|_| fs::rename(&tmp, &dest).map_err(io_error));
    if result.is_err() {
        let _ = fs::remove_file(tmp.join(k.payload));
        let _ = fs::remove_file(tmp.join("mod.json"));
        let _ = fs::remove_dir(tmp);
    }
    result
}

pub fn metadata(root: &Path, id: usize, name: &str) -> Result<Value> {
    valid(name)?;
    let dir = base(root, &kind(id)?, false)?.join(name);
    folder(&dir)?;
    let raw = bytes(&dir.join("mod.json"))?;
    if raw.len() > 128 * 1024 {
        return Err(FORMAT.into());
    }
    let meta: Value = serde_json::from_slice(&raw).map_err(|_| FORMAT)?;
    if !meta.is_object() {
        return Err(FORMAT.into());
    }
    Ok(meta)
}
pub fn restore_file(
    root: &Path,
    id: usize,
    name: &str,
    text: &str,
    meta: Option<Value>,
) -> Result<()> {
    if meta.as_ref().is_some_and(|m| !m.is_object()) {
        return Err(FORMAT.into());
    }
    install(root, &kind(id)?, name, text.as_bytes(), meta, false)
}
#[cfg(test)]
pub fn description(root: &Path, id: usize, name: &str) -> Result<String> {
    Ok(byline(&metadata(root, id, name)?))
}
pub fn byline(meta: &Value) -> String {
    ["author", "description"]
        .iter()
        .filter_map(|k| meta[*k].as_str())
        .filter(|x| !x.is_empty())
        .map(|x| {
            x.chars()
                .filter(|c| !c.is_control())
                .take(256)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" · ")
}
pub fn create(root: &Path, id: usize, name: &str, text: &str) -> Result<()> {
    install(root, &kind(id)?, name, text.as_bytes(), None, false)
}
pub fn save(root: &Path, id: usize, name: &str, text: &str) -> Result<()> {
    install(root, &kind(id)?, name, text.as_bytes(), None, true)
}

// 402 exports exactly two entries in a seekable ZIP with no comment. Read the
// central directory rather than following archive names on disk. Reject ZIP64,
// encryption, extra entries, oversized output and invalid checksums.
fn unpack(archive: &[u8], k: &Kind) -> Option<(Value, Vec<u8>)> {
    fn word(s: &[u8], i: usize) -> Option<usize> {
        Some(u16::from_le_bytes(s.get(i..i + 2)?.try_into().ok()?) as usize)
    }
    fn dword(s: &[u8], i: usize) -> Option<usize> {
        Some(u32::from_le_bytes(s.get(i..i + 4)?.try_into().ok()?) as usize)
    }
    let end = archive.len().checked_sub(22)?;
    let footer = archive.get(end..)?;
    if footer.get(..4)? != b"PK\x05\x06" || word(footer, 10)? != 2 || word(footer, 20)? != 0 {
        return None;
    }
    let offset = dword(footer, 16)?;
    let mut table = archive.get(offset..end)?;
    let files = archive.get(..offset)?;
    let (mut meta, mut text) = (None, None);
    for _ in 0..2 {
        if table.get(..4)? != b"PK\x01\x02" || word(table, 8)? & 1 != 0 {
            return None;
        }
        let name_end = 46 + word(table, 28)?;
        let name = table.get(46..name_end)?;
        let bound = if name == b"mod.json" {
            64 * 1024
        } else if name == k.payload.as_bytes() {
            LIMIT
        } else {
            return None;
        };
        let length = dword(table, 24)?;
        if length > bound {
            return None;
        }
        let local = files.get(dword(table, 42)?..)?;
        let local_end = 30 + word(local, 26)?;
        if local.get(..4)? != b"PK\x03\x04" || local.get(30..local_end)? != name {
            return None;
        }
        let start = local_end + word(local, 28)?;
        let packed = local.get(start..start + dword(table, 20)?)?;
        let mut data = Vec::new();
        match word(table, 10)? {
            0 if length == packed.len() => data.extend_from_slice(packed),
            8 => {
                DeflateDecoder::new(packed)
                    .take(length as u64 + 1)
                    .read_to_end(&mut data)
                    .ok()?;
            }
            _ => return None,
        }
        let mut crc = Crc::new();
        crc.update(&data);
        if data.len() != length || crc.sum() as usize != dword(table, 16)? {
            return None;
        }
        if name == b"mod.json" {
            let value = package::canonical(serde_json::from_str(utf8(&data).ok()?).ok()?)?;
            if value.get("type")?.as_str()? != k.tag {
                return None;
            }
            for key in ["targetFile", "sourceFileName"] {
                if let Some(s) = value
                    .get(key)
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    valid(s).ok()?;
                }
            }
            meta = Some(value);
        } else {
            text = Some(data);
        }
        table = table.get(name_end + word(table, 30)? + word(table, 32)?..)?;
    }
    if !table.is_empty() {
        return None;
    }
    Some((meta?, text?))
}

#[cfg(test)]
fn import(root: &Path, id: usize, path: &Path) -> Result<String> {
    let candidate = package::Preview::read(id, path, false)?;
    candidate.copy_to(root)?;
    Ok(candidate.name)
}

/// Write a portable ZIP with exactly the two documented entries. File
/// names inside the container are constants, not imported paths.
pub fn export(root: &Path, id: usize, name: &str) -> Result<PathBuf> {
    valid(name)?;
    let k = kind(id)?;
    let dir = base(root, &k, false)?.join(name);
    folder(&dir)?;
    let mut body = vec![];
    let mut table = vec![];
    for file in ["mod.json", k.payload] {
        let data = bytes(&dir.join(file))?;
        let mut crc = Crc::new();
        crc.update(&data);
        let mut common = vec![];
        for field in [20u16, 0, 0, 0, 0x21] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        for field in [crc.sum(), data.len() as u32, data.len() as u32] {
            common.extend_from_slice(&field.to_le_bytes());
        }
        common.extend_from_slice(&(file.len() as u16).to_le_bytes());
        common.extend_from_slice(&[0; 2]);
        table.extend_from_slice(b"PK\x01\x02\x14\0");
        table.extend_from_slice(&common);
        table.extend_from_slice(&[0; 10]);
        table.extend_from_slice(&(body.len() as u32).to_le_bytes());
        table.extend_from_slice(file.as_bytes());
        body.extend_from_slice(b"PK\x03\x04");
        body.extend_from_slice(&common);
        body.extend_from_slice(file.as_bytes());
        body.extend_from_slice(&data);
    }
    let base = body.len() as u32;
    body.extend_from_slice(&table);
    body.extend_from_slice(b"PK\x05\x06\0\0\0\0\x02\0\x02\0");
    body.extend_from_slice(&(table.len() as u32).to_le_bytes());
    body.extend_from_slice(&base.to_le_bytes());
    body.extend_from_slice(&[0; 2]);
    if body.len() > LIMIT + 128 * 1024 || unpack(&body, &k).is_none() {
        return Err(FORMAT.into());
    }
    let out = root.join("Exports");
    if !out.exists() {
        fs::create_dir(&out).map_err(io_error)?
    }
    folder(&out)?;
    for i in 0..1000 {
        let suffix = if i == 0 {
            String::new()
        } else {
            format!(" ({i})")
        };
        let path = out.join(format!("{name}{suffix}.netfix-mod"));
        if !path.try_exists().map_err(io_error)? {
            write_new(&path, &body)?;
            return Ok(path);
        }
    }
    Err(DUPLICATE.into())
}
pub fn archive(root: &Path, id: usize, name: &str) -> Result<()> {
    valid(name)?;
    let k = kind(id)?;
    let source = base(root, &k, false)?.join(name);
    folder(&source)?;
    let trash = root.join("Archive");
    if !trash.exists() {
        fs::create_dir(&trash).map_err(io_error)?
    }
    folder(&trash)?;
    for i in 0..1000 {
        let path = trash.join(format!("{}-{i}-{name}", k.folder));
        if !path.try_exists().map_err(io_error)? {
            return fs::rename(&source, path).map_err(io_error);
        }
    }
    Err(DUPLICATE.into())
}
#[cfg(test)]
mod tests {
    #[test]
    fn exported_mod_reimports_and_archives() {
        let root = std::env::temp_dir().join(format!("export404-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for (i, name) in ["тест.bat", "sites", "custom.hosts"].iter().enumerate() {
            super::save(&root, i, name, "hello").unwrap();
            let zip = super::export(&root, i, name).unwrap();
            super::archive(&root, i, name).unwrap();
            assert!(super::list(&root, i).is_empty());
            assert_eq!(super::import(&root, i, &zip).unwrap(), *name);
            assert_eq!(super::read(&root, i, name).unwrap(), "hello")
        }
        std::fs::remove_dir_all(root).unwrap()
    }

    use super::*;

    #[test]
    fn rejects_path_components_and_devices() {
        for bad in [
            "..",
            ".",
            "a/b",
            r"a\b",
            "C:temp",
            "a.txt:stream",
            "NUL.txt",
            "com1",
            "x.",
        ] {
            assert!(valid(bad).is_err());
        }
        assert!(kind(3).is_err());
        assert!(unpack(b"PK\x03\x04", &kind(1).unwrap()).is_none());
    }

    #[test]
    fn edits_are_scoped_by_kind() {
        let root = temp(&std::env::temp_dir());
        fs::create_dir(&root).unwrap();
        for id in 0..3 {
            save(&root, id, "Мой мод", "первый").unwrap();
            save(&root, id, "Мой мод", &id.to_string()).unwrap();
            assert_eq!(list(&root, id), ["Мой мод"]);
        }
        for id in 0..3 {
            assert_eq!(read(&root, id, "Мой мод").unwrap(), id.to_string());
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn importing_does_not_replace_edits_or_touch_source() {
        let root = temp(&std::env::temp_dir());
        fs::create_dir(&root).unwrap();
        let file = root.join("domains.txt");
        fs::write(&file, b"\xef\xbb\xbfexample.org").unwrap();
        assert!(import(&root, 0, &file).is_err());
        let name = import(&root, 1, &file).unwrap();
        assert_eq!(read(&root, 1, &name).unwrap(), "example.org");
        save(&root, 1, &name, "example.net").unwrap();
        assert!(import(&root, 1, &file).is_err());
        assert_eq!(read(&root, 1, &name).unwrap(), "example.net");
        assert_eq!(bytes(&file).unwrap(), b"\xef\xbb\xbfexample.org");
        fs::remove_dir_all(&root).unwrap();
    }
}
