//! Unmodified standard pack from the two-source installer used by WPF 403.
//! The checked, embedded copy works offline. No batch script is executed.
use super::{
    Result, base, folder, kind, metadata, package, plain, read, restore_file, utf8, valid,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    sync::OnceLock,
};
const ZIP: &[u8] = include_bytes!("../data/NetFix_Mods_v1.zip");
const PIN: &str = "fcfc34019811fba720d413a88f7024bf5c459a4e55a90ad5a0bafb7b1719265e";
const INVALID: &str = "Не удалось проверить стандартный набор модов";
const CHANGED: &str = "Файлы изменились. Проверьте набор ещё раз.";
const IO: &str = "Не удалось восстановить набор модов. Проверьте доступ к папке данных.";
pub struct Entry {
    pub kind: usize,
    pub name: String,
    pub text: String,
    pub meta: Value,
}
impl Entry {
    pub fn v2(&self) -> Option<bool> {
        if self.kind == 0 {
            Some(self.name.ends_with("(Zapret 2)"))
        } else {
            None
        }
    }
}
fn checked() -> Result<Vec<Entry>> {
    if Sha256::digest(ZIP)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        != PIN
    {
        return Err(INVALID.into());
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(ZIP)).map_err(|_| INVALID)?;
    if zip.len() != 61 {
        return Err(INVALID.into());
    }
    let mut paths = zip
        .file_names()
        .map(str::to_owned)
        .filter(|s| s.ends_with("/mod.json"))
        .collect::<Vec<_>>();
    paths.sort();
    let mut contents = |s: &str| -> Result<String> {
        let file = zip.by_name(s).map_err(|_| INVALID)?;
        let mut buffer = vec![];
        file.take(1024 * 1024 + 1)
            .read_to_end(&mut buffer)
            .map_err(|_| INVALID)?;
        if buffer.len() > 1024 * 1024 {
            return Err(INVALID.into());
        }
        Ok(utf8(&buffer)?.to_string())
    };
    let manifest: Value = serde_json::from_str(&contents("pack.json")?).map_err(|_| INVALID)?;
    if manifest["version"] != 1 || paths.len() != 30 {
        return Err(INVALID.into());
    }
    let mut entries = vec![];
    for path in paths {
        let group = path.strip_suffix("/mod.json").ok_or(INVALID)?;
        let (root, name) = group.split_once('/').ok_or(INVALID)?;
        valid(name)?;
        let id = (0..3)
            .find(|i| kind(*i).is_ok_and(|k| k.folder == root))
            .ok_or(INVALID)?;
        let k = kind(id)?;
        let raw = serde_json::from_str(&contents(&path)?).map_err(|_| INVALID)?;
        let meta = package::canonical(raw).ok_or(INVALID)?;
        if !meta["type"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(k.tag))
        {
            return Err(INVALID.into());
        }
        let text = contents(&format!("{group}/{}", k.payload))?;
        entries.push(Entry {
            kind: id,
            name: name.into(),
            text,
            meta,
        })
    }
    Ok(entries)
}
pub fn items() -> Result<&'static [Entry]> {
    static PACK: OnceLock<Result<Vec<Entry>>> = OnceLock::new();
    PACK.get_or_init(checked).as_deref().map_err(Clone::clone)
}
pub fn known_generation(text: &str) -> Option<bool> {
    items()
        .ok()?
        .iter()
        .find(|e| e.kind == 0 && e.text == text)?
        .v2()
}
#[derive(Clone, PartialEq, Eq)]
enum State {
    Missing,
    Original,
    Edited(String),
    Skip,
}
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Preview {
    states: Vec<State>,
    pub missing: usize,
    pub same: usize,
    pub conflict: usize,
    pub skipped: usize,
}
impl Preview {
    pub fn differences(&self) -> Vec<(String, &'static str)> {
        self.states
            .iter()
            .zip(items().unwrap_or_default())
            .filter_map(|(state, e)| {
                Some((
                    e.name.clone(),
                    match state {
                        State::Missing => "Добавить",
                        State::Edited(_) => "Изменён",
                        State::Skip => "Пропустить",
                        State::Original => return None,
                    },
                ))
            })
            .collect()
    }
}
fn state(root: &Path, entry: &Entry) -> Result<State> {
    let k = kind(entry.kind)?;
    let mut path = root.to_path_buf();
    for sub in ["Mods", k.folder, &entry.name] {
        path.push(sub);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(State::Missing),
            Ok(m) if plain(&m) && m.is_dir() => (),
            _ => return Ok(State::Skip),
        }
    }
    let mut names = vec![];
    for file in fs::read_dir(&path).map_err(|_| IO)? {
        let f = file.map_err(|_| IO)?;
        let meta = fs::symlink_metadata(f.path()).map_err(|_| IO)?;
        if !plain(&meta) || !meta.is_file() || meta.len() > 8 * 1024 * 1024 {
            return Ok(State::Skip);
        }
        let Ok(name) = f.file_name().into_string() else {
            return Ok(State::Skip);
        };
        names.push(name);
        if names.len() > 128 {
            return Ok(State::Skip);
        }
    }
    names.sort();
    if !names.iter().any(|n| n == "mod.json") || !names.iter().any(|n| n == k.payload) {
        return Ok(State::Skip);
    }
    if names.len() == 2
        && read(root, entry.kind, &entry.name).is_ok_and(|v| v == entry.text)
        && metadata(root, entry.kind, &entry.name).is_ok_and(|v| v == entry.meta)
    {
        return Ok(State::Original);
    }
    let mut sha = Sha256::new();
    for name in names {
        let bytes = super::bytes(&path.join(&name))?;
        sha.update(name.as_bytes());
        sha.update([0]);
        sha.update(Sha256::digest(bytes));
    }
    Ok(State::Edited(
        sha.finalize().iter().map(|b| format!("{b:02x}")).collect(),
    ))
}
pub fn preview(root: &Path) -> Result<Preview> {
    folder(root)?;
    let mut p = Preview::default();
    for entry in items()? {
        let status = state(root, entry)?;
        match status {
            State::Missing => p.missing += 1,
            State::Original => p.same += 1,
            State::Edited(_) => p.conflict += 1,
            State::Skip => p.skipped += 1,
        }
        p.states.push(status);
    }
    Ok(p)
}
fn path(root: &Path, e: &Entry) -> Result<PathBuf> {
    Ok(base(root, &kind(e.kind)?, true)?.join(&e.name))
}
pub fn apply(root: &Path, old: &Preview, replace: bool) -> Result<usize> {
    commit(root, old, replace, |_| Ok(()))
}
fn commit(
    root: &Path,
    old: &Preview,
    replace: bool,
    before: impl Fn(usize) -> Result<()>,
) -> Result<usize> {
    if old != &preview(root)? {
        return Err(CHANGED.into());
    }
    let selected = items()?
        .iter()
        .zip(&old.states)
        .filter(|(_, s)| **s == State::Missing || replace && matches!(s, State::Edited(_)))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Ok(0);
    }
    let archive = root.join("Archive");
    if !archive.try_exists().map_err(|_| IO)? {
        fs::create_dir(&archive).map_err(|_| IO)?;
    }
    folder(&archive)?;
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| IO)?
        .as_nanos();
    let stage = archive.join(format!("Standard-{id}"));
    fs::create_dir(&stage).map_err(|_| IO)?;
    let incoming = stage.join("Staged");
    fs::create_dir(&incoming).map_err(|_| IO)?;
    let mut done: Vec<(PathBuf, PathBuf, Option<PathBuf>)> = vec![];
    let result = (|| -> Result<()> {
        for &(e, _) in &selected {
            restore_file(&incoming, e.kind, &e.name, &e.text, Some(e.meta.clone()))?;
        }
        for (i, &(e, prior)) in selected.iter().enumerate() {
            before(i)?;
            if state(root, e)? != *prior || state(&incoming, e)? != State::Original {
                return Err(CHANGED.into());
            }
            let new = path(&incoming, e)?;
            let dest = path(root, e)?;
            let previous = if matches!(prior, State::Edited(_)) {
                let backup = path(&stage, e)?;
                fs::rename(&dest, &backup).map_err(|_| IO)?;
                Some(backup)
            } else {
                None
            };
            if fs::rename(&new, &dest).is_err() {
                if let Some(b) = previous
                    && fs::rename(b, dest).is_err()
                {
                    return Err(
                        "Исходный каталог сохранён в Archive. Закройте редактор и проверьте файлы."
                            .into(),
                    );
                }
                return Err(IO.into());
            }
            done.push((new, dest, previous));
        }
        Ok(())
    })();
    let mut incomplete = false;
    if result.is_err() {
        for (new, dest, previous) in done.iter().rev() {
            if fs::rename(dest, new).is_err() {
                incomplete = true;
                continue;
            }
            if let Some(b) = previous
                && fs::rename(b, dest).is_err()
            {
                incomplete = true;
            }
        }
    }
    // Remove only verified staging files. Never recursively delete a mod folder.
    for (e, _) in &selected {
        if state(&incoming, e) == Ok(State::Original)
            && let Ok(k) = kind(e.kind)
        {
            let p = incoming.join("Mods").join(k.folder).join(&e.name);
            for f in [k.payload, "mod.json"] {
                let _ = fs::remove_file(p.join(f));
            }
            let _ = fs::remove_dir(&p);
        }
    }
    for p in [&incoming, &stage] {
        for kind in ["lists", "hosts", "strategies"] {
            let _ = fs::remove_dir(p.join("Mods").join(kind));
        }
        let _ = fs::remove_dir(p.join("Mods"));
        let _ = fs::remove_dir(p);
    }
    if incomplete {
        return Err("Не удалось вернуть все файлы. Предыдущие папки сохранены в Archive.".into());
    }
    result.map(|_| selected.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_repair_keeps_extra_files_and_rolls_back() {
        let root = std::env::temp_dir().join(format!("Mods406-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let data = items().unwrap();
        assert_eq!(
            (0..3)
                .map(|id| data.iter().filter(|e| e.kind == id).count())
                .collect::<Vec<_>>(),
            [6, 17, 7]
        );
        let p = preview(&root).unwrap();
        assert_eq!(p.missing, 30);
        assert!(
            commit(&root, &p, false, |i| if i == 4 {
                Err("fixture".into())
            } else {
                Ok(())
            })
            .is_err()
        );
        assert!(preview(&root).unwrap() == p);
        assert_eq!(apply(&root, &p, false).unwrap(), 30);
        assert_eq!(preview(&root).unwrap().same, 30);
        let first = &data[0];
        let old = path(&root, first).unwrap();
        fs::write(old.join("extra.txt"), b"preserve").unwrap();
        super::super::save(&root, first.kind, &first.name, "#user modification").unwrap();
        let diff = preview(&root).unwrap();
        assert_eq!(diff.conflict, 1);
        assert_eq!(apply(&root, &diff, false).unwrap(), 0);
        fs::write(old.join("extra.txt"), b"edited after preview").unwrap();
        assert!(apply(&root, &diff, true).is_err());
        let p = preview(&root).unwrap();
        assert_eq!(apply(&root, &p, true).unwrap(), 1);
        assert_eq!(preview(&root).unwrap().same, 30);
        let saved = fs::read_dir(root.join("Archive")).unwrap().find_map(|dir| {
            let archived = dir
                .ok()?
                .path()
                .join("Mods")
                .join(kind(first.kind).ok()?.folder)
                .join(&first.name);
            fs::read(archived.join("extra.txt")).ok()
        });
        assert_eq!(saved.unwrap(), b"edited after preview");
        let d = data.iter().find(|e| e.kind == 0).unwrap();
        assert_eq!(known_generation(&d.text), d.v2());
        assert!(known_generation(&(d.text.clone() + " & other")).is_none());
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    #[ignore = "Dry-run of the six explicitly verified, embedded strategy argument sets only"]
    fn vm_pack() {
        use crate::{hosts, processes, store, zapret};
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let dir = store::root();
        assert!(
            dir.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEnginePack")
        );
        let pids = processes::winws_pids().unwrap();
        fs::create_dir(&dir).unwrap();
        let p = preview(&dir).unwrap();
        assert_eq!(apply(&dir, &p, false).unwrap(), 30);
        let list = items()
            .unwrap()
            .iter()
            .filter(|e| e.kind == 1)
            .map(|e| e.name.clone())
            .collect::<Vec<_>>();
        let mut failures = Vec::new();
        for e in items().unwrap() {
            if let Some(v2) = e.v2() {
                let mut c = zapret::Choice::from(
                    &serde_json::json!({"zapretGeneration":if v2{2}else{1},"gameFilter":3,"youtubeWsMode":if v2{1}else{0}}),
                );
                c.custom = Some(e.name.clone());
                c.lists = list.clone();
                if let Err(message) = zapret::validate(c) {
                    failures.push((e.name.clone(), message))
                }
            } else if e.kind == 2 {
                match hosts::entries(&[e.name.clone()]) {
                    Ok(v) => println!("Hosts preview only · {} · {} records", e.name, v.len()),
                    Err(message) => failures.push((e.name.clone(), message)),
                }
            }
        }
        let rec = ["YouTube превью", "dns_malw_link", "Блокировка IP-логгеров"].map(str::to_string);
        match hosts::entries(&rec) {
            Ok(v) => println!("Merged preview · {} records", v.len()),
            Err(e) => failures.push(("combined".into(), e)),
        }
        assert_eq!(pids, processes::winws_pids().unwrap());
        assert!(failures.is_empty(), "{failures:?}");
        println!(
            "6 verified built-in templates, all 17 lists and 7 hosts. No shell, WFP or system hosts changes."
        )
    }
}
