//! Preflight for service launch. Reuse the component release verifier,
//! cache, backup and transactional installer. Never switch the client itself.
use super::*;

#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub kind: Kind,
    pub status: Status,
}
#[derive(Default, Debug)]
pub(crate) struct Plan {
    pub items: Vec<Item>,
    pub releases: Vec<Release>,
}
impl Plan {
    pub fn names(&self) -> String {
        self.releases
            .iter()
            .map(|r| format!("{} {}", r.kind.name(), r.version))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn matches(&self, k: Kind) -> bool {
        self.items.iter().any(|i| {
            i.kind == k
                && i.status.installed == installed(k).ok()
                && i.status.pinned == is_pinned(k)
        })
    }
}
pub(crate) fn selected(zap: bool, v2: bool, tg: bool) -> Vec<Kind> {
    zap.then_some(if v2 { Z2 } else { Z1 })
        .into_iter()
        .chain(tg.then_some(Tg))
        .collect()
}
fn reachable(cancel: &AtomicBool) -> bool {
    for _ in 0..2 {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        for host in ["1.1.1.1", "8.8.8.8"] {
            let tx = tx.clone();
            thread::spawn(move || {
                let _ =
                    tx.send(crate::diagnostics::https(host, "/").is_some_and(|code| code < 500));
            });
        }
        drop(tx);
        while !cancel.load(Ordering::Acquire) {
            match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(true) => return true,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
        }
    }
    false
}
fn decide(row: &Status, full: bool) -> Option<Release> {
    if row.pinned || (!full && row.installed.is_some()) {
        return None;
    }
    row.available().then(|| row.latest.clone()).flatten()
}
pub(crate) fn check(kinds: &[Kind], full: bool, cancel: &AtomicBool) -> Res<Plan> {
    let mut plan = Plan::default();
    if isolated_guest() || kinds.is_empty() {
        return Ok(plan);
    }
    if kinds.len() > 2 || kinds.contains(&App) {
        return Err(BAD.into());
    }
    if full && !reachable(cancel) {
        return Err(if cancel.load(Ordering::Acquire) {
            CANCEL
        } else {
            "Нет интернета. Подключитесь к сети и повторите запуск в «Сервисах»."
        }
        .into());
    }
    // One feed per selected family. A failed API call never turns an
    // embedded rollback package into an advertised upgrade.
    let results = thread::scope(|s| {
        let jobs = kinds
            .iter()
            .copied()
            .map(|k| {
                s.spawn(move || {
                    if cancel.load(Ordering::Acquire) {
                        return Err(CANCEL.into());
                    }
                    let prior = installed(k).ok();
                    if !full && prior.is_some() {
                        return Ok(None);
                    }
                    let reply = load_feed(k.repo(), cancel);
                    if cancel.load(Ordering::Acquire) {
                        return Err(CANCEL.into());
                    }
                    if let Ok(releases) = &reply {
                        for r in releases
                            .iter()
                            .filter(|r| r.kind == k && pin(k, &r.version).is_none())
                        {
                            remember(r)
                        }
                        if matches!(k, Z1 | Z2) && zapret::names(k == Z2).next().is_none() {
                            hydrate(k)
                        }
                    }
                    let mut row = Status {
                        installed: prior.or_else(|| installed(k).ok()),
                        pinned: is_pinned(k),
                        ..Default::default()
                    };
                    row.found(k, &reply);
                    Ok::<_, String>(Some(Item {
                        kind: k,
                        status: row,
                    }))
                })
            })
            .collect::<Vec<_>>();
        jobs.into_iter()
            .map(|j| j.join().unwrap_or_else(|_| Err(FETCH.into())))
            .collect::<Res<Vec<_>>>()
    })?;
    for item in results.into_iter().flatten() {
        let k = item.kind;
        let row = &item.status;
        if let Some(release) = decide(row, full) {
            plan.releases.push(release)
        } else if row.installed.is_none() {
            if row.pinned {
                return Err(format!(
                    "Закреплённая версия {} недоступна. Восстановите её в разделе «Версии».",
                    k.name()
                ));
            }
            if let Some(entry) = pin(k, k.bundled()).filter(|r| cached(r).is_ok()) {
                plan.releases.push(entry.clone());
            } else {
                return Err(format!(
                    "Для {} нет проверенного файла. Откройте «Сервисы» → «Проверить обновления».",
                    k.name()
                ));
            }
        }
        plan.items.push(item)
    }
    Ok(plan)
}
pub(crate) fn install(
    plan: &Plan,
    stop: &AtomicBool,
    mut notify: impl FnMut(Progress),
    running: Option<services::Request>,
    before: impl FnOnce() -> Res<()>,
) -> Res<()> {
    if isolated_guest()
        || plan.releases.is_empty()
        || plan.releases.len() > 2
        || plan
            .releases
            .iter()
            .any(|r| r.kind == App || !plan.matches(r.kind))
    {
        return Err("Версии изменились. Проверьте обновления заново.".into());
    }
    let (missing, existing): (Vec<_>, Vec<_>) = plan.releases.iter().cloned().partition(|r| {
        plan.items
            .iter()
            .any(|i| i.kind == r.kind && i.status.installed.is_none())
    });
    // A genuinely absent package has no rollback image. Repair it separately
    // and never use this path to overwrite an active instance.
    if let Some(request) = &running
        && missing.iter().any(|r| match r.kind {
            Tg => request.restart.proxy.is_some(),
            Z1 | Z2 => request.restart.zap.is_some(),
            App => true,
        })
    {
        return Err("Сначала остановите компонент, который нужно восстановить.".into());
    }
    let mut once = Some(before);
    let mut backup = || match once.take() {
        Some(f) => f(),
        None => Ok(()),
    };
    let mut restored = Vec::new();
    let result = (|| {
        for r in missing {
            if stop.load(Ordering::Acquire) {
                return Err(CANCEL.into());
            }
            let job = Job {
                release: r.clone(),
                pin: false,
            };
            install_checked(&job, stop, &mut notify, None, || {
                if !plan.matches(r.kind) {
                    return Err("Пакет уже изменился".into());
                }
                backup()
            })?;
            restored.push(r.kind.name());
        }
        if !existing.is_empty() {
            if existing.iter().any(|r| !plan.matches(r.kind)) {
                return Err("Версии изменились во время установки.".into());
            }
            install_group(&existing, true, stop, &mut notify, running, backup)?
        }
        for r in &plan.releases {
            if installed(r.kind)? != r.version {
                return Err(format!(
                    "Не подтвердилась версия {} после установки.",
                    r.kind.name()
                ));
            }
        }
        Ok(())
    })();
    result.map_err(|e: String| {
        if restored.is_empty() {
            e
        } else {
            format!("Восстановлено · {}. {e}", restored.join(", "))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn home_never_installs_the_client_or_other_branch() {
        assert_eq!(selected(true, true, true), vec![Z2, Tg]);
        assert_eq!(selected(true, false, false), vec![Z1]);
        assert_eq!(selected(false, true, true), vec![Tg]);
        assert!(selected(false, true, false).is_empty());
    }
    #[test]
    fn fast_is_repair_only_and_full_obeys_pins_and_version_order() {
        let entry = pins().iter().find(|r| r.kind == Z2).unwrap().clone();
        let mut row = Status {
            latest: Some(entry.clone()),
            ..Default::default()
        };
        assert_eq!(decide(&row, false), Some(entry.clone()));
        row.installed = Some("1.0.0".into());
        assert_eq!(decide(&row, false), None);
        assert_eq!(decide(&row, true), Some(entry.clone()));
        row.pinned = true;
        assert_eq!(decide(&row, true), None);
        row.pinned = false;
        row.installed = Some(entry.version.clone());
        assert_eq!(decide(&row, true), None);
        row.installed = Some("99.0.0".into());
        assert_eq!(decide(&row, true), None);
        row.latest = None;
        assert_eq!(decide(&row, true), None);
    }
}
