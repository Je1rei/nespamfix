//! User-owned Zapret list edits. No system hosts or service modifications.
use super::{
    Controller, Res, UserLists, assets, domain, personal, personal_name, store, validate_personal,
};
use crate::updates::sha;
use std::{fs, net::IpAddr, path::Path};
const CHANGED: &str = "Список исключений изменился. Откройте его заново.";
const BUSY: &str = "Изменилось состояние Zapret. Повторите проверку.";
#[derive(Clone, Debug)]
pub(crate) struct Edit {
    pub value: String,
    pub remove: bool,
    pub v2: bool,
    slot: usize,
    previous: String,
}
#[derive(Default)]
pub(crate) struct Lists {
    v2: bool,
    previous: String,
    items: Vec<(usize, String)>,
}
fn value(line: &str) -> Option<&str> {
    let s = line
        .split('#')
        .next()?
        .trim()
        .trim_start_matches('\u{feff}');
    (!s.is_empty() && !s.starts_with(';')).then_some(s)
}
fn normalize(input: &str) -> Option<String> {
    if let Ok(ip) = input.parse::<IpAddr>() {
        return Some(ip.to_string());
    }
    if let Some((ip, prefix)) = input.split_once('/') {
        let addr = ip.parse::<IpAddr>().ok()?;
        let bits = prefix.parse::<u8>().ok()?;
        if bits > if addr.is_ipv4() { 32 } else { 128 } {
            return None;
        }
        return Some(format!("{addr}/{bits}"));
    }
    domain(input).ok()
}
fn revision(lists: &UserLists) -> String {
    sha(&serde_json::to_vec(lists).expect("three strings"))
}
impl Lists {
    fn from(v2: bool, lists: &UserLists) -> Self {
        let mut items = Vec::new();
        for (i, text) in lists.iter().enumerate().skip(1) {
            for line in text.lines().filter_map(value).filter_map(normalize) {
                items.push((i, line))
            }
        }
        items.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
        items.dedup();
        Self {
            items,
            v2,
            previous: revision(lists),
        }
    }
    pub fn load(v2: bool) -> Res<Self> {
        Ok(Self::from(v2, &personal(&store::root(), v2)?))
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn remove(&self, index: usize) -> Option<Edit> {
        let (slot, entry) = self.items.get(index)?;
        Some(Edit {
            slot: *slot,
            value: entry.clone(),
            v2: self.v2,
            remove: true,
            previous: self.previous.clone(),
        })
    }
    pub fn entries(&self) -> impl Iterator<Item = (usize, &str)> {
        self.items
            .iter()
            .enumerate()
            .map(|(i, (_, s))| (i, s.as_str()))
    }
    pub fn for_peer(&self, ip: IpAddr, names: &[String], allow_new: bool) -> Option<Edit> {
        let exact = ip.to_string();
        let host = if let [single] = names {
            domain(single.strip_prefix("www.").unwrap_or(single)).ok()
        } else {
            None
        };
        let same = |s: &str| self.items.iter().position(|(_, value)| value == s);
        if let Some(i) = same(&exact).or_else(|| host.as_deref().and_then(same)) {
            return self.remove(i);
        }
        if !allow_new || ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() {
            return None;
        }
        // A hosts address can name a whole CDN. Do not silently exclude the
        // first name or a whole prefix. Show the exact IP at confirmation.
        Some(Edit {
            value: exact,
            remove: false,
            slot: 2,
            v2: self.v2,
            previous: self.previous.clone(),
        })
    }
}
impl Edit {
    fn apply_at(self, root: &Path, restart: impl FnOnce() -> Res<()>) -> Res<()> {
        assets::ordinary(root, true)?;
        let file = root.join(personal_name(self.v2));
        let mut texts = personal(root, self.v2)?;
        if revision(&texts) != self.previous
            || !matches!(self.slot, 1 | 2)
            || normalize(&self.value).as_ref() != Some(&self.value)
        {
            return Err(CHANGED.into());
        }
        let before = if file.try_exists().map_err(|_| CHANGED)? {
            assets::ordinary(&file, false)?;
            let raw = fs::read(&file).map_err(|_| CHANGED)?;
            if serde_json::from_slice::<UserLists>(&raw).ok().as_ref() != Some(&texts) {
                return Err(CHANGED.into());
            }
            Some(raw)
        } else {
            None
        };
        let data = &mut texts[self.slot];
        if self.remove {
            let mut out = String::new();
            for line in data.split_inclusive('\n') {
                if value(line).and_then(normalize).as_ref() == Some(&self.value) {
                    if let Some((_, comment)) = line.split_once('#') {
                        out.push('#');
                        out.push_str(comment)
                    }
                } else {
                    out.push_str(line)
                }
            }
            if out == *data {
                return Err(CHANGED.into());
            }
            *data = out;
        } else {
            if self.slot != 2
                || self.value.parse::<IpAddr>().is_err()
                || data
                    .lines()
                    .filter_map(value)
                    .filter_map(normalize)
                    .any(|s| s == self.value)
            {
                return Err(CHANGED.into());
            }
            if !data.is_empty() && !data.ends_with('\n') {
                data.push_str("\r\n")
            }
            data.push_str(&self.value);
            data.push_str("\r\n")
        }
        validate_personal(&texts)?;
        let next = serde_json::to_vec(&texts).map_err(|_| CHANGED)?;
        if file.try_exists().map_err(|_| CHANGED)? != before.is_some()
            || before
                .as_ref()
                .is_some_and(|b| fs::read(&file).ok().as_ref() != Some(b))
        {
            return Err(CHANGED.into());
        }
        store::save(&file, &next)?;
        if let Err(e) = restart() {
            if assets::ordinary(&file, false).is_err() || fs::read(&file).ok() != Some(next) {
                return Err(
                    "Не удалось применить исключение. Список изменён извне, проверьте его.".into(),
                );
            }
            let rollback = match before {
                Some(raw) => store::save(&file, &raw),
                None => fs::remove_file(&file).map_err(|_| CHANGED.to_owned()),
            };
            return Err(if rollback.is_ok() {
                format!("{e}. Прежний список восстановлен")
            } else {
                "Не удалось восстановить список исключений. Проверьте копию профиля.".into()
            });
        }
        Ok(())
    }
}
impl Controller {
    pub(crate) fn edit_exclusion(&mut self, edit: Edit, pid: Option<u32>) -> Res<String> {
        let current = self.state();
        if self.pid() != pid || current.as_ref().is_some_and(|c| c.v2 != edit.v2) {
            return Err(BUSY.into());
        }
        let removed = edit.remove;
        edit.apply_at(&store::root(), || {
            if let Some(old) = current {
                self.restart_checked(old, pid)?;
            }
            Ok(())
        })?;
        let verb = if removed {
            "Исключение удалено"
        } else {
            "Адрес добавлен в исключения"
        };
        let when = if pid.is_some() {
            "Zapret перезапущен"
        } else {
            "Применится при следующем запуске этой копии"
        };
        Ok(format!("{verb}. {when}"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_change_and_restart_failure_restore_original() {
        let folder = std::env::temp_dir().join(format!("nf-list-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let file = folder.join(personal_name(true));
        let original = [
            "news.test\n".into(),
            "Example.test # local note\r\nexample.test\n".into(),
            "192.0.2.0/25\r\n203.0.113.1\r\n".into(),
        ];
        let bytes = serde_json::to_vec_pretty(&original).unwrap();
        store::save(&file, &bytes).unwrap();
        let lists = Lists::from(true, &original);
        assert!(
            lists
                .for_peer("127.0.0.1".parse().unwrap(), &[], true)
                .is_none()
        );
        let target = lists
            .for_peer(
                "192.0.2.251".parse().unwrap(),
                &["aa.test".into(), "bb.test".into()],
                true,
            )
            .unwrap();
        assert_eq!(target.value, "192.0.2.251");
        assert!(
            target
                .clone()
                .apply_at(&folder, || Err("simulated".into()))
                .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), bytes);
        let old = lists
            .for_peer(
                "192.0.2.1".parse().unwrap(),
                &["www.example.test".into()],
                false,
            )
            .unwrap();
        assert!(old.remove);
        old.apply_at(&folder, || Ok(())).unwrap();
        assert!(target.apply_at(&folder, || Ok(())).is_err());
        let next = personal(&folder, true).unwrap();
        assert_eq!(next[1], "# local note\r\n");
        assert_eq!(next[2], original[2]);
        assert_eq!(next[0], original[0]);
        let fresh = Lists::from(true, &next);
        fresh
            .for_peer("192.0.2.250".parse().unwrap(), &[], true)
            .unwrap()
            .apply_at(&folder, || Ok(()))
            .unwrap();
        assert!(personal(&folder, true).unwrap()[2].ends_with("192.0.2.250\r\n"));
        assert!(!folder.join(personal_name(false)).exists());
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&folder).unwrap()
    }
}
