//! Prepares a value to show as text, JSON or hex.
//!
//! Built off the interface thread; afterwards, drawing any line is immediate.

use std::fmt::Write;
use std::ops::Range;
use std::sync::Arc;

use crate::json;

/// Longer lines are split: laying out one of several megabytes would block a frame.
const MAX_LINE_CHARS: usize = 200;
const HEX_BYTES_PER_LINE: usize = 16;

#[derive(Clone, Copy, Debug)]
struct Line {
    start: usize,
    end: usize,
    continuation: bool,
}

/// Text with a line index.
#[derive(Debug)]
pub struct TextDoc {
    text: String,
    lines: Vec<Line>,
    longest: usize,
}

impl TextDoc {
    pub fn new(text: String) -> Self {
        let mut lines = Vec::new();
        let mut longest = 0;
        let mut offset = 0;
        for raw in text.split_inclusive('\n') {
            let line = raw.trim_end_matches(['\n', '\r']);
            split_long(line, |range, continuation| {
                longest = longest.max(range.len());
                lines.push(Line {
                    start: offset + range.start,
                    end: offset + range.end,
                    continuation,
                });
            });
            offset += raw.len();
        }
        if lines.is_empty() || text.ends_with('\n') {
            lines.push(Line {
                start: text.len(),
                end: text.len(),
                continuation: false,
            });
        }
        Self {
            text,
            lines,
            longest,
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Bytes of the longest line: an upper bound on its width in characters.
    pub fn longest(&self) -> usize {
        self.longest
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Text of the line and whether it continues the previous one (a long split line).
    pub fn line(&self, index: usize) -> (&str, bool) {
        self.lines.get(index).map_or(("", false), |l| {
            (&self.text[l.start..l.end], l.continuation)
        })
    }
}

fn split_long(line: &str, mut emit: impl FnMut(Range<usize>, bool)) {
    let mut start = 0;
    let mut count = 0;
    for (i, _) in line.char_indices() {
        if count == MAX_LINE_CHARS {
            emit(start..i, start > 0);
            start = i;
            count = 0;
        }
        count += 1;
    }
    emit(start..line.len(), start > 0);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueView {
    Text,
    Json,
    Hex,
}

#[derive(Debug)]
pub struct ValueDoc {
    bytes: Arc<[u8]>,
    text: Option<TextDoc>,
    json: Option<TextDoc>,
}

impl ValueDoc {
    pub fn new(bytes: Arc<[u8]>) -> Self {
        let text = std::str::from_utf8(&bytes).ok();
        let json = text.and_then(json::pretty).map(TextDoc::new);
        let text = text.map(|t| TextDoc::new(t.to_owned()));
        Self { bytes, text, json }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// `None` if the value is not UTF-8.
    pub fn text(&self) -> Option<&TextDoc> {
        self.text.as_ref()
    }

    pub fn json(&self) -> Option<&TextDoc> {
        self.json.as_ref()
    }

    /// Most useful view when opening the value.
    pub fn best_view(&self) -> ValueView {
        let Some(text) = &self.text else {
            return ValueView::Hex;
        };
        // A bare number or string is JSON too, but gains nothing from that view.
        if self.json.is_some() && text.text().trim_start().starts_with(['{', '[']) {
            return ValueView::Json;
        }
        let binary = self
            .bytes
            .iter()
            .any(|b| *b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x1b));
        if binary {
            ValueView::Hex
        } else {
            ValueView::Text
        }
    }

    pub fn hex_len(&self) -> usize {
        self.bytes.len().div_ceil(HEX_BYTES_PER_LINE)
    }

    /// `00000010  48 6f 6c 61 …  |Hola…|`
    pub fn hex_line(&self, index: usize) -> String {
        let start = (index * HEX_BYTES_PER_LINE).min(self.bytes.len());
        let end = (start + HEX_BYTES_PER_LINE).min(self.bytes.len());
        let chunk = &self.bytes[start..end];
        let mut out = String::with_capacity(80);
        // Writing to a String cannot fail.
        let _ = write!(out, "{start:08x} ");
        for i in 0..HEX_BYTES_PER_LINE {
            if i % 8 == 0 {
                out.push(' ');
            }
            match chunk.get(i) {
                Some(b) => {
                    let _ = write!(out, "{b:02x} ");
                }
                None => out.push_str("   "),
            }
        }
        out.push_str(" |");
        out.extend(chunk.iter().map(|b| match b {
            0x20..=0x7e => char::from(*b),
            _ => '.',
        }));
        out.push('|');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(bytes: &[u8]) -> ValueDoc {
        ValueDoc::new(bytes.into())
    }

    #[test]
    fn picks_the_best_view() {
        assert_eq!(doc(b"{\"a\":1}").best_view(), ValueView::Json);
        assert_eq!(doc(b"42").best_view(), ValueView::Text);
        assert_eq!(doc(b"").best_view(), ValueView::Text);
        assert_eq!(doc(b"a\0b").best_view(), ValueView::Hex);
        assert_eq!(doc(&[0xff, 0xfe]).best_view(), ValueView::Hex);
    }

    #[test]
    fn splits_lines_without_losing_text() {
        let long = "ñ".repeat(450);
        let text = format!("uno\r\n\n{long}\nfin\n");
        let d = TextDoc::new(text);
        let lines: Vec<_> = (0..d.len()).map(|i| d.line(i)).collect();
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0], ("uno", false));
        assert_eq!(lines[1], ("", false));
        assert_eq!((lines[2].1, lines[3].1, lines[4].1), (false, true, true));
        assert_eq!([lines[2].0, lines[3].0, lines[4].0].concat(), long);
        assert_eq!(lines[6], ("", false));
        assert_eq!(d.line(99), ("", false));
    }

    #[test]
    fn hex_dump() {
        let d = doc("Hola ñ, esto es hex".as_bytes());
        assert_eq!(d.hex_len(), 2);
        assert_eq!(
            d.hex_line(0),
            "00000000  48 6f 6c 61 20 c3 b1 2c  20 65 73 74 6f 20 65 73  |Hola .., esto es|"
        );
        assert_eq!(
            d.hex_line(1),
            "00000010  20 68 65 78                                       | hex|"
        );
    }
}
