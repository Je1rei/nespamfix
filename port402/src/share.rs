//! WPF 403 interchange for stock and generated strategies. A package is a reference into
//! the pinned catalogue, never a path, shell program or command line.
use crate::{assets, zapret};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
const INVALID: &str = "Файл .nespam повреждён или создан для другого комплекта Zapret";
use crate::zapret::recipes::{self, Recipe, Verified};
const LIMIT: u64 = 262144;
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    pub games: u8,
    pub steam: u8,
    pub generated: Option<Verified>,
    digest: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
struct Package {
    format: u8,
    generation: u8,
    name: String,
    sha256: String,
    game: u8,
    steam: u8,
    #[serde(deserialize_with = "required_auto")]
    auto: Option<Recipe>,
}
fn required_auto<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Recipe>, D::Error> {
    Option::deserialize(d)
}
impl Item {
    pub(crate) fn selection_key(&self) -> impl std::hash::Hash + '_ {
        (&self.name, &self.digest, self.games, self.steam)
    }
    pub fn from_settings(c: &serde_json::Value, name: &str) -> Option<Self> {
        let choice = zapret::Choice::from(c);
        let generated = choice.v2.then(|| recipes::saved(c, name)).flatten();
        let digest = if let Some(v) = &generated {
            v.check(name).ok()?.hash
        } else {
            zapret::stock_digest(choice.v2, name)?
        };
        Some(Self {
            name: name.into(),
            games: choice.games,
            steam: choice.steam,
            generated,
            digest,
        })
    }
    pub fn title(&self) -> String {
        self.generated
            .as_ref()
            .and_then(|v| v.check(&self.name).ok())
            .map(|r| r.title)
            .unwrap_or_else(|| self.name.clone())
    }
    pub fn add(&self, c: &mut serde_json::Value, v2: bool) -> Result<(), String> {
        self.package(v2)?;
        if let Some(recipe) = &self.generated {
            recipes::add(c, &self.name, recipe)?
        }
        Ok(())
    }
    pub fn update(&self, c: &mut zapret::Choice) -> Result<(), String> {
        self.package(c.v2)?;
        c.name = self.name.clone();
        c.steam = self.steam;
        c.games = self.games;
        c.custom = None;
        c.generated = self.generated.clone();
        Ok(())
    }
    pub fn assign(&self, c: &mut serde_json::Value) -> Result<(), String> {
        let v2 = c["zapretGeneration"] == 2;
        self.add(c, v2)?;
        c[if v2 { "strategyV2" } else { "strategy" }] = self.name.clone().into();
        c[if v2 { "customV2" } else { "customV1" }] = serde_json::Value::Null;
        c["gameFilter"] = self.games.into();
        if v2 {
            c["steam"] = self.steam.into()
        }
        Ok(())
    }
    fn package(&self, v2: bool) -> Result<Package, String> {
        if self.steam > 3 || !v2 && (self.steam != 0 || self.generated.is_some()) {
            return Err(INVALID.into());
        }
        let (name, sha256, auto) = if let Some(v) = &self.generated {
            let r = v.check(&self.name)?;
            (r.slug, r.hash, Some(v.recipe.clone()))
        } else {
            (
                format!("{}.bat", self.name),
                zapret::stock_digest(v2, &self.name).ok_or(INVALID)?,
                None,
            )
        };
        if self.digest != sha256 {
            return Err("Версия стратегии изменилась. Откройте файл заново.".into());
        }
        Ok(Package {
            format: if auto.as_ref().is_some_and(|r| r.community != 0) {
                2
            } else {
                1
            },
            generation: if v2 { 2 } else { 1 },
            name,
            sha256,
            game: *[0, 2, 3, 1].get(self.games as usize).ok_or(INVALID)?,
            steam: self.steam,
            auto,
        })
    }
}
#[cfg(test)]
fn encode(v2: bool, name: &str, games: u8, steam: u8) -> Result<Vec<u8>, String> {
    encode_many(
        v2,
        &[Item {
            name: name.into(),
            games,
            steam,
            generated: None,
            digest: zapret::stock_digest(v2, name).ok_or(INVALID)?,
        }],
    )
}
pub fn encode_many(v2: bool, items: &[Item]) -> Result<Vec<u8>, String> {
    if !(1..=64).contains(&items.len()) {
        return Err("Выберите от 1 до 64 стратегий".into());
    }
    let packs = items
        .iter()
        .map(|i| i.package(v2))
        .collect::<Result<Vec<_>, _>>()?;
    let bytes = if packs.len() == 1 {
        serde_json::to_vec_pretty(&packs[0])
    } else {
        serde_json::to_vec_pretty(&packs)
    }
    .map_err(|_| INVALID)?;
    if bytes.len() > LIMIT as usize {
        return Err(INVALID.into());
    }
    Ok(bytes)
}
fn add(items: &mut Vec<Item>, entry: Item) -> Result<(), String> {
    if let Some(old) = items.iter().find(|f| f.name == entry.name) {
        if old != &entry {
            return Err(
                "Для одной стратегии указаны разные настройки. Откройте файлы по отдельности."
                    .into(),
            );
        }
    } else {
        if items.len() == 64 {
            return Err("За один раз можно выбрать до 64 стратегий".into());
        }
        items.push(entry)
    }
    Ok(())
}
fn decode(bytes: &[u8], v2: bool) -> Result<Vec<Item>, String> {
    if !(2..=LIMIT as usize).contains(&bytes.len()) {
        return Err(INVALID.into());
    }
    let list: Vec<&[u8]> = if bytes.iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'[') {
        let elements: Vec<&serde_json::value::RawValue> =
            serde_json::from_slice(bytes).map_err(|_| INVALID)?;
        elements
            .into_iter()
            .map(|value| value.get().as_bytes())
            .collect()
    } else {
        vec![bytes]
    };
    if !(1..=64).contains(&list.len()) {
        return Err(INVALID.into());
    }
    let mut items = Vec::new();
    for raw in list {
        if raw.len() > 8192 {
            return Err(INVALID.into());
        }
        let p: Package = serde_json::from_slice(raw).map_err(|_| INVALID)?;
        if p.generation != if v2 { 2 } else { 1 } {
            return Err("Выберите соответствующее поколение Zapret в настройках".into());
        }
        if p.name.is_empty()
            || p.name.encode_utf16().count() > 100
            || p.sha256.len() != 64
            || p.steam > 3
            || !v2 && (p.steam != 0 || p.auto.is_some())
        {
            return Err(INVALID.into());
        }
        let games = *[0, 3, 1, 2].get(p.game as usize).ok_or(INVALID)?;
        let (name, generated) = if let Some(raw) = p.auto {
            let v = Verified::resolve(raw, &p.name, &p.sha256, p.format)?;
            (v.render()?.id(), Some(v))
        } else {
            if p.format != 1 {
                return Err(INVALID.into());
            }
            let name = zapret::names(v2)
                .find(|name| format!("{name}.bat").eq_ignore_ascii_case(&p.name))
                .ok_or(INVALID)?;
            if !zapret::stock_digest(v2, &name).is_some_and(|sha| sha == p.sha256) {
                return Err(
                    "У вас другая версия стратегии. Сверьте версии Zapret с отправителем.".into(),
                );
            }
            (name, None)
        };
        add(
            &mut items,
            Item {
                name,
                games,
                steam: p.steam,
                generated,
                digest: p.sha256,
            },
        )?;
    }
    Ok(items)
}
pub fn load_many(paths: &[std::path::PathBuf], v2: bool) -> Result<Vec<Item>, String> {
    if !(1..=64).contains(&paths.len()) {
        return Err("Выберите от 1 до 64 файлов .nespam".into());
    }
    let mut out = vec![];
    for path in paths {
        for value in load(path, v2)? {
            add(&mut out, value)?
        }
    }
    Ok(out)
}
fn extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("nespam"))
}
pub fn load(path: &Path, v2: bool) -> Result<Vec<Item>, String> {
    if !extension(path) {
        return Err("Выберите файл .nespam".into());
    }
    assets::ordinary(path, false)?;
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| INVALID)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    decode(&bytes, v2)
}
pub fn save(path: &Path, data: &[u8]) -> Result<(), String> {
    let out = if path.extension().is_none() {
        path.with_extension("nespam")
    } else {
        path.to_owned()
    };
    if !extension(&out) {
        return Err("Сохраните файл с расширением .nespam".into());
    }
    let mut f =
        File::create_new(out).map_err(|_| "Не удалось создать файл. Укажите свободное имя.")?;
    f.write_all(data)
        .and_then(|_| f.sync_all())
        .map_err(|_| "Ошибка сохранения стратегии".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wpf_stock_strategies_round_trip() {
        for v2 in [false, true] {
            for name in zapret::names(v2) {
                for games in 0..4 {
                    let steam = if v2 { games } else { 0 };
                    let bytes = encode(v2, &name, games, steam).unwrap();
                    assert_eq!(
                        decode(&bytes, v2).unwrap(),
                        [Item {
                            name: name.clone(),
                            games,
                            steam,
                            generated: None,
                            digest: zapret::stock_digest(v2, &name).unwrap()
                        }]
                    );
                    assert!(decode(&bytes, !v2).is_err());
                }
            }
        }
        let sample=br#"{"Format":1,"Generation":1,"Name":"general.bat","Sha256":"2C0723BE1D3539A70392607B9CF2EF590EFCCEEC8E6139B1A0D2984EA1DA1947","Game":1,"Steam":0,"Auto":null}"#;
        assert_eq!(decode(sample, false).unwrap()[0].games, 3);
    }
    #[test]
    fn refuses_unknown_or_ambiguous_exchange_data() {
        let data = String::from_utf8(encode(true, "general", 0, 0).unwrap()).unwrap();
        for bad in [
            data.replace("general.bat", "..\\general.bat"),
            data.replace("general.bat", "other.bat"),
            data.replace("7D0A422C", "FFFF0000"),
            data.replace("\"Format\": 1", "\"Format\": 1,\"Format\": 1"),
            data.replace("\"Game\": 0", "\"Game\": 4"),
            data.replace("\"Steam\": 0", "\"Steam\": 4"),
            data.replace("null", "{}"),
            data.replace("\"Auto\"", "\"Args\""),
            "[]".into(),
        ] {
            assert!(decode(bad.as_bytes(), true).is_err());
        }
        let grouped = format!("[{data},{data}]");
        assert_eq!(decode(grouped.as_bytes(), true).unwrap().len(), 1);
        assert!(decode(&vec![0; LIMIT as usize + 1], true).is_err());
        let oversized = format!(
            "[{}]",
            data.replacen('{', &format!("{{{}", " ".repeat(8193)), 1)
        );
        assert!(decode(oversized.as_bytes(), true).is_err());
        assert!(
            decode(
                format!("[{}]", vec![data.clone(); 65].join(",")).as_bytes(),
                true
            )
            .is_err()
        );
        assert!(
            decode(
                format!("[{data},{}]", data.replace("\"Steam\": 0", "\"Steam\": 2")).as_bytes(),
                true
            )
            .is_err()
        );
    }

    #[test]
    #[ignore = "Uses independent WPF 403 serializer in a fresh guest folder"]
    fn vm_wpf() {
        assert_eq!(std::env::var("COMPUTERNAME").unwrap(), "DESKTOP-BEKIN16");
        let parent = assets::base().unwrap().join("Share403");
        let reference = std::fs::read(parent.join("catalog.json")).unwrap();
        assert_eq!(reference, include_bytes!("../data/wpf403-recipes.json"));
        let mut settings = serde_json::json!({"zapretGeneration":2});
        let mut totals = [0; 2];
        for f in std::fs::read_dir(&parent).unwrap() {
            let entry = f.unwrap();
            let path = entry.path();
            if !extension(&path) {
                continue;
            }
            let base = path.file_name().unwrap().to_str().unwrap();
            let v2 = base.starts_with("auto") || base.ends_with("2.nespam");
            let inputs = load(&path, v2).unwrap_or_else(|e| panic!("{base}: {e}"));
            for item in &inputs {
                totals[item.generated.is_some() as usize] += 1;
                settings["zapretGeneration"] = serde_json::json!(if v2 { 2 } else { 1 });
                item.assign(&mut settings).unwrap();
                let saved = Item::from_settings(&settings, &item.name).unwrap();
                assert_eq!(&saved, item);
            }
            let encoded = encode_many(v2, &inputs).unwrap();
            save(&parent.join(format!("returned-{base}")), &encoded).unwrap();
        }
        assert_eq!(totals, [48, 112]);
        let paths = [parent.join("one2.nespam"), parent.join("stock2.nespam")];
        assert_eq!(load_many(&paths, true).unwrap().len(), 24);
        println!(
            "WPF to Rust: {} stock, {} strict generated references. No scripts executed.",
            totals[0], totals[1]
        );
    }
}
