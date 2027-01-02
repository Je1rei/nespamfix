//! GPUI sends ordinary text and composed Unicode input through the platform
//! input handler. KeyDown is reserved for navigation and shortcuts.
use super::{AuxUi, Field, Ui};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};
use std::ops::Range;

pub(super) fn offset(text: &str, index: usize) -> usize {
    let mut at = 0;
    for (pos, c) in text.char_indices() {
        at += c.len_utf16();
        if at > index {
            return pos;
        }
    }
    text.len()
}
impl Ui {
    pub(super) fn input_text(&mut self) -> Option<&mut String> {
        match self.field {
            Field::None => None,
            Field::Dns(i) => self.extra.dns.draft.get_mut(i),
            Field::Mod(i) => self.scene.mod_dialog.fields.get_mut(i),
            Field::File => Some(&mut self.name),
            Field::Content => Some(&mut self.content),
            _ => Some(&mut self.search),
        }
    }
    pub(super) fn insert_text(&mut self, range: Option<Range<usize>>, s: &str, mark: bool) {
        if !mark && !s.is_empty() && self.field != Field::None {
            self.play(crate::sounds::Sound::Typing)
        }
        if self.field == Field::Content {
            return self.insert_code(range, s, mark);
        }
        if self.field == Field::Faq {
            self.scene.question = None;
        }
        let range = range.or(self.marked.take());
        let all = std::mem::take(&mut self.select_all);
        let field = self.field;
        let subscription = self.side == super::Side::ServerTools;
        let Some(text) = self.input_text() else {
            return;
        };
        let edit = if let Some(r) = range {
            offset(text, r.start)..offset(text, r.start.max(r.end))
        } else if all {
            0..text.len()
        } else {
            text.len()..text.len()
        };
        let limit = match field {
            Field::Mod(i) => crate::mods::package::LIMITS[i],
            Field::Dns(i) => [40, 15, 15, 2048, 140].get(i).copied().unwrap_or(0),
            Field::Settings if subscription => 8192,
            _ => 160,
        };
        let multi = matches!(field, Field::Mod(3 | 4));
        let mut room = limit.saturating_sub(
            text.encode_utf16().count() - text[edit.clone()].encode_utf16().count(),
        );
        let clean: String = s
            .chars()
            .filter(|c| !c.is_control() || (multi && *c == '\n'))
            .take_while(|c| {
                if room < c.len_utf16() {
                    return false;
                }
                room -= c.len_utf16();
                true
            })
            .collect();
        let start = text[..edit.start].encode_utf16().count();
        text.replace_range(edit, &clean);
        if field == Field::Mod(2) && !mark {
            *text = crate::mods::package::version(text);
        }
        self.marked =
            (mark && !clean.is_empty()).then_some(start..start + clean.encode_utf16().count());
    }
}
impl Ui {
    fn code_selection(&self) -> Option<UTF16Selection> {
        if self.field == Field::Content {
            let e = &self.scene.editor;
            let sel = e.select();
            return Some(UTF16Selection {
                range: self.content[..sel.start].encode_utf16().count()
                    ..self.content[..sel.end].encode_utf16().count(),
                reversed: e.anchor > e.cursor,
            });
        }
        None
    }
}
impl AuxUi {
    fn code_selection(&self) -> Option<UTF16Selection> {
        None
    }
}
macro_rules! platform_input {
    ($kind:ty) => {
        impl EntityInputHandler for $kind {
            fn text_for_range(
                &mut self,
                r: Range<usize>,
                actual: &mut Option<Range<usize>>,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> Option<String> {
                let s = self.input_text()?;
                let i = offset(s, r.start);
                let j = offset(s, r.end.max(r.start));
                *actual = Some(s[..i].encode_utf16().count()..s[..j].encode_utf16().count());
                Some(s[i..j].to_owned())
            }
            fn selected_text_range(
                &mut self,
                _: bool,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> Option<UTF16Selection> {
                if let Some(sel) = self.code_selection() {
                    return Some(sel);
                }
                let n = self.input_text()?.encode_utf16().count();
                Some(UTF16Selection {
                    range: if self.select_all { 0..n } else { n..n },
                    reversed: false,
                })
            }
            fn marked_text_range(
                &self,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> Option<Range<usize>> {
                self.marked.clone()
            }
            fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
                self.marked = None;
                cx.notify()
            }
            fn replace_text_in_range(
                &mut self,
                r: Option<Range<usize>>,
                text: &str,
                w: &mut Window,
                cx: &mut Context<Self>,
            ) {
                self.insert_text(r, text, false);
                w.notify_text_input_changed(&self.focus);
                cx.notify()
            }
            fn replace_and_mark_text_in_range(
                &mut self,
                r: Option<Range<usize>>,
                text: &str,
                _: Option<Range<usize>>,
                w: &mut Window,
                cx: &mut Context<Self>,
            ) {
                self.insert_text(r, text, true);
                w.notify_text_input_changed(&self.focus);
                cx.notify()
            }
            fn bounds_for_range(
                &mut self,
                _: Range<usize>,
                bounds: Bounds<Pixels>,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> Option<Bounds<Pixels>> {
                Some(bounds)
            }
            fn character_index_for_point(
                &mut self,
                _: Point<Pixels>,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> Option<usize> {
                None
            }
        }
    };
}
platform_input!(Ui);
platform_input!(AuxUi);
