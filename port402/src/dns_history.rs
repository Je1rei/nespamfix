//! Backup content excludes transient lease addresses and numeric interface IDs.
use super::{
    Adapter, BUSY, CONFLICT, Change, Family, INVALID, Live, Res, State, read, store,
    system_resolution, transact,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedDns {
    guid: String,
    alias: String,
    values: [Family; 2],
}
impl SavedDns {
    pub fn id(&self) -> &str {
        &self.guid
    }
    pub fn config(&self) -> &[Family; 2] {
        &self.values
    }
    pub fn same_config(&self, other: &Self) -> bool {
        self.guid == other.guid && self.values == other.values
    }
    pub fn label(&self) -> String {
        self.alias
            .chars()
            .filter(|c| !c.is_control())
            .take(30)
            .collect()
    }
    pub fn description(&self) -> String {
        let text = |v: &Family| {
            if v.fixed.is_empty() {
                "авто".to_owned()
            } else {
                let extra = if v.fixed.len() > 1 {
                    format!(" +{}", v.fixed.len() - 1)
                } else {
                    String::new()
                };
                format!(
                    "{}{}{}",
                    v.fixed[0],
                    extra,
                    if v.encrypted() { " (DoH)" } else { "" }
                )
            }
        };
        format!(
            "IPv4 — {}, IPv6 — {}",
            text(&self.values[0]),
            text(&self.values[1])
        )
    }
    fn of(state: &State, alias: String) -> Res<Self> {
        for (i, f) in state.config.iter().enumerate() {
            if f.profile {
                return Err(INVALID.into());
            }
            f.validate(i == 1)?;
        }
        Ok(Self {
            guid: state.guid.clone(),
            alias,
            values: state.config.clone(),
        })
    }
}
pub fn saved_adapters() -> Vec<SavedDns> {
    let mut list = crate::traffic::uplinks()
        .into_iter()
        .take(32)
        .filter_map(|(i, alias)| {
            let state = read(i).ok()?;
            if state.recovery_available() {
                return None;
            }
            SavedDns::of(&state, alias).ok()
        })
        .collect::<Vec<_>>();
    list.sort_by(|a, b| a.guid.cmp(&b.guid));
    list.dedup_by(|a, b| a.guid == b.guid);
    list
}
fn commit(
    adapter: &mut impl Adapter,
    current: &State,
    source: &SavedDns,
    desired: &SavedDns,
    root: &Path,
    probe: impl FnOnce() -> bool,
) -> Res<State> {
    if current.guid != source.guid
        || source.guid != desired.guid
        || current.config != source.values
        || desired.values.iter().any(|f| f.profile)
        || source.values.iter().any(|f| f.profile)
    {
        return Err(CONFLICT.into());
    }
    transact(
        adapter,
        current,
        &Change::FromCopy(desired.values.clone()),
        root,
        probe,
    )
}
pub(crate) fn apply_copy(source: &SavedDns, target: &SavedDns) -> Res<String> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Для возврата DNS нужны права администратора".into());
    }
    let _hold = BUSY
        .try_lock()
        .map_err(|_| "Дождитесь завершения смены DNS")?;
    let before = crate::traffic::uplinks()
        .into_iter()
        .filter(|(_, name)| name == &source.alias)
        .filter_map(|(i, _)| read(i).ok())
        .find(|s| s.guid == source.guid)
        .ok_or(CONFLICT)?;
    let result = commit(
        &mut Live(before.index),
        &before,
        source,
        target,
        &store::root(),
        system_resolution,
    )?;
    if result.config != target.values {
        return Err(CONFLICT.into());
    }
    let linked =
        crate::profile::network::record(&source.guid, &before.config, &result.config).is_ok();
    Ok(if linked {
        "DNS восстановлен и проверен".into()
    } else {
        "DNS восстановлен, история изменений недоступна".into()
    })
}
// An all-sections restore has a single commit point at the profile switch.
// Hold the adapter lock while the callback commits hosts and the profile.
// Rewind an earlier adapter only if the values we wrote are still present.
fn copy_group<A: Adapter>(
    items: &mut [(A, State, SavedDns, SavedDns)],
    root: &Path,
    probe: impl FnOnce() -> bool,
    finish: impl FnOnce() -> Res<()>,
) -> Res<()> {
    let mut ids = std::collections::BTreeSet::new();
    let mut last_good = Vec::new();
    for (adapter, before, from, to) in items.iter() {
        if !ids.insert(before.guid.clone())
            || before.guid != from.guid
            || from.guid != to.guid
            || before.config != from.values
            || before.config == to.values
            || before
                .backup(root, "pending")?
                .try_exists()
                .map_err(|_| INVALID)?
        {
            return Err(CONFLICT.into());
        }
        super::verify(adapter, before)?;
        super::desired(before, &Change::FromCopy(to.values.clone()), root)?;
        let file = before.backup(root, "last")?;
        last_good.push(if file.try_exists().map_err(|_| INVALID)? {
            Some(super::bounded(&file)?)
        } else {
            None
        });
    }
    let mut changed = 0usize;
    let attempt = (|| {
        for (adapter, before, source, target) in items.iter_mut() {
            commit(adapter, before, source, target, root, || true)?;
            changed += 1;
        }
        if changed > 0 && !probe() {
            return Err("После восстановления DNS имена сайтов не разрешаются".into());
        }
        for (adapter, before, _, target) in items.iter() {
            let mut expected = before.clone();
            expected.config = target.values.clone();
            super::verify(adapter, &expected)?;
        }
        finish()
    })();
    let Err(reason) = attempt else { return Ok(()) };
    let mut failed = vec![];
    for i in (0..changed).rev() {
        let (adapter, before, from, target) = &mut items[i];
        let undo = (|| -> Res<()> {
            let last = before.backup(root, "last")?;
            let journal = super::load(&last, &before.guid)?;
            if journal.original != before.config || journal.requested != target.values {
                return Err(CONFLICT.into());
            }
            let touched = std::array::from_fn(|i| before.config[i] != target.values[i]);
            super::rollback(adapter, before, &target.values, touched)?;
            super::verify(adapter, before)?;
            match last_good[i].as_deref() {
                Some(content) => store::save(&last, content)?,
                None => std::fs::remove_file(last).map_err(|_| INVALID)?,
            }
            Ok(())
        })();
        if undo.is_err() {
            failed.push(from.label())
        }
    }
    if failed.is_empty() {
        Err(reason)
    } else {
        Err(format!(
            "{reason} Проверьте DNS адаптеров · {}. Возврат не подтверждён.",
            failed.join(", ")
        ))
    }
}
pub(crate) fn with_copies(
    changes: &[(SavedDns, SavedDns)],
    finish: impl FnOnce() -> Res<()>,
) -> Res<bool> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Для возврата DNS нужны права администратора".into());
    }
    let _hold = BUSY
        .try_lock()
        .map_err(|_| "Дождитесь завершения смены DNS")?;
    let adapters = crate::traffic::uplinks();
    let mut items = Vec::new();
    for (source, target) in changes {
        let before = adapters
            .iter()
            .filter(|(_, name)| name == &source.alias)
            .filter_map(|(i, _)| read(*i).ok())
            .find(|s| s.guid == source.guid)
            .ok_or(CONFLICT)?;
        items.push((Live(before.index), before, source.clone(), target.clone()))
    }
    copy_group(&mut items, &store::root(), system_resolution, finish)?;
    let mut recorded = true;
    for (_, before, _, to) in items {
        recorded &=
            crate::profile::network::record(&before.guid, &before.config, &to.values).is_ok();
    }
    Ok(recorded)
}
#[cfg(test)]
mod tests {
    use super::super::tests::lab_copy;
    use super::*;
    #[test]
    fn group_compensates_after_profile_failure_and_keeps_old_journal() {
        let (root, adapter, before) = lab_copy("batch-rollback");
        let from = SavedDns::of(&before, "Lab".into()).unwrap();
        let mut to = from.clone();
        to.values = [
            Family::from_settings(vec!["192.0.2.89".parse().unwrap()], ""),
            Family::default(),
        ];
        let path = before.backup(&root, "last").unwrap();
        let original = b"prior user undo record";
        store::save(&path, original).unwrap();
        let mut items = [(adapter, before.clone(), from, to)];
        let r = copy_group(&mut items, &root, || true, || Err("profile error".into()));
        assert_eq!(r.unwrap_err(), "profile error");
        assert_eq!(items[0].0.current().unwrap().config, before.config);
        assert_eq!(std::fs::read(path).unwrap(), original);
        assert!(!before.backup(&root, "pending").unwrap().exists());
        super::super::tests::finish(root);
    }
    #[test]
    fn archived_dns_restores_each_family_and_refuses_reused_interface() {
        let (root, mut adapter, before) = lab_copy("snapshot");
        let from = SavedDns::of(&before, "Lab".into()).unwrap();
        let mut to = from.clone();
        to.values = [
            Family::from_settings(
                vec!["192.0.2.89".parse().unwrap()],
                "https://dns.example/dns-query",
            ),
            Family::from_settings(vec!["2001:db8::1".parse().unwrap()], ""),
        ];
        let mut other = to.clone();
        other.guid.push('0');
        assert!(commit(&mut adapter, &before, &from, &other, &root, || true).is_err());
        assert_eq!(adapter.current().unwrap().config, before.config);
        let mut managed = to.clone();
        managed.values[1].profile = true;
        assert!(commit(&mut adapter, &before, &from, &managed, &root, || true).is_err());
        assert!(commit(&mut adapter, &before, &from, &to, &root, || false).is_err());
        assert_eq!(adapter.current().unwrap().config, before.config);
        let after = commit(&mut adapter, &before, &from, &to, &root, || true).unwrap();
        assert_eq!(after.config, to.values);
        assert!(commit(&mut adapter, &before, &from, &to, &root, || true).is_err());
        assert_eq!(super::super::restore(&after, &root).unwrap(), before.config);
        let rolled = commit(&mut adapter, &after, &to, &from, &root, || true).unwrap();
        assert_eq!(rolled.config, before.config);
        super::super::tests::finish(root)
    }
}
