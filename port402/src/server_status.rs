//! How the server panel scores repeat attempts, records a trial and estimates time.
//! None of this display state authorizes changing a live strategy.
use super::{Report, Row, Target};
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Attempt {
    pub ok: bool,
    pub detail: String,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Outcome {
    Unchanged,
    Proposed,
    Applied,
    Restored,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Trial {
    pub id: u64,
    pub outcome: Outcome,
    pub before: Vec<String>,
    pub reason: String,
}
impl Trial {
    pub fn valid(&self, report: &Report) -> bool {
        self.id != 0
            && self.reason.len() <= 512
            && !self.reason.chars().any(char::is_control)
            && self.before.len() <= report.rows.len()
            && self
                .before
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.before.len()
            && self
                .before
                .iter()
                .all(|key| report.rows.iter().any(|r| r.key == *key))
    }
}
impl Target {
    pub fn optional(&self) -> bool {
        self.group == "Необязательные"
    }
    pub fn advisory(&self) -> bool {
        self.key == "S3Transfer"
            || self.kind == "ping"
            || matches!(self.group.as_str(), "Голос и RTC" | "Telegram")
    }
    pub(super) fn confirm_success(&self) -> bool {
        self.key == "site:https://redirector.googlevideo.com"
            || self.url.starts_with("https://i.ytimg.com/") && self.url.ends_with(".jpg")
    }
}
impl Row {
    pub fn unstable(&self) -> bool {
        // Old reports kept only the successful second attempt and recovered=true.
        !self.skipped && (self.recovered || (!self.ok && self.first.as_ref().is_some_and(|x| x.ok)))
    }
    pub fn passed(&self) -> bool {
        self.ok && !self.skipped && !self.unstable()
    }
    pub fn tunable(&self) -> bool {
        !self.ok
            && !self.skipped
            && !self.unstable()
            && !self.final_response
            && self.target().is_some_and(|t| {
                !t.optional() && !t.advisory() && (t.steam_change() != 0 || t.site().is_some())
            })
    }
    pub(super) fn confirm(self, mut second: Self) -> Self {
        if self.key != second.key {
            // There is never a legitimate mixed-key pair. Make the row unavailable.
            return Self {
                ok: false,
                skipped: true,
                detail: "Адрес повторной проверки изменился".into(),
                ..self
            };
        }
        second.skipped |= self.skipped;
        second.recovered = !second.skipped && !self.ok && second.ok;
        second.ok &= self.ok && !second.skipped;
        second.final_response |= self.final_response;
        second.first = Some(Attempt {
            ok: self.ok,
            detail: self.detail,
        });
        second
    }
}
impl Report {
    pub fn counts(&self) -> (usize, usize) {
        let scored = self
            .rows
            .iter()
            .filter(|r| !r.skipped && r.target().is_some_and(|t| !t.optional()));
        (
            scored.clone().filter(|r| r.passed()).count(),
            scored.count(),
        )
    }
    pub fn skipped(&self) -> usize {
        self.rows.iter().filter(|r| r.skipped).count()
    }
    pub fn unstable(&self) -> usize {
        self.rows.iter().filter(|r| r.unstable() && r.target().is_some_and(|t|!t.optional())).count()
    }
    pub fn optional_count(&self) -> usize {
        self.rows.iter().filter(|r| !r.skipped && r.target().is_some_and(Target::optional)).count()
    }
    pub fn complete_for_comparison(&self) -> bool {
        self.valid() && !self.context.is_empty() && self.skipped() == 0
    }
    pub fn compare_cloud(&self) -> bool {
        !self.quick
            && self.complete_for_comparison()
            && self
                .rows
                .iter()
                .any(|r| r.key == "S3Transfer" && !r.ok && !r.unstable())
            && self.rows.iter().any(|r| {
                matches!(r.key.as_str(), "CloudS3" | "CloudAzure" | "CloudGoogle") && r.passed()
            })
    }
    pub fn can_compare(&self) -> bool {
        if self.compare_cloud() {
            return true;
        }
        self.complete_for_comparison()
            && self
                .rows
                .iter()
                .any(|r| r.passed() && r.target().is_some_and(|t| !t.optional() && !t.advisory()))
            && self.rows.iter().any(Row::tunable)
    }
    pub fn improves(&self, base: &Self) -> bool {
        if self.quick
            || base.quick
            || self.context != base.context
            || !self.complete_for_comparison()
            || !base.can_compare()
        {
            return false;
        }
        let passed = |row: &Row| self.rows.iter().any(|r| r.key == row.key && r.passed());
        base.rows
            .iter()
            .filter(|r| r.passed() && r.target().is_some_and(|t| !t.optional() && !t.advisory()))
            .all(passed)
            && (base.rows.iter().any(|r| r.tunable() && passed(r))
                || (base.compare_cloud()
                    && ["S3Transfer", "CloudS3", "CloudAzureSweden"]
                        .iter()
                        .all(|key| self.rows.iter().any(|r| r.key == *key && r.passed()))))
    }
    pub fn caption(&self) -> String {
        if let Some(t) = &self.trial {
            let before = self
                .rows
                .iter()
                .filter(|r| r.target().is_some_and(|x| !x.optional()) && t.before.contains(&r.key))
                .count();
            let delta = self.counts().0 as i32 - before as i32;
            return match t.outcome {
                Outcome::Applied => format!("Применено · {delta:+}"),
                Outcome::Restored => "Прежний режим возвращён".into(),
                Outcome::Proposed => format!("Предложено · {delta:+}"),
                Outcome::Unchanged => "Без изменений".into(),
            };
        }
        if !self.trials.is_empty() {
            return "Результаты подбора".into();
        }
        if self.quick {
            "Быстрая проверка".into()
        } else {
            "Полная проверка".into()
        }
    }
}
pub fn duration(n: u32) -> String {
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{:02}:{:02}", n / 60, n % 60)
    }
}

pub struct Clock {
    started: Instant,
    prior: f64,
    estimate: f64,
    last: f64,
    tick: u64,
}
impl Clock {
    pub fn start(history: &[Report], quick: bool, trial: bool) -> Self {
        let mut count = 0;
        let mut sum = 0;
        for r in history
            .iter()
            .filter(|r| {
                r.seconds > 0
                    && r.seconds <= 86400
                    && r.trial.is_some() == trial
                    && (trial || r.quick == quick)
            })
            .take(5)
        {
            sum += r.seconds;
            count += 1;
        }
        let prior = if count > 0 {
            sum as f64 / count as f64
        } else if trial {
            40.
        } else if quick {
            13.
        } else {
            25.
        };
        Self {
            started: Instant::now(),
            prior,
            estimate: prior,
            last: 0.,
            tick: 0,
        }
    }
    pub fn elapsed(&self) -> u32 {
        self.started
            .elapsed()
            .as_secs_f64()
            .ceil()
            .clamp(1., 86400.) as u32
    }
    pub fn changed(&mut self) -> bool {
        let now = self.started.elapsed().as_secs();
        std::mem::replace(&mut self.tick, now) != now
    }
    pub fn progress(&mut self, done: usize, count: usize) {
        let s = self.started.elapsed().as_secs_f64();
        self.last = s;
        if s < 1. || done == 0 || done >= count {
            return;
        }
        let w = (s / self.prior * 0.65).min(0.5);
        let target = (self.prior * (1. - w) + w * s * count as f64 / done as f64)
            .clamp(self.prior * 0.75, self.prior * 3.);
        self.estimate = self.estimate * 0.65 + target * 0.35;
    }
    pub fn label(&self) -> String {
        let s = self.started.elapsed().as_secs_f64();
        let remaining = self.estimate + (s - self.last - 2.).clamp(0., 8.) - s;
        let left = if remaining > 0. {
            format!("≈ {}", duration(remaining.ceil() as u32))
        } else {
            "уточняем…".into()
        };
        format!("Прошло {}   ·   Осталось {left}", duration(s as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(key: &str, ok: bool) -> Row {
        Row {
            key: key.into(),
            ok,
            detail: if ok {
                "OK".into()
            } else {
                "Нет ответа".into()
            },
            ms: 7,
            recovered: false,
            first: None,
            final_response: false,
            skipped: false,
        }
    }
    fn full() -> Report {
        Report {
            rows: super::super::targets(false)
                .iter()
                .map(|t| row(&t.key, true))
                .collect(),
            context: "safe fixture".into(),
            ..Default::default()
        }
    }
    fn get<'a>(r: &'a mut Report, key: &str) -> &'a mut Row {
        r.rows.iter_mut().find(|r| r.key == key).unwrap()
    }
    #[test]
    fn mixed_answers_never_count_as_success_or_a_reason_to_tune() {
        for first in [true, false] {
            let result = row("Akamai", first).confirm(row("Akamai", !first));
            assert!(result.unstable() && !result.passed() && !result.tunable() && !result.skipped);
            assert_eq!(result.first.unwrap().ok, first);
        }
        let older: Row = serde_json::from_str(
            r#"{"key":"Store","ok":true,"detail":"Повтор","ms":10,"recovered":true}"#,
        )
        .unwrap();
        assert!(older.unstable() && !older.passed());
        assert!(row("Akamai", true).confirm(row("Akamai", true)).passed());
        assert!(row("Akamai", false).confirm(row("Akamai", false)).tunable());
        assert!(row("Akamai", true).confirm(row("Community", true)).skipped);
        let mut failure = row("Akamai", false);
        failure.final_response = true;
        assert!(!failure.tunable());
        assert!(
            super::super::find("site:https://redirector.googlevideo.com")
                .unwrap()
                .confirm_success()
        );
    }
    #[test]
    fn optional_and_skipped_targets_have_different_scores_and_gates() {
        let mut base = full();
        let count = base
            .rows
            .iter()
            .filter(|r| !r.target().unwrap().optional())
            .count();
        assert_eq!(count, 109);
        assert_eq!(base.counts(), (count, count));
        for r in &mut base.rows {
            if r.target().unwrap().optional() {
                r.ok = false;
            }
        }
        assert_eq!(base.counts(), (count, count));
        assert!(base.complete_for_comparison());
        get(&mut base, "Akamai").ok = false;
        assert!(base.can_compare());
        let proxy = get(&mut base, "site:tgws://localhost/2");
        proxy.skipped = true;
        proxy.ok = false;
        assert!(base.valid());
        assert_eq!(base.counts(), (count - 2, count - 1));
        assert_eq!(base.skipped(), 1);
        assert!(!base.can_compare());
        assert!(!full().improves(&base));
    }
    #[test]
    fn final_trial_preserves_other_main_services_and_original_context() {
        let mut base = full();
        get(&mut base, "Akamai").ok = false;
        let mut next = full();
        assert!(next.improves(&base));
        get(&mut next, "site:https://www.facebook.com").ok = false;
        assert!(next.improves(&base));
        get(&mut next, "site:tgws://localhost/2").ok = false;
        assert!(next.improves(&base)); // measured advisory, not skipped
        get(&mut next, "Community").ok = false;
        assert!(!next.improves(&base));
        let mut next = full();
        next.context = "other network".into();
        assert!(!next.improves(&base));
        assert!(!full().improves(&full()));
        get(&mut base, "Akamai").recovered = true;
        assert!(!full().improves(&base));
    }
    #[test]
    fn cloud_requires_a_stable_failed_file_and_a_working_control() {
        let mut r = full();
        let data = get(&mut r, "S3Transfer");
        data.ok = false;
        data.final_response = true;
        assert!(r.compare_cloud() && r.can_compare());
        assert!(full().improves(&r));
        let copy = r.clone();
        assert!(!copy.improves(&r));
        get(&mut r, "S3Transfer").recovered = true;
        assert!(!r.compare_cloud());
        get(&mut r, "S3Transfer").recovered = false;
        for key in ["CloudS3", "CloudAzure", "CloudGoogle"] {
            get(&mut r, key).ok = false
        }
        assert!(!r.compare_cloud());
        assert!(
            !Report {
                quick: true,
                ..full()
            }
            .compare_cloud()
        );
    }
    #[test]
    fn separate_trial_history_keeps_the_old_format_and_a_bounded_estimate() {
        let mut base = full();
        let mut raw = serde_json::to_value(&base).unwrap();
        for field in ["seconds", "strategy", "trial", "proxy", "context"] {
            raw.as_object_mut().unwrap().remove(field);
        }
        let older: Report = serde_json::from_value(raw).unwrap();
        assert!(older.valid() && !older.can_compare());
        assert_eq!(Clock::start(&[], true, false).prior, 13.);
        assert_eq!(Clock::start(&[], false, false).prior, 25.);
        assert_eq!(duration(3672), "1:01:12");
        let v: Vec<Report> = [1, 2, 3, 4, 5, 600]
            .into_iter()
            .map(|seconds| Report {
                seconds,
                ..Default::default()
            })
            .collect();
        assert_eq!(Clock::start(&v, false, false).prior, 3.);
        assert_eq!(Clock::start(&v, true, true).prior, 40.);
        base.trial = Some(Trial {
            id: 9,
            outcome: Outcome::Proposed,
            before: base.rows.iter().skip(1).map(|r| r.key.clone()).collect(),
            reason: "Предложен новый режим".into(),
        });
        assert!(base.valid());
        assert_eq!(base.caption(), "Предложено · +1");
        base.trial
            .as_mut()
            .unwrap()
            .before
            .push("not-in-catalog".into());
        assert!(!base.valid());
        base.trial = None;
        base.seconds = 86401;
        assert!(!base.valid());
    }
}
