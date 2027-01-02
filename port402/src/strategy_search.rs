//! Search is deliberately bounded by the signed-off catalogue. No scripts or
//! command lines are deserialized from history. Each trial owns its process.
use super::{Choice, Controller, Prepared, Res, available, diagnostics, names, store, verify};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PROBES: usize = 15;
include!("strategy_session.rs");
include!("generation_controller.rs");
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Score {
    pub name: String,
    pub first: usize,
    pub repeat: Option<usize>,
    pub when: u64,
    pub ms: u64,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub expected: usize,
    #[serde(default)]
    pub recipe: Option<Verified>,
    #[serde(default)]
    pub detail: Option<Reading>,
    #[serde(default)]
    pub missing: u8,
}
impl Score {
    pub fn valid(&self) -> bool {
        let n = self.expected();
        n >= PROBES
            && n <= 41
            && self.first <= n
            && self.repeat.is_none_or(|v| v <= n)
            && self.profile.len() < 192
            && self.missing < 16
            && self.ms < 1_000_000
            && self.detail.as_ref().is_none_or(Reading::valid)
            && match &self.recipe {
                Some(v) => v.check(&self.name).is_ok() && visible_count(v.mode()) == n,
                None => names(true).any(|s| s == self.name),
            }
    }
    pub fn title(&self) -> String {
        self.recipe
            .as_ref()
            .and_then(|v| v.check(&self.name).ok())
            .map(|r| r.title)
            .unwrap_or_else(|| self.name.clone())
    }
    pub fn expected(&self) -> usize {
        if self.expected == 0 {
            PROBES
        } else {
            self.expected
        }
    }
    pub fn stable(&self) -> bool {
        self.first == self.expected() && self.repeat == Some(self.expected())
    }
    pub fn recent(&self, now: u64) -> bool {
        self.when <= now && now - self.when < 86400
    }
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn history(data: &serde_json::Value) -> Vec<Score> {
    let mut list = serde_json::from_value::<Vec<Score>>(data.clone()).unwrap_or_default();
    list.retain(Score::valid);
    list.truncate(96);
    list
}
pub fn rank(mut list: Vec<Score>) -> Vec<Score> {
    list.retain(Score::stable);
    list.sort_by_key(|r| r.ms);
    let mut used = std::collections::BTreeSet::new();
    list.retain(|s| used.insert(s.name.clone()));
    list.truncate(3);
    list
}
pub struct Request {
    pub choice: Choice,
    pub minutes: u8,
    pub skip: bool,
    pub history: Vec<Score>,
    pub previous: Option<Choice>,
    pub resume: Option<Run>,
    pub pause: Arc<AtomicBool>,
}
impl Controller {
    fn restore(&mut self, original: Option<Prepared>) -> Res<()> {
        if let Some(prepared) = original {
            let child = available(None)
                .and_then(|_| prepared.launch(false))
                .map_err(|e| format!("Не удалось вернуть предыдущую стратегию. {e}"))?;
            self.0 = Some((child, prepared));
        }
        Ok(())
    }
    pub fn repair(
        &mut self,
        old: Choice,
        history: Vec<Score>,
        cancel: &AtomicBool,
        budget: &mut RepairBudget,
    ) -> Res<String> {
        let hash = context(&old)?;
        budget.available(Instant::now())?;
        if !diagnostics::status().0 {
            return Err("Нет соединения с интернетом. Автопочинка приостановлена".into());
        }
        let mut seen = std::collections::BTreeSet::new();
        let candidates = history
            .into_iter()
            .filter(|s| {
                s.profile == hash
                    && s.recent(now())
                    && s.name != old.name
                    && !budget.attempted(&hash, &s.name)
                    && seen.insert(s.name.clone())
            })
            .collect();
        let score = rank(candidates)
            .into_iter()
            .next()
            .ok_or("Нет дважды проверенных вариантов для этой сети и настроек")?;
        let name = score.name.clone();
        if !crate::tunnel::admin()
            || self.state().as_ref() != Some(&old)
            || old.custom.is_some()
            || !old.v2
            || !score.valid()
            || name == old.name
        {
            return Err("Стратегия изменилась. Проверка отменена".into());
        }
        available(self.pid())?;
        let mut c = old;
        c.name = name.clone();
        c.generated = score.recipe.clone();
        let next = Prepared::new(&verify(true)?, &store::root(), c)?;
        next.validate()?;
        available(self.pid())?;
        if cancel.load(Ordering::Acquire) {
            return Err("Проверка отменена".into());
        }
        let next = self.for_live(next)?;
        let Some((child, prior)) = self.take_current()? else {
            return Err("Zapret уже остановлен".into());
        };
        budget.record(Instant::now(), hash, name);
        drop(child);
        let trial = available(None).and_then(|_| next.launch(false));
        if let Ok(mut process) = trial {
            let ok = health() == CORE && process.live() && available(Some(process.id())).is_ok();
            if ok && !cancel.load(Ordering::Acquire) {
                self.0 = Some((process, next));
                return Ok(format!(
                    "Связь восстановлена. До перезапуска работает {}",
                    score.title()
                ));
            }
            process.stop_service()?;
        }
        self.restore(Some(prior))?;
        Err("Альтернатива не прошла проверку. Возвращена исходная стратегия".into())
    }
}
// WPF caps automatic trials at three per hour. This worker outlives
// changes to the chosen strategy and the settings screen.
#[derive(Default)]
pub struct RepairBudget(std::collections::VecDeque<(Instant, String, String)>);
impl RepairBudget {
    fn available(&mut self, now: Instant) -> Res<()> {
        while self
            .0
            .front()
            .is_some_and(|(t, _, _)| now.saturating_duration_since(*t) >= Duration::from_secs(3600))
        {
            self.0.pop_front();
        }
        if self.0.len() >= 3 {
            return Err(
                "За час уже было три попытки автопочинки. Смените стратегию вручную.".into(),
            );
        }
        Ok(())
    }
    fn attempted(&self, hash: &str, name: &str) -> bool {
        self.0.iter().any(|(_, h, n)| hash == h && name == n)
    }
    fn record(&mut self, now: Instant, hash: String, name: String) {
        self.0.push_back((now, hash, name))
    }
}
// Matching SiteProbe.Core, Telegram Web alone must not replace a
// working strategy, especially for users connected via local TgWsProxy.
const CORE: u8 = 0b11;
const OFFLINE: u8 = 0x80;
pub fn health() -> u8 {
    let stop = AtomicBool::new(false);
    let status = std::thread::scope(|s| {
        let first = s.spawn(|| crate::servers::http::measure_site(0, &stop).is_some());
        let second = crate::servers::http::measure_site(1, &stop).is_some();
        u8::from(first.join().unwrap_or(false)) | (u8::from(second) << 1)
    });
    if status == 0 && !diagnostics::status().0 {
        OFFLINE
    } else {
        status
    }
}
#[derive(Default)]
pub struct WatchState {
    passed: u8,
    retry: u8,
}
impl WatchState {
    /// A target must have worked before. A single failure is not a reason to
    /// replace an owned process, nor are unrelated errors on other targets.
    pub fn update(&mut self, now: u8) -> (Duration, bool) {
        if now == OFFLINE {
            self.retry = 0;
            return (Duration::from_secs(180), false);
        }
        let now = now & CORE;
        self.passed |= now;
        let lost = self.passed & !now;
        if self.retry & lost != 0 {
            self.retry = 0;
            (Duration::from_secs(180), true)
        } else {
            self.retry = lost;
            (Duration::from_secs(if lost == 0 { 180 } else { 40 }), false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(name: &str, ms: u64) -> Score {
        Score {
            name: name.into(),
            when: 500,
            first: 15,
            repeat: Some(15),
            ms,
            expected: 15,
            profile: String::new(),
            missing: 0,
            recipe: None,
            detail: None,
        }
    }
    #[test]
    fn no_partial_or_duplicate_winners() {
        let mut missed = row("missed", 0);
        missed.repeat = Some(14);
        let r = rank(vec![
            row("a", 2),
            row("a", 4),
            row("b", 3),
            missed,
            row("c", 1),
            row("d", 9),
        ]);
        assert_eq!(
            r.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["c", "a", "b"]
        );
        assert!(!r[0].recent(10));
        assert!(r[0].recent(501));
        assert!(!r[0].recent(86900));
        assert!(history(&serde_json::json!([row("unknown strategy", 40)])).is_empty());
    }
    #[test]
    fn repair_budget_is_per_hour_and_profile() {
        let mut b = RepairBudget::default();
        let start = Instant::now();
        for i in 0..3 {
            let t = start + Duration::from_secs(i);
            assert!(b.available(t).is_ok());
            b.record(t, "home".into(), i.to_string());
        }
        assert!(b.available(start + Duration::from_secs(3599)).is_err());
        assert!(b.attempted("home", "0") && !b.attempted("other", "0"));
        assert!(b.available(start + Duration::from_secs(3600)).is_ok());
        assert!(!b.attempted("home", "0") && b.attempted("home", "1"))
    }
    #[test]
    fn watch_requires_matching_confirmed_loss() {
        let mut w = WatchState::default();
        for (now, wait, repair) in [
            (0, 180, false),
            (7, 180, false),
            (6, 40, false),
            (5, 40, false),
            (7, 180, false),
            (3, 180, false),
            (1, 40, false),
            (OFFLINE, 180, false),
            (1, 40, false),
            (1, 180, true),
            (7, 180, false),
        ] {
            assert_eq!(w.update(now), (Duration::from_secs(wait), repair));
        }
    }
}
