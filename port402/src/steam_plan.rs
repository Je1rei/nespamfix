//! Comparison policy for the fixed, bundled WPF options. A stored choice
//! contains numbers and a context digest only; it cannot contribute a command.
use super::{Choice, Report, Res, Row, STALE, candidates, cloud_result};
use crate::{
    servers,
    servers::sites::{self, Selection as Sites, Site},
    zapret::recipes,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preset {
    pub mode: u8,
    alternate: u8,
    community: u8,
    pub(super) transfer: bool,
    #[serde(default, skip_serializing_if = "Sites::empty")]
    sites: Sites,
}
impl Preset {
    fn valid(self) -> bool {
        self.mode <= 3
            && self.alternate & !self.mode == 0
            && (!self.transfer || (self.mode & 2 != 0 && self.alternate & 2 == 0))
            && recipes::launch_profiles(self.mode, self.alternate, self.community, self.transfer)
                .is_ok()
    }
    fn with_mode(mut self, mode: u8) -> Self {
        self.mode = mode;
        self.alternate &= mode;
        if mode & 1 == 0 {
            self.community = 0
        }
        if mode & 2 == 0 || self.alternate & 2 != 0 {
            self.transfer = false
        }
        self
    }
    fn base(mode: u8) -> Self {
        Self {
            mode,
            ..Default::default()
        }
    }
    pub fn label(self) -> String {
        let mut pieces =
            vec![["Выкл.", "Медиа", "Облако", "Все"][usize::from(self.mode.min(3))].to_owned()];
        if self.alternate != 0 {
            pieces.push(format!(
                "вариант 2 ({})",
                ["", "медиа", "облако", "все"][usize::from(self.alternate.min(3))]
            ));
        }
        if self.community > 0 {
            pieces.push(format!("сообщество {}", u16::from(self.community) + 1))
        }
        if self.transfer {
            pieces.push("файл Cloud".into())
        }
        if !self.sites.empty() {
            pieces.push(self.sites.summary())
        }
        pieces.join(" · ")
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Saved {
    slot: String,
    preset: Preset,
}
const MAX_SLOTS: usize = 64;
pub(crate) fn saved(settings: &serde_json::Value) -> Vec<Saved> {
    let Some(entries) = settings["steamPresetsV3"]
        .as_array()
        .filter(|v| v.len() <= MAX_SLOTS)
    else {
        return Vec::new();
    };
    let mut keys = BTreeSet::new();
    let mut result = Vec::new();
    for entry in entries {
        let Ok(item) = Saved::deserialize(entry) else {
            continue;
        };
        if item.slot.len() != 64
            || !item
                .slot
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || !item.preset.valid()
        {
            continue;
        }
        if !keys.insert(item.slot.clone()) {
            return vec![];
        }
        result.push(item);
    }
    result.sort_by(|a, b| a.slot.cmp(&b.slot));
    result
}
/// Called on the component worker, never from Choice::from while painting.
fn slot_for(c: &Choice, route: &str) -> Res<String> {
    let source = super::super::strategy_text(c)?;
    let mut h = Sha256::new();
    h.update(b"nf-services-v3\0");
    static DATA: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    h.update(DATA.get_or_init(|| {
        let mut hash = Sha256::new();
        hash.update(include_bytes!("../data/service-probes.json"));
        hash.update(include_bytes!("../data/wpf403-recipes.json"));
        hash.finalize().into()
    }));
    for field in [route, c.name.as_str(), source.as_str()] {
        h.update((field.len() as u64).to_le_bytes());
        h.update(field.as_bytes());
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}
pub(crate) fn slot(c: &Choice) -> Res<String> {
    slot_for(c, &super::network_key::connected().ok_or(STALE)?)
}
fn prior(c: &Choice, slot: &str) -> Preset {
    c.steam_presets
        .iter()
        .find(|p| p.slot == slot && p.preset.valid())
        .map_or_else(|| Preset::base(c.steam), |p| p.preset.with_mode(c.steam))
}
#[derive(Default)]
pub(crate) struct Options {
    pub alt: u8,
    pub community: u8,
    pub transfer: bool,
    pub sites: Sites,
    pub scope: Option<String>,
}
pub(crate) fn options(c: &Choice) -> Res<Options> {
    let mut result = Options {
        transfer: c.testing,
        ..Default::default()
    };
    if let Some(g) = &c.generated {
        (result.alt, result.community) = g.options(c.steam);
        return Ok(result);
    }
    if c.custom.is_some() || !c.v2 || c.steam_presets.is_empty() || c.testing {
        return Ok(result);
    }
    // No ambiguous fallback to an IP address or interface name.
    let Ok(key) = slot(c) else { return Ok(result) };
    let p = prior(c, &key);
    if !p.valid() {
        return Err(STALE.into());
    }
    if p != Preset::base(c.steam) {
        result.alt = p.alternate;
        result.community = p.community;
        result.transfer = p.transfer;
        result.sites = p.sites;
        result.scope = Some(key);
    }
    Ok(result)
}
fn setting(c: &Choice, slot: &str) -> Option<Saved> {
    c.steam_presets.iter().find(|p| p.slot == slot).cloned()
}
fn replace(c: &Choice, slot: &str, mode: u8, item: Option<Saved>) -> Res<Choice> {
    if mode > 3
        || c.testing
        || c.custom.is_some()
        || !c.v2
        || c.generated.is_some()
        || item
            .as_ref()
            .is_some_and(|p| p.slot != slot || !p.preset.valid())
    {
        return Err(STALE.into());
    }
    let mut next = c.clone();
    next.steam = mode;
    let found = next.steam_presets.iter().position(|v| v.slot == slot);
    match (found, item) {
        (Some(i), Some(p)) => next.steam_presets[i] = p,
        (Some(i), None) => {
            next.steam_presets.remove(i);
        }
        (None, Some(p)) if next.steam_presets.len() < MAX_SLOTS => next.steam_presets.push(p),
        (None, Some(_)) => {
            return Err("Память режимов заполнена. Освободите место перед сравнением.".into());
        }
        _ => {}
    }
    next.steam_presets.sort_by(|a, b| a.slot.cmp(&b.slot));
    Ok(next)
}

/// A proof is minted in this module only after a full control measurement.
/// Neither the history nor the JSON settings can be used as approval.
#[derive(Clone, Debug)]
pub(crate) struct Selection {
    slot: String,
    old: Option<Saved>,
    next: Option<Saved>,
    before: u8,
    after: u8,
}
impl Selection {
    pub(crate) fn site_changes(&self) -> Vec<(String, String)> {
        let old = self
            .old
            .as_ref()
            .map(|s| s.preset.sites)
            .unwrap_or_default();
        let new = self
            .next
            .as_ref()
            .map(|s| s.preset.sites)
            .unwrap_or_default();
        let label = |n: u8| {
            if n == 0 {
                "основной".to_owned()
            } else {
                n.to_string()
            }
        };
        old.entries()
            .chain(new.entries())
            .map(|(site, _)| site)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|&site| old.get(site) != new.get(site))
            .map(|site| {
                (
                    site.name().to_owned(),
                    format!("{} → {}", label(old.get(site)), label(new.get(site))),
                )
            })
            .collect()
    }
    pub fn label(&self) -> String {
        self.next
            .as_ref()
            .map_or_else(
                || Preset::base(self.after),
                |p| p.preset.with_mode(self.after),
            )
            .label()
    }
    pub fn active_label(&self) -> String {
        self.old
            .as_ref()
            .map_or_else(
                || Preset::base(self.before),
                |p| p.preset.with_mode(self.before),
            )
            .label()
    }
    pub fn check(&self, before: &Choice, after: &Choice) -> Res<()> {
        if self.slot != slot(before)? || !self.matches(before, after) {
            return Err(STALE.into());
        }
        Ok(())
    }
    fn matches(&self, before: &Choice, after: &Choice) -> bool {
        before.steam == self.before
            && setting(before, &self.slot) == self.old
            && replace(before, &self.slot, self.after, self.next.clone()).as_ref() == Ok(after)
    }
    pub fn reversed(self) -> Self {
        Self {
            slot: self.slot,
            old: self.next,
            next: self.old,
            before: self.after,
            after: self.before,
        }
    }
}
#[derive(Clone)]
pub(crate) struct Candidate {
    pub choice: Choice,
    pub preset: Preset,
    pub changed: u8,
    pub community: bool,
    pub cloud: bool,
    pub site: Option<Site>,
    key: String,
}
impl Candidate {
    pub fn method(&self) -> Option<(Site, u8)> {
        self.site.map(|site| (site, self.preset.sites.get(site)))
    }
    pub fn eligible(&self, evidence: &super::cloud::Evidence) -> bool {
        if self.cloud && self.preset.transfer {
            return evidence.transfer_allowed();
        }
        if self.changed & 2 != 0 && self.preset.mode & 2 != 0 {
            return evidence.mode_allowed(self.preset.alternate & 2 != 0);
        }
        true
    }
    pub fn label(&self) -> String {
        match self.site {
            None => self.preset.label(),
            Some(site) => {
                let value = self.preset.sites.get(site);
                let desc = if value == 0 {
                    "основной".to_string()
                } else {
                    format!("вариант {value}")
                };
                format!("{} · {desc}", site.name())
            }
        }
    }
    pub fn proof(&self, original: &Choice) -> Option<Selection> {
        if self.choice.steam_presets == original.steam_presets {
            return None;
        }
        Some(Selection {
            slot: self.key.clone(),
            old: setting(original, &self.key),
            next: setting(&self.choice, &self.key),
            before: original.steam,
            after: self.choice.steam,
        })
    }
}
fn community(key: &str) -> bool {
    matches!(key, "CommunityStyles" | "CommunityScript")
}
fn cloud_key(key: &str) -> bool {
    matches!(key, "CloudS3" | "CloudAzureSweden" | "S3Transfer")
}

pub(crate) fn plan(c: &Choice, base: &Report, key: &str) -> Res<Vec<Candidate>> {
    let stock = c.generated.is_none() && c.custom.is_none() && c.v2 && !c.testing;
    let source = if stock {
        prior(c, key)
    } else {
        Preset::base(c.steam)
    };
    let mut choices = Vec::new();
    let mut add = |preset: Preset| -> Res<()> {
        if !preset.valid()
            || preset == source
            || choices.iter().any(|q: &Candidate| q.preset == preset)
        {
            return Ok(());
        }
        let mut copy = c.clone();
        if stock {
            let item = if preset == Preset::base(preset.mode) {
                None
            } else {
                Some(Saved {
                    slot: key.into(),
                    preset,
                })
            };
            copy = replace(c, key, preset.mode, item)?;
        } else {
            copy.steam = preset.mode
        }
        let mut changed = (source.mode ^ preset.mode) | (source.alternate ^ preset.alternate);
        let community = preset.community != source.community;
        let cloud = preset.transfer != source.transfer;
        if community {
            changed |= 1
        }
        if cloud {
            changed |= 2
        }
        choices.push(Candidate {
            choice: copy,
            preset,
            changed,
            community,
            cloud,
            site: preset.sites.difference(&source.sites),
            key: key.to_owned(),
        });
        Ok(())
    };
    let failed = |f: fn(&str) -> bool| base.rows.iter().any(|r| r.tunable() && f(&r.key));
    if stock && base.compare_cloud() {
        add(Preset {
            mode: source.mode | 2,
            alternate: source.alternate & !2,
            transfer: true,
            ..source
        })?;
    }
    for mode in candidates(base, c.steam) {
        add(source.with_mode(mode))?
    }
    if stock {
        let relevant = base
            .rows
            .iter()
            .filter(|r| r.tunable())
            .filter_map(Row::target)
            .fold(0, |bits, t| bits | t.steam_change());
        for mask in [1, 2, 3] {
            if relevant & mask != mask {
                continue;
            }
            let mut next = source.with_mode(source.mode | mask);
            next.alternate ^= mask;
            if next.alternate & 2 != 0 {
                next.transfer = false
            }
            add(next)?;
        }
        if failed(community) {
            for i in 1..=12 {
                let next = source.with_mode(source.mode | 1);
                add(Preset {
                    community: (source.community + i) % 12,
                    ..next
                })?;
            }
        }
        // Interleave on the method number so every affected site is considered
        // once before allocating a second attempt to any individual site.
        let mut affected = BTreeSet::new();
        let failures = base
            .rows
            .iter()
            .filter(|r| r.tunable())
            .filter_map(Row::target)
            .filter_map(servers::Target::site)
            .filter(|site| affected.insert(*site))
            .collect::<Vec<_>>();
        for offset in 1..=sites::METHODS {
            for &site in &failures {
                add(Preset {
                    sites: source.sites.updated(site, offset),
                    ..source
                })?;
            }
        }
        // A prior success can influence order, never the decision itself.
        if let Some(pref) = setting(c, key) {
            choices.sort_by_key(|v| v.preset != pref.preset);
        }
    }
    Ok(choices)
}

/// A round is never a union of multiple partial successes. Every vote belongs
/// to the exact endpoint that recovered with the same candidate, and only on
/// rounds that preserved the previously healthy controls.
#[derive(Default)]
pub(crate) struct Rounds {
    votes: BTreeMap<String, u8>,
    pub count: u8,
}
impl Rounds {
    pub fn confirmed(&self) -> Vec<String> {
        self.votes
            .iter()
            .filter(|(_, n)| **n >= 2)
            .map(|(key, _)| key.clone())
            .collect()
    }
    pub fn finished(&self) -> bool {
        self.count >= 3 || self.votes.values().any(|n| *n >= 2)
    }
    pub fn best(&self) -> u8 {
        self.votes.values().copied().max().unwrap_or(0)
    }
    pub fn add(&mut self, keys: &[String]) {
        if self.finished() {
            return;
        }
        self.count += 1;
        for key in keys.iter().collect::<BTreeSet<_>>() {
            *self.votes.entry(key.clone()).or_default() += 1;
        }
    }
}
fn passes(rows: &[Row], key: &str) -> bool {
    rows.iter().any(|r| r.key == key && r.passed())
}
pub(crate) fn focus(c: &Candidate) -> Vec<&'static servers::Target> {
    servers::catalog()
        .iter()
        .filter(|t| {
            if t.key == sites::CONTROL {
                return true;
            }
            if let Some(site) = c.site {
                return site.includes(t);
            }
            t.mode != 0
                && (t.mode & c.changed != 0 || t.mode == 3 || (c.cloud && cloud_key(&t.key)))
        })
        .collect()
}
pub(crate) fn recovered(base: &Report, c: &Candidate, trial: &[Row]) -> Vec<String> {
    let list = focus(c);
    if trial.len() != list.len()
        || list.iter().any(|t| {
            !trial.iter().any(|r| r.key == t.key && !r.skipped)
                || (passes(&base.rows, &t.key)
                    && !t.advisory()
                    && !t.optional()
                    && !passes(trial, &t.key))
        })
    {
        return vec![];
    }
    if let Some(site) = c.site {
        return base
            .rows
            .iter()
            .filter(|r| {
                r.tunable()
                    && r.target().and_then(servers::Target::site) == Some(site)
                    && passes(trial, &r.key)
            })
            .map(|r| r.key.clone())
            .collect();
    }
    if c.cloud && c.preset.transfer {
        if !base.compare_cloud() || cloud_result(trial) != Some((3, true)) {
            return vec![];
        }
        return vec!["S3Transfer".into()];
    }
    let community_ok = ["CommunityStyles", "CommunityScript"]
        .iter()
        .all(|k| passes(trial, k));
    base.rows
        .iter()
        .filter(|r| {
            r.tunable()
                && passes(trial, &r.key)
                && r.target()
                    .is_some_and(|t| t.steam_change() & c.changed != 0)
                && (!c.community || community(&r.key))
                && (!community(&r.key) || community_ok)
        })
        .map(|r| r.key.clone())
        .collect()
}

pub(crate) fn confirmed_full(base: &Report, measured: &Report, keys: &[String]) -> bool {
    !base.quick
        && !measured.quick
        && measured.improves(base)
        && keys.iter().any(|k| passes(&measured.rows, k))
        && (!keys.iter().any(|k| community(k))
            || ["CommunityStyles", "CommunityScript"]
                .iter()
                .all(|k| passes(&measured.rows, k)))
        && (!keys.iter().any(|k| k == "S3Transfer")
            || cloud_result(&measured.rows) == Some((3, true)))
}
pub(crate) fn may_check_again(base: &Report, measured: &Report, keys: &[String]) -> bool {
    if !keys.iter().any(|k| k == "S3Transfer")
        || measured.quick
        || !measured.complete_for_comparison()
        || measured.context != base.context
        || cloud_result(&measured.rows) != Some((3, true))
    {
        return false;
    }
    let mut lost = false;
    for row in &measured.rows {
        let Some(t) = row.target() else { return false };
        if !row.passed() && !t.advisory() && !t.optional() && passes(&base.rows, &row.key) {
            if t.mode != 0 || row.final_response || row.skipped || row.unstable() {
                return false;
            }
            lost = true;
        }
    }
    lost
}
pub(crate) fn recovered_title(r: &Report, keys: &[String]) -> String {
    keys.iter()
        .filter(|key| passes(&r.rows, key))
        .filter_map(|k| servers::find(k))
        .map(|v| v.title.as_str())
        .take(2)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn report() -> Report {
        Report {
            context: "same".into(),
            rows: servers::targets(false)
                .iter()
                .map(|t| Row {
                    key: t.key.clone(),
                    ok: true,
                    detail: String::new(),
                    ms: 1,
                    recovered: false,
                    first: None,
                    final_response: false,
                    skipped: false,
                })
                .collect(),
            ..Default::default()
        }
    }
    fn failed(r: &mut Report, k: &str) {
        r.rows.iter_mut().find(|r| r.key == k).unwrap().ok = false;
    }
    fn stock() -> Choice {
        Choice::from(&json!({"zapretGeneration":2,"strategyV2":"general","steam":0}))
    }
    #[test]
    fn votes_require_the_same_endpoint_in_two_distinct_rounds() {
        let mut v = Rounds::default();
        v.add(&["a".into(), "a".into()]);
        v.add(&["b".into()]);
        assert!(!v.finished() && v.confirmed().is_empty() && v.best() == 1);
        v.add(&["a".into()]);
        assert!(v.finished());
        assert_eq!(v.confirmed(), vec!["a"]);
        v.add(&["b".into()]);
        assert_eq!(v.count, 3);
        let mut v = Rounds::default();
        for k in ["a", "b", "c"] {
            v.add(&[k.into()]);
        }
        assert!(v.finished() && v.confirmed().is_empty());
    }
    #[test]
    fn quick_or_different_success_cannot_authorize_saving() {
        let mut base = report();
        failed(&mut base, "Akamai");
        failed(&mut base, "Community");
        let keys = vec!["Akamai".into()];
        let mut other = report();
        failed(&mut other, "Akamai");
        assert!(!confirmed_full(&base, &other, &keys));
        assert!(confirmed_full(&base, &report(), &keys));
        let quick = |mut r: Report| {
            r.quick = true;
            r.rows.retain(|v| v.target().unwrap().quick);
            r
        };
        let quick_base = quick(base);
        let next = quick(report());
        assert!(quick_base.valid() && next.valid());
        assert!(!confirmed_full(&quick_base, &next, &keys));
    }
    #[test]
    fn an_approved_variant_never_changes_other_settings_or_another_scope() {
        let mut base = report();
        failed(&mut base, "CommunityStyles");
        let original = stock();
        let key = "a".repeat(64);
        let choices = plan(&original, &base, &key).unwrap();
        let variant = choices.iter().find(|x| x.preset.community > 0).unwrap();
        let proof = variant.proof(&original).unwrap();
        assert!(proof.matches(&original, &variant.choice));
        assert!(proof.clone().reversed().matches(&variant.choice, &original));
        assert_eq!(proof.label(), variant.preset.label());
        assert_eq!(proof.clone().reversed().active_label(), proof.label());
        assert_eq!(proof.clone().reversed().label(), proof.active_label());
        let mut forged = variant.choice.clone();
        forged.games ^= 1;
        assert!(!proof.matches(&original, &forged));
        let settings = json!({"steamPresetsV3":variant.choice.steam_presets});
        assert_eq!(saved(&settings), variant.choice.steam_presets);
        let mut settings_copy = json!({"zapretGeneration":2});
        variant.choice.copy_options(&mut settings_copy);
        assert_eq!(
            Choice::from(&settings_copy).steam_presets,
            variant.choice.steam_presets
        );
        settings_copy["steamPresetsV3"] = json!([]);
        assert!(
            variant
                .choice
                .with_options(&Choice::from(&settings_copy))
                .steam_presets
                .is_empty()
        );
        let duplicate = json!({"steamPresetsV3":[&variant.choice.steam_presets[0],&variant.choice.steam_presets[0]]});
        assert!(saved(&duplicate).is_empty());
        let mut bad = settings.clone();
        bad["steamPresetsV3"][0]["preset"]["community"] = json!(255);
        assert!(saved(&bad).is_empty());
        bad = settings;
        bad["steamPresetsV3"][0]["preset"]["command"] = json!("foreign");
        assert!(saved(&bad).is_empty());
        assert_eq!(
            prior(&variant.choice, &"b".repeat(64)),
            Preset::base(variant.choice.steam)
        );
        assert!(choices.len() < 20);
    }
    #[test]
    fn a_site_trial_keeps_sibling_controls_and_never_uses_an_unrelated_success() {
        let mut base = report();
        let first = "site:https://www.cloudflare.com";
        let second = "site:https://redirector.googlevideo.com";
        failed(&mut base, first);
        failed(&mut base, second);
        let original = stock();
        let key = "f".repeat(64);
        let options = plan(&original, &base, &key).unwrap();
        assert_eq!(options.len(), 2 * usize::from(sites::METHODS));
        assert_ne!(options[0].site, options[1].site);
        let selected = options
            .iter()
            .find(|c| c.site.is_some_and(|s| s.name() == "www.cloudflare.com"))
            .unwrap();
        assert_eq!(selected.choice.steam, original.steam);
        let list = focus(selected);
        assert!(list.iter().any(|t| t.key == sites::CONTROL));
        assert!(list.iter().any(|t| t.key == first));
        assert!(!list.iter().any(|t| t.key == second));
        let sample = |r: &Report| {
            r.rows
                .iter()
                .filter(|r| list.iter().any(|t| r.key == t.key))
                .cloned()
                .collect::<Vec<_>>()
        };
        let mut check = report();
        assert_eq!(
            recovered(&base, selected, &sample(&check)),
            vec![first.to_string()]
        );
        failed(&mut check, sites::CONTROL);
        assert!(recovered(&base, selected, &sample(&check)).is_empty());
        let mut other = report();
        failed(&mut other, first);
        assert!(recovered(&base, selected, &sample(&other)).is_empty());
        let proof = selected.proof(&original).unwrap();
        assert_eq!(
            proof.site_changes(),
            [("www.cloudflare.com".to_owned(), "основной → 1".to_owned())]
        );
        assert_eq!(proof.reversed().site_changes()[0].1, "1 → основной");
        let mut stale = base;
        for r in &mut stale.rows {
            if !r.ok {
                r.final_response = true
            }
        }
        assert!(plan(&original, &stale, &key).unwrap().is_empty());
    }
    #[test]
    fn both_community_files_and_all_cloud_controls_are_required() {
        let original = stock();
        let key = "a".repeat(64);
        let mut base = report();
        failed(&mut base, "CommunityStyles");
        failed(&mut base, "CommunityScript");
        let options = plan(&original, &base, &key).unwrap();
        let c = options.iter().find(|v| v.community).unwrap();
        let keys = focus(c);
        let mut checked = report();
        let filter = |r: &Report| {
            r.rows
                .iter()
                .filter(|r| keys.iter().any(|t| t.key == r.key))
                .cloned()
                .collect::<Vec<_>>()
        };
        assert_eq!(recovered(&base, c, &filter(&checked)).len(), 2);
        failed(&mut checked, "CommunityScript");
        assert!(recovered(&base, c, &filter(&checked)).is_empty());
        let mut base = report();
        failed(&mut base, "S3Transfer");
        let mut next = report();
        let keys = vec!["S3Transfer".into()];
        assert!(confirmed_full(&base, &next, &keys));
        failed(&mut next, "CloudS3");
        assert!(!confirmed_full(&base, &next, &keys));
        assert!(!may_check_again(&base, &next, &keys));
        let mut next = report();
        let external = next
            .rows
            .iter()
            .find(|r| {
                r.target()
                    .is_some_and(|t| t.mode == 0 && !t.advisory() && !t.optional())
            })
            .unwrap()
            .key
            .clone();
        failed(&mut next, &external);
        assert!(may_check_again(&base, &next, &keys));
    }
}
