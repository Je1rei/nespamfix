//! Match program families by creation time and installation directory. PIDs
//! alone can be recycled. Never widen a helper path to a global basename.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    mem::size_of,
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_MORE_FILES, FILETIME, GetLastError, INVALID_HANDLE_VALUE},
    System::{
        Diagnostics::ToolHelp::*,
        Threading::{
            GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    },
};
#[path = "process_review.rs"]
pub mod review;
type Res<T> = Result<T, String>;
const ERROR: &str = "Не удалось обновить список процессов";
pub(crate) struct Entry {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    pub(crate) name: String,
}
pub(crate) fn snapshot() -> Res<Vec<Entry>> {
    unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Err(ERROR.into());
        }
        let _owned = OwnedHandle::from_raw_handle(handle);
        let mut row = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut list = vec![];
        let mut ok = Process32FirstW(handle, &mut row);
        while ok != 0 {
            let end = row
                .szExeFile
                .iter()
                .position(|v| *v == 0)
                .unwrap_or(row.szExeFile.len());
            list.push(Entry {
                pid: row.th32ProcessID,
                parent: row.th32ParentProcessID,
                name: String::from_utf16_lossy(&row.szExeFile[..end]),
            });
            ok = Process32NextW(handle, &mut row);
        }
        if GetLastError() != ERROR_NO_MORE_FILES {
            return Err(ERROR.into());
        }
        Ok(list)
    }
}
pub(crate) fn winws_pids() -> Res<Vec<u32>> {
    Ok(snapshot()?
        .into_iter()
        .filter(|e| {
            e.name.eq_ignore_ascii_case("winws.exe") || e.name.eq_ignore_ascii_case("winws2.exe")
        })
        .map(|e| e.pid)
        .collect())
}
#[cfg(not(test))]
pub fn watched(watch: &[crate::scenario::Watch]) -> Option<Vec<bool>> {
    let session = crate::diagnostics::session(std::process::id())?;
    let mut present = vec![false; watch.len()];
    for e in snapshot().ok()? {
        if !watch.iter().any(|w| w.file().eq_ignore_ascii_case(&e.name))
            || crate::diagnostics::session(e.pid) != Some(session)
        {
            continue;
        }
        let Some(info) = image(&e) else { continue };
        for (i, w) in watch.iter().enumerate() {
            present[i] |= w.matches(&info.path)
        }
    }
    Some(present)
}
pub fn running() -> Vec<String> {
    let mut names = BTreeMap::new();
    for row in snapshot().unwrap_or_default() {
        if crate::routing::app_name(&row.name) {
            names.insert(row.name.to_lowercase(), row.name);
        }
    }
    names.into_values().collect()
}
#[derive(Clone)]
pub(crate) struct Image {
    pub(crate) path: String,
    pub(crate) born: u64,
}
pub(crate) fn image(e: &Entry) -> Option<Image> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, e.pid);
        if h.is_null() {
            return None;
        }
        let _owned = OwnedHandle::from_raw_handle(h);
        read_pinned(h, &e.name)
    }
}
fn read_pinned(h: windows_sys::Win32::Foundation::HANDLE, name: &str) -> Option<Image> {
    unsafe {
        let mut path = [0u16; 32768];
        let mut n = path.len() as u32;
        let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
        if QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n) == 0
            || GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) == 0
        {
            return None;
        }
        let path = String::from_utf16(&path[..n as usize]).ok()?;
        if Path::new(&path).file_name()?.to_str()?.to_lowercase() != name.to_lowercase() {
            return None;
        }
        Some(Image {
            path,
            born: (start.dwHighDateTime as u64) << 32 | start.dwLowDateTime as u64,
        })
    }
}
// WFP protects names even when a program is closed. The bind driver needs
// complete local image paths. Only accept hints matching the protected list.
pub fn local_image(path: &str) -> Option<&str> {
    let file = Path::new(path);
    if !path.as_bytes().first()?.is_ascii_alphabetic()
        || path.as_bytes().get(1..3) != Some(b":\\")
        || path[3..].contains([':', '/', '"', '\r', '\n', '\0'])
        || path[3..]
            .split('\\')
            .any(|p| p.is_empty() || p == ".." || p == ".")
    {
        return None;
    }
    file.file_name()?
        .to_str()
        .filter(|n| crate::routing::app_name(n))
}
pub fn selected_images(names: &[String], hints: &[String]) -> Res<Vec<String>> {
    let names: HashSet<_> = names.iter().map(|n| n.to_lowercase()).collect();
    let mut files = BTreeMap::new();
    for file in hints {
        if local_image(file).is_some_and(|n| names.contains(&n.to_lowercase()))
            && Path::new(file).is_file()
        {
            files.insert(file.to_lowercase(), file.clone());
        }
    }
    for e in snapshot()? {
        if names.contains(&e.name.to_lowercase()) {
            if let Some(img) = image(&e).filter(|im| local_image(&im.path).is_some()) {
                files.insert(img.path.to_lowercase(), img.path);
            }
        }
    }
    Ok(files.into_values().collect())
}
/// Sibling programs distributed with a selected application can start for
/// the first time while the upstream is down. Pre-arm *those paths only*.
/// In particular, never turn node.exe or Update.exe into global selections.
pub(crate) fn family(images: &[String]) -> Vec<String> {
    let mut found = BTreeMap::new();
    for file in images {
        let Some(name) = local_image(file) else {
            continue;
        };
        if root(file).is_none() {
            continue;
        }
        let dir = Path::new(file).parent().unwrap();
        let mut add = |p: std::path::PathBuf| {
            if let Some(path) = p.to_str().filter(|s| local_image(s).is_some()) {
                if crate::assets::ordinary(&p, false).is_ok()
                    && !images.iter().any(|a| a.eq_ignore_ascii_case(path))
                {
                    found.insert(path.to_lowercase(), path.to_string());
                }
            }
        };
        match name.to_ascii_lowercase().as_str() {
            "codex.exe" => {
                let resources = dir.join("resources");
                for folder in [dir, resources.as_path()] {
                    for helper in [
                        "codex-sandbox",
                        "codex-windows-sandbox",
                        "codex-windows-sandbox-service",
                        "codex-windows-sandbox-setup",
                        "codex-command-runner",
                        "codex-code-mode-host",
                        "codex-computer-use",
                        "codex-computer-use-swift",
                        "codex-app-server",
                    ] {
                        add(folder.join(format!("{helper}.exe")))
                    }
                }
                if resources.join("codex.exe").is_file() {
                    for helper in [
                        r"cua_node\bin\node.exe",
                        r"cua_node\bin\node_repl.exe",
                        r"cua_node\bin\node_modules\@oai\cua\bin\windows\codex-computer-use.exe",
                        r"cua_node\bin\node_modules\@oai\sky\bin\windows\codex-computer-use.exe",
                        r"cua_node\bin\node_modules\@oai\sky\bin\windows\swift\x64\codex-computer-use-swift.exe",
                        r"plugins\openai-bundled\plugins\chrome\extension-host\windows\x64\extension-host.exe",
                    ] {
                        add(resources.join(helper))
                    }
                }
            }
            "discord.exe" | "discordcanary.exe" | "discordptb.exe" => {
                if let Some(parent) = dir.parent().filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|s| s.eq_ignore_ascii_case(&name[..name.len() - 4]))
                }) {
                    if dir
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("app-"))
                    {
                        add(parent.join("Update.exe"));
                    }
                }
            }
            "steam.exe" => add(dir.join(r"bin\cef\cef.win7x64\steamwebhelper.exe")),
            "firefox.exe" => add(dir.join("plugin-container.exe")),
            _ => {}
        }
    }
    found.into_values().collect()
}
/// Dynamic helpers that later exit remain protected until explicit release.
pub(crate) fn keep(paths: &mut Vec<String>, extra: impl IntoIterator<Item = String>) {
    let mut unique: BTreeMap<String, String> = paths
        .drain(..)
        .chain(extra)
        .map(|p| (p.to_lowercase(), p))
        .collect();
    unique.retain(|_, path| local_image(path).is_some());
    *paths = unique.into_values().collect();
}
fn root(path: &str) -> Option<String> {
    let dir = Path::new(path).parent()?.to_str()?.to_lowercase();
    if dir.len() < 4 || dir.as_bytes().get(1..3) != Some(b":\\") {
        return None;
    }
    for var in [
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "CommonProgramFiles(x86)",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "SystemRoot",
        "ProgramData",
    ] {
        if let Ok(value) = std::env::var(var) {
            let base = value.to_lowercase();
            if base == dir || (var == "SystemRoot" && dir.starts_with(&format!("{base}\\"))) {
                return None;
            }
            if var == "ProgramFiles" {
                let packages = format!("{base}\\windowsapps\\");
                if let Some(sub) = dir.strip_prefix(&packages) {
                    return Some(format!("{packages}{}\\", sub.split('\\').next()?));
                }
            }
        }
    }
    Some(format!("{dir}\\"))
}
#[derive(Clone)]
struct Member {
    image: Image,
    dir: String,
}
#[derive(Default)]
pub struct Tree {
    previous: HashMap<u32, Member>,
}
impl Tree {
    pub fn children(&mut self, apps: &[String]) -> Res<Vec<String>> {
        let entries = snapshot()?;
        let names: HashSet<_> = apps.iter().map(|n| n.to_lowercase()).collect();
        let mut group = HashMap::new();
        let mut images = HashMap::new();
        let mut lookup = |e: &Entry| images.entry(e.pid).or_insert_with(|| image(e)).clone();
        for e in &entries {
            if names.contains(&e.name.to_lowercase()) {
                if let Some(img) = lookup(e) {
                    if let Some(dir) = root(&img.path) {
                        group.insert(e.pid, Member { dir, image: img });
                    }
                }
            } else if let Some(prev) = self.previous.get(&e.pid) {
                if lookup(e)
                    .is_some_and(|im| im.born == prev.image.born && im.path == prev.image.path)
                {
                    group.insert(e.pid, prev.clone());
                }
            }
        }
        for _ in 0..64 {
            let before = group.len();
            for e in &entries {
                if group.contains_key(&e.pid) {
                    continue;
                }
                let Some(parent) = group.get(&e.parent) else {
                    continue;
                };
                if let Some(img) = lookup(e) {
                    if img.born > parent.image.born {
                        group.insert(
                            e.pid,
                            Member {
                                image: img,
                                dir: parent.dir.clone(),
                            },
                        );
                    }
                }
            }
            if group.len() == before {
                break;
            }
        }
        let mut candidates = BTreeMap::new();
        let mut relevant = HashSet::new();
        for e in &entries {
            let Some(m) = group.get(&e.pid) else { continue };
            let key = m.image.path.to_lowercase();
            if !key.starts_with(&m.dir)
                || names.contains(&e.name.to_lowercase())
                || !key.ends_with(".exe")
                || key.contains([';', '*', '?', ',', '"', '\r', '\n'])
            {
                continue;
            }
            relevant.insert(e.name.to_lowercase());
            candidates.insert(key, m.image.path.clone());
        }
        for e in &entries {
            let name = e.name.to_lowercase();
            if !relevant.contains(&name) {
                continue;
            }
            if let Some(img) = lookup(e) {
                let key = img.path.to_lowercase();
                if !group.get(&e.pid).is_some_and(|m| key.starts_with(&m.dir)) {
                    candidates.remove(&key);
                }
            } else {
                candidates.retain(|p, _| !p.ends_with(&format!("\\{name}")));
            }
        }
        self.previous = group;
        Ok(candidates.into_values().collect())
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn protected_paths_require_matching_local_executables() {
        for p in [
            r"\\server\share\x.exe",
            r"C:\app\..\test.exe",
            r"D:\test.exe:app.exe",
            "foo.exe",
            r"C:\foo.dll",
        ] {
            assert_eq!(super::local_image(p), None);
        }
        let path = std::env::current_exe().unwrap();
        let hint = path.to_str().unwrap().to_string();
        let hints = vec![hint.clone(), hint.clone()];
        assert!(
            super::selected_images(&["unrelated-test-45062.exe".into()], &hints)
                .unwrap()
                .is_empty()
        );
        let name = super::local_image(&hint).unwrap().to_string();
        assert_eq!(super::selected_images(&[name], &hints).unwrap().len(), 1);
    }
    #[test]
    fn prearm_package_siblings_without_catching_shared_names() {
        let dir = std::env::temp_dir().join(format!("family404-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for file in [
            "codex.exe",
            "codex-app-server.exe",
            "node.exe",
            "Update.exe",
            "Discord.exe",
        ] {
            std::fs::write(dir.join(file), b"x").unwrap()
        }
        let helper = dir.join("codex-app-server.exe").display().to_string();
        let mut seen = super::family(&[dir.join("codex.exe").display().to_string()]);
        assert_eq!(seen, [helper.clone()]);
        super::keep(&mut seen, [helper.clone(), helper.clone()]);
        assert_eq!(seen, [helper]);
        assert!(super::family(&[dir.join("Discord.exe").display().to_string()]).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn exclude_shared_dirs() {
        let shell = format!(
            "{}\\System32\\example.exe",
            std::env::var("SystemRoot").unwrap()
        );
        assert_eq!(super::root(&shell), None);
        assert_eq!(super::root(r"C:\example.exe"), None);
        assert_eq!(
            super::root(r"C:\My App\launcher.exe").unwrap(),
            "c:\\my app\\"
        );
        assert!(super::running().iter().all(|n| crate::routing::app_name(n)));
    }
}
