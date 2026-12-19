//! The text of one note and every way it can be edited, with undo and redo.
//!
//! This holds no window, so all of it is tested without a screen.

use cosmic_text::{
    Action, Attrs, Buffer, Change, Cursor, Edit, Editor, Family, FontSystem, Metrics, Motion,
    Selection, Shaping, Wrap,
};
use std::time::{Duration, Instant};

pub const FONT_FAMILY: &str = "Inter";
/// Typing within this long of the last keystroke is undone together.
const TYPING_GROUP: Duration = Duration::from_millis(1000);

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Other,
}

struct UndoEntry {
    change: Change,
    kind: EditKind,
    at: Instant,
}

pub struct Note {
    editor: Editor<'static>,
    undo: Vec<UndoEntry>,
    redo: Vec<Change>,
    /// Goes up by one for every change to the text, so saves know what they wrote.
    revision: u64,
}

pub fn attrs() -> Attrs<'static> {
    Attrs::new().family(Family::Name(FONT_FAMILY))
}

impl Note {
    pub fn new(font_system: &mut FontSystem, metrics: Metrics, text: &str) -> Self {
        let mut buffer = Buffer::new(font_system, metrics);
        buffer.set_wrap(Wrap::WordOrGlyph);
        buffer.set_text(text, &attrs(), Shaping::Advanced, None);
        let mut editor = Editor::new(buffer);
        editor.action(font_system, Action::Motion(Motion::BufferEnd));
        Self {
            editor,
            undo: Vec::new(),
            redo: Vec::new(),
            revision: 0,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn editor(&mut self) -> &mut Editor<'static> {
        &mut self.editor
    }

    pub fn text(&self) -> String {
        self.editor.with_buffer(|buffer| {
            let mut out = String::new();
            for line in &buffer.lines {
                out.push_str(line.text());
                out.push_str(line.ending().as_str());
            }
            out
        })
    }

    /// Lays the text out again from scratch, keeping the cursor. Used when the fonts change.
    pub fn relayout(&mut self, font_system: &mut FontSystem) {
        let text = self.text();
        let cursor = self.editor.cursor();
        self.editor.with_buffer_mut(|buffer| {
            buffer.set_text(&text, &attrs(), Shaping::Advanced, None);
        });
        self.editor.set_cursor(cursor);
        self.editor.shape_as_needed(font_system, false);
    }

    fn record(&mut self, kind: EditKind, edit: impl FnOnce(&mut Editor<'static>)) {
        self.editor.start_change();
        edit(&mut self.editor);
        let Some(change) = self.editor.finish_change() else {
            return;
        };
        if change.items.is_empty() {
            return;
        }
        self.revision += 1;
        self.redo.clear();
        let now = Instant::now();
        if let Some(last) = self.undo.last_mut()
            && kind == EditKind::Typing
            && last.kind == EditKind::Typing
            && now.duration_since(last.at) < TYPING_GROUP
        {
            last.change.items.extend(change.items);
            last.at = now;
            return;
        }
        self.undo.push(UndoEntry {
            change,
            kind,
            at: now,
        });
    }

    /// Types text at the cursor, replacing any selection.
    pub fn type_text(&mut self, font_system: &mut FontSystem, text: &str) {
        let kind = if text.chars().count() == 1 && !text.contains(char::is_whitespace) {
            EditKind::Typing
        } else {
            EditKind::Other
        };
        self.record(kind, |editor| {
            editor.delete_selection();
            for c in text.chars() {
                editor.action(font_system, Action::Insert(c));
            }
        });
    }

    /// Inserts pasted text in one step, replacing any selection.
    pub fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.record(EditKind::Other, |editor| {
            editor.delete_selection();
            editor.insert_string(&text, None);
        });
    }

    /// Runs an editing action (Enter, Backspace, Delete, Tab).
    pub fn edit(&mut self, font_system: &mut FontSystem, action: Action) {
        self.record(EditKind::Other, |editor| editor.action(font_system, action));
    }

    /// Deletes from the cursor to the next word boundary in the direction of `motion`.
    pub fn delete_word(&mut self, font_system: &mut FontSystem, motion: Motion) {
        self.record(EditKind::Other, |editor| {
            if editor.selection() == Selection::None {
                editor.set_selection(Selection::Normal(editor.cursor()));
                editor.action(font_system, Action::Motion(motion));
            }
            editor.delete_selection();
        });
    }

    /// Moves the cursor. With `extend` the selection grows; without it any selection collapses.
    pub fn move_cursor(&mut self, font_system: &mut FontSystem, motion: Motion, extend: bool) {
        let editor = &mut self.editor;
        if extend {
            if editor.selection() == Selection::None {
                editor.set_selection(Selection::Normal(editor.cursor()));
            }
            editor.action(font_system, Action::Motion(motion));
            return;
        }
        if let Some((start, end)) = editor.selection_bounds() {
            editor.set_selection(Selection::None);
            match motion {
                Motion::Left | Motion::Previous => {
                    editor.set_cursor(start);
                    return;
                }
                Motion::Right | Motion::Next => {
                    editor.set_cursor(end);
                    return;
                }
                _ => {}
            }
        }
        editor.set_selection(Selection::None);
        editor.action(font_system, Action::Motion(motion));
    }

    pub fn select_all(&mut self) {
        let end = self.editor.with_buffer(|buffer| {
            let line = buffer.lines.len().saturating_sub(1);
            Cursor::new(line, buffer.lines.get(line).map_or(0, |l| l.text().len()))
        });
        self.editor
            .set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.editor.set_cursor(end);
    }

    /// The selected text; `None` when nothing is selected, so an empty selection never
    /// replaces what is on the clipboard.
    pub fn copy(&self) -> Option<String> {
        self.editor.copy_selection().filter(|t| !t.is_empty())
    }

    pub fn cut(&mut self) -> Option<String> {
        let text = self.copy()?;
        self.record(EditKind::Other, |editor| {
            editor.delete_selection();
        });
        Some(text)
    }

    pub fn undo(&mut self) {
        let Some(entry) = self.undo.pop() else { return };
        let mut reverse = entry.change.clone();
        reverse.reverse();
        self.editor.set_selection(Selection::None);
        self.editor.apply_change(&reverse);
        self.redo.push(entry.change);
        self.revision += 1;
    }

    pub fn redo(&mut self) {
        let Some(change) = self.redo.pop() else {
            return;
        };
        self.editor.set_selection(Selection::None);
        self.editor.apply_change(&change);
        self.undo.push(UndoEntry {
            change,
            kind: EditKind::Other,
            at: Instant::now(),
        });
        self.revision += 1;
    }

    /// Mouse actions in text coordinates (click, double click, drag, scroll).
    pub fn pointer(&mut self, font_system: &mut FontSystem, action: Action) {
        self.editor.action(font_system, action);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn font_system() -> FontSystem {
        crate::fonts::bundled()
    }

    fn note(fs: &mut FontSystem, text: &str) -> Note {
        let mut note = Note::new(fs, Metrics::new(16.0, 22.0), text);
        note.editor()
            .with_buffer_mut(|b| b.set_size(Some(300.0), Some(300.0)));
        note
    }

    fn type_str(note: &mut Note, fs: &mut FontSystem, s: &str) {
        for c in s.chars() {
            if c == '\n' {
                note.edit(fs, Action::Enter);
            } else {
                note.type_text(fs, &c.to_string());
            }
        }
    }

    #[test]
    fn typing_appends_at_the_end_of_an_opened_note() {
        let fs = &mut font_system();
        let mut n = note(fs, "hello");
        type_str(&mut n, fs, " world\nline two");
        assert_eq!(n.text(), "hello world\nline two");
        assert!(n.revision() > 0);
    }

    #[test]
    fn undo_takes_back_a_typed_word_at_once_and_redo_restores_it() {
        let fs = &mut font_system();
        let mut n = note(fs, "");
        type_str(&mut n, fs, "one two");
        n.undo();
        assert_eq!(n.text(), "one ");
        n.undo();
        assert_eq!(n.text(), "one");
        n.undo();
        assert_eq!(n.text(), "");
        n.redo();
        n.redo();
        assert_eq!(n.text(), "one ");
    }

    #[test]
    fn select_all_and_cut_empties_the_note_and_undo_brings_it_back() {
        let fs = &mut font_system();
        let mut n = note(fs, "a\nb\nc");
        n.select_all();
        assert_eq!(n.cut().as_deref(), Some("a\nb\nc"));
        assert_eq!(n.text(), "");
        n.undo();
        assert_eq!(n.text(), "a\nb\nc");
    }

    #[test]
    fn an_empty_selection_copies_and_cuts_nothing() {
        let fs = &mut font_system();
        let mut n = note(fs, "abc");
        n.move_cursor(fs, Motion::Left, true);
        n.move_cursor(fs, Motion::Right, true);
        let before = n.revision();
        assert_eq!(n.copy(), None);
        assert_eq!(n.cut(), None);
        assert_eq!(n.revision(), before);
        assert_eq!(n.text(), "abc");
    }

    #[test]
    fn paste_replaces_the_selection_and_normalises_line_endings() {
        let fs = &mut font_system();
        let mut n = note(fs, "old");
        n.select_all();
        n.paste("x\r\ny");
        assert_eq!(n.text(), "x\ny");
        n.undo();
        assert_eq!(n.text(), "old");
    }

    #[test]
    fn typing_over_a_selection_replaces_it() {
        let fs = &mut font_system();
        let mut n = note(fs, "replace me");
        n.select_all();
        n.type_text(fs, "k");
        assert_eq!(n.text(), "k");
    }

    #[test]
    fn backspace_and_word_delete() {
        let fs = &mut font_system();
        let mut n = note(fs, "keep these words");
        n.edit(fs, Action::Backspace);
        assert_eq!(n.text(), "keep these word");
        n.delete_word(fs, Motion::PreviousWord);
        assert_eq!(n.text(), "keep these ");
    }

    #[test]
    fn arrow_without_shift_collapses_a_selection_to_its_edge() {
        let fs = &mut font_system();
        let mut n = note(fs, "abc");
        n.select_all();
        n.move_cursor(fs, Motion::Left, false);
        n.type_text(fs, "X");
        assert_eq!(n.text(), "Xabc");
    }

    #[test]
    fn shift_arrows_select_text() {
        let fs = &mut font_system();
        let mut n = note(fs, "abc");
        n.move_cursor(fs, Motion::Left, true);
        n.move_cursor(fs, Motion::Left, true);
        assert_eq!(n.copy().as_deref(), Some("bc"));
    }

    #[test]
    fn crlf_files_keep_their_line_endings() {
        let fs = &mut font_system();
        let n = note(fs, "a\r\nb\r\n");
        assert_eq!(n.text(), "a\r\nb\r\n");
    }

    #[test]
    fn relayout_keeps_text_and_cursor() {
        let fs = &mut font_system();
        let mut n = note(fs, "abc");
        n.move_cursor(fs, Motion::Left, false);
        n.relayout(fs);
        n.type_text(fs, "X");
        assert_eq!(n.text(), "abXc");
    }
}
