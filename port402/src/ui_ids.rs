//! GPUI keeps the pending mouse-down and delayed hint in the element's state.
//! A paint-order index would transfer both to a different button whenever the
//! map, an asynchronous result or an optional row changed above it.
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

fn key(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

/// One instance per window paint. Never persist data from user lists or expose
/// file names in the element tree. No coordinate or hover state goes in a key.
pub(super) struct Actions {
    scope: u64,
    subject: Option<u64>,
    occurrences: HashMap<u64, u32>,
    // First label/icon after a glass face in this draw list.
    ink: Option<(u64, usize)>,
}

impl Actions {
    pub fn new(scope: impl Hash) -> Self {
        Self {
            scope: key(scope),
            subject: None,
            occurrences: HashMap::new(),
            ink: None,
        }
    }

    pub fn is_header(&self) -> bool {
        self.scope == key("header")
    }

    pub fn layer(&mut self, scope: impl Hash) {
        self.ink = None;
        self.scope = key(scope);
        self.clear_subject();
    }

    /// Bind an indexed command to the record and role currently at that index.
    /// A replacement or reorder must not inherit a press from another record.
    pub fn subject(&mut self, value: impl Hash) {
        self.subject = Some(key(value));
    }

    pub fn clear_subject(&mut self) {
        self.subject = None;
    }

    /// Preview the very same identity before drawing the surface and its ink.
    pub fn peek(&self, action: &str) -> u64 {
        let token = key((self.scope, self.subject, action));
        key((
            token,
            self.occurrences.get(&token).copied().unwrap_or_default(),
        ))
    }

    pub fn before_ink(&mut self, action: &str, index: usize) {
        self.ink = Some((self.peek(action), index));
    }

    pub fn take_ink(&mut self, id: u64) -> Option<usize> {
        self.ink.take().filter(|(k, _)| *k == id).map(|(_, i)| i)
    }

    pub fn rail(&self, name: &str) -> u64 {
        key(("rail", self.scope, self.subject, name))
    }

    pub fn reveal(&self, name: impl Hash) -> u64 {
        key(("reveal", self.scope, self.subject, name))
    }

    pub fn next(&mut self, action: &str) -> u64 {
        // Repeated buttons for the same action still require distinct IDs.
        // Count only equivalent controls within the same layer and record.
        let token = key((self.scope, self.subject, action));
        let occurrence = self.occurrences.entry(token).or_default();
        let id = key((token, *occurrence));
        *occurrence += 1;
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_hint_survives_map_fading_and_a_different_country_count() {
        let header = |count: usize, show_info: bool| {
            let mut ids = Actions::new("home");
            for i in 0..count {
                ids.next(&format!("country{i}"));
            }
            if show_info {
                ids.next("vpn");
            }
            ids.layer("header");
            [ids.next("settings"), ids.next("min"), ids.next("exit")]
        };
        let resting = header(0, false);
        assert_eq!(resting, header(6, true));
        assert_eq!(resting, header(32, false));
        assert_ne!(resting[1], resting[2]);
    }

    #[test]
    fn painted_glass_uses_the_same_occurrence_as_the_hitbox() {
        let mut ids = Actions::new("page");
        ids.layer("header");
        let first = ids.peek("diag");
        ids.before_ink("diag", 9);
        assert_eq!(first, ids.next("diag"));
        assert_eq!(ids.take_ink(first), Some(9));
        assert_eq!(ids.take_ink(first), None);
        ids.before_ink("unrelated", 14);
        let second = ids.peek("diag");
        assert_eq!(ids.take_ink(second), None);
        assert_ne!(first, second);
        assert_eq!(second, ids.next("diag"));
        let tab = ids.rail("tab");
        ids.layer("drawer");
        assert_ne!(tab, ids.rail("tab"));
        assert_ne!(ids.rail("tab"), ids.reveal("tab"));
        ids.subject("server-1");
        assert_eq!(ids.peek("edit"), ids.next("edit"));
    }

    #[test]
    fn overlays_duplicates_and_entry_roles_are_distinct() {
        let mut ids = Actions::new("page");
        let a = ids.next("settings");
        let b = ids.next("settings");
        assert_ne!(a, b);
        ids.layer("drawer");
        assert!(!ids.is_header());
        assert_ne!(a, ids.next("settings"));
        ids.subject(("backup-A", "row"));
        let row = ids.next("backup-preview-0");
        ids.subject(("backup-A", "button"));
        assert_ne!(row, ids.next("backup-preview-0"));
        ids.layer("header");
        assert!(ids.is_header());
        assert_eq!(ids.next("exit"), Actions::new("header").next("exit"));
    }

    #[test]
    fn replacing_or_reordering_a_row_cancels_the_old_press() {
        let id = |item: &str, position: u8| {
            let mut ids = Actions::new("versions");
            ids.subject(item);
            ids.next(&format!("backup-delete-{position}"))
        };
        let pressed = id("A", 0);
        assert_eq!(pressed, id("A", 0));
        assert_ne!(pressed, id("B", 0));
        assert_ne!(pressed, id("A", 1));
    }
}
