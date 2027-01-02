//! Integer selectors for the public site checks shipped with WPF 403.
//! The catalog, including the host for each ID, is part of the slot digest.
//! User preferences cannot extend the catalog or supply addresses.
use super::Target;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const VIDEO: &str = "redirector.googlevideo.com";
const MAX: usize = 64;
pub(crate) const METHODS: u8 = 12;
pub(crate) const CONTROL: &str = "site:https://example.com/";

fn authority(t: &Target) -> Option<&str> {
    t.url
        .strip_prefix("https://")?
        .split(['/', '?', '#'])
        .next()
}

fn host(t: &Target) -> Option<&str> {
    let authority = authority(t)?;
    // The WPF Twitch socket probe spells out the default TLS port.
    // Keep rejecting other ports and never store a port as part of a host.
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    (!host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .as_bytes()
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        }))
    .then_some(host)
}
fn names() -> &'static [&'static str] {
    static NAMES: OnceLock<Vec<&'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        // V3 profiles persist site IDs. Keep 0 for video and all previously
        // recognised unqualified names in their original order. New names
        // present only with an explicit HTTPS port must be appended.
        let mut plain = BTreeSet::new();
        let mut explicit = BTreeSet::new();
        for t in super::catalog().iter().filter(|t| t.site_eligible()) {
            if let Some(domain) = host(t) {
                if authority(t) == Some(domain) {
                    plain.insert(domain);
                } else {
                    explicit.insert(domain);
                }
            }
        }
        explicit.retain(|d| !plain.contains(d));
        if plain.len() + explicit.len() > MAX || !plain.remove(VIDEO) {
            return Vec::new();
        }
        std::iter::once(VIDEO)
            .chain(plain)
            .chain(explicit)
            .collect()
    })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Site(u8);
impl Site {
    pub fn name(self) -> &'static str {
        names()[self.0 as usize]
    }
    pub fn video(self) -> bool {
        self.0 == 0
    }
    pub fn includes(self, target: &Target) -> bool {
        host(target) == Some(self.name())
    }
}

impl Target {
    fn site_eligible(&self) -> bool {
        self.key.strip_prefix("site:") == Some(self.url.as_str())
            && matches!(
                self.group.as_str(),
                "Discord"
                    | "YouTube"
                    | "GitHub"
                    | "Twitch"
                    | "Epic Games"
                    | "Вход, чат и площадки"
                    | "Загрузка игр и клиента"
                    | "Облако и сохранения"
                    | "Cloudflare"
            )
    }
    pub fn site(&self) -> Option<Site> {
        if !self.site_eligible() {
            return None;
        }
        let domain = host(self)?;
        names()
            .iter()
            .position(|&s| s == domain)
            .map(|p| Site(p as u8))
    }
    pub fn steam_change(&self) -> u8 {
        if self.mode == 1 {
            1
        } else if matches!(self.key.as_str(), "CloudS3" | "CloudAzureSweden") {
            2
        } else {
            0
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<(u8,u8)>", into = "Vec<(u8,u8)>")]
pub(crate) struct Selection([u8; MAX]);
impl Default for Selection {
    fn default() -> Self {
        Self([0; MAX])
    }
}
impl TryFrom<Vec<(u8, u8)>> for Selection {
    type Error = &'static str;
    fn try_from(entries: Vec<(u8, u8)>) -> Result<Self, Self::Error> {
        let mut selected = Self::default();
        for (id, method) in entries {
            if id as usize >= names().len()
                || !(1..=METHODS).contains(&method)
                || selected.0[id as usize] != 0
            {
                return Err("Повторяющийся или неизвестный вариант сайта.");
            }
            selected.0[id as usize] = method;
        }
        Ok(selected)
    }
}
impl From<Selection> for Vec<(u8, u8)> {
    fn from(s: Selection) -> Self {
        s.entries().map(|(site, method)| (site.0, method)).collect()
    }
}
impl Selection {
    pub fn empty(&self) -> bool {
        self.0.iter().all(|&n| n == 0)
    }
    pub fn entries(&self) -> impl Iterator<Item = (Site, u8)> + '_ {
        self.0
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, n)| *n != 0)
            .map(|(i, n)| (Site(i as u8), n))
    }
    pub fn get(&self, site: Site) -> u8 {
        self.0[site.0 as usize]
    }
    pub fn updated(mut self, site: Site, offset: u8) -> Self {
        self.0[site.0 as usize] = (self.get(site) + offset) % (METHODS + 1);
        self
    }
    pub fn summary(&self) -> String {
        let mut items = self.entries();
        let Some((site, m)) = items.next() else {
            return String::new();
        };
        let rest = items.count();
        if rest > 0 {
            format!("сайтов {}", rest + 1)
        } else if site.video() {
            format!("видео {m}")
        } else {
            format!("{} · {m}", site.name())
        }
    }
    pub fn difference(&self, older: &Self) -> Option<Site> {
        let mut changes = self
            .0
            .iter()
            .zip(older.0.iter())
            .enumerate()
            .filter(|(_, (a, b))| a != b);
        let id = changes.next()?.0;
        changes.next().is_none().then_some(Site(id as u8))
    }
    pub fn grouped(&self) -> (u8, Vec<(u8, Vec<&'static str>)>) {
        let mut groups = Vec::<(u8, Vec<&'static str>)>::new();
        let mut index = BTreeMap::<u8, usize>::new();
        for (site, method) in self.entries().filter(|(s, _)| !s.video()) {
            let at = index.entry(method).or_insert_with(|| {
                groups.push((method, Vec::new()));
                groups.len() - 1
            });
            groups[*at].1.push(site.name());
        }
        (self.0[0], groups)
    }
    pub fn video_host() -> &'static str {
        VIDEO
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_https_keeps_the_existing_site_ids_and_rejects_other_ports() {
        let catalog = super::super::catalog();
        let old: BTreeSet<_> = catalog
            .iter()
            .filter(|t| t.site_eligible())
            .filter_map(authority)
            .filter(|d| *d != VIDEO && !d.contains(':'))
            .collect();
        let existing: Vec<_> = std::iter::once(VIDEO).chain(old).collect();
        assert_eq!(existing.len(), 47);
        assert!(names().starts_with(&existing));
        let mut probe = catalog
            .iter()
            .find(|t| t.url == "https://irc-ws.chat.twitch.tv:443/")
            .map(|t| Target {
                key: t.key.clone(),
                url: t.url.clone(),
                group: t.group.clone(),
                title: t.title.clone(),
                kind: t.kind.clone(),
                mode: t.mode,
                quick: t.quick,
            })
            .unwrap();
        let chat = probe.site().unwrap();
        assert_eq!(chat.0, 47);
        assert_eq!(chat.name(), "irc-ws.chat.twitch.tv");
        probe.url = "https://irc-ws.chat.twitch.tv/".into();
        probe.key = format!("site:{}", probe.url);
        assert_eq!(probe.site(), Some(chat));
        for suffix in [":80", ":0443", ":443:443", ":443@another.test", ":"] {
            probe.url = format!("https://irc-ws.chat.twitch.tv{suffix}/");
            probe.key = format!("site:{}", probe.url);
            assert!(probe.site().is_none());
        }
    }

    #[test]
    fn exact_public_sites_only_and_one_selector_per_host() {
        let catalog = super::super::catalog();
        assert_eq!(names().len(), 48);
        let video = catalog
            .iter()
            .find(|t| t.key == "site:https://redirector.googlevideo.com")
            .unwrap()
            .site()
            .unwrap();
        assert!(video.video());
        assert_eq!(video.name(), VIDEO);
        let repeated = catalog
            .iter()
            .filter(|t| host(t) == Some("www.cloudflare.com"))
            .map(|t| t.site().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(repeated.len(), 2);
        assert_eq!(repeated[0], repeated[1]);
        for target in catalog {
            if target.optional() || target.advisory() || target.key == CONTROL || target.mode != 0 {
                assert!(target.site().is_none(), "{}", target.key);
            }
        }
        let empty = Selection::default();
        let one = empty.updated(video, 12);
        assert_eq!(one.difference(&empty), Some(video));
        assert_eq!(one.updated(video, 1), empty);
        let two = one.updated(repeated[0], 12);
        assert_eq!(two.difference(&empty), None);
        assert_eq!(two.grouped(), (12, vec![(12, vec!["www.cloudflare.com"])]));
        assert_eq!(
            serde_json::from_slice::<Selection>(&serde_json::to_vec(&two).unwrap()).unwrap(),
            two
        );
        for bad in [
            "[[0,0]]",
            "[[0,1],[0,2]]",
            "[[64,1]]",
            "[[48,1]]",
            "[[0,13]]",
            r#"[["unknown",1]]"#,
        ] {
            assert!(serde_json::from_str::<Selection>(bad).is_err());
        }
    }
}
