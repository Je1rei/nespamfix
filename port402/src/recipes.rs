//! Exact declarative codec for WPF 403's built-in templates. The reference
//! table is compiled into this binary. No input text becomes an argument.
//! No .bat file is installed or executed, even during WPF interoperability tests.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;
type Res<T> = Result<T, String>;
const BAD: &str = "Рецепт не совпадает с шаблонами Nespamfix 403";
const LEGACY: &str = "www.youtube.com,discord.com";
const MODES: [&str; 4] = ["Off", "Media", "Cloud", "All"];
const NAMES: [&str; 4] = ["выключен", "медиа", "облако", "медиа и облако"];
#[derive(Deserialize)]
struct Catalog {
    domains: String,
    candidates: Vec<Candidate>,
    variants: Vec<Variant>,
}
#[derive(Deserialize)]
struct Candidate {
    #[serde(rename = "Name")]
    name: String,
    slug: String,
    profiles: Vec<String>,
    batch: usize,
}
#[derive(Deserialize)]
struct Variant {
    mode: u8,
    alt: u8,
    n: u8,
    text: String,
    testing: String,
    launch: String,
}
fn catalog() -> &'static Catalog {
    static TABLE: OnceLock<Catalog> = OnceLock::new();
    TABLE.get_or_init(|| {
        serde_json::from_str(include_str!("../data/wpf403-recipes.json"))
            .expect("WPF reference table")
    })
}
fn known(slug: &str) -> Res<&'static Candidate> {
    catalog()
        .candidates
        .iter()
        .find(|c| c.slug == slug)
        .ok_or_else(|| BAD.to_owned())
}
fn variant(mode: u8, alt: u8, n: u8) -> Res<&'static Variant> {
    catalog()
        .variants
        .iter()
        .find(|v| (v.mode, v.alt, v.n) == (mode, alt, n))
        .ok_or_else(|| BAD.to_owned())
}
pub fn launch_profiles(mode: u8, alt: u8, n: u8, testing: bool) -> Res<&'static str> {
    let v = variant(mode, alt, n)?;
    Ok(if testing { &v.testing } else { &v.launch })
}
fn required<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d)
}
fn zero(n: &u8) -> bool {
    *n == 0
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "PascalCase")]
pub struct Recipe {
    base: String,
    #[serde(deserialize_with = "required")]
    second: Option<String>,
    mask: u8,
    mode: u8,
    alternate: u8,
    #[serde(default, skip_serializing_if = "zero")]
    pub community: u8,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Verified {
    pub recipe: Recipe,
    pub legacy: bool,
}
pub struct Rendered {
    pub slug: String,
    pub title: String,
    pub hash: String,
}
impl Rendered {
    pub fn id(&self) -> String {
        format!("autogen_{}", &self.hash[..24])
    }
}
fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}
fn rule(domains: &str, c: &Candidate) -> String {
    let mut value = format!(
        "--filter-tcp=443 --filter-l7=tls --hostlist-domains={domains} --payload=tls_client_hello"
    );
    for token in &c.profiles {
        value.push_str(" --lua-desync=");
        value.push_str(token)
    }
    value
}
const BASE: &str =
    r"--wf-tcp-out=443 --lua-init=@..\lua\zapret-lib.lua --lua-init=@..\lua\zapret-antidpi.lua";
impl Verified {
    fn parts(&self) -> Res<(String, String, String)> {
        let r = &self.recipe;
        let c = known(&r.base)?;
        let all = &catalog().domains;
        let mut slug = c.slug.clone();
        let mut title = c.name.clone();
        let body = if let Some(other) = &r.second {
            if self.legacy || !(1..15).contains(&r.mask) {
                return Err(BAD.into());
            }
            let second = known(other)?;
            let mut yes = vec![];
            let mut no = vec![];
            for (i, s) in all.split(',').enumerate() {
                if r.mask & (1 << i) != 0 {
                    yes.push(s)
                } else {
                    no.push(s)
                }
            }
            let selected = yes.join(",");
            let key = format!(
                "{all}|{selected}|{}|{}",
                c.profiles.join(" "),
                second.profiles.join(" ")
            );
            let hash = digest(&key)[..12].to_ascii_lowercase();
            slug = format!("split-{hash}");
            title = format!("Раздельные правила · {hash}");
            format!(
                "{} --new {}",
                rule(&selected, second),
                rule(&no.join(","), c)
            )
        } else {
            if r.mask != 0 {
                return Err(BAD.into());
            }
            rule(if self.legacy { LEGACY } else { all }, c)
        };
        Ok((slug, title, body))
    }
    pub fn render(&self) -> Res<Rendered> {
        let r = &self.recipe;
        let v = variant(r.mode, r.alternate, r.community)?;
        let (mut slug, mut title, body) = self.parts()?;
        let mode = MODES[r.mode as usize];
        let alt = MODES[r.alternate as usize];
        let mut marker = String::new();
        if r.mode != 0 {
            marker = format!("rem Nespamfix Steam: {mode} {alt}\r\n");
            slug.push_str(&format!("-steam-{}", mode.to_ascii_lowercase()));
            title.push_str(&format!(" · Steam ({})", NAMES[r.mode as usize]));
        }
        if r.alternate != 0 {
            slug.push_str(&format!("-alt-{}", alt.to_ascii_lowercase()));
            title.push_str(&format!(" · вариант 2 ({})", NAMES[r.alternate as usize]));
        }
        if r.community != 0 {
            slug.push_str(&format!("-c{}", r.community + 1));
            title.push_str(&format!(" · сообщество {}", r.community + 1));
        }
        // Compute the canonical CRLF digest in memory for StrategyShare.Resolve.
        let reference = format!(
            "{marker}@echo off\r\nsetlocal\r\nset \"BIN=%~dp0bin\\\"\r\ncd /d \"%BIN%\" || exit /b 1\r\nstart \"\" /min \"%BIN%winws2.exe\" {BASE} {}{body}\r\n",
            v.text
        );
        Ok(Rendered {
            slug,
            title,
            hash: digest(&reference),
        })
    }
    pub fn check(&self, id: &str) -> Res<Rendered> {
        let out = self.render()?;
        if out.id() != id {
            return Err(BAD.into());
        }
        Ok(out)
    }
    pub fn resolve(recipe: Recipe, name: &str, hash: &str, format: u8) -> Res<Self> {
        if format != if recipe.community == 0 { 1 } else { 2 } {
            return Err(BAD.into());
        }
        let mut result = Self {
            recipe,
            legacy: false,
        };
        for legacy in [false, true] {
            if legacy && result.recipe.second.is_some() {
                break;
            }
            result.legacy = legacy;
            let v = result.render()?;
            if name == v.slug && hash == v.hash {
                return Ok(result);
            }
        }
        Err(BAD.into())
    }
    pub fn options(&self, steam: u8) -> (u8, u8) {
        (
            self.recipe.alternate & steam,
            if steam & 1 != 0 {
                self.recipe.community
            } else {
                0
            },
        )
    }
    pub fn arguments(&self, id: &str) -> Res<Vec<String>> {
        self.check(id)?;
        let (_, _, mut body) = self.parts()?;
        if self.legacy {
            body = body.replace(LEGACY, "www.youtube.com,discord.com,i.ytimg.com")
        }
        Ok(BASE
            .split_ascii_whitespace()
            .map(|t| t.replace('\\', "/"))
            .chain(body.split_ascii_whitespace().map(str::to_owned))
            .collect())
    }
}
pub fn builtins(steam: u8) -> Vec<(usize, Verified)> {
    catalog()
        .candidates
        .iter()
        .map(|c| {
            (
                c.batch,
                Verified {
                    recipe: Recipe {
                        base: c.slug.clone(),
                        second: None,
                        mask: 0,
                        mode: steam,
                        alternate: 0,
                        community: 0,
                    },
                    legacy: false,
                },
            )
        })
        .collect()
}
pub fn saved(c: &serde_json::Value, id: &str) -> Option<Verified> {
    if !id.starts_with("autogen_") {
        return None;
    }
    let v: Verified = serde_json::from_value(c["generatedStrategies"].get(id)?.clone()).ok()?;
    v.check(id).ok()?;
    Some(v)
}
pub fn all(c: &serde_json::Value) -> Vec<String> {
    c["generatedStrategies"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .take(128)
        .filter(|k| saved(c, k).is_some())
        .cloned()
        .collect()
}
pub fn add(c: &mut serde_json::Value, id: &str, recipe: &Verified) -> Res<()> {
    recipe.check(id)?;
    let saved = &mut c["generatedStrategies"];
    if saved.is_null() {
        *saved = serde_json::json!({})
    }
    let map = saved.as_object_mut().ok_or(BAD)?;
    if !map.contains_key(id) && map.len() >= 128 {
        return Err("В списке уже 128 сгенерированных стратегий".into());
    }
    map.insert(
        id.to_owned(),
        serde_json::to_value(recipe).map_err(|_| BAD)?,
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_matches_independent_ref() {
        let reference = include_bytes!("../data/wpf403-recipes.json");
        assert_eq!(
            digest(std::str::from_utf8(reference).unwrap()),
            "49484334F6054EDB2F655854F83564408235BA77BB9B4B937F91FE4AE0F78C86"
        );
        assert_eq!(catalog().candidates.len(), 23);
        assert_eq!(catalog().variants.len(), 75);
        for v in &catalog().variants {
            for arg in v
                .launch
                .split_ascii_whitespace()
                .chain(v.testing.split_ascii_whitespace())
            {
                assert!(arg.starts_with("--"));
                assert!(!arg.contains(['\\', '/', '"', '%', '\0']));
            }
        }
    }
    #[test]
    fn reject_modified_recipe_or_path() {
        let mut c = serde_json::json!({});
        let mut v = builtins(3).remove(0).1;
        let r = v.render().unwrap();
        let key = r.id();
        add(&mut c, &key, &v).unwrap();
        assert!(saved(&c, &key).is_some());
        for bad in ["..\\file.bat", "--lua-init=bad", "unknown"] {
            let mut broken = v.clone();
            broken.recipe.base = bad.into();
            assert!(broken.render().is_err());
            assert!(add(&mut c, &key, &broken).is_err())
        }
        v.recipe.mask = 3;
        assert!(v.render().is_err());
        v.recipe.mask = 0;
        v.recipe.community = 255;
        assert!(v.render().is_err());
        c["generatedStrategies"][&key]["recipe"]["Base"] = serde_json::json!("another");
        assert!(saved(&c, &key).is_none());
    }
}

// Only IDs from the built-in catalog can participate in a saved WPF split.
// A trial never consumes an expression from a package or report.
impl Verified {
    pub fn mode(&self) -> u8 {
        self.recipe.mode
    }
    pub fn split(&self) -> bool {
        self.recipe.second.is_some()
    }
    pub fn plain(&self) -> bool {
        !self.split() && self.recipe.alternate == 0 && self.recipe.community == 0 && !self.legacy
    }
    pub fn paired(&self, other: &Self, mask: u8) -> Option<Self> {
        if !self.plain()
            || !other.plain()
            || self.mode() != other.mode()
            || !(1..15).contains(&mask)
        {
            return None;
        }
        let mut pair = self.clone();
        pair.recipe.second = Some(other.recipe.base.clone());
        pair.recipe.mask = mask;
        pair.render().ok().map(|_| pair)
    }
    pub fn alternative(&self, media: bool, cloud: bool, community: bool) -> Option<Self> {
        let mut v = self.clone();
        let r = &mut v.recipe;
        r.alternate |= r.mode & ((media as u8) | ((cloud as u8) << 1));
        if community && variant(r.mode, r.alternate, r.community.saturating_add(1)).is_ok() {
            r.community += 1
        }
        if v == *self {
            return None;
        }
        v.render().ok().map(|_| v)
    }
}
pub fn queue(mode: u8) -> Vec<Verified> {
    let mut rows = builtins(mode);
    rows.sort_by_key(|(batch, _)| *batch);
    let mut list = rows.into_iter().map(|(_, v)| v).collect::<Vec<_>>();
    let find = |s: &str| list.iter().find(|r| r.recipe.base == s);
    if let (Some(a), Some(b)) = (find("fakeddisorder-domen"), find("fake-multisplit-domen"))
        && let Some(pair) = a.paired(b, 14)
    {
        list.insert(0, pair)
    }
    list
}
