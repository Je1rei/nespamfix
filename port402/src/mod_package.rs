//! File selection and preview are read-only. Installation uses the reviewed bytes,
//! even if the source is moved or replaced in the meantime.
use super::{
    FORMAT, INVALID, LIMIT, Result, bytes, bytes_limited, install, kind, unpack, utf8, valid,
};
use serde_json::{Value, json};
use std::path::Path;
pub const ICONS: [&str; 20] = [
    "Shuffle",
    "Globe",
    "Cloud",
    "Gamepad2",
    "Swords",
    "Bot",
    "Send",
    "AtSign",
    "Smartphone",
    "Play",
    "Disc3",
    "AudioWaveform",
    "Server",
    "MapPin",
    "Shield",
    "Zap",
    "Feather",
    "Heart",
    "Star",
    "Gem",
];
pub const LIMITS: [usize; 5] = [20, 10, 4, 100, 262144];
pub fn icon(meta: &Value) -> Option<&'static str> {
    let key = meta["icon"].as_str()?.strip_prefix("Lucide")?;
    ICONS[1..].iter().copied().find(|k| *k == key)
}
pub(crate) fn canonical(mut meta: Value) -> Option<Value> {
    let fields = meta.as_object_mut()?;
    for key in [
        "name",
        "type",
        "author",
        "version",
        "description",
        "requiredBuild",
        "sourceFileName",
        "targetFile",
        "icon",
    ] {
        let mut names = fields.keys().filter(|k| k.eq_ignore_ascii_case(key));
        let Some(name) = names.next().cloned() else {
            continue;
        };
        if names.next().is_some() {
            return None;
        }
        let v = fields.remove(&name)?;
        if !v.is_null()
            && v.as_str()
                .is_none_or(|s| s.len() > 4096 || s.contains('\0'))
        {
            return None;
        }
        fields.insert(key.into(), v);
    }
    Some(meta)
}
pub struct File {
    pub name: String,
    data: Vec<u8>,
}
impl File {
    pub fn select(id: usize, path: &Path) -> Result<Self> {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        valid(name)?;
        let lower = name.to_ascii_lowercase();
        let allowed = match id {
            0 => lower.ends_with(".bat"),
            1 => lower.ends_with(".txt"),
            2 => lower.ends_with(".txt") || lower.ends_with(".hosts") || lower == "hosts",
            _ => false,
        };
        if !allowed {
            return Err("Выберите .bat для стратегии или текстовый файл для списка".into());
        }
        let data = bytes(path)?;
        utf8(&data)?;
        Ok(Self {
            name: name.to_owned(),
            data,
        })
    }
}
pub struct Preview {
    pub id: usize,
    pub name: String,
    pub meta: Value,
    data: Vec<u8>,
    pub lines: usize,
    pub warnings: Vec<&'static str>,
}
impl Preview {
    pub fn read(id: usize, path: &Path, auto: bool) -> Result<Self> {
        let name = path.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        valid(name)?;
        if name.to_ascii_lowercase().ends_with(".netfix-mod") {
            let archive = bytes_limited(path, LIMIT + 128 * 1024)?;
            for which in 0..3 {
                if !auto && which != id {
                    continue;
                }
                if let Some((meta, data)) = unpack(&archive, &kind(which)?) {
                    let name = meta["name"].as_str().ok_or(FORMAT)?.to_owned();
                    return Self::from_data(which, name, meta, data);
                }
            }
            Err("Проверьте тип и содержимое архива .netfix-mod".into())
        } else {
            let id = if auto {
                let s = name.to_ascii_lowercase();
                if s.ends_with(".bat") {
                    0
                } else if s.ends_with(".hosts") || s == "hosts" {
                    2
                } else if id == 2 {
                    2
                } else {
                    1
                }
            } else {
                id
            };
            let file = File::select(id, path)?;
            Self::from_data(id, file.name, Value::Null, file.data)
        }
    }
    fn from_data(id: usize, name: String, meta: Value, data: Vec<u8>) -> Result<Self> {
        valid(&name)?;
        let text = utf8(&data)?;
        let lines = records(text).count();
        let mut warnings = Vec::new();
        if id == 0 {
            let lower = text.to_ascii_lowercase();
            for (label, commands) in [
                (
                    "Запуск других команд",
                    &["powershell", "cmd.exe", "wscript", "cscript", "mshta"][..],
                ),
                (
                    "Загрузка файлов",
                    &["curl ", "wget ", "downloadfile", "bitsadmin"][..],
                ),
                (
                    "Изменение системы",
                    &[
                        "reg add ",
                        "reg delete ",
                        "netsh ",
                        "schtasks ",
                        "sc.exe ",
                        "sc create ",
                    ][..],
                ),
                ("Удаление файлов", &["del ", "erase ", "rd ", "rmdir "][..]),
            ] {
                if commands.iter().any(|cmd| lower.contains(cmd)) {
                    warnings.push(label)
                }
            }
        }
        Ok(Self {
            id,
            name,
            meta,
            data,
            lines,
            warnings,
        })
    }
    pub fn source(&self) -> &str {
        self.meta["sourceFileName"].as_str().unwrap_or(&self.name)
    }
    pub fn copy_to(&self, root: &Path) -> Result<()> {
        install(
            root,
            &kind(self.id)?,
            &self.name,
            &self.data,
            (!self.meta.is_null()).then(|| self.meta.clone()),
            false,
        )
    }
}
fn records(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#') && !s.starts_with("//"))
}
pub fn version(input: &str) -> String {
    let mut d = input.chars().filter(char::is_ascii_digit);
    match (d.next(), d.next()) {
        (Some(x), Some(y)) => format!("v{x}.{y}"),
        (Some(x), _) => format!("v{x}"),
        _ => String::new(),
    }
}
pub fn make(
    root: &Path,
    id: usize,
    fields: &[String; 5],
    icon: usize,
    file: Option<&File>,
) -> Result<()> {
    let k = kind(id)?;
    let [name, author, v, desc, typed] = fields;
    let name = name.trim();
    if name.is_empty() {
        return Err("Введите название мода".into());
    }
    valid(name)?;
    if fields
        .iter()
        .zip(LIMITS)
        .any(|(s, limit)| s.encode_utf16().count() > limit)
    {
        return Err("Проверьте длину полей".into());
    }
    let v = version(v);
    if v.is_empty() {
        return Err("Введите версию".into());
    }
    let file = file.ok_or(if id == 0 {
        "Выберите .bat файл стратегии"
    } else {
        "Выберите файл списка"
    })?;
    let icon = ICONS
        .get(icon)
        .filter(|s| **s != "Shuffle")
        .map(|s| format!("Lucide{s}"));
    let meta = json!({"name":name,"author":author.trim(),"version":v,"description":desc.trim(),"type":k.tag,
  "sourceFileName":file.name,"targetFile":(id!=0).then_some(&file.name),"requiredBuild":"","icon":icon});
    if id == 0 {
        return install(root, &k, name, &file.data, Some(meta), false);
    }
    let mut seen = std::collections::HashSet::new();
    let mut text = String::new();
    for line in records(utf8(&file.data)?).chain(records(typed)) {
        if !seen.insert(line.to_lowercase()) {
            continue;
        }
        if !text.is_empty() {
            text.push('\n')
        }
        text.push_str(line);
        if text.len() > LIMIT {
            return Err(super::SIZE.into());
        }
    }
    if text.is_empty() {
        return Err(if id == 1 {
            "Добавьте хотя бы один домен"
        } else {
            "Добавьте хотя бы одну запись"
        }
        .into());
    }
    install(root, &k, name, text.as_bytes(), Some(meta), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods;
    use std::fs;
    #[test]
    fn package_review_uses_exact_selected_bytes_and_never_activates() {
        let root = super::super::temp(&std::env::temp_dir());
        fs::create_dir(&root).unwrap();
        let src = root.join("list-general.txt");
        fs::write(&src, "# Example\nExample.org\n// comment\nEXAMPLE.ORG\n").unwrap();
        let source = File::select(1, &src).unwrap();
        let fields = [
            "Список".to_owned(),
            "Автор".into(),
            "v2.3".into(),
            "Разные домены".into(),
            "example.org\nexample.net".into(),
        ];
        assert!(make(&root, 1, &fields, 4, None).is_err());
        make(&root, 1, &fields, 4, Some(&source)).unwrap();
        let m = mods::metadata(&root, 1, "Список").unwrap();
        assert_eq!(m["author"], "Автор");
        assert_eq!(m["version"], "v2.3");
        assert_eq!(m["targetFile"], "list-general.txt");
        assert_eq!(m["icon"], "LucideSwords");
        assert_eq!(
            mods::read(&root, 1, "Список").unwrap(),
            "Example.org\nexample.net"
        );
        let export = mods::export(&root, 1, "Список").unwrap();
        assert!(Preview::read(2, &export, false).is_err());
        let preview = Preview::read(0, &export, true).unwrap();
        assert_eq!(preview.meta, m);
        assert_eq!(preview.lines, 2);
        assert!(preview.copy_to(&root).is_err());
        mods::archive(&root, 1, &preview.name).unwrap();
        fs::write(&export, "replacement").unwrap();
        preview.copy_to(&root).unwrap();
        assert_eq!(mods::metadata(&root, 1, "Список").unwrap(), m);
        assert_eq!(
            mods::read(&root, 1, "Список").unwrap(),
            "Example.org\nexample.net"
        );
        assert!(!root.join("settings.json").exists());
        assert_eq!(
            fs::read_to_string(&src).unwrap(),
            "# Example\nExample.org\n// comment\nEXAMPLE.ORG\n"
        );
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn preview_rejects_bad_metadata_and_flags_script_text() {
        assert!(canonical(json!({"name":"A","Name":"B"})).is_none());
        assert!(canonical(json!({"type":true})).is_none());
        assert!(
            canonical(json!({"Type":"list","Name":"Items","Icon":"LucideGlobe"}))
                .is_some_and(|m| m["name"] == "Items" && icon(&m) == Some("Globe"))
        );
        assert!(Preview::from_data(0, "../../folder".into(), Value::Null, vec![]).is_err());
        assert!(Preview::from_data(0, "demo".into(), Value::Null, b"a\0b".to_vec()).is_err());
        let raw = b"rem powerShell and netsh commands should warn";
        let p = Preview::from_data(0, "demo".into(), Value::Null, raw.to_vec()).unwrap();
        assert_eq!(p.warnings.len(), 2);
        assert_eq!(version("1.0"), "v1.0");
        assert_eq!(version("v2.39"), "v2.3");
    }
}
