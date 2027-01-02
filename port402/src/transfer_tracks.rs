//! Preserve WPF's optional user levels as opaque data. No player, installer,
//! extractor or shell sees the original filenames. Backups point at immutable
//! profile-local objects, so restoring one can also undo a level import.
use super::{BAD, Files, LARGE, LIMIT, Res, assets, store, updates};
use crate::updates::sha as digest;
use serde_json::Value;
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};
pub(in crate::profile) const KEY: &str = "legacyTracksId";
const BROKEN: &str =
    "Не удалось проверить сохранённые треки. Восстановите их из исходного .netfix.";
const CHUNK: usize = 4 * 1024 * 1024;
const MAX: u64 = LIMIT + 512 * 1024;
pub(super) fn level(path: &str) -> bool {
    path.starts_with("appdata/levels/") || path.starts_with("appdata/osu_levels/")
}
pub(super) fn supported(path: &str, bytes: &[u8]) -> bool {
    if !level(path) || bytes.starts_with(b"MZ") || bytes.starts_with(b"\x7fELF") {
        return false;
    }
    let Some((_, ext)) = path.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "json"
            | "txt"
            | "osu"
            | "osb"
            | "mp3"
            | "ogg"
            | "opus"
            | "wav"
            | "flac"
            | "m4a"
            | "aac"
            | "jpg"
            | "jpeg"
            | "bmp"
            | "png"
            | "webp"
            | "gif"
            | "mp4"
            | "webm"
            | "avi"
    )
}
fn pack(files: &Files) -> Res<Vec<u8>> {
    if files.is_empty()
        || files.len() > 2000
        || files.values().map(Vec::len).sum::<usize>() as u64 > LIMIT
    {
        return Err(LARGE.into());
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in files {
        if !supported(name, data) {
            return Err(BAD.into());
        }
        zip.start_file(name.as_str(), opt).map_err(|_| BAD)?;
        zip.write_all(data).map_err(|_| BAD)?;
    }
    let bytes = zip.finish().map_err(|_| BAD)?.into_inner();
    if bytes.len() as u64 > LIMIT {
        return Err(LARGE.into());
    }
    Ok(bytes)
}
fn unpack(data: &[u8]) -> Res<Files> {
    let mut result = Files::new();
    updates::unpack(data, LIMIT, |name, item| {
        if !supported(name, item) {
            return Err(BAD.into());
        }
        result.insert(name.to_owned(), item.to_vec());
        Ok(())
    })?;
    if result.is_empty() {
        return Err(BROKEN.into());
    }
    Ok(result)
}
fn seal(bytes: &[u8]) -> Res<Vec<u8>> {
    let mut out = b"NFT1".to_vec();
    for piece in bytes.chunks(CHUNK) {
        let blob = store::dpapi(piece, true)?;
        out.extend_from_slice(&(blob.len() as u32).to_le_bytes());
        out.extend_from_slice(&blob);
    }
    if out.len() as u64 > MAX {
        return Err(LARGE.into());
    }
    Ok(out)
}
fn open(bytes: &[u8]) -> Res<Vec<u8>> {
    let mut rest = bytes.strip_prefix(b"NFT1").ok_or(BROKEN)?;
    let mut out = vec![];
    while !rest.is_empty() {
        let (size, tail) = rest.split_at_checked(4).ok_or(BROKEN)?;
        let size = u32::from_le_bytes(size.try_into().map_err(|_| BROKEN)?) as usize;
        if size == 0 || size > CHUNK + 65536 {
            return Err(BROKEN.into());
        }
        let (piece, tail) = tail.split_at_checked(size).ok_or(BROKEN)?;
        let data = store::dpapi(piece, false)?;
        if data.is_empty()
            || data.len() > CHUNK
            || (!tail.is_empty() && data.len() != CHUNK)
            || out.len() + data.len() > LIMIT as usize
        {
            return Err(BROKEN.into());
        }
        out.extend_from_slice(&data);
        rest = tail;
    }
    Ok(out)
}
pub(in crate::profile) fn load(root: &Path, settings: &Value) -> Res<Files> {
    let Some(id) = settings.get(KEY) else {
        return Ok(Files::new());
    };
    let id = id
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or(BROKEN)?;
    assets::ordinary(root, true)?;
    let folder = root.join("Tracks");
    assets::ordinary(&folder, true)?;
    let file = folder.join(format!("{id}.dat"));
    assets::ordinary(&file, false)?;
    if fs::metadata(&file).map_err(|_| BROKEN)?.len() > MAX {
        return Err(BROKEN.into());
    }
    let data = open(&fs::read(file).map_err(|_| BROKEN)?)?;
    if digest(&data) != id {
        return Err(BROKEN.into());
    }
    unpack(&data)
}
pub(super) fn merge(root: &Path, c: &mut Value, files: &Files) -> Res<()> {
    if files.is_empty() {
        return Err(BAD.into());
    }
    let mut merged = load(root, c)?;
    let names = files
        .keys()
        .map(|s| s.to_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    merged.retain(|name, _| !names.contains(&name.to_lowercase()));
    merged.extend(files.clone());
    let archive = pack(&merged)?;
    if unpack(&archive)? != merged {
        return Err(BAD.into());
    }
    let id = digest(&archive);
    assets::ordinary(root, true)?;
    let dir = root.join("Tracks");
    if !dir.try_exists().map_err(|_| BROKEN)? {
        fs::create_dir(&dir).map_err(|_| BROKEN)?
    }
    assets::ordinary(&dir, true)?;
    let path = dir.join(format!("{id}.dat"));
    if !path.try_exists().map_err(|_| BROKEN)? {
        store::save(&path, &seal(&archive)?)?;
    }
    let mut proposed = serde_json::json!({});
    proposed[KEY] = id.clone().into();
    if load(root, &proposed)? != merged {
        return Err(BROKEN.into());
    }
    c[KEY] = id.into();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encrypted_objects_are_bounded_and_reversible() {
        let root = super::super::tests::new_root("tracks");
        let mut settings = serde_json::json!({});
        assert!(load(&root, &settings).unwrap().is_empty());
        let mut files = Files::from([(
            "appdata/levels/Проект/level.json".to_string(),
            br#"{"sample":"a"}"#.to_vec(),
        )]);
        merge(&root, &mut settings, &files).unwrap();
        let before = settings.clone();
        let first = files.clone();
        files.insert(
            "appdata/osu_levels/song/map.osu".into(),
            b"isolated test".to_vec(),
        );
        merge(&root, &mut settings, &files).unwrap();
        assert_eq!(load(&root, &before).unwrap(), first);
        assert_eq!(load(&root, &settings).unwrap(), files);
        assert!(!root.join("levels").exists());
        for path in [
            "appdata/levels/a.exe",
            "appdata/osu_levels/b.cmd",
            "appdata/levels/L.lnk",
            "appdata/music/x.txt",
        ] {
            assert!(!supported(path, b"data"));
        }
        assert!(!supported("appdata/levels/x.ogg", b"MZ"));
        assert!(load(&root, &serde_json::json!({"legacyTracksId":".."})).is_err());
        let file = root
            .join("Tracks")
            .join(format!("{}.dat", settings[KEY].as_str().unwrap()));
        let mut data = fs::read(&file).unwrap();
        assert!(!data.windows(4).any(|s| s == b"song"));
        data.truncate(data.len() - 1);
        fs::write(&file, &data).unwrap();
        assert!(load(&root, &settings).is_err());
        assert_eq!(load(&root, &before).unwrap(), first);
        let sample = vec![0x4a; CHUNK + 1];
        assert_eq!(open(&seal(&sample).unwrap()).unwrap(), sample);
        fs::remove_dir_all(root).unwrap()
    }
}
