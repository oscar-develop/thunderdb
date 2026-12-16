//! Automatic closing of quotes, braces, brackets and parentheses while typing.
//!
//! It looks at what changed in the field this frame: if an opening character was typed, the
//! closing one is added; if the closing one is typed and was already there, it's skipped; and if an
//! opening one is deleted with its empty partner next to it, both are deleted.

use eframe::egui::{
    Context, Id,
    text::{CCursor, CCursorRange},
    text_edit::{TextEditOutput, TextEditState},
};

/// Pairs that close by themselves in JSON.
pub const JSON: &[(char, char)] = &[('{', '}'), ('[', ']'), ('"', '"')];
/// Pairs that close by themselves in SQL.
pub const SQL: &[(char, char)] = &[('(', ')'), ('[', ']'), ('\'', '\''), ('"', '"')];

/// Fixes the text after a keystroke. `cursor` is the character index after the change.
/// Returns the new text and cursor if there's something to do.
pub fn fix(
    before: &str,
    after: &str,
    cursor: usize,
    pairs: &[(char, char)],
) -> Option<(String, usize)> {
    let b: Vec<char> = before.chars().collect();
    let a: Vec<char> = after.chars().collect();
    if a.len() == b.len() + 1 && cursor >= 1 {
        // A character was typed at `cursor - 1`.
        let at = cursor - 1;
        if a[..at] != b[..at] || a[cursor..] != b[at..] {
            return None;
        }
        let typed = a[at];
        let next = a.get(cursor).copied();
        // The closing one, when it was already there: skipped.
        if pairs.iter().any(|(_, close)| *close == typed) && next == Some(typed) {
            let mut out = a.clone();
            out.remove(cursor);
            return Some((out.into_iter().collect(), cursor));
        }
        let (_, close) = pairs.iter().find(|(open, _)| *open == typed)?;
        let previous = at.checked_sub(1).map(|i| a[i]);
        // Not in front of a word: it would be wrapping something already typed.
        if next.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        // A quote after a letter is usually an apostrophe or the end of a string.
        if typed == *close && previous.is_some_and(|c| c.is_alphanumeric() || c == '\\') {
            return None;
        }
        let mut out = a.clone();
        out.insert(cursor, *close);
        return Some((out.into_iter().collect(), cursor));
    }
    if b.len() == a.len() + 1 {
        // The character that was at `cursor` was deleted (Backspace).
        let at = cursor;
        if at >= b.len() || b[..at] != a[..at] || b[at + 1..] != a[at..] {
            return None;
        }
        let deleted = b[at];
        let (_, close) = pairs.iter().find(|(open, _)| *open == deleted)?;
        if a.get(at) == Some(close) {
            let mut out = a.clone();
            out.remove(at);
            return Some((out.into_iter().collect(), cursor));
        }
    }
    None
}

/// Applies `fix` to an already drawn text field and keeps the cursor in place.
pub fn apply(
    ctx: &Context,
    id: Id,
    before: &str,
    text: &mut String,
    output: &TextEditOutput,
    pairs: &[(char, char)],
) {
    if before == text.as_str() {
        return;
    }
    let Some(range) = output.cursor_range else {
        return;
    };
    let cursor = range.primary.index.0;
    if let Some((fixed, at)) = fix(before, text, cursor, pairs) {
        *text = fixed;
        let mut state = TextEditState::load(ctx, id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(at))));
        state.store(ctx, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_and_closes() {
        assert_eq!(fix("", "{", 1, JSON), Some(("{}".into(), 1)));
        assert_eq!(fix("{ ", "{ \"", 3, JSON), Some(("{ \"\"".into(), 3)));
        assert_eq!(fix("[]", "[[]", 2, JSON), Some(("[[]]".into(), 2)));
        // Skip the one that was already there.
        assert_eq!(fix("{}", "{}}", 2, JSON), Some(("{}".into(), 2)));
        assert_eq!(fix("\"a\"", "\"a\"\"", 3, JSON), Some(("\"a\"".into(), 3)));
        // Delete the empty pair.
        assert_eq!(fix("{}", "}", 0, JSON), Some(("".into(), 0)));
        assert_eq!(fix("[1]", "[1", 2, JSON), None);
    }

    #[test]
    fn leaves_words_alone() {
        // In front of a word, or a quote after a letter.
        assert_eq!(fix("abc", "{abc", 1, JSON), None);
        assert_eq!(fix("ab", "ab\"", 3, JSON), None);
        assert_eq!(fix("it", "it'", 3, SQL), None);
        assert_eq!(fix("f", "f(", 2, SQL), Some(("f()".into(), 2)));
        // Multi-byte characters.
        assert_eq!(fix("ñ ", "ñ {", 3, JSON), Some(("ñ {}".into(), 3)));
    }
}
