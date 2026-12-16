//! JSON formatting and highlighting that work on the original text.
//!
//! It never goes through `serde_json::Value` on purpose: that would round big numbers and lose
//! repeated keys, and what is shown has to be exactly what is stored.

use std::ops::Range;

use serde::de::IgnoredAny;

/// Indents valid JSON without changing any value. `None` if the text is not JSON.
pub fn pretty(text: &str) -> Option<String> {
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth = 0usize;
    let mut rest = text.trim_start();
    while let Some(c) = rest.chars().next() {
        let mut used = c.len_utf8();
        match c {
            '{' | '[' => {
                out.push(c);
                let after = rest[used..].trim_start();
                let close = if c == '{' { '}' } else { ']' };
                if after.starts_with(close) {
                    out.push(close);
                    rest = after[1..].trim_start();
                    continue;
                }
                depth += 1;
                newline(&mut out, depth);
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(',');
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            '"' => {
                used = string_len(rest);
                out.push_str(&rest[..used]);
            }
            _ => {
                used = rest
                    .find(|c: char| c.is_ascii_whitespace() || ",:{}[]\"".contains(c))
                    .unwrap_or(rest.len());
                out.push_str(&rest[..used]);
            }
        }
        rest = rest[used..].trim_start();
    }
    Some(out)
}

/// Removes the extra whitespace from valid JSON, without changing any value.
pub fn compact(text: &str) -> Option<String> {
    serde_json::from_str::<IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim_start();
    while !rest.is_empty() {
        let used = if rest.starts_with('"') {
            string_len(rest)
        } else {
            rest.find(|c: char| c.is_ascii_whitespace() || c == '"')
                .unwrap_or(rest.len())
        };
        out.push_str(&rest[..used]);
        rest = rest[used..].trim_start();
    }
    Some(out)
}

fn newline(out: &mut String, depth: usize) {
    out.push('\n');
    out.extend(std::iter::repeat_n("  ", depth));
}

/// Length in bytes of the string that starts at `text`, quotes included.
fn string_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    text.len()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Key,
    String,
    Number,
    Literal,
    Punctuation,
}

/// Splits a line of JSON to colour it. Tolerates incomplete or invalid text.
pub fn highlight(line: &str) -> Vec<(Range<usize>, TokenKind)> {
    let bytes = line.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let kind = match bytes[i] {
            b'"' => {
                i += string_len(&line[i..]);
                if line[i..].trim_start().starts_with(':') {
                    TokenKind::Key
                } else {
                    TokenKind::String
                }
            }
            b'-' | b'0'..=b'9' => {
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
                {
                    i += 1;
                }
                TokenKind::Number
            }
            b'a'..=b'z' => {
                while i < bytes.len() && bytes[i].is_ascii_lowercase() {
                    i += 1;
                }
                TokenKind::Literal
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                i += 1;
                TokenKind::Punctuation
            }
            _ => {
                i += line[i..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
        };
        tokens.push((start..i, kind));
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacts_without_touching_strings() {
        let text = "{ \"a b\" : [ 1 , 2.50 ],\n \"c\": \"x \\\" y\" }";
        let expected = "{\"a b\":[1,2.50],\"c\":\"x \\\" y\"}";
        assert_eq!(compact(text).as_deref(), Some(expected));
        assert_eq!(compact("{"), None);
    }

    #[test]
    fn pretty_keeps_values_untouched() {
        let src = r#" {"id":12345678901234567890123,"n":1.10,"a":[ ],"o":{},"s":"a\"{,:ñ","a":[1,[true,null]]} "#;
        let expected = r#"{
  "id": 12345678901234567890123,
  "n": 1.10,
  "a": [],
  "o": {},
  "s": "a\"{,:ñ",
  "a": [
    1,
    [
      true,
      null
    ]
  ]
}"#;
        assert_eq!(pretty(src).as_deref(), Some(expected));
    }

    #[test]
    fn pretty_rejects_invalid_text() {
        for bad in ["", "hola", "{\"a\":}", "[1,]", "{} {}"] {
            assert_eq!(pretty(bad), None, "{bad}");
        }
    }

    #[test]
    fn highlight_tolerates_anything() {
        use TokenKind::*;
        let kinds = |s: &str| highlight(s).into_iter().map(|t| t.1).collect::<Vec<_>>();
        assert_eq!(
            kinds(r#"  "a" : -1.5e3,"#),
            [Key, Punctuation, Number, Punctuation]
        );
        assert_eq!(kinds(r#""sin cerrar \"#), [String]);
        assert_eq!(kinds("ñandú €"), [Literal]);
    }
}
