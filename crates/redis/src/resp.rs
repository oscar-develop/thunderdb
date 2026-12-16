//! Redis replies as text, in `redis-cli` format.

use std::fmt::Write;

use redis::{RedisError, Value};

/// Limits on what is shown. An `LRANGE` of a million items must not take up hundreds of
/// megabytes in the console.
const MAX_LINES: usize = 10_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_STRING: usize = 64 * 1024;

pub fn format(value: &Value) -> String {
    let mut out = Output::default();
    out.value(value, 0);
    out.text
}

/// Plain-text report (`INFO`, `CLIENT LIST`…), without quotes or escapes.
pub fn format_report(value: &Value) -> String {
    match value {
        Value::BulkString(bytes) => String::from_utf8_lossy(bytes).replace("\r\n", "\n"),
        Value::VerbatimString { text, .. } | Value::SimpleString(text) => {
            text.replace("\r\n", "\n")
        }
        other => format(other),
    }
}

/// Server message as it sends it, with its code in front.
pub fn error_text(error: &RedisError) -> String {
    match (error.code(), error.detail()) {
        (Some(code), Some(detail)) => format!("{code} {detail}"),
        _ => error.to_string(),
    }
}

#[derive(Default)]
struct Output {
    text: String,
    lines: usize,
}

impl Output {
    fn full(&self) -> bool {
        self.lines >= MAX_LINES || self.text.len() >= MAX_BYTES
    }

    /// Writing to a String cannot fail.
    fn put(&mut self, args: std::fmt::Arguments<'_>) {
        let _ = self.text.write_fmt(args);
    }

    fn newline(&mut self, indent: usize) {
        self.lines += 1;
        self.text.push('\n');
        self.text.extend(std::iter::repeat_n(' ', indent));
    }

    fn value(&mut self, value: &Value, indent: usize) {
        match value {
            Value::Nil => self.text.push_str("(nil)"),
            Value::Int(n) => self.put(format_args!("(integer) {n}")),
            Value::BulkString(bytes) => self.string(bytes),
            Value::SimpleString(text) => self.text.push_str(text),
            Value::Okay => self.text.push_str("OK"),
            Value::Double(n) => self.put(format_args!("(double) {n}")),
            Value::Boolean(b) => self.put(format_args!("({b})")),
            Value::BigNumber(n) => {
                let digits = String::from_utf8_lossy(n);
                self.put(format_args!("(big number) {digits}"));
            }
            Value::VerbatimString { text, .. } => {
                let mut lines = text.lines();
                self.text.push_str(lines.next().unwrap_or_default());
                for line in lines {
                    self.newline(indent);
                    self.text.push_str(line);
                }
            }
            Value::Array(items) => self.items(items, ')', "(empty array)", indent),
            Value::Set(items) => self.items(items, '~', "(empty set)", indent),
            Value::Push { data, .. } => self.items(data, '>', "(empty push)", indent),
            Value::Map(pairs) => self.pairs(pairs, indent),
            Value::Attribute { data, .. } => self.value(data, indent),
            Value::ServerError(e) => {
                self.put(format_args!("(error) {}", e.code()));
                if let Some(details) = e.details() {
                    self.put(format_args!(" {details}"));
                }
            }
            other => self.put(format_args!("{other:?}")),
        }
    }

    fn items(&mut self, items: &[Value], mark: char, empty: &str, indent: usize) {
        if items.is_empty() {
            self.text.push_str(empty);
            return;
        }
        let digits = width(items.len());
        for (i, item) in items.iter().enumerate() {
            if !self.next(i, items.len(), indent) {
                return;
            }
            self.put(format_args!("{:>digits$}{mark} ", i + 1));
            self.value(item, indent + digits + 2);
        }
    }

    fn pairs(&mut self, pairs: &[(Value, Value)], indent: usize) {
        if pairs.is_empty() {
            self.text.push_str("(empty hash)");
            return;
        }
        let digits = width(pairs.len());
        for (i, (key, value)) in pairs.iter().enumerate() {
            if !self.next(i, pairs.len(), indent) {
                return;
            }
            let inner = indent + digits + 2;
            self.put(format_args!("{:>digits$}# ", i + 1));
            self.value(key, inner);
            self.text.push_str(" => ");
            self.value(value, inner);
        }
    }

    /// Prepares the line of item `i`. `false` if it no longer fits: it says how many are missing.
    fn next(&mut self, i: usize, total: usize, indent: usize) -> bool {
        if i > 0 {
            self.newline(indent);
        }
        if self.full() && i > 0 {
            self.put(format_args!("… +{}", total - i));
            return false;
        }
        true
    }

    /// Quoted string. Valid UTF-8 is shown as is; the rest, as `\xNN`.
    fn string(&mut self, bytes: &[u8]) {
        let shown = &bytes[..bytes.len().min(MAX_STRING)];
        self.text.push('"');
        for chunk in shown.utf8_chunks() {
            for c in chunk.valid().chars() {
                match c {
                    '"' => self.text.push_str("\\\""),
                    '\\' => self.text.push_str("\\\\"),
                    '\n' => self.text.push_str("\\n"),
                    '\r' => self.text.push_str("\\r"),
                    '\t' => self.text.push_str("\\t"),
                    '\u{7}' => self.text.push_str("\\a"),
                    '\u{8}' => self.text.push_str("\\b"),
                    c if c.is_control() => {
                        for b in c.encode_utf8(&mut [0; 4]).bytes() {
                            self.put(format_args!("\\x{b:02x}"));
                        }
                    }
                    c => self.text.push(c),
                }
            }
            for b in chunk.invalid() {
                self.put(format_args!("\\x{b:02x}"));
            }
        }
        self.text.push('"');
        if shown.len() < bytes.len() {
            self.put(format_args!("… ({} bytes)", bytes.len()));
        }
    }
}

fn width(n: usize) -> usize {
    n.max(1).ilog10() as usize + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(s: &str) -> Value {
        Value::BulkString(s.as_bytes().to_vec())
    }

    #[test]
    fn scalars() {
        assert_eq!(format(&Value::Nil), "(nil)");
        assert_eq!(format(&Value::Int(-3)), "(integer) -3");
        assert_eq!(format(&Value::Okay), "OK");
        assert_eq!(format(&Value::Double(1.5)), "(double) 1.5");
        assert_eq!(format(&Value::Boolean(true)), "(true)");
        assert_eq!(format(&bulk("")), "\"\"");
        assert_eq!(format(&bulk("ñ \"x\"\n\\")), r#""ñ \"x\"\n\\""#);
        assert_eq!(
            format(&Value::BulkString(vec![0xff, 0, b'a', 0x1b])),
            r#""\xff\x00a\x1b""#
        );
    }

    #[test]
    fn nested_arrays_are_aligned() {
        let value = Value::Array(vec![
            bulk("a"),
            Value::Array(vec![Value::Int(1), Value::Nil]),
            Value::Array(vec![]),
        ]);
        let expected = "1) \"a\"\n2) 1) (integer) 1\n   2) (nil)\n3) (empty array)";
        assert_eq!(format(&value), expected);

        let ten = Value::Array((0..10).map(Value::Int).collect());
        let text = format(&ten);
        assert!(text.starts_with(" 1) (integer) 0\n"));
        assert!(text.ends_with("\n10) (integer) 9"));
    }

    #[test]
    fn maps() {
        let value = Value::Map(vec![(
            bulk("k"),
            Value::Array(vec![Value::Int(1), Value::Int(2)]),
        )]);
        assert_eq!(
            format(&value),
            "1# \"k\" => 1) (integer) 1\n   2) (integer) 2"
        );
        assert_eq!(format(&Value::Map(vec![])), "(empty hash)");
    }

    #[test]
    fn huge_replies_are_cut() {
        let value = Value::Array((0..1_000_000).map(Value::Int).collect());
        let text = format(&value);
        assert_eq!(text.lines().count(), MAX_LINES + 1);
        assert!(
            text.ends_with("\n… +990000"),
            "{}",
            &text[text.len() - 40..]
        );

        let long = format(&Value::BulkString(vec![b'x'; 1_000_000]));
        assert!(long.ends_with("\"… (1000000 bytes)") && long.len() < 70_000);
    }

    #[test]
    fn reports_are_plain_text() {
        assert_eq!(
            format_report(&bulk("# Server\r\na:1\r\n")),
            "# Server\na:1\n"
        );
    }
}
