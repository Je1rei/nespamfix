//! Evidence for the two existing WPF Cloud variants. No temporary profile
//! is eligible to become a saved selection merely because it was measured.
use super::{
    Choice, Options, Prepared, Res, Row, STALE, available, cloud_result, plan, samples, servers,
    store,
};
use std::path::Path;
use std::sync::atomic::AtomicBool;

#[derive(Default)]
pub(super) struct Evidence {
    rounds: [plan::Rounds; 2],
}
impl Evidence {
    fn vote(&mut self, version: usize, results: &[Row]) {
        if cloud_result(results) == Some((3, true)) {
            self.rounds[version].add(&["S3Transfer".to_owned()])
        } else {
            self.rounds[version].add(&[])
        }
    }
    pub fn transfer_allowed(&self) -> bool {
        self.rounds[0].best() == 2 && self.rounds[0].count == 2
    }
    pub fn mode_allowed(&self, alternate: bool) -> bool {
        self.rounds[usize::from(alternate)].best() >= 2
    }
    pub fn summary(&self) -> String {
        let [a, b] = &self.rounds;
        format!(
            "Cloud 1 · {}/{}   Cloud 2 · {}/{}",
            a.best(),
            a.count,
            b.best(),
            b.count
        )
    }
}

pub(super) fn compare(
    root: &Path,
    original: &Choice,
    slot: &str,
    stop: &AtomicBool,
    check: &impl Fn() -> Res<()>,
    progress: &impl Fn(String),
) -> Res<Evidence> {
    let mut result = Evidence::default();
    let targets = ["CloudS3", "CloudAzureSweden", "S3Transfer"].map(servers::find);
    let [Some(a), Some(b), Some(file)] = targets else {
        return Err(STALE.into());
    };
    let prior = plan::options(original)?;
    let first = usize::from(prior.alt & 2 != 0);
    for version in [first, 1 - first] {
        check()?;
        available(None)?;
        let mut choice = original.clone();
        choice.steam |= 2;
        // The temporary transfer-check flag is local to this Prepared
        // value. Selection::check never accepts this as a saved profile.
        let options = Options {
            alt: (prior.alt & !2) | (version as u8 * 2),
            community: prior.community,
            transfer: true,
            sites: prior.sites,
            scope: Some(slot.to_owned()),
        };
        let source = super::super::catalog(true);
        let prepared =
            Prepared::with_options(root, &store::root(), choice, &source, false, options)?;
        prepared.validate()?;
        check()?;
        let mut owner = prepared.launch(false)?;
        while !result.rounds[version].finished() {
            check()?;
            if !owner.live() {
                return Err(STALE.into());
            }
            available(Some(owner.id()))?;
            progress(format!(
                "Steam Cloud · вариант {} · раунд {} из 3",
                version + 1,
                result.rounds[version].count + 1
            ));
            let rows = samples(&[a, b, file], stop)?;
            check()?;
            if !owner.live() {
                return Err(STALE.into());
            }
            available(Some(owner.id()))?;
            result.vote(version, &rows);
        }
        drop(owner);
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn probes(file: bool) -> Vec<Row> {
        ["CloudS3", "CloudAzureSweden", "S3Transfer"]
            .into_iter()
            .map(|name| Row {
                key: name.into(),
                ok: name != "S3Transfer" || file,
                ms: 12,
                skipped: false,
                first: None,
                detail: String::new(),
                final_response: false,
                recovered: false,
            })
            .collect()
    }
    #[test]
    fn only_two_first_clean_cloud_rounds_allow_file_transfer() {
        let mut clean = Evidence::default();
        clean.vote(0, &probes(true));
        clean.vote(1, &probes(true));
        assert!(!clean.transfer_allowed());
        clean.vote(0, &probes(true));
        assert!(clean.transfer_allowed() && clean.mode_allowed(false) && !clean.mode_allowed(true));
        let mut late = Evidence::default();
        for ok in [true, false, true] {
            late.vote(0, &probes(ok))
        }
        for _ in 0..2 {
            late.vote(1, &probes(true))
        }
        assert!(!late.transfer_allowed() && late.mode_allowed(false) && late.mode_allowed(true));
        let mut incomplete = Evidence::default();
        let mut data = probes(true);
        data[0].skipped = true;
        for _ in 0..3 {
            incomplete.vote(0, &data)
        }
        assert!(!incomplete.transfer_allowed() && !incomplete.mode_allowed(false));
    }
}
