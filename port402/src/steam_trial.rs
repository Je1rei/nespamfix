//! Compare only locally approved Steam profiles. Never adopt or
//! suspend a service owned by WPF. We keep the original prepared command and
//! files alive until the comparison is over, including on cancellation.
use super::{Choice, Controller, Prepared, Res, available, merged, verify};
use crate::{
    servers::{self, Report, Row},
    store,
};
use sha2::{Digest, Sha256};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

#[path = "cloud_compare.rs"]
mod cloud;
#[path = "network_key.rs"]
mod network_key;
#[path = "steam_plan.rs"]
mod plan;
pub(crate) use plan::{Options, Saved, options, saved, slot};

const STALE: &str = "Сеть или стратегия изменились. Проверьте связь ещё раз.";
const STOP: &str = "Сравнение остановлено. Предыдущий режим восстановлен.";
fn network() -> Res<String> {
    let uplinks = crate::traffic::uplinks();
    if uplinks.is_empty() {
        return Err(STALE.into());
    }
    // Connecting a datagram socket selects a local route. No datagrams are sent.
    let s = std::net::UdpSocket::bind(("0.0.0.0", 0)).map_err(|_| STALE)?;
    s.connect(("1.1.1.1", 443)).map_err(|_| STALE)?;
    let local = s.local_addr().map_err(|_| STALE)?.ip();
    let id = network_key::connected().unwrap_or_default();
    Ok(format!("{id}|{uplinks:?}|{local}"))
}
pub fn fingerprint(c: &Choice) -> Res<String> {
    if !c.v2 || c.custom.is_some() {
        return Err(STALE.into());
    }
    let mut digest = Sha256::new();
    digest.update(format!("{}|{c:?}|", network()?));
    digest.update(super::strategy_text(c)?);
    let root = store::root();
    for text in merged(&root, c)? {
        digest.update((text.len() as u64).to_le_bytes());
        digest.update(text)
    }
    if c.full {
        digest.update(crate::ipsets::read(&root, true)?.unwrap_or_default());
    }
    digest.update(verify(true)?.to_string_lossy().as_bytes());
    Ok(digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
#[derive(Clone, Debug)]
pub struct Change {
    pub before: Choice,
    pub after: Choice,
    pub context: String,
    pub pid: u32,
    pub trial_id: u64,
    pub proxy: Option<servers::Proxy>,
    selection: Option<plan::Selection>,
}
impl Change {
    pub fn site_changes(&self) -> Vec<(String, String)> {
        self.selection
            .as_ref()
            .map(|s| s.site_changes())
            .unwrap_or_default()
    }
    pub fn label(&self) -> String {
        self.selection
            .as_ref()
            .map(|s| s.label())
            .unwrap_or_else(|| self.after.steam_label().into())
    }
    pub fn active_label(&self) -> String {
        self.selection
            .as_ref()
            .map(|s| s.active_label())
            .unwrap_or_else(|| self.before.steam_label().into())
    }
    pub fn job(self, undo: bool) -> Job {
        if self.selection.is_some() {
            Job::ApplyPreset(self, undo)
        } else {
            Job::Commit(self, undo)
        }
    }
}
pub struct Evaluation {
    pub report: Report,
    pub lines: Vec<String>,
    pub proposed: Option<Change>,
}
pub struct Request {
    pub original: Choice,
    pub report: Report,
    pub pid: u32,
}
pub enum Job {
    Evaluate(Request),
    Commit(Change, bool),
    ApplyPreset(Change, bool),
}
pub enum ResultState {
    Measured(Evaluation),
    Applied(Change, bool),
}
#[cfg(test)]
fn good(rows: &[Row]) -> usize {
    rows.iter().filter(|v| v.passed()).count()
}
#[cfg(test)]
fn improves(current: &[Row], candidate: &[Row]) -> bool {
    current.len() == candidate.len()
        && good(candidate) > good(current)
        && current.iter().all(|base| {
            candidate
                .iter()
                .find(|r| r.key == base.key)
                .is_some_and(|r| !r.skipped && (!base.passed() || r.passed()))
        })
}
pub fn candidates(report: &Report, old: u8) -> Vec<u8> {
    let affected = report
        .rows
        .iter()
        .filter(|r| r.tunable())
        .filter_map(Row::target)
        .fold(0u8, |mask, t| mask | t.steam_change());
    let mut result = Vec::new();
    for mode in [old | affected, old ^ affected, 1, 2, 3, 0] {
        if mode != old && (mode ^ old) & !affected == 0 && !result.contains(&mode) {
            result.push(mode)
        }
    }
    if report.compare_cloud() {
        let comparison = old ^ 2;
        result.retain(|v| *v != comparison);
        result.insert(0, comparison);
    }
    result
}
fn cloud_result(rows: &[Row]) -> Option<(usize, bool)> {
    let mut passed = 0;
    for key in ["CloudS3", "CloudAzureSweden", "S3Transfer"] {
        let live = rows.iter().find(|r| r.key == key && !r.skipped)?.passed();
        passed += usize::from(live);
        if key == "S3Transfer" {
            return Some((passed, live));
        }
    }
    None
}
fn cloud_line(title: &str, rows: &[Row]) -> Res<String> {
    let (hits, file) = cloud_result(rows).ok_or(STALE)?;
    Ok(format!(
        "Cloud · {title} · {hits}/3 · {}",
        if file {
            "64 КБ получены"
        } else {
            "нет 64 КБ"
        }
    ))
}
fn trial_id() -> Res<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| STALE)?
        .as_micros() as u64)
}
fn check_token(stop: &AtomicBool) -> Res<()> {
    if stop.load(Ordering::Acquire) {
        Err(STOP.into())
    } else {
        Ok(())
    }
}
fn samples(list: &[&servers::Target], stop: &AtomicBool) -> Res<Vec<Row>> {
    let rows = Mutex::new(vec![]);
    servers::run(list, None, stop, false, |r| rows.lock().unwrap().push(r));
    check_token(stop)?;
    let result = rows.into_inner().map_err(|_| STALE)?;
    if result.len() != list.len() {
        return Err(STALE.into());
    }
    Ok(result)
}
impl Controller {
    fn steam_check(&mut self, c: &Choice, digest: &str, pid: u32) -> Res<()> {
        if self.state().as_ref() != Some(c)
            || self.boot_enabled()
            || !self
                .0
                .as_ref()
                .is_some_and(|(_, prepared)| prepared.scope_matches())
            || self.pid() != Some(pid)
            || !crate::tunnel::admin()
            || fingerprint(c)? != digest
        {
            return Err(STALE.into());
        }
        available(self.pid())
    }
    pub fn steam_job(
        &mut self,
        job: Job,
        stop: &AtomicBool,
        progress: impl Fn(String),
    ) -> Res<ResultState> {
        let preset = matches!(&job, Job::ApplyPreset(..));
        match job {
            Job::Evaluate(req) => self
                .steam_trials(req, stop, progress)
                .map(ResultState::Measured),
            Job::Commit(change, undo) | Job::ApplyPreset(change, undo) => {
                self.steam_check(&change.before, &change.context, change.pid)?;
                if !undo && !change.proxy.is_some_and(servers::Proxy::live) {
                    return Err(STALE.into());
                }
                if preset {
                    change
                        .selection
                        .as_ref()
                        .ok_or(STALE)?
                        .check(&change.before, &change.after)?;
                } else {
                    let mut expected = change.before.clone();
                    expected.steam = change.after.steam;
                    if change.selection.is_some()
                        || change.after != expected
                        || change.after.steam > 3
                    {
                        return Err(STALE.into());
                    }
                }
                check_token(stop)?;
                let after_digest = fingerprint(&change.after)?;
                self.apply(change.after.clone())?;
                if fingerprint(&change.after).ok().as_ref() != Some(&after_digest) {
                    self.apply(change.before)?;
                    return Err(STALE.into());
                }
                let next = Change {
                    before: change.after,
                    after: change.before,
                    context: after_digest,
                    pid: self.pid().ok_or(STALE)?,
                    trial_id: change.trial_id,
                    proxy: change.proxy,
                    selection: change.selection.map(plan::Selection::reversed),
                };
                Ok(ResultState::Applied(next, undo))
            }
        }
    }
    fn steam_trials(
        &mut self,
        req: Request,
        stop: &AtomicBool,
        progress: impl Fn(String),
    ) -> Res<Evaluation> {
        let Request {
            original,
            report,
            pid,
        } = req;
        let proxy = report.proxy.filter(|p| p.live()).ok_or(STALE)?;
        if !report.can_compare() {
            return Err(STALE.into());
        }
        self.steam_check(&original, &report.context, pid)?;
        check_token(stop)?;
        let key = plan::slot(&original)?;
        let base_dir = verify(true)?;
        progress(if report.quick {
            "Перехожу от быстрой проверки к полной…".into()
        } else {
            "Повторяю полную проверку исходного режима…".into()
        });
        let initial = full_report(&report, proxy, stop)?;
        self.steam_check(&original, &report.context, pid)?;
        if !proxy.live() || plan::slot(&original)? != key {
            return Err(STALE.into());
        }
        let mut lines = vec![format!(
            "Исходный режим · {} из {}",
            initial.counts().0,
            initial.counts().1
        )];
        if initial.compare_cloud() {
            lines.push(cloud_line("исходный режим", &initial.rows)?)
        }
        let repeated = report
            .rows
            .iter()
            .any(|r| r.tunable() && initial.rows.iter().any(|p| p.key == r.key && p.tunable()))
            || (report.compare_cloud() && initial.compare_cloud());
        let mut pending = if initial.can_compare() && repeated {
            plan::plan(&original, &initial, &key)?
        } else {
            Vec::new()
        };
        if pending.is_empty() {
            let reason = if repeated {
                "Для этой ошибки нет подходящего варианта в комплекте."
            } else {
                "Прежний сбой не повторился при полной проверке. Настройки не изменены."
            };
            return evaluation(
                initial.clone(),
                &initial,
                &original,
                pid,
                proxy,
                lines,
                None,
                reason,
            );
        }
        check_token(stop)?;
        self.steam_check(&original, &report.context, pid)?;
        let (child, previous) = self.take_current()?.ok_or(STALE)?;
        drop(child);
        let result = (|| -> Res<_> {
            let check = || -> Res<()> {
                check_token(stop)?;
                if !proxy.live()
                    || fingerprint(&original)? != initial.context
                    || plan::slot(&original)? != key
                {
                    return Err(STALE.into());
                }
                Ok(())
            };
            let evidence = if initial.compare_cloud() && original.generated.is_none() {
                let v = cloud::compare(&base_dir, &original, &key, stop, &check, &progress)?;
                lines.push(v.summary());
                Some(v)
            } else {
                None
            };
            let mut tried = Vec::new();
            let mut methods = std::collections::BTreeSet::new();
            let mut steam_count = 0;
            let mut winner = None;
            let mut best = initial.clone();
            // The queue contains only choices from the embedded table.
            // Recompute after an improvement to preserve previously healed
            // endpoints. Stop if no further useful change remains.
            while let Some(candidate) = pending.first().cloned() {
                pending.remove(0);
                if tried.contains(&candidate.preset) || candidate.choice == original {
                    continue;
                }
                if evidence.as_ref().is_some_and(|e| !candidate.eligible(e)) {
                    continue;
                }
                if let Some(method) = candidate.method() {
                    if !methods.insert(method) {
                        continue;
                    }
                } else {
                    if steam_count >= 24 {
                        continue;
                    }
                    steam_count += 1;
                }
                tried.push(candidate.preset);
                let label = candidate.label();
                let focus = plan::focus(&candidate);
                if focus.is_empty() {
                    continue;
                }
                check()?;
                available(None)?;
                progress(format!("Проверяю вариант {} · {label}", tried.len()));
                let prepared = Prepared::new(&base_dir, &store::root(), candidate.choice.clone())?;
                prepared.validate()?;
                check()?;
                available(None)?;
                let mut owner = prepared.launch(false)?;
                let mut rounds = plan::Rounds::default();
                while !rounds.finished() {
                    check()?;
                    if !owner.live() {
                        return Err(STALE.into());
                    }
                    available(Some(owner.id()))?;
                    progress(format!("{} · раунд {} из 3", label, rounds.count + 1));
                    let sample = samples(&focus, stop)?;
                    if !owner.live() || !proxy.live() {
                        return Err(STALE.into());
                    }
                    rounds.add(&plan::recovered(&best, &candidate, &sample));
                }
                check()?;
                let keys = rounds.confirmed();
                let mut description = format!("{label} · {} из {}", rounds.best(), rounds.count);
                if !keys.is_empty() {
                    let mut final_report = None;
                    for attempt in 1..=3 {
                        progress(format!("Полная контрольная проверка · {attempt}"));
                        check()?;
                        if !owner.live() {
                            return Err(STALE.into());
                        }
                        available(Some(owner.id()))?;
                        let measured = full_report(&initial, proxy, stop)?;
                        check()?;
                        if !owner.live() {
                            return Err(STALE.into());
                        }
                        available(Some(owner.id()))?;
                        if keys.iter().any(|k| k == "S3Transfer") {
                            lines.push(cloud_line("контроль", &measured.rows)?);
                        }
                        if plan::confirmed_full(&best, &measured, &keys)
                            && measured.improves(&initial)
                            && winner.as_ref().is_none_or(|v: &plan::Candidate| {
                                !v.preset.transfer
                                    || cloud_result(&measured.rows) == Some((3, true))
                            })
                        {
                            final_report = Some(measured);
                            break;
                        }
                        if !plan::may_check_again(&best, &measured, &keys) {
                            break;
                        }
                    }
                    if let Some(measured) = final_report {
                        let restored = plan::recovered_title(&measured, &keys);
                        description.push_str(" · подтверждено");
                        if !restored.is_empty() {
                            lines.push(format!("Снова доступны · {restored}"))
                        }
                        pending = plan::plan(&candidate.choice, &measured, &key)?;
                        best = measured;
                        winner = Some(candidate);
                    } else {
                        description.push_str(" · нет полного подтверждения")
                    }
                } else {
                    description.push_str(" · нет устойчивого улучшения")
                }
                if !owner.live() {
                    return Err("Проверяемый процесс завершился.".into());
                }
                available(Some(owner.id()))?;
                lines.push(description);
                drop(owner);
                if !best.can_compare() {
                    break;
                }
            }
            check_token(stop)?;
            if let Some(e) = evidence
                && let Some(file) = best.rows.iter_mut().find(|r| r.key == "S3Transfer")
            {
                let mut detail = file.detail.chars().take(128).collect::<String>();
                detail.push_str(" · ");
                detail.push_str(&e.summary());
                if detail.len() <= 512 {
                    file.detail = detail
                }
            }
            Ok((best, winner))
        })();
        progress("Возвращаю предыдущий режим…".into());
        let restored = available(None)
            .and_then(|_| previous.launch(false))
            .map_err(|e| format!("Не удалось вернуть предыдущий режим. {e}"))?;
        self.0 = Some((restored, previous));
        let pid = self.pid().ok_or(STALE)?;
        self.steam_check(&original, &initial.context, pid)?;
        check_token(stop)?;
        if !proxy.live() {
            return Err(STALE.into());
        }
        let (best, winner) = result?;
        let reason = winner
            .as_ref()
            .map(|c| {
                format!(
                    "Проверен вариант «{}». Прежние настройки сохранены.",
                    c.preset.label()
                )
            })
            .unwrap_or_else(|| "Устойчивого улучшения нет. Возвращён прежний режим.".into());
        evaluation(
            best, &initial, &original, pid, proxy, lines, winner, &reason,
        )
    }
}

fn full_report(base: &Report, proxy: servers::Proxy, stop: &AtomicBool) -> Res<Report> {
    check_token(stop)?;
    if !proxy.live() {
        return Err(STALE.into());
    }
    let rows = Mutex::new(Vec::new());
    servers::run(&servers::targets(false), Some(proxy.pid), stop, true, |r| {
        rows.lock().unwrap().push(r)
    });
    check_token(stop)?;
    let report = Report {
        quick: false,
        rows: rows.into_inner().map_err(|_| STALE)?,
        context: base.context.clone(),
        strategy: base.strategy.clone(),
        time: servers::stamp(),
        proxy: Some(proxy),
        ..Default::default()
    };
    if !report.complete_for_comparison() || !proxy.live() {
        return Err(STALE.into());
    }
    Ok(report)
}
fn evaluation(
    mut report: Report,
    base: &Report,
    original: &Choice,
    pid: u32,
    proxy: servers::Proxy,
    lines: Vec<String>,
    winner: Option<plan::Candidate>,
    reason: &str,
) -> Res<Evaluation> {
    let id = trial_id()?;
    // Keep reports bounded for the encrypted history. A large catalog can
    // have hundreds of rejected options. Preserve evidence and all successes.
    let mut lines = lines;
    if lines.len() > 128 {
        let before = lines.len();
        let mut drop_count = before - 127;
        lines.retain(|l| {
            if drop_count > 0 && l.ends_with("нет устойчивого улучшения") {
                drop_count -= 1;
                return false;
            }
            true
        });
        if lines.len() > 127 {
            lines.drain(4..(4 + lines.len() - 127));
        }
        lines.push(format!("В истории скрыто строк · {}", before - lines.len()));
    }
    report.time = servers::stamp();
    report.trial = Some(servers::Trial {
        id,
        outcome: if winner.is_some() {
            servers::Outcome::Proposed
        } else {
            servers::Outcome::Unchanged
        },
        before: base
            .rows
            .iter()
            .filter(|r| r.passed())
            .map(|r| r.key.clone())
            .collect(),
        reason: reason.into(),
    });
    report.context.clear();
    report.proxy = None;
    if !report.valid() {
        return Err(STALE.into());
    }
    Ok(Evaluation {
        report,
        lines,
        proposed: winner.map(|v| Change {
            before: original.clone(),
            selection: v.proof(original),
            after: v.choice,
            context: base.context.clone(),
            pid,
            trial_id: id,
            proxy: Some(proxy),
        }),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str, ok: bool) -> Row {
        Row {
            key: name.to_owned(),
            ok,
            ms: 33,
            recovered: false,
            first: None,
            final_response: false,
            skipped: false,
            detail: String::new(),
        }
    }
    #[test]
    fn trials_reject_lost_service_or_false_positive() {
        let old = vec![
            sample("Akamai", true),
            sample("CloudS3", false),
            sample("CloudGoogle", false),
        ];
        let mut better = old.clone();
        better[1].ok = true;
        assert!(improves(&old, &better));
        better[0].ok = false;
        better[2].ok = true;
        assert!(!improves(&old, &better));
        better[0].ok = true;
        better[2].recovered = true;
        better[1].ok = false;
        assert!(!improves(&old, &better));
        assert_eq!(
            candidates(
                &Report {
                    rows: old,
                    ..Default::default()
                },
                1
            ),
            vec![3]
        );
        assert!(
            candidates(
                &Report {
                    rows: vec![sample("ping:1.1.1.1", false)],
                    ..Default::default()
                },
                1
            )
            .is_empty()
        );
    }
    #[test]
    fn cloud_evidence_distinguishes_two_endpoints_from_the_actual_transfer() {
        let mut rows = vec![sample("CloudS3", true), sample("CloudAzureSweden", true)];
        assert_eq!(cloud_result(&rows), None);
        rows.push(sample("S3Transfer", false));
        assert_eq!(cloud_result(&rows), Some((2, false)));
        rows[2].ok = true;
        assert_eq!(cloud_result(&rows), Some((3, true)));
        rows[2].recovered = true;
        assert_eq!(cloud_result(&rows), Some((2, false)));
    }
    #[test]
    fn cannot_control_another_process() {
        let mut c = Controller::default();
        let selected = Choice::from(&serde_json::json!({"zapretGeneration":2}));
        let r = c.steam_job(
            Job::Commit(
                Change {
                    after: selected.clone(),
                    before: selected,
                    context: String::new(),
                    pid: 0,
                    trial_id: 0,
                    selection: None,
                    proxy: None,
                },
                false,
            ),
            &AtomicBool::new(false),
            |_| {},
        );
        assert!(r.is_err() && c.pid().is_none());
    }
}
