//! Buffer model for typst-writer (pure logic, no UI).
//!
//! [`DocumentBuffer`] wraps [`tw_text::TextBuffer`] with transaction-based
//! editing, undo/redo history, dirty tracking, search/replace and document
//! statistics. Selection state and rendering live in the UI layer above.

pub mod buffer;
pub mod search;
pub mod stats;

pub use buffer::{BufferError, DEFAULT_MAX_HISTORY, DocumentBuffer, Edit};
pub use search::SearchOptions;
pub use stats::DocStats;

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use proptest::prelude::*;

    fn edit(start: usize, end: usize, new_text: &str) -> Edit {
        Edit {
            range: start..end,
            new_text: new_text.to_string(),
        }
    }

    fn buf_with(text: &str) -> DocumentBuffer {
        DocumentBuffer::from_str(text)
    }

    #[test]
    fn apply_basic_edit() {
        let mut buf = buf_with("hello world");
        buf.apply(edit(5, 11, " reader")).unwrap();
        assert_eq!(buf.text(), "hello reader");
        assert_eq!(buf.len_bytes(), 12);
        assert_eq!(buf.len_chars(), 12);
        assert_eq!(buf.line_count(), 1);
        assert!(buf.is_dirty());
    }

    #[test]
    fn apply_invalid_range_is_rejected_atomically() {
        let mut buf = buf_with("你好");
        let err = buf.apply(edit(1, 3, "x")).unwrap_err();
        assert!(matches!(
            err,
            BufferError::Text(tw_text::TextError::NotCharBoundary { .. })
        ));
        assert_eq!(
            buf.apply(Edit {
                range: 0..100,
                new_text: "x".to_string(),
            }),
            Err(BufferError::Text(tw_text::TextError::OutOfBounds {
                offset: 100,
                len: 6,
            }))
        );
        assert_eq!(buf.text(), "你好");
        assert!(!buf.is_dirty());
    }

    #[test]
    fn single_edit_undoes_and_redoes() {
        let mut buf = buf_with("abc");
        buf.apply(edit(1, 2, "X")).unwrap();
        assert_eq!(buf.text(), "aXc");

        let undone = buf.undo().unwrap();
        assert_eq!(buf.text(), "abc");
        // The inverse edit describes what undo restored.
        assert_eq!(undone, vec![edit(1, 2, "b")]);

        let redone = buf.redo().unwrap();
        assert_eq!(buf.text(), "aXc");
        assert_eq!(redone, vec![edit(1, 2, "X")]);

        // Redo refills the undo stack, so history can continue.
        assert!(buf.can_undo());
        assert!(!buf.can_redo());
        buf.undo().unwrap();
        assert_eq!(buf.text(), "abc");
        assert!(!buf.can_undo());
    }

    #[test]
    fn undo_and_redo_return_none_when_empty() {
        let mut buf = DocumentBuffer::new();
        assert!(buf.undo().is_none());
        assert!(buf.redo().is_none());
        assert!(!buf.can_undo());
        assert!(!buf.can_redo());
    }

    #[test]
    fn transaction_groups_edits_into_one_undo_step() {
        let mut buf = buf_with("ab");
        buf.begin_transaction();
        buf.apply(edit(0, 1, "A")).unwrap(); // "Ab"
        buf.apply(edit(2, 2, "B")).unwrap(); // "AbB"
        buf.commit_transaction();
        assert_eq!(buf.text(), "AbB");

        let undone = buf.undo().unwrap();
        assert_eq!(buf.text(), "ab");
        // Both inverse edits in one group, application order. The
        // insertion is inverted as an empty replacement over its inserted
        // range.
        assert_eq!(undone, vec![edit(0, 1, "a"), edit(2, 3, "")]);

        let redone = buf.redo().unwrap();
        assert_eq!(buf.text(), "AbB");
        assert_eq!(redone, vec![edit(0, 1, "A"), edit(2, 2, "B")]);
    }

    #[test]
    fn edits_outside_transaction_are_separate_groups() {
        let mut buf = buf_with("1234");
        buf.apply(edit(0, 1, "x")).unwrap();
        buf.apply(edit(3, 4, "y")).unwrap();
        assert_eq!(buf.text(), "x23y");

        buf.undo().unwrap();
        assert_eq!(buf.text(), "x234");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "1234");
        buf.redo().unwrap();
        assert_eq!(buf.text(), "x234");
    }

    #[test]
    fn nested_begin_and_stray_commit_are_harmless() {
        let mut buf = buf_with("a");
        buf.begin_transaction();
        buf.begin_transaction(); // no-op: transactions do not nest
        buf.apply(edit(0, 1, "b")).unwrap();
        buf.commit_transaction();
        buf.commit_transaction(); // no-op outside transaction
        assert_eq!(buf.text(), "b");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "a");
    }

    #[test]
    fn commit_without_edits_creates_no_history() {
        let mut buf = buf_with("a");
        buf.apply(edit(0, 1, "b")).unwrap();
        buf.undo().unwrap();
        buf.begin_transaction();
        buf.commit_transaction();
        // The empty commit neither records history nor clears redo.
        assert!(buf.can_redo());
        assert!(!buf.can_undo());
    }

    #[test]
    fn new_edit_clears_redo_stack() {
        let mut buf = buf_with("abc");
        buf.apply(edit(0, 1, "X")).unwrap();
        buf.undo().unwrap();
        assert!(buf.can_redo());
        buf.apply(edit(2, 3, "Y")).unwrap();
        assert!(!buf.can_redo());
        assert_eq!(buf.text(), "abY");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "abc");
        assert!(!buf.can_undo());
    }

    #[test]
    fn undo_stack_is_capped() {
        let mut buf = DocumentBuffer::with_max_history(2);
        for ch in ['a', 'b', 'c', 'd'] {
            let len = buf.len_bytes();
            buf.apply(edit(len, len, &ch.to_string())).unwrap();
        }
        assert_eq!(buf.text(), "abcd");
        // Only the last two groups survive.
        buf.undo().unwrap();
        assert_eq!(buf.text(), "abc");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "ab");
        assert!(!buf.can_undo());
    }

    #[test]
    fn zero_history_still_applies_edits() {
        let mut buf = DocumentBuffer::with_max_history(0);
        buf.apply(edit(0, 0, "x")).unwrap();
        assert_eq!(buf.text(), "x");
        assert!(!buf.can_undo());
        assert_eq!(buf.max_history(), 0);
    }

    #[test]
    fn dirty_flag_lifecycle() {
        let mut buf = buf_with("abc");
        assert!(!buf.is_dirty());
        buf.apply(edit(3, 3, "d")).unwrap();
        assert!(buf.is_dirty());
        buf.undo().unwrap();
        assert!(buf.is_dirty()); // undo still changed the content
        buf.mark_saved();
        assert!(!buf.is_dirty());
        buf.redo().unwrap();
        assert!(buf.is_dirty());
        buf.mark_saved();
        assert!(!buf.is_dirty());
    }

    #[test]
    fn undo_restores_multibyte_content_exactly() {
        let mut buf = buf_with("你好 world");
        buf.apply(edit(0, 6, "こんにちは")).unwrap();
        assert_eq!(buf.text(), "こんにちは world");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "你好 world");
        buf.redo().unwrap();
        assert_eq!(buf.text(), "こんにちは world");
    }

    #[test]
    fn find_case_sensitivity() {
        let buf = buf_with("Abc abc ABC aBc");
        assert_eq!(buf.find("abc", SearchOptions::default()), vec![4..7]);
        let insensitive = SearchOptions {
            case_sensitive: false,
            ..SearchOptions::default()
        };
        assert_eq!(
            buf.find("abc", insensitive),
            vec![0..3, 4..7, 8..11, 12..15]
        );
    }

    #[test]
    fn find_whole_word() {
        let buf = buf_with("word wordwide aword word");
        let whole = SearchOptions {
            whole_word: true,
            ..SearchOptions::default()
        };
        assert_eq!(buf.find("word", whole), vec![0..4, 20..24]);
        // Non-overlapping: "aa" in "aaa" matches only 0..2.
        let buf2 = buf_with("aaa");
        assert_eq!(buf2.find("aa", SearchOptions::default()), vec![0..2]);
        // A whole-word reject does not block a later non-overlapping match.
        let buf3 = buf_with("xaa aa");
        assert_eq!(buf3.find("aa", whole), vec![4..6]);
    }

    #[test]
    fn find_case_insensitive_whole_word() {
        let buf = buf_with("Note noted NOTE");
        let opts = SearchOptions {
            case_sensitive: false,
            whole_word: true,
        };
        // "noted" does not contain a whole "note" (the trailing "d" keeps
        // the match end off a word boundary).
        assert_eq!(buf.find("note", opts), vec![0..4, 11..15]);
    }

    #[test]
    fn find_cjk_and_multibyte() {
        // 你好 好世界: bytes 你0..3 好3..6 ' '6..7 好7..10 世10..13 界13..16.
        let buf = buf_with("你好 好世界");
        assert_eq!(buf.find("好", SearchOptions::default()), vec![3..6, 7..10]);
        assert_eq!(buf.find("好世界", SearchOptions::default()), vec![7..16]);

        // UAX#29 keeps ideographs as single-char words, so whole-word
        // matching works for CJK too.
        let whole = SearchOptions {
            whole_word: true,
            ..SearchOptions::default()
        };
        assert_eq!(buf.find("好", whole), vec![3..6, 7..10]);
        assert_eq!(buf.find("你好", whole), vec![0..6]);
        assert_eq!(buf.find("好世界", whole), vec![7..16]);

        // Four-byte emoji match by exact bytes.
        let emoji = buf_with("a👍b👍🎉");
        assert_eq!(emoji.find("👍🎉", SearchOptions::default()), vec![6..14]);
    }

    #[test]
    fn find_empty_query_returns_empty() {
        let buf = buf_with("anything");
        assert!(buf.find("", SearchOptions::default()).is_empty());
    }

    #[test]
    fn find_no_match_returns_empty() {
        let buf = buf_with("hello");
        assert!(buf.find("xyz", SearchOptions::default()).is_empty());
    }

    #[test]
    fn replace_all_single_transaction() {
        let mut buf = buf_with("ab Ab ab");
        let opts = SearchOptions {
            case_sensitive: false,
            whole_word: false,
        };
        let count = buf.replace_all("ab", "X", opts);
        assert_eq!(count, 3);
        assert_eq!(buf.text(), "X X X");
        // One undo reverts the entire replacement set.
        buf.undo().unwrap();
        assert_eq!(buf.text(), "ab Ab ab");
        assert!(!buf.can_undo());
    }

    #[test]
    fn replace_all_whole_word_and_counts() {
        let mut buf = buf_with("cat catalog cat");
        let opts = SearchOptions {
            whole_word: true,
            ..SearchOptions::default()
        };
        assert_eq!(buf.replace_all("cat", "dog", opts), 2);
        assert_eq!(buf.text(), "dog catalog dog");
        assert_eq!(buf.replace_all("missing", "x", opts), 0);
        assert_eq!(buf.replace_all("", "x", opts), 0);
        assert_eq!(buf.text(), "dog catalog dog");
    }

    #[test]
    fn replace_all_multibyte_replacement() {
        let mut buf = buf_with("x + x");
        assert_eq!(buf.replace_all("x", "你好", SearchOptions::default()), 2);
        assert_eq!(buf.text(), "你好 + 你好");
        assert_eq!(buf.len_bytes(), 15);
        buf.undo().unwrap();
        assert_eq!(buf.text(), "x + x");
    }

    #[test]
    fn replace_all_preserves_an_open_outer_transaction() {
        let mut buf = buf_with("a a");
        buf.begin_transaction();
        buf.apply(edit(0, 1, "A")).unwrap();
        assert_eq!(buf.replace_all("a", "X", SearchOptions::default()), 1);
        let end = buf.len_bytes();
        buf.apply(edit(end, end, "!")).unwrap();
        buf.commit_transaction();

        assert_eq!(buf.text(), "A X!");
        buf.undo().unwrap();
        assert_eq!(buf.text(), "a a");
        assert!(
            !buf.can_undo(),
            "replace_all must not split the outer group"
        );
    }

    #[test]
    fn stats_rules() {
        let buf = buf_with("你好 world abc\nsecond 行");
        let stats = buf.stats();
        // chars: 你好(2) + " world abc"(10) + \n + "second "(7) + 行(1) = 21.
        assert_eq!(
            stats,
            DocStats {
                bytes: 27,
                chars: 21,
                words: 6,
                lines: 2
            }
        );

        // Katakana counts per char even though UAX#29 joins the run.
        let kata = buf_with("カタカナ");
        assert_eq!(
            kata.stats(),
            DocStats {
                bytes: 12,
                chars: 4,
                words: 4,
                lines: 1
            }
        );

        let empty = DocumentBuffer::new();
        assert_eq!(
            empty.stats(),
            DocStats {
                bytes: 0,
                chars: 0,
                words: 0,
                lines: 1
            }
        );
    }

    #[test]
    fn rope_accessor_exposes_rope() {
        let buf = buf_with("hello");
        assert_eq!(buf.rope().len(), 5);
        assert_eq!(buf.rope().len_chars(), 5);
    }

    /// Reference model mirroring the buffer with plain snapshot stacks.
    struct Model {
        chars: Vec<char>,
        undo: Vec<Vec<char>>,
        redo: Vec<Vec<char>>,
        open_snapshot: Option<Vec<char>>,
        open_edits: usize,
        dirty: bool,
    }

    impl Model {
        fn new() -> Self {
            Self {
                chars: Vec::new(),
                undo: Vec::new(),
                redo: Vec::new(),
                open_snapshot: None,
                open_edits: 0,
                dirty: false,
            }
        }

        fn edit(&mut self, start: usize, len: usize, text: &str) -> Edit {
            let at = start.min(self.chars.len());
            let end = (at + len).min(self.chars.len());
            let b_start: usize = self.chars[..at].iter().map(|c| c.len_utf8()).sum();
            let b_end: usize = self.chars[..end].iter().map(|c| c.len_utf8()).sum();
            let edit = Edit {
                range: b_start..b_end,
                new_text: text.to_string(),
            };
            if self.open_snapshot.is_some() {
                self.open_edits += 1;
            } else {
                let before = self.chars.clone();
                self.undo.push(before);
                self.redo.clear();
            }
            self.chars.drain(at..end);
            self.chars.splice(at..at, text.chars());
            self.dirty = true;
            edit
        }

        fn begin(&mut self) {
            if self.open_snapshot.is_none() {
                self.open_snapshot = Some(self.chars.clone());
                self.open_edits = 0;
            }
        }

        fn commit(&mut self) {
            if let Some(snapshot) = self.open_snapshot.take()
                && self.open_edits > 0
            {
                self.undo.push(snapshot);
                self.redo.clear();
            }
        }

        fn undo(&mut self) {
            if self.open_snapshot.is_some() {
                self.commit();
            }
            if let Some(state) = self.undo.pop() {
                self.redo.push(self.chars.clone());
                self.chars = state;
                self.dirty = true;
            }
        }

        fn redo(&mut self) {
            if self.open_snapshot.is_some() {
                self.commit();
            }
            if let Some(state) = self.redo.pop() {
                self.undo.push(self.chars.clone());
                self.chars = state;
                self.dirty = true;
            }
        }
    }

    proptest! {
        #[test]
        fn random_edit_undo_sequences_match_model(
            ops in prop::collection::vec(
                prop_oneof![
                    (0usize..25, 0usize..8, "[ab 你👍🎉]{0,6}")
                        .prop_map(|(s, l, t)| Op::Edit { start: s, len: l, text: t }),
                    Just(Op::BeginTx),
                    Just(Op::CommitTx),
                    Just(Op::Undo),
                    Just(Op::Redo),
                    Just(Op::MarkSaved),
                ],
                0..80,
            ),
        ) {
            let mut buf = DocumentBuffer::new();
            let mut model = Model::new();

            for op in ops {
                match op {
                    Op::Edit { start, len, text } => {
                        let e = model.edit(start, len, &text);
                        prop_assert!(buf.apply(e).is_ok());
                    }
                    Op::BeginTx => {
                        model.begin();
                        buf.begin_transaction();
                    }
                    Op::CommitTx => {
                        model.commit();
                        buf.commit_transaction();
                    }
                    Op::Undo => {
                        prop_assert_eq!(buf.can_undo(), !model.undo.is_empty(), "can_undo diverged");
                        let _ = buf.undo();
                        model.undo();
                    }
                    Op::Redo => {
                        prop_assert_eq!(buf.can_redo(), !model.redo.is_empty(), "can_redo diverged");
                        let _ = buf.redo();
                        model.redo();
                    }
                    Op::MarkSaved => {
                        buf.mark_saved();
                        model.dirty = false;
                    }
                }
                let expected: String = model.chars.iter().collect();
                prop_assert_eq!(buf.text(), expected, "text diverged");
                prop_assert_eq!(buf.can_undo(), !model.undo.is_empty(), "can_undo diverged");
                prop_assert_eq!(buf.can_redo(), !model.redo.is_empty(), "can_redo diverged");
                prop_assert_eq!(buf.is_dirty(), model.dirty, "dirty diverged");
            }
        }
    }

    #[derive(Debug, Clone)]
    enum Op {
        Edit {
            start: usize,
            len: usize,
            text: String,
        },
        BeginTx,
        CommitTx,
        Undo,
        Redo,
        MarkSaved,
    }
}
