//! WPF schema 1 (.netfix). The preview owns exactly the bytes to import.
//! No archive-supplied path is ever passed to the filesystem for extraction.
use super::{
    Res, Restored, Snapshot, assets, capture, mods, preserve, snapshot_file, store, switch_parts,
};
use crate::{ipsets, tg, updates, zapret};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Write},
    path::Path,
};
#[path = "transfer_settings.rs"]
mod settings;
#[path = "classic_files.rs"]
pub(crate) mod classic_files;
#[path = "transfer_strategies.rs"]
pub mod strategies;
#[path = "transfer_tracks.rs"]
pub(super) mod tracks;
pub const COUNT: usize = 6;
const BAD: &str = "Файл .netfix повреждён или имеет неподдерживаемый формат";
const LARGE: &str = "Архив слишком большой. Разделите данные на несколько файлов.";
const EMPTY: &str = "Выберите хотя бы один раздел";
const LIMIT: u64 = 32 * 1024 * 1024;
const MANIFEST: &str = "netfix-export.json";
const SETTINGS: &str = "appdata/settings.json";
const TG: &str = "tgwsproxy/config.json";
const PARTS: [&str; COUNT] = [
    "Settings",
    "Strategies",
    "Mods",
    "ZapretFiles",
    "TgWsProxy",
    "Tracks",
];
pub const LABELS: [&str; COUNT] = [
    "Настройки и статистика",
    "Стратегии",
    "Моды",
    "Свои списки Zapret",
    "TgWsProxy",
    "Свои треки",
];
const KINDS: [(&str, &str, &str); 3] = [
    ("strategies", "strategy.bat", "strategy"),
    ("lists", "list.txt", "list"),
    ("hosts", "list.txt", "hosts"),
];
const FLAG: &str = "utils/game_filter.enabled";
const IP: &str = "lists/ipset-all.txt";
type Files = BTreeMap<String, Vec<u8>>;
#[derive(Default)]
pub struct Bundle {
    pub importing: bool,
    results_only: bool,
    pub version: String,
    pub date: String,
    pub note: String,
    files: [Files; COUNT],
    pub selected: [bool; COUNT],
}
fn utc() -> Res<String> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::FileTimeToSystemTime,
    };
    let value = (super::timestamp()? / 100) as u64 + 116444736000000000;
    let file = FILETIME {
        dwHighDateTime: (value >> 32) as u32,
        dwLowDateTime: value as u32,
    };
    let mut t = SYSTEMTIME::default();
    // SAFETY: distinct initialized structures covering the entire call.
    if unsafe { FileTimeToSystemTime(&file, &mut t) } == 0 {
        return Err(BAD.into());
    }
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    ))
}
fn text(data: &[u8]) -> Res<&str> {
    std::str::from_utf8(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data))
        .ok()
        .filter(|s| !s.contains('\0'))
        .ok_or_else(|| "Ожидается текст UTF-8".into())
}
fn object(data: &[u8]) -> Res<Value> {
    let value: Value = serde_json::from_str(text(data)?).map_err(|_| BAD)?;
    if !value.is_object() {
        return Err(BAD.into());
    }
    Ok(value)
}
fn bytes(v: &Value) -> Res<Vec<u8>> {
    serde_json::to_vec_pretty(v).map_err(|_| BAD.into())
}
fn classify(name: &str) -> Option<usize> {
    if name == SETTINGS || name == "appdata/.onboarded" {
        return Some(0);
    }
    if strategies::PATHS.contains(&name) {
        return Some(1);
    }
    if name == TG {
        return Some(4);
    }
    if let Some(rel) = name.strip_prefix("mods/") {
        let mut path = rel.split('/');
        let folder = path.next()?;
        let _dir = path.next()?;
        let file = path.next()?;
        return (path.next().is_none()
            && KINDS
                .iter()
                .any(|&(f, p, _)| folder == f && (file == "mod.json" || file == p)))
        .then_some(2);
    }
    let rest = name
        .strip_prefix("zapret/v1/")
        .or_else(|| name.strip_prefix("zapret/v2/"))?;
    (rest == FLAG
        || rest == IP
        || rest
            .strip_prefix("lists/")
            .is_some_and(|p| zapret::USER_FILES.contains(&p)))
    .then_some(3)
}
fn pack_files(
    groups: &[Files; COUNT],
    selected: [bool; COUNT],
    version: &str,
    date: &str,
) -> Res<Vec<u8>> {
    let parts: Vec<_> = PARTS
        .iter()
        .enumerate()
        .filter(|(i, _)| selected[*i] && !groups[*i].is_empty())
        .map(|(_, name)| name)
        .collect();
    if parts.is_empty() {
        return Err(EMPTY.into());
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opt = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let mut total = 0;
    let mut write = |name: &str, data: &[u8]| -> Res<()> {
        total += data.len();
        if total as u64 > LIMIT {
            return Err(LARGE.into());
        }
        zip.start_file(name, opt).map_err(|_| BAD)?;
        zip.write_all(data).map_err(|_| BAD.into())
    };
    write(
        MANIFEST,
        &bytes(&json!({"schema":1,"appVersion":version,"createdAt":date,"parts":parts}))?,
    )?;
    for (i, files) in groups.iter().enumerate() {
        if selected[i] {
            for (name, item) in files {
                write(name, item)?;
            }
        }
    }
    let result = zip.finish().map_err(|_| BAD)?.into_inner();
    if result.len() as u64 > LIMIT {
        return Err(LARGE.into());
    }
    Ok(result)
}
impl Bundle {
    pub fn size(&self, i: usize) -> Option<usize> {
        let files = self.files.get(i)?;
        (!files.is_empty()).then(|| files.values().map(Vec::len).sum())
    }
    pub fn toggle(&mut self, i: usize) {
        if self.size(i).is_some() {
            self.selected[i] = !self.selected[i];
        }
    }
    fn defaults(mut self) -> Res<Self> {
        self.selected = std::array::from_fn(|i| i != 4 && !self.files[i].is_empty());
        if self.files.iter().all(|p| p.is_empty()) {
            return Err(if self.note.is_empty() {
                BAD.into()
            } else {
                self.note
            });
        }
        Ok(self)
    }
    fn warn(&mut self, s: &str) {
        if !self.note.is_empty() {
            self.note.push(' ');
        }
        self.note.push_str(s);
    }
    pub fn read(path: &Path, v2: bool) -> Res<Self> {
        assets::ordinary(path, false)?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let legacy = ext.eq_ignore_ascii_case("json");
        if !legacy && !ext.eq_ignore_ascii_case("netfix") {
            return Err("Выберите .netfix или JSON с результатами стратегий".into());
        }
        if fs::metadata(path).map_err(|_| BAD)?.len() > if legacy { 2 * 1024 * 1024 } else { LIMIT }
        {
            return Err(LARGE.into());
        }
        let data = fs::read(path).map_err(|_| "Не удалось открыть выбранный файл")?;
        if legacy {
            let cache = strategies::clean(&object(&data)?, true)?;
            let mut out = Self {
                importing: true,
                version: "JSON".into(),
                results_only: true,
                note: format!(
                    "Результаты Zapret {}. Текущий выбор сохранится.",
                    if v2 { 2 } else { 1 }
                ),
                ..Default::default()
            };
            out.files[1].insert(strategies::PATHS[v2 as usize].into(), bytes(&cache)?);
            return out.defaults();
        }
        Self::decode(&data)
    }
    fn decode(data: &[u8]) -> Res<Self> {
        let mut out = Self {
            importing: true,
            ..Default::default()
        };
        let mut manifest = Value::Null;
        let mut skipped = false;
        if data.len() as u64 > LIMIT {
            return Err(LARGE.into());
        }
        updates::unpack(data, LIMIT, |name, item| {
            if name == MANIFEST {
                if item.len() > 16384 {
                    return Err(BAD.into());
                }
                manifest = object(item)?;
            } else if let Some(i) = classify(name) {
                if item.len() > 8 * 1024 * 1024 {
                    return Err(LARGE.into());
                }
                out.files[i].insert(name.to_string(), item.to_vec());
            } else if tracks::level(name) {
                if tracks::supported(name, item) {
                    out.files[5].insert(name.to_string(), item.to_vec());
                } else {
                    skipped = true
                }
            } else if name.starts_with("mods/builds/") {
                skipped = true;
            }
            Ok(())
        })
        .map_err(|e| if e == LARGE { e } else { BAD.into() })?;
        if manifest["schema"] != 1 {
            return Err(BAD.into());
        }
        let declared = manifest["parts"]
            .as_array()
            .filter(|p| !p.is_empty() && p.len() <= 6)
            .ok_or(BAD)?;
        let mut names = BTreeSet::new();
        for part in declared {
            let key = part.as_str().ok_or(BAD)?;
            if !PARTS.contains(&key) || !names.insert(key) {
                return Err(BAD.into());
            }
        }
        for (i, group) in out.files.iter_mut().enumerate() {
            if !names.contains(PARTS[i]) {
                group.clear();
            }
        }
        out.version = manifest["appVersion"]
            .as_str()
            .filter(|s| s.len() <= 48 && !s.chars().any(char::is_control))
            .ok_or(BAD)?
            .to_owned();
        out.date = manifest["createdAt"]
            .as_str()
            .filter(|s| s.len() <= 48 && s.is_ascii() && !s.chars().any(char::is_control))
            .ok_or(BAD)?
            .to_owned();
        if skipped {
            out.warn("Сторонние сборки и файлы неизвестных типов пропущены.");
        }
        if out.files[0].contains_key(SETTINGS)
            && object(&out.files[0][SETTINGS])?["postStartActions"]
                .as_array()
                .is_some_and(|v| !v.is_empty())
        {
            out.warn("Команды автозапуска останутся локальными.");
        }
        out.defaults()
    }
    pub fn write(&self, path: &Path) -> Res<String> {
        if self.importing {
            return Err(BAD.into());
        }
        let path = if path.extension().is_none() {
            let extended = path.with_extension("netfix");
            if extended.try_exists().map_err(|_| BAD)? {
                return Err(
                    "Такой .netfix уже существует. Выберите его явно или укажите другое имя."
                        .into(),
                );
            }
            extended
        } else {
            path.to_owned()
        };
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("netfix"))
        {
            return Err("Сохраните файл с расширением .netfix".into());
        }
        if path.try_exists().map_err(|_| BAD)? {
            assets::ordinary(&path, false)?;
        }
        let archive = pack_files(&self.files, self.selected, &self.version, &self.date)?;
        let verified = Self::decode(&archive)?;
        let mut count = 0;
        for i in 0..COUNT {
            if self.selected[i] {
                if verified.files[i] != self.files[i] {
                    return Err(BAD.into());
                }
                count += self.files[i].len();
            }
        }
        store::save(&path, &archive)?;
        Ok(format!(
            "Экспорт завершён · {count} файлов · {} КБ",
            archive.len().div_ceil(1024)
        ))
    }
    pub fn export(c: &Value) -> Res<Self> {
        let root = store::root();
        // This read-only snapshot never loads or serializes a VPN account.
        let mut data = super::snapshot(&root, c.clone(), None)?;
        let base = crate::updates::runtime::active()?;
        if base.join("Components").join("TgWsProxy").is_dir() {
            data.proxy_profile = Some(tg::read_config(&base)?);
        }
        Self::collect(&data)
    }
    fn collect(data: &Snapshot) -> Res<Self> {
        let mut out = Self {
            version: updates::VERSION.into(),
            date: utc()?,
            ..Default::default()
        };
        let c = &data.settings;
        out.files[0].insert(SETTINGS.into(), bytes(&settings::export(c)?)?);
        if c["configured"] == true {
            out.files[0].insert("appdata/.onboarded".into(), b"1".to_vec());
        }
        for v2 in [false, true] {
            out.files[1].insert(
                strategies::PATHS[v2 as usize].into(),
                bytes(&strategies::export(c, v2)?)?,
            );
            let mut cfg = c.clone();
            zapret::generation(&mut cfg, v2);
            let choice = zapret::Choice::from(&cfg);
            let prefix = if v2 { "zapret/v2/" } else { "zapret/v1/" };
            if choice.games != 0 {
                let mode = ["", "tcp", "udp", "all"][choice.games as usize];
                let flag = if v2 {
                    format!(
                        "mode={mode}\r\ntcp={}\r\nudp={}\r\n",
                        choice.ports[0], choice.ports[1]
                    )
                } else {
                    mode.to_owned()
                };
                out.files[3].insert(format!("{prefix}{FLAG}"), flag.into_bytes());
            }
            if let Some(personal) = &data.personal[v2 as usize] {
                for (file, text) in zapret::USER_FILES.into_iter().zip(personal) {
                    out.files[3].insert(format!("{prefix}lists/{file}"), text.as_bytes().to_vec());
                }
            }
            let ip = if choice.any {
                String::new()
            } else if choice.full {
                let stored = if v2 { &data.ip_list } else { &data.ip_list_v1 };
                if let Some(ip) = stored.as_ref().filter(|s| !s.is_empty()) {
                    ip.clone()
                } else {
                    let lists = zapret::verify(v2)?.join("lists");
                    let mut file = lists.join("ipset-all.txt.backup");
                    if !file.is_file() {
                        file = lists.join("ipset-all.txt");
                    }
                    assets::ordinary(&file, false)?;
                    ipsets::validate(&fs::read(file).map_err(|_| BAD)?)?
                }
            } else {
                "203.0.113.113/32\r\n".into()
            };
            out.files[3].insert(format!("{prefix}{IP}"), ip.into_bytes());
        }
        for (i, (kind, name, raw)) in data.files.iter().enumerate() {
            let (folder, file, _) = KINDS.get(*kind).ok_or(BAD)?;
            mods::valid(name)?;
            let dir = format!("mods/{folder}/{name}");
            let meta = data.metadata.get(i).ok_or(BAD)?;
            out.files[2].insert(format!("{dir}/mod.json"), bytes(meta)?);
            out.files[2].insert(format!("{dir}/{file}"), raw.as_bytes().to_vec());
        }
        if let Some(raw) = data.proxy_profile.as_ref().filter(|s| !s.is_empty()) {
            match object(raw.as_bytes()).and_then(|v| settings::proxy(&v)) {
                Ok(mut cfg) => {
                    if let Some(p) = c["tgPort"].as_u64().filter(|p| (1..=65535).contains(p)) {
                        cfg["port"] = p.into();
                    }
                    if let Some(v) = c["tgNoTls"].as_bool() {
                        cfg["no_secure"] = v.into();
                    }
                    out.files[4].insert(TG.into(), bytes(&cfg)?);
                }
                Err(_) => out.warn("Не удалось прочитать параметры TgWsProxy."),
            }
        }
        out.files[5] = tracks::load(&store::root(), c)?;
        out.defaults()
    }
    fn append_mods(&self, data: &mut Snapshot) -> Res<usize> {
        let mut keep = 0;
        let mut seen = data
            .files
            .iter()
            .map(|(i, name, _)| (*i, name.to_lowercase()))
            .collect::<BTreeSet<_>>();
        let mut left = self.files[2].len();
        for (path, raw) in &self.files[2] {
            let Some(parent) = path.strip_suffix("/mod.json") else {
                continue;
            };
            let (folder, name) = parent
                .strip_prefix("mods/")
                .and_then(|s| s.split_once('/'))
                .ok_or(BAD)?;
            let kind = KINDS.iter().position(|k| k.0 == folder).ok_or(BAD)?;
            mods::valid(name)?;
            let payload = self.files[2]
                .get(&format!("{parent}/{}", KINDS[kind].1))
                .ok_or("Мод неполный. Для импорта нужны описание и содержимое.")?;
            left = left.checked_sub(2).ok_or(BAD)?;
            if !seen.insert((kind, name.to_lowercase())) {
                keep += 1;
                continue;
            }
            if raw.len() > 128 * 1024 {
                return Err(BAD.into());
            }
            // Classic writes PascalCase. Use the same keys as .netfix-mod
            // and the bundled mods, including TargetFile for list routing.
            let meta = mods::package::canonical(object(raw)?).ok_or(BAD)?;
            if !meta["type"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(KINDS[kind].2))
            {
                return Err("Тип мода не совпадает с разделом".into());
            }
            data.metadata.push(meta);
            data.files
                .push((kind, name.to_owned(), text(payload)?.to_owned()));
        }
        if left != 0 {
            return Err("В архиве отсутствует описание мода".into());
        }
        if data.files.iter().map(|x| x.2.len()).sum::<usize>() > 14 * 1024 * 1024 {
            return Err("В профиле окажется больше 14 МБ модов".into());
        }
        Ok(keep)
    }
    fn set_zapret(&self, data: &mut Snapshot) -> Res<()> {
        let c = &mut data.settings;
        let original = c["zapretGeneration"] == 2;
        for v2 in [false, true] {
            let prefix = if v2 { "zapret/v2/" } else { "zapret/v1/" };
            let files = &self.files[3];
            if !files.keys().any(|key| key.starts_with(prefix)) {
                continue;
            }
            zapret::generation(c, v2);
            let flag = files
                .get(&format!("{prefix}{FLAG}"))
                .map(|b| text(b))
                .transpose()?
                .unwrap_or("");
            zapret::modes::import_flag(c, v2, flag)?;
            let personal = data.personal[v2 as usize].get_or_insert_with(Default::default);
            for (file, dest) in zapret::USER_FILES.into_iter().zip(personal.iter_mut()) {
                if let Some(raw) = files.get(&format!("{prefix}lists/{file}")) {
                    *dest = text(raw)?.to_owned();
                }
            }
            zapret::validate_personal(personal)?;
            if let Some(raw) = files.get(&format!("{prefix}{IP}")) {
                let ip = text(raw)?;
                let any = ip.is_empty();
                let full = !any && !ip.lines().any(|s| s.trim() == "203.0.113.113/32");
                c["fullIps"] = full.into();
                c["allIps"] = any.into();
                if full {
                    let slot = if v2 {
                        &mut data.ip_list
                    } else {
                        &mut data.ip_list_v1
                    };
                    *slot = Some(ipsets::validate(raw)?);
                }
            }
        }
        zapret::generation(c, original);
        Ok(())
    }
    fn prepare(&self, before: &Snapshot) -> Res<(Snapshot, String)> {
        self.prepare_traced(before, &mut "PROFILE")
    }
    fn prepare_traced(&self, before: &Snapshot, stage: &mut &'static str) -> Res<(Snapshot, String)> {
        if !self.importing || !self.selected.iter().any(|b| *b) {
            return Err(EMPTY.into());
        }
        let mut data = before.clone();
        let mut missing = 0;
        let mut kept = 0;
        let mut files = 0;
        for (i, group) in self.files.iter().enumerate() {
            if !self.selected[i] {
                continue;
            }
            if group.is_empty() {
                return Err(EMPTY.into());
            }
            *stage = ["SETTINGS", "STRATEGIES", "MODS", "ZAPRET", "TELEGRAM", "TRACKS"][i];
            files += group.len();
            match i {
                0 => {
                    if let Some(raw) = group.get(SETTINGS) {
                        settings::import(&mut data.settings, &object(raw)?)?;
                    }
                    if group.contains_key("appdata/.onboarded") {
                        data.settings["configured"] = true.into();
                    }
                }
                1 => {
                    for (i, key) in strategies::PATHS.iter().enumerate() {
                        if let Some(bytes) = group.get(*key) {
                            missing += usize::from(strategies::import(
                                &mut data.settings,
                                i == 1,
                                &object(bytes)?,
                                !self.results_only,
                            )?);
                        }
                    }
                }
                2 => kept = self.append_mods(&mut data)?,
                3 => self.set_zapret(&mut data)?,
                4 => {
                    let config = settings::proxy(&object(group.get(TG).ok_or(BAD)?)?)?;
                    data.settings["tgPort"] = config["port"].clone();
                    data.settings["tgNoTls"] =
                        config["no_secure"].as_bool().unwrap_or(false).into();
                    data.settings["tgPreset"] = Value::Null;
                    data.settings["tgBind"] = "127.0.0.1".into();
                    data.settings["tgManualRoutes"] = true.into();
                    data.proxy_profile = Some(config.to_string());
                }
                5 => {} // written only after explicit confirmation and a safety snapshot
                _ => return Err(BAD.into()),
            }
        }
        *stage = "PROFILE";
        preserve(&mut data, &before.settings)?;
        if serde_json::to_vec(&data).map_err(|_| BAD)?.len() > 15 * 1024 * 1024 {
            return Err(LARGE.into());
        }
        let mut note = format!("Импорт завершён · {files} файлов");
        if self.selected[2] {
            note += &format!(
                " · добавлено модов {}, оставлено своих {kept}",
                data.files.len() - before.files.len()
            );
        }
        if missing > 0 {
            note += ". Неизвестные стратегии остались в истории, текущий выбор сохранён.";
        }
        Ok((data, note))
    }
    pub fn apply(&self, c: &Value, account: Option<store::Account>) -> Res<(Restored, String)> {
        let root = store::root();
        let before = capture(&root, c, account)?;
        let (mut data, note) = self.prepare(&before)?;
        if !self.selected[4] {
            data.proxy_profile = None;
        }
        if !self.selected[3] {
            data.ip_list = None;
            data.ip_list_v1 = None;
            data.personal = [None, None];
        }
        let previous_count = before.files.len();
        snapshot_file(&root, before, super::Reason::Import)?;
        if self.selected[5] {
            tracks::merge(&root, &mut data.settings, &self.files[5])?;
        }
        switch_parts(&root, &data, Some(previous_count))?;
        Ok(((data.settings, data.account), note))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn new_root(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "transfer406-{label}-{}-{}",
            std::process::id(),
            super::super::timestamp().unwrap()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }
    #[test]
    fn classic_mod_fields_accept_both_casings_and_reject_ambiguous_types() {
        let root = new_root("mod-case");
        let before = super::super::snapshot(&root, super::super::defaults(), None).unwrap();
        let mut bundle = Bundle::default();
        let dir = "mods/hosts/Fixture";
        let key = format!("{dir}/mod.json");
        bundle.files[2].insert(format!("{dir}/list.txt"), b"192.0.2.1 test.invalid".to_vec());
        let classic = json!({
            "Type":"hosts", "Name":"Fixture", "Author":"Classic", "Version":"1",
            "Description":"Test", "Icon":"LucideGlobe", "RequiredBuild":null,
            "SourceFileName":"list.txt", "TargetFile":null, "FutureField":{"Test":42}
        });
        let expected = json!({
            "type":"hosts", "name":"Fixture", "author":"Classic", "version":"1",
            "description":"Test", "icon":"LucideGlobe", "requiredBuild":null,
            "sourceFileName":"list.txt", "targetFile":null, "FutureField":{"Test":42}
        });
        for meta in [&classic, &expected] {
            bundle.files[2].insert(key.clone(), bytes(meta).unwrap());
            let mut data = before.clone();
            assert_eq!(bundle.append_mods(&mut data).unwrap(), 0);
            assert_eq!(data.metadata, [expected.clone()]);
            assert_eq!(data.files[0].0, 2);
        }
        for meta in [
            json!({"Type":"list"}), json!({"Type":null}), json!({}),
            json!({"type":"hosts","Type":"list"}),
            json!({"type":"hosts","TargetFile":"a","targetFile":"b"}),
        ] {
            bundle.files[2].insert(key.clone(), bytes(&meta).unwrap());
            assert!(bundle.append_mods(&mut before.clone()).is_err());
        }
        fs::remove_dir(&root).unwrap();
    }

    #[test]
    fn selectable_transfer_rejects_bad_manifests_and_paths() {
        let root = new_root("checks");
        let mut c = super::super::defaults();
        c["discordRpc"] = true.into();
        c["vpnKey"] = "DO-NOT-INCLUDE".into();
        c["buttonScenario"] = json!({"cmd":"DO-NOT-INCLUDE"});
        c["customDns"] = json!([{"name":"Local","primary":"192.0.2.3","secondary":null,"doh":"https://dns.example.test/dns-query"}]);
        let mut snap = super::super::snapshot(&root, c, None).unwrap();
        snap.proxy_profile = Some(
            json!({"secret":"000102030405060708090a0b0c0d0e0f","host":"0.0.0.0","port":31445})
                .to_string(),
        );
        let mut b = Bundle::collect(&snap).unwrap();
        assert!(!b.selected[4]);
        b.selected = [true, false, false, false, false, false];
        let path = root.join("settings.netfix");
        b.write(&path).unwrap();
        let data = Bundle::read(&path, false).unwrap();
        assert_eq!(data.selected, b.selected);
        assert!(data.files[4].is_empty());
        let visible = text(&data.files[0][SETTINGS]).unwrap();
        assert!(!visible.contains("DO-NOT-INCLUDE") && !visible.contains("00010203"));
        assert!(visible.contains("dohTemplate"));
        let mut out = super::super::defaults();
        out["startVpn"] = false.into();
        settings::import(&mut out, &object(&data.files[0][SETTINGS]).unwrap()).unwrap();
        assert_eq!(
            out["customDns"][0]["doh"],
            "https://dns.example.test/dns-query"
        );
        assert_eq!(out["startVpn"], false);
        b.selected = [false; COUNT];
        assert!(b.write(&path).is_err());
        assert!(Bundle::read(&path, false).is_ok());
        let mut groups: [Files; COUNT] = Default::default();
        for p in [
            "appdata/../bad",
            "mods/lists/aux/list.txt",
            "appdata/settings.json:zone",
            "/absolute",
        ] {
            groups[0].clear();
            groups[0].insert(p.into(), b"{}".to_vec());
            let bytes = pack_files(&groups, [true; COUNT], "0.0.0", "").unwrap();
            assert!(Bundle::decode(&bytes).is_err());
        }
        let legacy = root.join("legacy.json");
        store::save(&legacy, b"{\"ValidConfigs\":[]}").unwrap();
        assert!(Bundle::read(&legacy, true).is_err());
        let mut legacy_cache = json!({"ValidConfigs":[{"Name":"general.bat","AveragePing":35}],"CurrentConfig":"general.bat","FavoriteConfigs":["general.bat"]});
        store::save(&legacy, &bytes(&legacy_cache).unwrap()).unwrap();
        let read = Bundle::read(&legacy, true).unwrap();
        assert!(read.files[1].contains_key(strategies::PATHS[1]));
        legacy_cache["CurrentConfig"] = "../outside.bat".into();
        store::save(&legacy, &bytes(&legacy_cache).unwrap()).unwrap();
        assert!(Bundle::read(&legacy, true).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn rollback_and_legacy_favorites() {
        let mut c = super::super::defaults();
        strategies::toggle(&mut c, true, "general");
        assert!(strategies::favorite(&c, true, "general"));
        assert!(!strategies::favorite(&c, false, "general"));
        strategies::toggle(&mut c, true, "general");
        assert!(!strategies::favorite(&c, true, "general"));
        let root = new_root("revert");
        let mut before = super::super::snapshot(&root, c.clone(), None).unwrap();
        store::save(&root.join("settings.json"), b"before").unwrap();
        before
            .files
            .push((1, "Test".into(), "new.example.test".into()));
        before.metadata.push(json!({"type":"list"}));
        mods::create(&root, 1, "Test", "kept.example.test").unwrap();
        assert!(switch_parts(&root, &before, Some(0)).is_err());
        assert_eq!(mods::read(&root, 1, "Test").unwrap(), "kept.example.test");
        assert_eq!(fs::read(root.join("settings.json")).unwrap(), b"before");
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    #[ignore = "WPF 403 interchange in isolated guest only"]
    fn vm_wpf() {
        assert!(updates::isolated_guest());
        let base = assets::base().unwrap();
        assert!(
            base.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("Rust406UpdatesEngine")
        );
        let root = store::root();
        fs::create_dir_all(&root).unwrap();
        assert!(!root.join("servers.dat").exists());
        fs::write(root.join("servers.dat"), b"preserve-the-local-file").unwrap();
        let mut c = super::super::defaults();
        c["startVpn"] = false.into();
        c["discordRpc"] = false.into();
        c["buttonScenario"] = json!({"private":"DO-NOT-EXPORT"});
        mods::create(&root, 2, "Keep", "192.0.2.2 mine.test").unwrap();
        let original_tg = tg::read_config(&crate::updates::runtime::active().unwrap()).unwrap();
        let mut pack = Bundle::read(&base.join("from-403.netfix"), true).unwrap();
        assert_eq!(pack.selected, [true, true, true, true, false, true]);
        let (preview, _) = pack.prepare(&capture(&root, &c, None).unwrap()).unwrap();
        assert_eq!(preview.proxy_profile.as_deref(), Some(original_tg.as_str()));
        pack.toggle(4);
        let ((mut conf, _), line) = pack.apply(&c, None).unwrap();
        println!("{line}");
        for name in ["classicHomeLayout", "homeBackground", "hideGlobe"] {
            assert!(conf.get(name).is_none(), "{name} came back after importing WPF");
        }
        assert_eq!(conf["soundVolume"], 37);
        assert_eq!(conf["tgPort"], 31445);
        assert_eq!(conf["tgNoTls"], true);
        assert_eq!(conf["enableVpn"], false);
        assert_eq!(conf["startVpn"], false);
        assert_eq!(conf["discordRpc"], false);
        assert_eq!(conf["buttonScenario"], c["buttonScenario"]);
        assert_eq!(
            fs::read(root.join("servers.dat")).unwrap(),
            b"preserve-the-local-file"
        );
        assert!(super::super::history().iter().any(|e| e.automatic));
        assert!(strategies::favorite(&conf, true, "general"));
        assert_eq!(strategies::score(&conf, true, "general"), Some((3, 3, 42)));
        assert_eq!(
            zapret::personal(&root, true).unwrap()[0],
            "# comment\r\none.example.test\r\n"
        );
        assert_eq!(
            mods::metadata(&root, 1, "Example").unwrap()["author"],
            "Fixture"
        );
        assert!(mods::read(&root, 2, "Keep").unwrap().contains("mine.test"));
        assert!(zapret::Choice::from(&conf).full && zapret::Choice::from(&conf).games == 2);
        assert_eq!(
            zapret::Choice::from(&conf).ports,
            ["31000-32000,32443", "2050,3000-4096"]
        );
        zapret::generation(&mut conf, false);
        assert!(!zapret::Choice::from(&conf).full && zapret::Choice::from(&conf).games == 1);
        zapret::generation(&mut conf, true);
        let mut outgoing = Bundle::export(&conf).unwrap();
        assert_eq!(outgoing.selected, [true, true, true, true, false, true]);
        assert_eq!(outgoing.files[5], pack.files[5]);
        assert_eq!(outgoing.files[5].len(), 2);
        assert!(outgoing.files[5].contains_key("appdata/levels/demo/level.json"));
        assert!(!root.join("levels").exists() && !root.join("osu_levels").exists());
        outgoing.toggle(4);
        outgoing.write(&base.join("from-rust.netfix")).unwrap();
        let mut entries = 0;
        updates::unpack(
            &fs::read(base.join("from-rust.netfix")).unwrap(),
            LIMIT,
            |_, data| {
                let s = text(data)?;
                assert!(!s.contains("DO-NOT-") && !s.contains("preserve-the-local-file"));
                entries += 1;
                Ok(())
            },
        )
        .unwrap();
        println!("Rust WPF round-trip and safety copy verified, {entries} archive entries");
        // Verify that the previous proxy config and both user lists are
        // restored together with the encrypted pre-import profile.
        let entry = super::super::history()
            .into_iter()
            .find(|e| e.automatic)
            .unwrap();
        let before = entry.read(&root).unwrap();
        let mut saved = before.clone();
        saved.account = None;
        super::super::switch(&root, &saved).unwrap();
        let reverted: Value =
            serde_json::from_slice(&fs::read(root.join("settings.json")).unwrap()).unwrap();
        assert!(tracks::load(&root, &reverted).unwrap().is_empty());
        assert_eq!(
            tg::read_config(&crate::updates::runtime::active().unwrap()).unwrap(),
            original_tg
        );
        assert!(
            zapret::personal(&root, true)
                .unwrap()
                .iter()
                .all(String::is_empty)
        );
        assert!(!mods::list(&root, 1).contains(&"Example".to_owned()));
        println!("Pre-import proxy configuration and user lists restored");
    }
}
