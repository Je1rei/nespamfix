//! Roll back only fields we wrote. A failed operation must not overwrite
//! either the last working backup or a concurrent change made in Windows.
use super::{
    Ipv4Addr, Ipv6Addr, Preset, Res, assets, check, store,
    windows::{self, Family},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
const CONFLICT: &str = "DNS изменился вне приложения. Обновите сведения об адаптере";
const UNFINISHED: &str = "Смена DNS не завершилась. Используйте «Вернуть прежний»";
const INVALID: &str = "Копия DNS повреждена или относится к другому адаптеру";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    pub index: u32,
    pub guid: String,
    pub automatic: bool,
    pub servers: Vec<Ipv4Addr>,
    pub servers6: Vec<Ipv6Addr>,
    config: [Family; 2],
}
fn preset_settings(p: &Preset, previous6: &Family) -> [Family; 2] {
    let v4 = Family::from_settings(p.addresses().into_iter().map(Into::into).collect(), &p.doh);
    let v6 = if p.primary6.is_none() {
        previous6.clone()
    } else {
        Family::from_settings(p.addresses6().into_iter().map(Into::into).collect(), &p.doh)
    };
    [v4, v6]
}
impl State {
    // The automatic flag on its own describes IPv4 (also used by old backups).
    // Only show a DHCP check when both families are actually automatic.
    pub fn fully_automatic(&self) -> bool {
        self.config
            .iter()
            .all(|f| f.fixed.is_empty() && f.properties.is_empty() && !f.profile)
    }
    pub fn matches_preset(&self, p: &Preset) -> bool {
        self.config == preset_settings(p, &self.config[1])
    }
    pub fn friendly_name(&self, presets: &[Preset]) -> String {
        if self.fully_automatic() {
            "Автоматически".into()
        } else if let Some(p) = presets.iter().find(|p| self.matches_preset(p)) {
            p.name.clone()
        } else {
            self.label()
        }
    }
    pub fn label(&self) -> String {
        if self.config.iter().any(|f| f.profile) {
            return "Профиль Windows".into();
        }
        let mode = if self.config[0].encrypted() {
            "DoH"
        } else if self.automatic {
            "Авто"
        } else {
            "IPv4"
        };
        let v6 = if self.config[1].encrypted() {
            " + DoH v6"
        } else if !self.config[1].fixed.is_empty() {
            " + IPv6"
        } else {
            ""
        };
        let primary = self
            .servers
            .first()
            .map(ToString::to_string)
            .unwrap_or_default();
        format!("{mode} {primary}{v6}")
    }
    fn backup(&self, root: &Path, kind: &str) -> Res<PathBuf> {
        let id = self.guid.as_bytes();
        if id.len() != 36
            || id.iter().enumerate().any(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *b != b'-'
                } else {
                    !b.is_ascii_hexdigit()
                }
            })
        {
            return Err(INVALID.into());
        }
        Ok(root.join(format!("dns-{}.{kind}", self.guid)))
    }
    pub fn recovery_available(&self) -> bool {
        self.backup(&store::root(), "pending")
            .is_ok_and(|f| f.is_file())
    }
    pub fn undo_summary(&self) -> Res<String> {
        let previous = restore(self, &store::root())?;
        let description = |v: &Family| {
            if v.fixed.is_empty() {
                "авто".to_owned()
            } else {
                format!(
                    "{}{}",
                    v.fixed
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                    if v.encrypted() { " (DoH)" } else { "" }
                )
            }
        };
        Ok(format!(
            "IPv4 — {}\nIPv6 — {}",
            description(&previous[0]),
            description(&previous[1])
        ))
    }
    fn same(&self, next: &Self) -> bool {
        self.index == next.index && self.guid == next.guid && self.config == next.config
    }
}
pub fn read(index: u32) -> Res<State> {
    let (key, guid) = windows::id(index)?;
    let config = [windows::family(guid, false)?, windows::family(guid, true)?];
    let (servers, servers6) = windows::effective(index)?;
    if windows::id(index)?.0 != key {
        return Err(CONFLICT.into());
    }
    Ok(State {
        index,
        guid: key,
        automatic: config[0].fixed.is_empty(),
        servers,
        servers6,
        config,
    })
}
#[path = "dns_history.rs"]
pub(crate) mod history;
pub enum Change {
    FromCopy([Family; 2]),
    Set(Preset),
    Auto,
    Restore,
}
pub enum Outcome {
    Applied(State),
    Ask(Preset),
}
#[derive(Clone, Serialize, Deserialize)]
struct Journal {
    guid: String,
    original: [Family; 2],
    requested: [Family; 2],
}
fn bounded(path: &Path) -> Res<Vec<u8>> {
    use std::io::Read;
    assets::ordinary(path, false)?;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(512 * 1024 + 1).read_to_end(&mut bytes))
        .map_err(|_| INVALID)?;
    if bytes.len() > 512 * 1024 {
        return Err(INVALID.into());
    }
    Ok(bytes)
}
fn load(path: &Path, id: &str) -> Res<Journal> {
    let j: Journal =
        serde_json::from_slice(&store::dpapi(&bounded(path)?, false)?).map_err(|_| INVALID)?;
    if j.guid != id {
        return Err(INVALID.into());
    }
    for v in [&j.original, &j.requested] {
        v[0].validate(false)?;
        v[1].validate(true)?
    }
    Ok(j)
}
fn legacy(path: &Path, state: &State) -> Res<[Family; 2]> {
    #[derive(Deserialize)]
    struct Legacy {
        guid: String,
        automatic: bool,
        servers: Vec<Ipv4Addr>,
    }
    let v: Legacy = serde_json::from_slice(&bounded(path)?).map_err(|_| INVALID)?;
    if !v.guid.eq_ignore_ascii_case(&state.guid)
        || (!v.automatic
            && (v.servers.is_empty()
                || v.servers.len() > 16
                || !v.servers.iter().copied().all(super::acceptable)))
    {
        return Err(INVALID.into());
    }
    let mut config = state.config.clone();
    config[0] = if v.automatic {
        Family::default()
    } else {
        Family::from_settings(v.servers.into_iter().map(Into::into).collect(), "")
    };
    Ok(config)
}
fn restore(current: &State, root: &Path) -> Res<[Family; 2]> {
    let pending = current.backup(root, "pending")?;
    let unfinished = pending.try_exists().map_err(|_| INVALID)?;
    let file = if unfinished {
        pending
    } else {
        current.backup(root, "last")?
    };
    if !file.try_exists().map_err(|_| INVALID)? {
        let v1 = current.backup(root, "json")?;
        if !v1.is_file() {
            return Err("Нет сохранённых настроек для этого адаптера".into());
        }
        return legacy(&v1, current);
    }
    let j = load(&file, &current.guid)?;
    let mut target = current.config.clone();
    for i in 0..2 {
        if j.original[i] == j.requested[i] {
            continue;
        }
        if current.config[i] != j.requested[i] && current.config[i] != j.original[i] {
            return Err(CONFLICT.into());
        }
        target[i] = j.original[i].clone();
    }
    Ok(target)
}
fn desired(before: &State, action: &Change, root: &Path) -> Res<[Family; 2]> {
    let result = match action {
        Change::FromCopy(values) => values.clone(),
        Change::Auto => Default::default(),
        Change::Restore => restore(before, root)?,
        Change::Set(p) => {
            p.validate()?;
            preset_settings(p, &before.config[1])
        }
    };
    for i in 0..2 {
        if before.config[i] != result[i] && (before.config[i].profile || result[i].profile) {
            return Err("DNS этого адаптера управляется профилем Windows".into());
        }
        result[i].validate(i == 1)?;
    }
    Ok(result)
}
trait Adapter {
    fn current(&self) -> Res<State>;
    fn write(&mut self, expected: &State, i: usize, value: &Family) -> Res<()>;
}
struct Live(u32);
impl Adapter for Live {
    fn current(&self) -> Res<State> {
        read(self.0)
    }
    fn write(&mut self, expected: &State, i: usize, value: &Family) -> Res<()> {
        windows::set(self.0, &expected.guid, i == 1, &expected.config[i], value)
    }
}
fn verify(adapter: &impl Adapter, expected: &State) -> Res<State> {
    let actual = adapter.current()?;
    if !actual.same(expected) {
        return Err(CONFLICT.into());
    }
    Ok(actual)
}
fn rollback(
    adapter: &mut impl Adapter,
    before: &State,
    target: &[Family; 2],
    touched: [bool; 2],
) -> Res<()> {
    let mut ok = true;
    for i in [1, 0] {
        if !touched[i] {
            continue;
        }
        let current = adapter.current()?;
        if current.guid != before.guid || current.index != before.index {
            return Err(CONFLICT.into());
        }
        let v = &current.config[i];
        if *v == before.config[i] {
            continue;
        }
        // Some Windows versions may take the addresses but fail to persist
        // their encryption properties. Revert that specific partial write.
        let partial = v.fixed == target[i].fixed
            && !v.profile
            && v.properties.is_empty()
            && target[i].encrypted();
        if (*v != target[i] && !partial) || adapter.write(&current, i, &before.config[i]).is_err() {
            ok = false;
            continue;
        }
        if adapter.current()?.config[i] != before.config[i] {
            ok = false
        }
    }
    if ok { Ok(()) } else { Err(CONFLICT.into()) }
}
fn transact(
    adapter: &mut impl Adapter,
    before: &State,
    action: &Change,
    root: &Path,
    check: impl FnOnce() -> bool,
) -> Res<State> {
    let pending = before.backup(root, "pending")?;
    let last = before.backup(root, "last")?;
    let recovering = pending.try_exists().map_err(|_| INVALID)?;
    if recovering && !matches!(action, Change::Restore) {
        return Err(UNFINISHED.into());
    }
    let target = desired(before, action, root)?;
    let mut expected = verify(adapter, before)?;
    if target == before.config {
        if recovering {
            std::fs::remove_file(pending).map_err(|_| UNFINISHED)?
        }
        return Ok(expected);
    }
    if !recovering {
        let j = Journal {
            guid: before.guid.clone(),
            original: before.config.clone(),
            requested: target.clone(),
        };
        let data = store::dpapi(&serde_json::to_vec(&j).map_err(|_| INVALID)?, true)?;
        store::save(&pending, &data)?;
        let saved = load(&pending, &before.guid)?;
        if saved.original != j.original || saved.requested != j.requested {
            return Err(INVALID.into());
        }
    }
    let mut touched = [false; 2];
    let attempt = (|| -> Res<State> {
        for i in 0..2 {
            if expected.config[i] == target[i] {
                continue;
            }
            verify(adapter, &expected)?;
            touched[i] = true;
            adapter.write(&expected, i, &target[i])?;
            expected.config[i] = target[i].clone();
            verify(adapter, &expected)?;
        }
        if !check() {
            return Err("После смены DNS имена сайтов не разрешаются".into());
        }
        let confirmed = verify(adapter, &expected)?;
        if recovering {
            std::fs::remove_file(&pending).map_err(|_| UNFINISHED)?
        } else {
            std::fs::rename(&pending, &last).map_err(|_| "Не удалось сохранить копию DNS")?
        }
        Ok(confirmed)
    })();
    match attempt {
        Ok(state) => Ok(state),
        Err(issue) => {
            if rollback(adapter, before, &target, touched).is_err() {
                return Err(format!(
                    "{issue}. Возврат не подтверждён. Проверьте DNS в Windows. Копия сохранена"
                ));
            }
            if !recovering {
                std::fs::remove_file(pending).map_err(|_| UNFINISHED)?
            }
            Err(format!("{issue}. Изменения приложения отменены"))
        }
    }
}
fn system_resolution() -> bool {
    use std::net::ToSocketAddrs;
    let (tx, rx) = std::sync::mpsc::channel();
    for host in ["www.youtube.com", "ya.ru"] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let result = (host, 443).to_socket_addrs().is_ok_and(|mut a| {
                a.any(|s| match s.ip().to_canonical() {
                    std::net::IpAddr::V4(ip) => crate::servers::http::public(ip),
                    std::net::IpAddr::V6(ip) => ip.segments()[0] & 0xe000 == 0x2000,
                })
            });
            let _ = tx.send(result);
        });
    }
    drop(tx);
    (0..2).all(|_| rx.recv_timeout(std::time::Duration::from_secs(5)) == Ok(true))
}
static BUSY: std::sync::Mutex<()> = std::sync::Mutex::new(());
impl State {
    pub fn reset_description(&self) -> String {
        let mode = |family: &Family| {
            if family.profile {
                "профиль Windows"
            } else if family.fixed.is_empty() {
                "авто"
            } else if family.encrypted() {
                "DoH"
            } else {
                "вручную"
            }
        };
        format!(
            "IPv4 — {} · IPv6 — {}",
            mode(&self.config[0]),
            mode(&self.config[1])
        )
    }
    pub fn can_reset(&self) -> bool {
        !self.recovery_available() && !self.config.iter().any(|f| f.profile)
    }
}
fn reset_many<A: Adapter>(items: &mut [(A, State)], root: &Path) -> Res<usize> {
    if items.is_empty() {
        return Err("Выберите адаптеры для сброса".into());
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut prior = Vec::new();
    for (adapter, before) in items.iter() {
        if !keys.insert(before.guid.clone())
            || before
                .backup(root, "pending")?
                .try_exists()
                .map_err(|_| INVALID)?
        {
            return Err(UNFINISHED.into());
        }
        desired(before, &Change::Auto, root)?;
        verify(adapter, before)?;
        let last = before.backup(root, "last")?;
        prior.push(if last.try_exists().map_err(|_| INVALID)? {
            Some(bounded(&last)?)
        } else {
            None
        });
    }
    let mut changed: Vec<usize> = vec![];
    for i in 0..items.len() {
        let (adapter, before) = &mut items[i];
        match transact(adapter, before, &Change::Auto, root, || true) {
            Ok(after) if after.config != before.config => changed.push(i),
            Ok(_) => {}
            Err(reason) => {
                let mut failed = false;
                for &j in changed.iter().rev() {
                    let (adapter, before) = &mut items[j];
                    let was_fixed = [
                        !before.config[0].fixed.is_empty(),
                        !before.config[1].fixed.is_empty(),
                    ];
                    if rollback(adapter, before, &Default::default(), was_fixed).is_err() {
                        failed = true;
                        continue;
                    }
                    let last = before.backup(root, "last")?;
                    let reverted = match prior[j].as_deref() {
                        Some(bytes) => store::save(&last, bytes).is_ok(),
                        None => std::fs::remove_file(&last).is_ok(),
                    };
                    if !reverted {
                        failed = true
                    }
                }
                return if failed {
                    Err(format!(
                        "{reason}. Возврат части адаптеров не подтверждён. Проверьте DNS Windows"
                    ))
                } else {
                    Err(reason)
                };
            }
        }
    }
    Ok(changed.len())
}
pub fn reset_selected(
    selected: Vec<State>,
    flush: bool,
    checkpoint: impl FnOnce() -> Res<()>,
) -> Res<String> {
    let _guard = BUSY
        .try_lock()
        .map_err(|_| "Дождитесь завершения смены DNS")?;
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Изменение DNS недоступно".into());
    }
    if selected.is_empty() || selected.iter().any(|s| !s.can_reset()) {
        return Err("Проверьте выбранные адаптеры".into());
    }
    let mut list = selected
        .into_iter()
        .map(|s| (Live(s.index), s))
        .collect::<Vec<_>>();
    checkpoint()?;
    let count = reset_many(&mut list, &store::root())?;
    for (_, before) in &list {
        let auto: [Family; 2] = Default::default();
        if before.config != auto {
            let _ = crate::profile::network::record(&before.guid, &before.config, &auto);
        }
    }
    let cache = if !flush {
        ""
    } else if super::flush().is_ok() {
        " · кеш очищен"
    } else {
        " · кеш очистить не удалось"
    };
    Ok(format!(
        "Автоматический DNS · изменено {count} из {}{cache}",
        list.len()
    ))
}
pub fn apply(
    before: &State,
    action: Change,
    force: bool,
    checkpoint: impl FnOnce() -> Res<()>,
) -> Res<Outcome> {
    let _guard = BUSY
        .try_lock()
        .map_err(|_| "Дождитесь завершения смены DNS")?;
    if crate::updates::isolated_guest() {
        return Err("Тестовая копия не меняет DNS Windows".into());
    }
    let root = store::root();
    if matches!(action, Change::FromCopy(_)) {
        return Err(INVALID.into());
    }
    let mut adapter = Live(before.index);
    let next = desired(before, &action, &root)?;
    verify(&adapter, before)?;
    if before.config != next {
        if let Change::Set(p) = &action {
            if !force && !check::preflight(p) {
                if !p.doh.is_empty() {
                    if !p.can_probe() {
                        return Err("Для проверки DNS-over-HTTPS нужен публичный адрес сервера. Настройки не изменены".into());
                    }
                    return Err("Не удалось проверить защищённый DNS. Настройки не изменены".into());
                }
                return Ok(Outcome::Ask(p.clone()));
            }
            if force && !p.doh.is_empty() {
                return Err("Сначала проверьте DNS-over-HTTPS".into());
            }
        }
        checkpoint()?;
    }
    let after = transact(&mut adapter, before, &action, &root, || {
        !matches!(action, Change::Set(_)) || system_resolution()
    })?;
    if before.config != after.config {
        let _ = crate::profile::network::record(&before.guid, &before.config, &after.config);
    }
    Ok(Outcome::Applied(after))
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) struct Fake {
        state: State,
        events: Vec<usize>,
        fail: Option<usize>,
        external: bool,
        strip: bool,
    }
    fn static4(last: u8) -> Family {
        Family::from_settings(vec![Ipv4Addr::new(192, 0, 2, last).into()], "")
    }
    impl Adapter for Fake {
        fn current(&self) -> Res<State> {
            Ok(self.state.clone())
        }
        fn write(&mut self, expected: &State, i: usize, value: &Family) -> Res<()> {
            verify(self, expected)?;
            self.events.push(i);
            if self.fail == Some(i) {
                self.fail = None;
                if self.external {
                    self.state.config[0] = static4(123)
                }
                return Err("denied".into());
            }
            self.state.config[i] = value.clone();
            if self.strip {
                self.state.config[i].properties.clear();
                self.strip = false
            }
            Ok(())
        }
    }
    #[test]
    fn dns_indicators_compare_both_families_and_encryption_not_just_the_first_ip() {
        let v6 = Family::from_settings(vec!["2001:db8::1".parse().unwrap()], "");
        let mut s = State {
            index: 77,
            guid: String::new(),
            automatic: true,
            servers: vec![],
            servers6: vec![],
            config: Default::default(),
        };
        assert!(s.fully_automatic());
        s.config[1] = v6.clone();
        assert!(!s.fully_automatic());
        s.config[1] = Default::default();
        s.config[1].profile = true;
        assert!(!s.fully_automatic());
        assert_eq!(s.friendly_name(&[]), "Профиль Windows");
        let mut p = super::super::catalog::items()
            .into_iter()
            .find(|p| p.name == "Google")
            .unwrap();
        p.doh = "https://dns.test/dns-query".into();
        p.primary6 = Some("2001:db8::53".parse().unwrap());
        p.secondary6 = None;
        p.secondary = Some("192.0.2.1".parse().unwrap());
        s.automatic = false;
        s.servers = p.addresses();
        s.config = preset_settings(&p, &v6);
        assert!(s.matches_preset(&p));
        assert_eq!(s.friendly_name(std::slice::from_ref(&p)), p.name);
        s.config[0].properties.clear();
        assert!(!s.matches_preset(&p));
        s.config = preset_settings(&p, &v6);
        s.config[0].fixed.pop();
        assert!(!s.matches_preset(&p));
        s.config = preset_settings(&p, &v6);
        s.config[1] = v6;
        assert!(!s.matches_preset(&p));
        p.primary6 = None;
        assert!(s.matches_preset(&p)); // Applying an IPv4-only preset preserves IPv6.
    }
    fn lab(tag: &str) -> (PathBuf, Fake, Change) {
        let dir = std::env::temp_dir().join(format!("nf-test-dns-{}-{tag}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let state = State {
            index: 77,
            guid: "1cb39583-a1d4-47e3-8684-dcf684ac5613".into(),
            automatic: true,
            servers: vec!["192.0.2.1".parse().unwrap()],
            servers6: vec![],
            config: [
                Family::default(),
                Family::from_settings(
                    vec!["2001:db8::1".parse().unwrap()],
                    "https://dns.test/dns-query",
                ),
            ],
        };
        let p = super::super::catalog::items()
            .into_iter()
            .find(|p| p.name == "Google")
            .unwrap();
        (
            dir,
            Fake {
                state,
                events: vec![],
                fail: None,
                external: false,
                strip: false,
            },
            Change::Set(p),
        )
    }
    pub(super) fn lab_copy(tag: &str) -> (PathBuf, Fake, State) {
        let (root, fake, _) = lab(tag);
        let before = fake.state.clone();
        (root, fake, before)
    }
    pub(super) fn finish(root: PathBuf) {
        for item in std::fs::read_dir(&root).unwrap() {
            let p = item.unwrap().path();
            assert!(p.file_name().unwrap().to_string_lossy().starts_with("dns-"));
            std::fs::remove_file(p).unwrap()
        }
        std::fs::remove_dir(root).unwrap()
    }
    #[test]
    fn multi_adapter_reset_reverts_previous_cards_and_snapshots() {
        let (root, one, _) = lab("multi");
        let (extra, mut two, _) = lab("other");
        two.state.index = 80;
        two.state.guid = "7fe3ec98-260a-4621-b1e2-03043c2d895f".into();
        two.fail = Some(1);
        two.state.config[0] = static4(49);
        let mut pairs = [(one.state.clone(), one), (two.state.clone(), two)].map(|(s, a)| (a, s));
        let old = pairs[0].1.backup(&root, "last").unwrap();
        store::save(&old, b"first-original-backup").unwrap();
        assert!(reset_many(&mut pairs, &root).is_err());
        assert_eq!(pairs[0].0.state, pairs[0].1);
        assert_eq!(pairs[1].0.state, pairs[1].1);
        assert_eq!(std::fs::read(&old).unwrap(), b"first-original-backup");
        pairs[1].0.state.index = 92;
        let done = pairs[0].0.events.len();
        assert!(reset_many(&mut pairs, &root).is_err());
        assert_eq!(pairs[0].0.events.len(), done);
        pairs[1].0.state.index = 80;
        assert_eq!(reset_many(&mut pairs, &root).unwrap(), 2);
        for (now, original) in &pairs {
            assert_eq!(now.state.config, [Family::default(), Family::default()]);
            assert_eq!(restore(&now.state, &root).unwrap(), original.config);
        }
        finish(root);
        finish(extra)
    }
    #[test]
    fn keeps_independent_modes_on_undo_and_legacy_import() {
        let (dir, mut a, operation) = lab("undo");
        let before = a.state.clone();
        let now = transact(&mut a, &before, &operation, &dir, || true).unwrap();
        assert_eq!(a.events, [0, 1]);
        assert!(now.config.iter().all(Family::encrypted));
        let words = std::fs::read(before.backup(&dir, "last").unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&words).contains("dns.google"));
        let restored = transact(&mut a, &now, &Change::Restore, &dir, || true).unwrap();
        assert_eq!(restored, before);
        let legacy_path = before.backup(&dir, "json").unwrap();
        store::save(&legacy_path,serde_json::json!({"index":8,"guid":before.guid,"servers":["192.0.2.4"],"automatic":false}).to_string().as_bytes()).unwrap();
        let v = legacy(&legacy_path, &before).unwrap();
        assert_eq!(v[0], static4(4));
        assert_eq!(v[1], before.config[1]);
        let Change::Set(mut p) = operation else {
            unreachable!()
        };
        p.primary6 = None;
        p.secondary6 = None;
        p.doh.clear();
        let v4 = transact(&mut a, &before, &Change::Set(p), &dir, || true).unwrap();
        assert_eq!(v4.config[1], before.config[1]);
        let next = transact(&mut a, &v4, &Change::Auto, &dir, || true).unwrap();
        assert_eq!(next.config, [Family::default(), Family::default()]);
        finish(dir)
    }
    #[test]
    fn failure_after_one_or_both_writes_preserves_last_good() {
        let (d, mut a, op) = lab("failure");
        let initial = a.state.clone();
        let before = transact(&mut a, &initial, &Change::Auto, &d, || true).unwrap();
        a.events.clear();
        let last = before.backup(&d, "last").unwrap();
        let saved = std::fs::read(&last).unwrap();
        a.fail = Some(1);
        assert!(transact(&mut a, &before, &op, &d, || true).is_err());
        assert_eq!(a.events, [0, 1, 0]);
        assert_eq!(a.state, before);
        a.events.clear();
        assert!(transact(&mut a, &before, &op, &d, || false).is_err());
        assert_eq!(a.events, [0, 1, 1, 0]);
        assert_eq!(a.state, before);
        a.events.clear();
        a.strip = true;
        assert!(transact(&mut a, &before, &op, &d, || true).is_err());
        assert_eq!(a.events, [0, 0]);
        assert_eq!(a.state, before);
        assert_eq!(std::fs::read(last).unwrap(), saved);
        finish(d)
    }
    #[test]
    fn external_edits_and_stale_indices_are_not_overwritten() {
        let (d, mut a, op) = lab("concurrent");
        let before = a.state.clone();
        a.state.guid = "00000000-0000-0000-0000-000000000000".into();
        assert!(transact(&mut a, &before, &op, &d, || true).is_err() && a.events.is_empty());
        a.state = before.clone();
        a.fail = Some(1);
        a.external = true;
        assert!(transact(&mut a, &before, &op, &d, || true).is_err());
        assert_eq!(a.state.config[0], static4(123));
        assert!(restore(&a.state, &d).is_err());
        let target = desired(&before, &op, &d).unwrap();
        a.state.config[0] = target[0].clone();
        let halfway = a.state.clone();
        assert!(transact(&mut a, &halfway, &Change::Auto, &d, || true).is_err());
        let recovered = transact(&mut a, &halfway, &Change::Restore, &d, || true).unwrap();
        assert_eq!(recovered, before);
        assert_eq!(a.events, [0, 1, 0]);
        finish(d)
    }
}
