//! Parsing of what is typed in the console, with the same quoting rules as `redis-cli`.

use thunderdb_core::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    UnclosedQuote,
    /// Text stuck to a closing quote: `"a"b`.
    TextAfterQuote,
}

impl ParseError {
    pub const fn text(self) -> Text {
        match self {
            Self::UnclosedQuote => Text::new(
                "Falta cerrar las comillas",
                "Falta tancar les cometes",
                "Missing closing quote",
            ),
            Self::TextAfterQuote => Text::new(
                "Tiene que haber un espacio después de las comillas",
                "Hi ha d'haver un espai després de les cometes",
                "A space is required after the closing quote",
            ),
        }
    }
}

/// Splits the arguments. They are bytes, not text: `"\xff"` is a valid argument.
pub fn parse(line: &str) -> Result<Vec<Vec<u8>>, ParseError> {
    let bytes = line.as_bytes();
    let mut args = Vec::new();
    let mut i = 0;
    loop {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        if i >= bytes.len() {
            return Ok(args);
        }
        let mut arg = Vec::new();
        while let Some(&b) = bytes.get(i) {
            match b {
                b if b.is_ascii_whitespace() => break,
                b'"' | b'\'' => {
                    i = quoted(bytes, i + 1, b, &mut arg)?;
                    if bytes.get(i).is_some_and(|b| !b.is_ascii_whitespace()) {
                        return Err(ParseError::TextAfterQuote);
                    }
                }
                b => {
                    arg.push(b);
                    i += 1;
                }
            }
        }
        args.push(arg);
    }
}

/// Reads up to the closing quote and returns the next position.
fn quoted(bytes: &[u8], mut i: usize, quote: u8, arg: &mut Vec<u8>) -> Result<usize, ParseError> {
    loop {
        let b = *bytes.get(i).ok_or(ParseError::UnclosedQuote)?;
        i += 1;
        if b == quote {
            return Ok(i);
        }
        if b != b'\\' {
            arg.push(b);
            continue;
        }
        let Some(&next) = bytes.get(i) else {
            return Err(ParseError::UnclosedQuote);
        };
        if quote == b'\'' {
            // Inside single quotes only the quote itself can be escaped.
            if next == b'\'' {
                arg.push(next);
                i += 1;
            } else {
                arg.push(b'\\');
            }
            continue;
        }
        if next == b'x'
            && let Some(byte) = bytes.get(i + 1..i + 3).and_then(hex_byte)
        {
            arg.push(byte);
            i += 3;
            continue;
        }
        arg.push(match next {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'b' => 0x08,
            b'a' => 0x07,
            other => other,
        });
        i += 1;
    }
}

fn hex_byte(digits: &[u8]) -> Option<u8> {
    let digit = |b: u8| char::from(b).to_digit(16);
    let [high, low] = digits else { return None };
    u8::try_from(digit(*high)? * 16 + digit(*low)?).ok()
}

/// Argument in upper case, to compare command and option names.
pub fn upper(args: &[Vec<u8>], index: usize) -> String {
    args.get(index)
        .map(|a| String::from_utf8_lossy(a).to_ascii_uppercase())
        .unwrap_or_default()
}

/// The command carries a password: it is neither stored in the history nor echoed on screen.
pub fn is_sensitive(line: &str) -> bool {
    let Ok(args) = parse(line) else {
        // With half-open quotes there's no telling which argument is which.
        let first = line.split_whitespace().next().unwrap_or_default();
        return ["AUTH", "HELLO", "ACL", "CONFIG", "MIGRATE"]
            .iter()
            .any(|c| first.eq_ignore_ascii_case(c));
    };
    let has = |words: &[&str]| (1..args.len()).any(|i| words.contains(&upper(&args, i).as_str()));
    match upper(&args, 0).as_str() {
        "AUTH" => true,
        "HELLO" => has(&["AUTH"]),
        "MIGRATE" => has(&["AUTH", "AUTH2"]),
        "ACL" => upper(&args, 1) == "SETUSER",
        "CONFIG" => {
            upper(&args, 1) == "SET"
                && (2..args.len()).any(|i| {
                    let name = upper(&args, i);
                    name.contains("PASS") || name.contains("AUTH")
                })
        }
        _ => false,
    }
}

/// A command that waits on the server on purpose: the time limit doesn't apply to it.
pub fn is_blocking(args: &[Vec<u8>]) -> bool {
    match upper(args, 0).as_str() {
        "BLPOP" | "BRPOP" | "BLMOVE" | "BLMPOP" | "BRPOPLPUSH" | "BZPOPMIN" | "BZPOPMAX"
        | "BZMPOP" | "WAIT" | "WAITAOF" => true,
        "XREAD" | "XREADGROUP" => (1..args.len()).any(|i| upper(args, i) == "BLOCK"),
        _ => false,
    }
}

/// Its reply is a plain-text report, which reads badly in quotes and with `\r\n`.
pub fn replies_with_report(args: &[Vec<u8>]) -> bool {
    let sub = upper(args, 1);
    match upper(args, 0).as_str() {
        "INFO" | "LOLWUT" => true,
        "CLIENT" => matches!(sub.as_str(), "LIST" | "INFO"),
        "CLUSTER" => matches!(sub.as_str(), "NODES" | "INFO"),
        "MEMORY" => matches!(sub.as_str(), "DOCTOR" | "MALLOC-STATS"),
        "LATENCY" => matches!(sub.as_str(), "DOCTOR" | "GRAPH"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(line: &str) -> Vec<Vec<u8>> {
        parse(line).unwrap()
    }

    #[test]
    fn splits_like_redis_cli() {
        assert_eq!(ok("  SET  key   value "), [&b"SET"[..], b"key", b"value"]);
        assert_eq!(ok(""), Vec::<Vec<u8>>::new());
        assert_eq!(ok(r#"SET k "a b""#)[2], b"a b");
        assert_eq!(ok(r#"SET k """#)[2], b"");
        assert_eq!(ok(r#"SET "ñandú €" x"#)[1], "ñandú €".as_bytes());
        assert_eq!(ok(r"SET a\b x")[1], br"a\b");
    }

    #[test]
    fn escapes() {
        assert_eq!(ok(r#"ECHO "\n\r\t\a\b\\\"""#)[1], b"\n\r\t\x07\x08\\\"");
        assert_eq!(ok(r#"ECHO "\xff\x00A\xZZ""#)[1], b"\xff\0AxZZ");
        assert_eq!(ok(r#"ECHO "\xf""#)[1], b"xf");
        assert_eq!(ok(r"ECHO 'it\'s \n'")[1], br"it's \n");
    }

    #[test]
    fn rejects_broken_quotes() {
        for line in [r#"SET k "a"#, "SET k 'a", r#"SET k "a\"#, r#"SET k "a\""#] {
            assert_eq!(parse(line), Err(ParseError::UnclosedQuote), "{line}");
        }
        assert_eq!(parse(r#"SET "k"v"#), Err(ParseError::TextAfterQuote));
    }

    #[test]
    fn detects_secrets() {
        for line in [
            "auth secret",
            "AUTH \"a medias",
            "HELLO 3 AUTH u p",
            "ACL SETUSER ana >secret",
            "config set requirepass x",
            "MIGRATE h 1 k 0 5 AUTH x",
        ] {
            assert!(is_sensitive(line), "{line}");
        }
        for line in ["GET auth", "HELLO 3", "ACL LIST", "CONFIG SET maxmemory 1"] {
            assert!(!is_sensitive(line), "{line}");
        }
    }

    #[test]
    fn detects_blocking_commands() {
        assert!(is_blocking(&ok("blpop k 0")));
        assert!(is_blocking(&ok("XREAD BLOCK 0 STREAMS s $")));
        assert!(!is_blocking(&ok("XREAD STREAMS s 0")));
    }
}
