//! Which fixes apply together: what `lsdocs lint --fix` writes and the
//! language server's "fix all" offers.

use lsdocs_protocol::{Fix, TextEdit};

/// The edits of the `fixes` that apply together, in order: a fix is
/// skipped when one of its edits overlaps an edit taken before it (its own
/// included) or lies off `text` (past its end, or inside a character).
/// Returns the edits taken, sorted by position, and how many fixes they
/// come from.
pub fn choose<'a>(text: &str, fixes: &[&'a Fix]) -> (Vec<&'a TextEdit>, usize) {
    let mut taken: Vec<&TextEdit> = Vec::new();
    let mut applied = 0;
    for fix in fixes {
        let fits = fix.edits.iter().enumerate().all(|(i, edit)| {
            let (start, end) = (edit.span.start as usize, edit.span.end as usize);
            start <= end
                && end <= text.len()
                && text.is_char_boundary(start)
                && text.is_char_boundary(end)
                && !taken
                    .iter()
                    .copied()
                    .chain(&fix.edits[..i])
                    .any(|e| overlaps(edit, e))
        });
        if fits {
            taken.extend(&fix.edits);
            applied += 1;
        }
    }
    taken.sort_by_key(|e| (e.span.start, e.span.end));
    (taken, applied)
}

/// `text` with the fixes [`choose`] takes applied, and how many it took.
pub fn apply(text: &str, fixes: &[&Fix]) -> (String, usize) {
    let (edits, applied) = choose(text, fixes);
    let mut out = text.to_owned();
    for edit in edits.iter().rev() {
        out.replace_range(edit.span.start as usize..edit.span.end as usize, &edit.text);
    }
    (out, applied)
}

/// Whether two edits share a byte, or start at the same place (two
/// insertions there would be applied in no defined order).
fn overlaps(a: &TextEdit, b: &TextEdit) -> bool {
    let (a, b) = (a.span, b.span);
    a.start == b.start || (a.start < b.end && b.start < a.end)
}

#[cfg(test)]
mod tests {
    use lsdocs_protocol::doctree::Span;

    use super::*;

    fn fix(start: u32, end: u32, text: &str) -> Fix {
        Fix {
            message: "f".into(),
            edits: vec![TextEdit {
                span: Span::new(start, end),
                text: text.into(),
            }],
            safe: true,
        }
    }

    #[test]
    fn apply_skips_overlaps() {
        let (a, b, c) = (fix(1, 3, "X"), fix(2, 4, "Y"), fix(4, 5, ""));
        assert_eq!(apply("abcdef", &[&a, &b, &c]), ("aXdf".to_owned(), 2));
    }

    #[test]
    fn apply_skips_edits_off_the_text() {
        let (a, b) = (fix(4, 9, ""), fix(1, 2, "")); // past the end
        assert_eq!(apply("abcd", &[&a, &b]), ("acd".to_owned(), 1));
        let c = fix(1, 2, ""); // inside a two-byte character
        assert_eq!(apply("\u{e9}x", &[&c]), ("\u{e9}x".to_owned(), 0));
    }

    #[test]
    fn apply_skips_a_fix_whose_own_edits_overlap() {
        let mut both = fix(1, 3, "X");
        both.edits.push(TextEdit {
            span: Span::new(2, 4),
            text: "Y".into(),
        });
        let after = fix(5, 6, "");
        assert_eq!(apply("abcdef", &[&both, &after]), ("abcde".to_owned(), 1));
    }

    #[test]
    fn choose_sorts_the_edits() {
        let (a, b) = (fix(4, 5, "B"), fix(0, 1, "A"));
        let (edits, n) = choose("abcdef", &[&a, &b]);
        assert_eq!(n, 2);
        let texts: Vec<_> = edits.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["A", "B"]);
    }
}
