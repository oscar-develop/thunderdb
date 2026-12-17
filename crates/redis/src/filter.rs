//! The key filter built without writing a pattern: the name (starts with, contains, ends with or
//! is), the type and the expiry. The name becomes the `SCAN MATCH` pattern and the type its
//! `TYPE`; the expiry is checked with `PTTL` on each round of keys.

/// How the name is compared.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NameOp {
    StartsWith,
    #[default]
    Contains,
    EndsWith,
    Equals,
}

impl NameOp {
    pub const ALL: [NameOp; 4] = [
        NameOp::StartsWith,
        NameOp::Contains,
        NameOp::EndsWith,
        NameOp::Equals,
    ];
}

/// The types `SCAN … TYPE` knows, with the name Redis gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    String,
    Hash,
    List,
    Set,
    SortedSet,
    Stream,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::String,
        Kind::Hash,
        Kind::List,
        Kind::Set,
        Kind::SortedSet,
        Kind::Stream,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::String => "string",
            Kind::Hash => "hash",
            Kind::List => "list",
            Kind::Set => "set",
            Kind::SortedSet => "zset",
            Kind::Stream => "stream",
        }
    }
}

/// What is asked of the expiry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Expiry {
    #[default]
    Any,
    /// Without expiry.
    Never,
    /// With one, whichever.
    Expires,
    /// It expires in this many seconds or less.
    Within(u64),
    /// It expires, but after this many seconds.
    Beyond(u64),
}

impl Expiry {
    /// Whether a key with this `PTTL` is kept: -1 has no expiry, -2 no longer exists.
    pub fn keeps(self, pttl: i64) -> bool {
        let millis = |seconds: u64| i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX);
        match self {
            Expiry::Any => pttl != -2,
            Expiry::Never => pttl == -1,
            Expiry::Expires => pttl >= 0,
            Expiry::Within(seconds) => pttl >= 0 && pttl <= millis(seconds),
            Expiry::Beyond(seconds) => pttl > millis(seconds),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyFilter {
    pub name_op: NameOp,
    /// Empty: any name.
    pub name: String,
    pub kind: Option<Kind>,
    pub expiry: Expiry,
}

impl KeyFilter {
    /// The `SCAN MATCH` pattern of the name: its special characters match themselves.
    pub fn pattern(&self) -> String {
        if self.name.is_empty() {
            return String::new();
        }
        let name = escape_glob(&self.name);
        match self.name_op {
            NameOp::StartsWith => format!("{name}*"),
            NameOp::Contains => format!("*{name}*"),
            NameOp::EndsWith => format!("*{name}"),
            NameOp::Equals => name,
        }
    }

    /// The name of a pattern, if it can be written with the name alone: `user:*`, `*:42`,
    /// `*cart*`, an exact name or everything. The type and the expiry stay as they are.
    pub fn with_pattern(&self, pattern: &str) -> Option<KeyFilter> {
        let (name_op, name) = match pattern.trim() {
            "" | "*" => (self.name_op, String::new()),
            pattern => {
                let (starts, rest) = match pattern.strip_prefix('*') {
                    Some(rest) => (true, rest),
                    None => (false, pattern),
                };
                let (ends, middle) = match strip_unescaped_star(rest) {
                    Some(middle) => (true, middle),
                    None => (false, rest),
                };
                let name = unescape_glob(middle)?;
                if name.is_empty() {
                    return None;
                }
                let op = match (starts, ends) {
                    (false, true) => NameOp::StartsWith,
                    (true, true) => NameOp::Contains,
                    (true, false) => NameOp::EndsWith,
                    (false, false) => NameOp::Equals,
                };
                (op, name)
            }
        };
        Some(KeyFilter {
            name_op,
            name,
            ..self.clone()
        })
    }

    /// The expiry has to be asked about each key.
    pub fn checks_expiry(&self) -> bool {
        self.expiry != Expiry::Any
    }

    /// Something besides the name.
    pub fn narrows(&self) -> bool {
        self.kind.is_some() || self.checks_expiry()
    }
}

/// The type and expiry that a pattern written by hand is searched with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Narrowing {
    pub kind: Option<Kind>,
    pub expiry: Expiry,
}

impl From<&KeyFilter> for Narrowing {
    fn from(filter: &KeyFilter) -> Self {
        Self {
            kind: filter.kind,
            expiry: filter.expiry,
        }
    }
}

/// A trailing `*` that isn't escaped.
fn strip_unescaped_star(text: &str) -> Option<&str> {
    let rest = text.strip_suffix('*')?;
    let backslashes = rest.chars().rev().take_while(|c| *c == '\\').count();
    (backslashes % 2 == 0).then_some(rest)
}

/// A pattern's text that matches only itself: `None` if it has a wildcard.
fn unescape_glob(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '*' | '?' | '[' | ']' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

/// A name in a pattern, matching only itself.
pub fn escape_glob(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\' | '^') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(op: NameOp, text: &str) -> KeyFilter {
        KeyFilter {
            name_op: op,
            name: text.into(),
            ..KeyFilter::default()
        }
    }

    #[test]
    fn patterns_of_the_name() {
        assert_eq!(name(NameOp::StartsWith, "user:").pattern(), "user:*");
        assert_eq!(name(NameOp::Contains, "cart").pattern(), "*cart*");
        assert_eq!(name(NameOp::EndsWith, ":42").pattern(), "*:42");
        assert_eq!(name(NameOp::Equals, "session").pattern(), "session");
        assert_eq!(name(NameOp::Contains, "").pattern(), "");
        // Special characters match themselves.
        assert_eq!(
            name(NameOp::StartsWith, r"a*b?c[d]e\f^").pattern(),
            r"a\*b\?c\[d\]e\\f\^*"
        );
        assert_eq!(name(NameOp::Equals, "é ñ").pattern(), "é ñ");
    }

    #[test]
    fn patterns_back_to_names() {
        let any = KeyFilter {
            kind: Some(Kind::Hash),
            expiry: Expiry::Never,
            ..KeyFilter::default()
        };
        for op in NameOp::ALL {
            for text in ["user:", r"a*b?[c]\d", "x"] {
                let filter = KeyFilter {
                    name_op: op,
                    name: text.into(),
                    ..any.clone()
                };
                assert_eq!(
                    any.with_pattern(&filter.pattern()),
                    Some(filter),
                    "{op:?} {text}"
                );
            }
        }
        assert_eq!(any.with_pattern("*"), Some(any.clone()));
        assert_eq!(any.with_pattern(""), Some(any.clone()));
        // An escaped star at the end is part of the name.
        assert_eq!(
            any.with_pattern(r"a\*").map(|f| (f.name_op, f.name)),
            Some((NameOp::Equals, "a*".into()))
        );
        // Wildcards in the middle can't be written with the name alone.
        for pattern in ["a*b", "user:?", "[ab]*", "**", r"a\"] {
            assert_eq!(any.with_pattern(pattern), None, "{pattern}");
        }
    }

    #[test]
    fn expiry() {
        let (never, gone) = (-1, -2);
        assert!(Expiry::Any.keeps(never) && Expiry::Any.keeps(5));
        assert!(!Expiry::Any.keeps(gone));
        assert!(Expiry::Never.keeps(never) && !Expiry::Never.keeps(0));
        assert!(Expiry::Expires.keeps(0) && !Expiry::Expires.keeps(never));
        let hour = Expiry::Within(3600);
        assert!(hour.keeps(3_600_000) && hour.keeps(1));
        assert!(!hour.keeps(3_600_001) && !hour.keeps(never) && !hour.keeps(gone));
        let day = Expiry::Beyond(86_400);
        assert!(day.keeps(86_400_001));
        assert!(!day.keeps(86_400_000) && !day.keeps(never) && !day.keeps(gone));
        assert!(Expiry::Within(u64::MAX).keeps(i64::MAX));
    }
}
