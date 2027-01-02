// Byte indices stay on UTF-8 character boundaries. GPUI communicates with the
// input method in UTF-16. Wrapped display rows do not modify the source file.
const FILE_BYTES: usize = 8 * 1024 * 1024;
#[derive(Default)]
struct Editor {
    standalone: bool,
    empty: bool,
    dragging: bool,
    original: Option<(String, String)>,
    pending: Option<String>,
    cursor: usize,
    anchor: usize,
    layout: std::cell::RefCell<(usize, Vec<u32>)>,
    reveal: std::cell::Cell<bool>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    history_size: usize,
}
struct Change {
    start: usize,
    old: String,
    new: String,
}
impl Change {
    fn bytes(&self) -> usize {
        self.old.len() + self.new.len()
    }
}
fn wrapped(text: &str, columns: usize) -> Vec<u32> {
    let mut rows = vec![0];
    let mut col = 0;
    for (i, c) in text.char_indices() {
        if c == '\n' {
            rows.push((i + 1) as u32);
            col = 0;
            continue;
        }
        if c == '\r' {
            continue;
        }
        if col >= columns {
            rows.push(i as u32);
            col = 0;
        }
        col += 1
    }
    rows
}
fn line_at<'a>(s: &'a str, rows: &[u32], i: usize) -> (usize, &'a str) {
    let start = rows[i] as usize;
    let end = rows.get(i + 1).map(|p| *p as usize).unwrap_or(s.len());
    (start, s[start..end].trim_end_matches(['\n', '\r']))
}
fn line_col(s: &str, rows: &[u32], pos: usize) -> (usize, usize) {
    let i = rows
        .partition_point(|r| *r as usize <= pos)
        .saturating_sub(1);
    let col = s[rows[i] as usize..pos].chars().count();
    (i, col)
}
fn at_col(s: &str, rows: &[u32], index: usize, column: usize) -> usize {
    let (begin, line) = line_at(s, rows, index.min(rows.len() - 1));
    begin
        + line
            .char_indices()
            .nth(column)
            .map(|(i, _)| i)
            .unwrap_or(line.len())
}
fn prev_char(s: &str, index: usize) -> usize {
    if s[..index].ends_with("\r\n") {
        index - 2
    } else {
        s[..index]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or_default()
    }
}
fn next_char(s: &str, index: usize) -> usize {
    if s[index..].starts_with("\r\n") {
        index + 2
    } else {
        index + s[index..].chars().next().map(char::len_utf8).unwrap_or(0)
    }
}
impl Editor {
    fn select(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
    fn position(&mut self, cursor: usize, select: bool) {
        self.cursor = cursor;
        if !select {
            self.anchor = cursor
        }
        self.reveal.set(true)
    }
    fn changed(&mut self, pos: usize) {
        self.layout.get_mut().0 = 0;
        self.position(pos, false)
    }
    fn replace(&mut self, text: &mut String, range: std::ops::Range<usize>, piece: &str) -> bool {
        if text.len() - range.len() + piece.len() > FILE_BYTES {
            return false;
        }
        let start = range.start;
        if text[range.clone()] == *piece {
            self.position(start + piece.len(), false);
            return true;
        }
        let change = Change {
            start,
            old: text[range.clone()].to_owned(),
            new: piece.to_owned(),
        };
        for c in self.redo.drain(..) {
            self.history_size -= c.bytes()
        }
        self.history_size += change.bytes();
        self.undo.push(change);
        while self.undo.len() > 128 || self.history_size > FILE_BYTES * 2 {
            self.history_size -= self.undo.remove(0).bytes()
        }
        text.replace_range(range, piece);
        self.changed(start + piece.len());
        true
    }
    fn replay(&mut self, text: &mut String, forward: bool) {
        let Some(c) = (if forward {
            self.redo.pop()
        } else {
            self.undo.pop()
        }) else {
            return;
        };
        let (from, to) = if forward {
            (&c.old, &c.new)
        } else {
            (&c.new, &c.old)
        };
        text.replace_range(c.start..c.start + from.len(), to);
        self.changed(c.start + to.len());
        if forward {
            self.undo.push(c)
        } else {
            self.redo.push(c)
        }
    }
}
#[cfg(test)]
mod editor_tests {
    use super::*;
    #[test]
    fn utf8_wrap_does_not_change_windows_line_endings() {
        let text = "а😊\r\nпосле\n";
        let rows = wrapped(text, 3);
        assert_eq!(rows.len(), 4);
        assert_eq!(line_at(text, &rows, 0).1, "а😊");
        assert_eq!(line_at(text, &rows, 1).1, "пос");
        assert_eq!(prev_char(text, rows[1] as usize), "а😊".len());
        assert_eq!(next_char(text, "а😊".len()), rows[1] as usize);
        assert_eq!(at_col(text, &rows, 17, 68), text.len());
    }
    #[test]
    fn editor_roundtrips_with_undo_and_limits() {
        let mut e = Editor::default();
        let mut s = "host".to_owned();
        assert!(e.replace(&mut s, 0..4, "домен"));
        assert!(e.replace(&mut s, 10..10, "\r\n"));
        e.replay(&mut s, false);
        assert_eq!(s, "домен");
        e.replay(&mut s, false);
        assert_eq!(s, "host");
        e.replay(&mut s, true);
        assert_eq!(s, "домен");
        assert!(!e.replace(&mut s, 0..0, &"x".repeat(FILE_BYTES)));
        assert_eq!(s, "домен");
    }
}
