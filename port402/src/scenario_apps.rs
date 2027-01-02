use super::{Scenario, Start, Stop, Watch};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Close,
    Trigger,
}
impl Action {
    fn entries(self, plan: &Scenario) -> Vec<(usize, &str)> {
        match self {
            Self::Open => plan
                .start
                .iter()
                .enumerate()
                .filter_map(|(i, s)| match s {
                    Start::Program(p) => Some((i, p.as_str())),
                    _ => None,
                })
                .collect(),
            Self::Close => plan
                .stop
                .iter()
                .enumerate()
                .filter_map(|(i, s)| match s {
                    Stop::Close(Watch::Path(p)) => Some((i, p.as_str())),
                    _ => None,
                })
                .collect(),
            Self::Trigger => plan
                .watch
                .iter()
                .enumerate()
                .filter_map(|(i, s)| match s {
                    Watch::Path(p) => Some((i, p.as_str())),
                    _ => None,
                })
                .collect(),
        }
    }
    pub fn selected(self, plan: &Scenario) -> Vec<String> {
        self.entries(plan)
            .into_iter()
            .map(|(_, p)| p.to_owned())
            .collect()
    }
    // Only the explicit path-based close operation belongs in this list.
    // "Close my child" has different semantics and must remain separate.
    pub fn set(self, plan: &mut Scenario, path: String, on: bool) {
        let key = path.to_lowercase();
        let existing = self
            .entries(plan)
            .into_iter()
            .find(|(_, p)| p.to_lowercase() == key);
        if let Some((index, _)) = existing {
            if !on {
                plan.remove(
                    match self {
                        Self::Open => 0,
                        Self::Close => 1,
                        Self::Trigger => 2,
                    },
                    index,
                );
            }
        } else if on {
            match self {
                Self::Open => plan.start.push(Start::Program(path)),
                Self::Close => plan.stop.push(Stop::Close(Watch::Path(path))),
                Self::Trigger => plan.watch.push(Watch::Path(path)),
            }
        }
    }
}
pub fn catalog(selected: &[String], paths: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut rows = BTreeMap::new();
    for path in selected.iter().cloned().chain(paths) {
        if let Some(name) = crate::processes::local_image(&path) {
            let lower = path.to_lowercase();
            let pinned = selected.iter().any(|p| p.to_lowercase() == lower);
            rows.entry((!pinned, name.to_lowercase(), lower))
                .or_insert(path);
        }
    }
    rows.into_values().collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguish_installs_pin_inactive_and_deduplicate() {
        let a = r"C:\One\demo.exe".to_string();
        let b = r"D:\Two\Demo.exe".to_string();
        let off = r"C:\Old\zz.exe".to_string();
        assert_eq!(
            catalog(
                std::slice::from_ref(&off),
                [
                    a.clone(),
                    a.to_uppercase(),
                    b.clone(),
                    "demo.exe".to_string()
                ]
            ),
            [off.clone(), a.clone(), b.clone()]
        );
        let mut p = Scenario::default();
        p.start.push(Start::Vpn);
        for action in [Action::Open, Action::Close, Action::Trigger] {
            action.set(&mut p, a.clone(), true);
            action.set(&mut p, a.to_uppercase(), true);
            action.set(&mut p, b.clone(), true);
            assert_eq!(action.selected(&p), [a.clone(), b.clone()]);
        }
        p.stop.push(Stop::Program(a.clone()));
        Action::Open.set(&mut p, a.to_uppercase(), false);
        assert_eq!(p.start, [Start::Vpn, Start::Program(b.clone())]);
        assert!(!p.stop.contains(&Stop::Program(a.clone())));
        assert_eq!(Action::Close.selected(&p), [a.clone(), b.clone()]);
        Action::Close.set(&mut p, b.clone(), false);
        assert_eq!(Action::Trigger.selected(&p), [a, b]);
    }
}
