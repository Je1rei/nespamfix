//! Live updates share the exact owners of the child processes. Each owner
//! retains the original Windows job and process handles throughout preparation.
//! No lookup by executable name is used to stop or restart a component.
use super::*;
#[path = "update_resume.rs"]
mod resume;
pub(crate) use resume::Resume;
use crate::tg;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

const CHANGED: &str = "Состояние служб изменилось. Проверьте версии и повторите.";
const BUSY: &str = "Компонент уже занят. Дождитесь завершения операции.";
const PROXY: &str = "Изменились параметры TgWsProxy. Проверьте порт и настройки.";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProxyOptions {
    pub port: u16,
    pub updates: bool,
    pub no_secure: bool,
    pub preset: Option<u8>,
    pub bind: Ipv4Addr,
}
#[derive(Default)]
pub(crate) struct ProxyOwner {
    task: tg::Proxy,
    last: Option<ProxyOptions>,
}
impl ProxyOwner {
    pub(crate) fn attach_classic(&mut self, conf: &serde_json::Value) -> Option<u32> {
        let options = proxy_for_profile(conf);
        let pid = self.task.attach_classic(options.port)?;
        self.last = Some(options);
        Some(pid)
    }
    pub(crate) fn resume_local(&mut self,conf:&serde_json::Value)->Res<Option<u32>> {
        self.change(Some(proxy_for_profile(conf)))
    }
    pub fn running(&mut self) -> Option<u32> {
        self.task.running().then(|| self.task.pid()).flatten()
    }
    pub fn change(&mut self, options: Option<ProxyOptions>) -> Res<Option<u32>> {
        let Some(options) = options else {
            self.task.stop()?;
            self.last = None;
            return Ok(None);
        };
        if self.running().is_none() {
            self.task.start(
                options.port,
                options.updates,
                options.no_secure,
                options.preset,
                options.bind,
            )?;
            self.last = Some(options);
        }
        self.running().map(Some).ok_or_else(|| CHANGED.into())
    }
    pub fn tray(&mut self, pid: u32, restart: bool) -> Res<Option<u32>> {
        if self.running() != Some(pid) {
            return Ok(self.running());
        }
        if restart {
            let options = self.last.ok_or(CHANGED)?;
            self.task.stop_for_restart()?;
            self.change(Some(options))
        } else {
            self.change(None)
        }
    }
}
#[derive(Clone, Default)]
pub(crate) struct Owners {
    pub zap: Arc<Mutex<zapret::Controller>>,
    pub proxy: Arc<Mutex<ProxyOwner>>,
}

/// Capture the running identities BEFORE showing the confirmation. The caller
/// must compare them with the current UI state and the owners recheck them
/// under their locks immediately before switching.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Restart {
    pub zap: Option<(u32, zapret::Choice)>,
    pub proxy: Option<u32>,
}
impl Restart {
    pub fn selected(
        kinds: impl IntoIterator<Item = Kind>,
        active: Option<&zapret::Choice>,
        pid: Option<u32>,
        proxy: Option<u32>,
    ) -> Self {
        let mut selected = Self::default();
        for kind in kinds {
            match kind {
                Z1 | Z2 => {
                    if let Some(choice) = active.filter(|c| c.v2 == (kind == Z2)) {
                        // A missing PID must fail the owner's check, never match another session.
                        selected.zap = Some((pid.unwrap_or(0), choice.clone()));
                    }
                }
                Tg => selected.proxy = proxy,
                App => {}
            }
        }
        selected
    }
    pub fn any(&self) -> bool {
        self.zap.is_some() || self.proxy.is_some()
    }
    pub fn notice(&self) -> &'static str {
        match (self.zap.is_some(), self.proxy.is_some()) {
            (true, true) => " Zapret и TgWsProxy этой копии перезапустятся.",
            (true, false) => " Zapret перезапустится с текущей стратегией.",
            (false, true) => " TgWsProxy перезапустится с тем же портом и ключом.",
            _ => "",
        }
    }
}
pub(crate) struct Request {
    pub owners: Owners,
    pub restart: Restart,
}
pub(crate) struct Running {
    pub zap: Option<(
        Option<zapret::Choice>,
        Option<u32>,
        Option<Arc<zapret::matches::Rules>>,
    )>,
    pub proxy: Option<Option<u32>>,
}
type Lists = Option<(PathBuf, Vec<u8>)>;
fn apply_lists<T>(clear: &Lists, commit: impl FnOnce() -> Res<T>) -> Res<T> {
    let Some((path, prior)) = clear else {
        return commit();
    };
    assets::ordinary(path, false)?;
    if fs::read(path).map_err(|_| IO)? != *prior {
        return Err("Списки изменились. Обновление отменено.".into());
    }
    let blank = serde_json::to_vec(&zapret::UserLists::default()).map_err(|_| IO)?;
    store::save(path, &blank)?;
    let result = commit();
    if result.is_err() {
        if assets::ordinary(path, false).is_err()
            || !fs::read(path).is_ok_and(|bytes| bytes == blank)
            || store::save(path, prior).is_err()
        {
            return Err(
                "Не удалось вернуть личные списки. Откройте копию перед обновлением.".into(),
            );
        }
    }
    result
}
fn proxy_config(base: &Path, options: ProxyOptions) -> Res<(String, serde_json::Value)> {
    let raw = tg::read_config(base)?;
    let cfg: serde_json::Value =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|_| PROXY)?;
    if !tg::valid_secret(&cfg)
        || cfg["port"].as_u64() != Some(u64::from(options.port))
        || cfg["host"]
            .as_str()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            != Some(options.bind)
    {
        return Err(PROXY.into());
    }
    Ok((raw, cfg))
}

/// Both old and new executables are pre-verified. The old one is retained
/// until the other component's restart and selector write have succeeded.
fn with_proxy<T>(
    owner: &mut ProxyOwner,
    expected: Option<u32>,
    old: &LocalRelease,
    next: &LocalRelease,
    commit: impl FnOnce() -> Res<T>,
) -> Res<T> {
    if owner.running() != expected {
        return Err(CHANGED.into());
    }
    let base = runtime::active()?;
    let prior = checked_file(&tg_exe()?, &old.release)?;
    if prior != old.bytes {
        return Err(CHANGED.into());
    }
    let state = if let Some(pid) = expected {
        let options = owner.last.ok_or(CHANGED)?;
        let (raw, cfg) = proxy_config(&base, options)?;
        if owner.running() != Some(pid) {
            return Err(CHANGED.into());
        }
        owner.task.stop_for_restart()?;
        Some((options, raw, cfg))
    } else {
        None
    };
    let mut started = None;
    let result = (|| {
        replace_telegram(&next.release, &next.bytes)?;
        if let Some((options, raw, before)) = &state {
            if tg::read_config(&base)? != *raw {
                return Err(PROXY.into());
            }
            started = owner.change(Some(*options))?;
            let (_, after) = proxy_config(&base, *options)?;
            if after["secret"] != before["secret"] || owner.running() != started {
                return Err(PROXY.into());
            }
        }
        commit()
    })();
    let Err(e) = result else { return result };
    let rollback = (|| -> Res<()> {
        if started.is_some() && owner.running().is_some() {
            if owner.running() != started {
                return Err(CHANGED.into());
            }
            owner.task.stop_for_restart()?;
        }
        let current = assets::digest(&tg_exe()?)?;
        if current == next.release.digest && current != old.release.digest {
            replace_telegram(&old.release, &old.bytes)?;
        } else if current != old.release.digest {
            return Err(CHANGED.into());
        }
        if let Some((options, raw, before)) = &state {
            if tg::read_config(&base)? != *raw {
                // Restore only the configuration we owned, never an externally
                // changed secret or address.
                let (_, now) = proxy_config(&base, *options)?;
                if now["secret"] != before["secret"] {
                    return Err(PROXY.into());
                }
                tg::save_config(&base, raw)?;
            }
            owner.change(Some(*options))?;
        }
        Ok(())
    })();
    Err(if rollback.is_err() {
        format!("{e} Проверьте TgWsProxy. Не удалось завершить возврат.")
    } else {
        format!("{e} Прежняя версия TgWsProxy сохранена.")
    })
}

pub(crate) struct Restoring {
    pub result: Res<crate::profile::Restored>,
    pub running: Option<Box<Running>>,
    pub warning: Option<String>,
}
fn proxy_for_profile(c: &serde_json::Value) -> ProxyOptions {
    ProxyOptions {
        port: c["tgPort"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n != 0)
            .unwrap_or(1443),
        updates: c["tgWsProxyCheckUpdates"].as_bool().unwrap_or(true),
        no_secure: c["tgNoTls"].as_bool().unwrap_or(false),
        preset: if c["tgManualRoutes"] == true {
            None
        } else {
            c["tgPreset"].as_u64().filter(|n| *n <= 3).map(|n| n as u8)
        },
        bind: crate::tg_profile::bind(c),
    }
}
impl Request {
    /// A preview is not permission to stop another window. Keep both owner
    /// locks from the final identity check through the restart and its report.
    pub(crate) fn restore(self, work: impl FnOnce() -> Res<crate::profile::Restored>) -> Restoring {
        let failed = |reason: &str| Restoring {
            result: Err(reason.into()),
            running: None,
            warning: None,
        };
        let Ok(mut zap) = self.owners.zap.try_lock() else {
            return failed(BUSY);
        };
        let Ok(mut proxy) = self.owners.proxy.try_lock() else {
            return failed(BUSY);
        };
        let current = zap.state();
        let zap_id = zap.pid();
        let tg_id = proxy.running();
        if self.restart.zap.is_some() != zap_id.is_some()
            || self.restart.zap != zap_id.zip(current)
            || self.restart.proxy != tg_id
            || tg_id.is_some() && proxy.last.is_none()
        {
            return failed(CHANGED);
        }
        let old_proxy = proxy.last;
        let mut suspended = None;
        let mut stopped_proxy = false;
        let result = (|| {
            if zap_id.is_some() {
                suspended = Some(zap.suspend()?)
            }
            if tg_id.is_some() {
                proxy.task.stop_for_restart()?;
                stopped_proxy = true;
            }
            work()
        })();
        let mut errors = vec![];
        if let Some(previous) = suspended {
            let restarted = match &result {
                Ok((cfg, _)) if cfg["enableZapret"] == true => zap.apply(zapret::Choice::from(cfg)),
                Ok(_) => Ok(()),
                Err(_) => zap.resume(previous),
            };
            if let Err(e) = restarted {
                errors.push(format!("Zapret · {e}"))
            }
        }
        if stopped_proxy {
            let request = match &result {
                Ok((cfg, _)) if cfg["enableTgWsProxy"] == true => Some(proxy_for_profile(cfg)),
                Ok(_) => None,
                Err(_) => old_proxy,
            };
            if let Err(e) = proxy.change(request) {
                errors.push(format!("TgWsProxy · {e}"))
            }
        } else if tg_id.is_some() && proxy.running().is_none() {
            errors.push("Не удалось подтвердить остановку TgWsProxy для перезапуска.".into())
        }
        let warning = (!errors.is_empty())
            .then(|| format!("Проверьте запуск компонентов. {}", errors.join(" · ")));
        let running = Some(Box::new(Running {
            zap: Some((zap.state(), zap.pid(), zap.report_rules())),
            proxy: Some(proxy.running()),
        }));
        Restoring {
            result,
            running,
            warning,
        }
    }
}
impl Request {
    pub(super) fn commit(
        &self,
        plans: &[(LocalRelease, LocalRelease)],
        clear: &Lists,
        stop: &AtomicBool,
        mut notify: impl FnMut(Progress),
    ) -> Res<()> {
        let proxy_plan = plans.iter().find(|(_, n)| n.release.kind == Tg);
        let zap_plan = plans
            .iter()
            .find(|(_, n)| matches!(n.release.kind, Z1 | Z2));
        if !self.restart.any()
            || proxy_plan.is_none() && self.restart.proxy.is_some()
            || zap_plan.is_none() && self.restart.zap.is_some()
        {
            return Err(CHANGED.into());
        }
        let mut zap = zap_plan
            .map(|_| self.owners.zap.try_lock().map_err(|_| BUSY))
            .transpose()?;
        let mut proxy = proxy_plan
            .map(|_| self.owners.proxy.try_lock().map_err(|_| BUSY))
            .transpose()?;
        let result = (|| -> Res<()> {
            let dir = versions_dir(true)?;
            if let Some(p) = proxy.as_mut()
                && p.running() != self.restart.proxy
            {
                return Err(CHANGED.into());
            }
            let mut selected = None;
            let mut replacement = None;
            if let Some((old, next)) = zap_plan {
                let v2 = next.release.kind == Z2;
                let controller = zap.as_mut().ok_or(CHANGED)?;
                let current = controller.state().filter(|c| c.v2 == v2);
                if current.as_ref() != self.restart.zap.as_ref().map(|(_, choice)| choice)
                    || current.is_some()
                        && controller.pid() != self.restart.zap.as_ref().map(|(pid, _)| *pid)
                    || installed(next.release.kind)? != old.release.version
                    || is_pinned(next.release.kind) != old.pin
                {
                    return Err(CHANGED.into());
                }
                let previous = selection(&dir, next.release.kind).ok();
                let (stage, choice, cat) =
                    unpack_zapret(&next.release, &next.bytes, &dir, next.pin)?;
                if let Some(c) = current {
                    zapret::available(controller.pid())?;
                    notify("Проверяю текущую стратегию в новой версии…".into());
                    replacement=Some(zapret::prepare_replacement(&c,&cat,clear.is_some())
                        .map_err(|_|"Текущая стратегия не прошла проверку в новой версии. Прежняя служба продолжает работать.")?);
                }
                selected = Some((stage, choice, cat, previous));
            }
            if stop.load(Ordering::Acquire) {
                return Err(CANCEL.into());
            }
            notify(Progress::Applying);
            if stop.load(Ordering::Acquire) {
                return Err(CANCEL.into());
            }
            let finish = || -> Res<()> {
                let Some((_, next)) = zap_plan else {
                    return Ok(());
                };
                let (mut stage, choice, cat, previous) = selected.ok_or(CHANGED)?;
                let kind = next.release.kind;
                let path = state_file(&dir, kind);
                let check = || -> Res<()> {
                    if previous.is_some() {
                        let now = selection(&dir, kind)?;
                        if previous.as_ref() != Some(&now) {
                            return Err(CHANGED.into());
                        }
                    } else if path.try_exists().map_err(|_| IO)? {
                        return Err(CHANGED.into());
                    }
                    Ok(())
                };
                check()?;
                zapret::verify_catalog(stage.path(), kind == Z2, &cat)?;
                let activate = || {
                    apply_lists(clear, || {
                        check()?;
                        store::save(&path, &serde_json::to_vec(&choice).map_err(|_| IO)?)?;
                        stage.commit();
                        remember(&next.release);
                        zapret::activate(kind == Z2, cat);
                        Ok(())
                    })
                };
                if let Some(candidate) = replacement {
                    let pid = self.restart.zap.as_ref().ok_or(CHANGED)?.0;
                    zap.as_mut()
                        .ok_or(CHANGED)?
                        .replace_running(pid, candidate, activate)?;
                } else {
                    activate()?;
                }
                // Old working files may only be retired once the new process
                // and all selectors are committed and the old job has exited.
                archive_replaced_zapret(&dir, &next.release, &choice, previous);
                Ok(())
            };
            if let Some((old, next)) = proxy_plan {
                with_proxy(
                    proxy.as_mut().ok_or(CHANGED)?,
                    self.restart.proxy,
                    old,
                    next,
                    finish,
                )
            } else {
                finish()
            }
        })();
        notify(Progress::Running(Box::new(Running {
            zap: zap.as_mut().map(|c| (c.state(), c.pid(), c.report_rules())),
            proxy: proxy.as_mut().map(|p| p.running()),
        })));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn only_targeted_owners_may_restart() {
        let choice = zapret::Choice::from(&json!({"zapretGeneration":2,"strategyV2":"general"}));
        let capture =
            |kinds: Vec<Kind>| Restart::selected(kinds, Some(&choice), Some(750), Some(38));
        assert!(!capture(vec![Z1]).any());
        assert!(!capture(vec![App]).any());
        assert_eq!(capture(vec![Z2]).zap, Some((750, choice.clone())));
        assert!(capture(vec![Z2]).proxy.is_none());
        assert!(capture(vec![Tg]).zap.is_none());
        assert_eq!(capture(vec![Z1, Tg]).proxy, Some(38));
        assert_ne!(
            capture(vec![Z2, Tg]),
            Restart::selected([Z2, Tg], Some(&choice), Some(751), Some(38))
        );
    }
    #[test]
    fn failed_commit_restores_only_lists_cleared_by_this_request() {
        let root = std::env::temp_dir().join(format!("lists-406-{}", tick()));
        fs::create_dir(&root).unwrap();
        let data = b"original".to_vec();
        let file = root.join("user.dat");
        fs::write(&file, &data).unwrap();
        let request = Some((file.clone(), data.clone()));
        let fail = || -> Res<()> { Err("test".into()) };
        assert_eq!(apply_lists(&request, fail).unwrap_err(), "test");
        assert_eq!(fs::read(&file).unwrap(), data);
        assert!(
            apply_lists(&request, || {
                fs::write(&file, b"new").unwrap();
                fail()
            })
            .is_err()
        );
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert!(apply_lists(&request, || Ok(())).is_err());
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&root).unwrap();
    }
    #[test]
    #[ignore = "Dedicated guest and private loopback port only"]
    fn vm_running() {
        assert!(
            isolated_guest()
                && assets::base()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Rust406UpdatesEngineLive")
        );
        assert!(
            !crate::diagnostics::status().2,
            "another proxy is already running"
        );
        initialize();
        let base = runtime::active().unwrap();
        let stop = AtomicBool::new(false);
        let release = pin(Tg, "1.11.4").unwrap().clone();
        let next = LocalRelease {
            bytes: load_release(&release, &stop, |_| {}).unwrap(),
            release,
            pin: false,
        };
        let tg = pin(Tg, Tg.bundled()).unwrap().clone();
        let original = LocalRelease {
            bytes: cached(&tg).unwrap(),
            release: tg.clone(),
            pin: false,
        };
        let owned = Owners::default();
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let options = ProxyOptions {
            port,
            updates: false,
            no_secure: false,
            preset: Some(0),
            bind: Ipv4Addr::LOCALHOST,
        };
        let current = || owned.proxy.lock().unwrap().running().unwrap();
        let id = owned
            .proxy
            .lock()
            .unwrap()
            .change(Some(options))
            .unwrap()
            .unwrap();
        let (_, config) = proxy_config(&base, options).unwrap();
        let verify = |version: &str| {
            let (_, restored) = proxy_config(&base, options).unwrap();
            assert!(config["secret"] == restored["secret"], "test key changed");
            assert_eq!(installed(Tg).unwrap(), version);
            let _stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        };
        let request = |id: u32| Request {
            owners: owned.clone(),
            restart: Restart {
                proxy: Some(id),
                zap: None,
            },
        };
        let mut reported = None;
        let mut sender = |p| {
            if let Progress::Running(report) = p {
                reported = report.proxy.flatten();
            }
        };
        let plans = [(original, next)];
        assert!(
            request(id + 1)
                .commit(&plans, &None, &stop, &mut sender)
                .is_err()
        );
        assert_eq!(id, current());
        let cancel = AtomicBool::new(true);
        assert!(
            request(id)
                .commit(&plans, &None, &cancel, &mut sender)
                .is_err()
        );
        assert_eq!(id, current());
        verify(Tg.bundled());
        let mut candidate =
            zapret::Choice::from(&json!({"zapretGeneration":2,"strategyV2":"general"}));
        let r = pin(Z2, Z2.bundled()).unwrap().clone();
        let dir = versions_dir(true).unwrap();
        let (_stage, _, cat) = unpack_zapret(&r, &cached(&r).unwrap(), &dir, false).unwrap();
        zapret::prepare_replacement(&candidate, &cat, false).unwrap();
        candidate.name = "missing in selected version".into();
        assert!(zapret::prepare_replacement(&candidate, &cat, true).is_err());
        assert!(!state_file(&dir, Z2).exists());
        println!(
            "Candidate validated in isolation, absent strategy refused. Wrong PID and cancellation left the same listener alive."
        );
        let fail = with_proxy(
            &mut owned.proxy.lock().unwrap(),
            Some(id),
            &plans[0].0,
            &plans[0].1,
            || -> Res<()> {
                verify("1.11.4");
                Err("second component rejected".into())
            },
        );
        assert!(fail.unwrap_err().contains("second component rejected"));
        let rollback = current();
        assert_ne!(rollback, id);
        verify(Tg.bundled());
        println!(
            "Live rollback after a failed second component restored binary, key and owned listener."
        );
        request(rollback)
            .commit(&plans, &None, &stop, &mut sender)
            .unwrap();
        assert_eq!(reported, Some(current()));
        assert_ne!(current(), rollback);
        verify("1.11.4");
        let before = current();
        install_group(
            &[r, tg],
            true,
            &stop,
            |_| {},
            Some(request(before)),
            || {
                crate::profile::checkpoint(
                    &json!({"configured":true}),
                    None,
                    crate::profile::Reason::Components,
                )
                .map(drop)
            },
        )
        .unwrap();
        assert_ne!(before, current());
        verify(Tg.bundled());
        assert!(state_file(&dir, Z2).is_file() && installed(Z2).unwrap() == Z2.bundled());
        let mut proxy = owned.proxy.lock().unwrap();
        let final_pid = proxy.running().unwrap();
        assert_eq!(proxy.tray(before, false).unwrap(), Some(final_pid));
        proxy.tray(final_pid, false).unwrap();
        assert!(proxy.running().is_none());
        println!(
            "Live TgWsProxy 1.12.0 -> 1.11.4 -> 1.12.0 plus Zapret 2 reinstall. Proxy key and ephemeral loopback port unchanged. No live Zapret launch."
        );
    }
}
