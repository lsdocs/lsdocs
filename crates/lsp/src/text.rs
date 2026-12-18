//! Positions in documents (LSP's line and character, in UTF-16 code units
//! or UTF-8 bytes) and incremental edits.

use std::ops::Range;

use crate::types::{Position, TextDocumentContentChangeEvent};

/// What a position's `character` counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    /// UTF-16 code units (LSP's default).
    Utf16,
    /// UTF-8 bytes, when the client offers `utf-8`.
    Utf8,
}

impl Encoding {
    fn width(self, c: char) -> usize {
        match self {
            Self::Utf16 => c.len_utf16(),
            Self::Utf8 => c.len_utf8(),
        }
    }
}

/// Where each line of a text starts.
#[derive(Debug, Clone)]
pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    /// The index of `text`'s lines (a line ends after `\n`).
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { starts }
    }

    /// The position of byte `offset` (clamped to the text and to a
    /// character boundary).
    pub fn position(&self, text: &str, offset: usize, enc: Encoding) -> Position {
        let mut offset = offset.min(text.len());
        while !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let line = self
            .starts
            .partition_point(|&s| s <= offset)
            .saturating_sub(1);
        let start = self.starts.get(line).copied().unwrap_or(0);
        let character: usize = text
            .get(start..offset)
            .unwrap_or("")
            .chars()
            .map(|c| enc.width(c))
            .sum();
        Position {
            line: u32::try_from(line).unwrap_or(u32::MAX),
            character: u32::try_from(character).unwrap_or(u32::MAX),
        }
    }

    /// The byte offset of `pos`: a character past the end of its line is
    /// the line's end (before its line break); `None` for a line past the
    /// last.
    pub fn offset(&self, text: &str, pos: Position, enc: Encoding) -> Option<usize> {
        let line = usize::try_from(pos.line).ok()?;
        let start = *self.starts.get(line)?;
        let mut end = self
            .starts
            .get(line + 1)
            .map_or(text.len(), |&next| next - 1);
        if end > start && text.as_bytes().get(end - 1) == Some(&b'\r') {
            end -= 1;
        }
        let want = usize::try_from(pos.character).unwrap_or(usize::MAX);
        let mut units = 0;
        for (i, c) in text.get(start..end)?.char_indices() {
            if units >= want {
                return Some(start + i);
            }
            units += enc.width(c);
        }
        Some(end)
    }
}

/// Applies one change to `text`: for a ranged change, the byte range it
/// replaced and the length of the text it put there; `None` for a whole
/// replacement.
pub fn apply_change(
    text: &mut String,
    change: &TextDocumentContentChangeEvent,
    enc: Encoding,
) -> Option<(Range<usize>, usize)> {
    match change {
        TextDocumentContentChangeEvent::Object0(c) => {
            let index = LineIndex::new(text);
            let start = index
                .offset(text, c.range.start.clone(), enc)
                .unwrap_or(text.len());
            let end = index
                .offset(text, c.range.end.clone(), enc)
                .unwrap_or(text.len())
                .max(start);
            text.replace_range(start..end, &c.text);
            Some((start..end, c.text.len()))
        }
        TextDocumentContentChangeEvent::Object1(c) => {
            text.clone_from(&c.text);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::types::{
        Position, Range, TextDocumentContentChangeEvent, TextDocumentContentChangeEvent0,
        TextDocumentContentChangeEvent1,
    };

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    #[test]
    fn positions_utf16_and_utf8() {
        let text = "a\u{1F600}b\nc";
        let index = LineIndex::new(text);
        let b = text.find('b').unwrap();
        assert_eq!(index.position(text, b, Encoding::Utf16), pos(0, 3));
        assert_eq!(index.position(text, b, Encoding::Utf8), pos(0, 5));
        assert_eq!(index.offset(text, pos(0, 3), Encoding::Utf16), Some(b));
        assert_eq!(index.offset(text, pos(0, 5), Encoding::Utf8), Some(b));
        let c = text.find('c').unwrap();
        assert_eq!(index.position(text, c, Encoding::Utf16), pos(1, 0));
        assert_eq!(index.offset(text, pos(1, 0), Encoding::Utf16), Some(c));
    }

    #[test]
    fn positions_crlf() {
        let text = "x\r\ny";
        let index = LineIndex::new(text);
        assert_eq!(index.position(text, 3, Encoding::Utf16), pos(1, 0));
        // Past the end of a line: its end, before the line break.
        assert_eq!(index.offset(text, pos(0, 5), Encoding::Utf16), Some(1));
        assert_eq!(index.position(text, 1, Encoding::Utf16), pos(0, 1));
        // Past the last line: no offset.
        assert_eq!(index.offset(text, pos(5, 0), Encoding::Utf16), None);
    }

    #[test]
    fn combining_marks() {
        let text = "e\u{301}x";
        let index = LineIndex::new(text);
        let x = text.find('x').unwrap();
        assert_eq!(index.position(text, x, Encoding::Utf16), pos(0, 2));
        assert_eq!(index.position(text, x, Encoding::Utf8), pos(0, 3));
    }

    #[test]
    fn several_changes_in_order() {
        let mut text = "Hello world\nbye\n".to_owned();
        let first = TextDocumentContentChangeEvent::Object0(TextDocumentContentChangeEvent0 {
            range: Range {
                start: pos(0, 6),
                end: pos(0, 11),
            },
            range_length: None,
            text: "there".into(),
        });
        let second = TextDocumentContentChangeEvent::Object0(TextDocumentContentChangeEvent0 {
            range: Range {
                start: pos(1, 0),
                end: pos(1, 3),
            },
            range_length: None,
            text: "ciao!".into(),
        });
        assert_eq!(
            apply_change(&mut text, &first, Encoding::Utf16),
            Some((6..11, 5))
        );
        assert_eq!(
            apply_change(&mut text, &second, Encoding::Utf16),
            Some((12..15, 5))
        );
        assert_eq!(text, "Hello there\nciao!\n");
        let whole = TextDocumentContentChangeEvent::Object1(TextDocumentContentChangeEvent1 {
            text: "new".into(),
        });
        assert_eq!(apply_change(&mut text, &whole, Encoding::Utf16), None);
        assert_eq!(text, "new");
    }
}
