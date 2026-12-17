//! Lexer for PostgreSQL SQL.
//!
//! Used to colour, split statements and know what is being typed when autocompleting.
//! It validates nothing: half-typed text (unclosed quotes, open comments) is
//! analysed just the same, to the end.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Unquoted word: keyword or identifier.
    Word,
    /// `"Identifier"`.
    QuotedIdent,
    /// `'text'`, `E'text'`, `$$text$$`…
    String,
    Number,
    Comment,
    /// `$1`
    Param,
    Semicolon,
    OpenParen,
    CloseParen,
    Dot,
    /// Any other sign.
    Punct,
    Space,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub range: Range<usize>,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

fn is_ident_char(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit() || b == b'$'
}

/// Splits the text into tokens that cover all of it, without gaps.
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut lexer = Lexer {
        bytes: text.as_bytes(),
        at: 0,
    };
    while lexer.at < lexer.bytes.len() {
        let start = lexer.at;
        let kind = lexer.next_kind();
        // A token can never be empty or split a character.
        let mut end = lexer.at.max(start + 1);
        while end < text.len() && !text.is_char_boundary(end) {
            end += 1;
        }
        lexer.at = end;
        out.push(Token {
            kind,
            range: start..end,
        });
    }
    out
}

struct Lexer<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Lexer<'_> {
    fn peek(&self, ahead: usize) -> Option<u8> {
        self.bytes.get(self.at + ahead).copied()
    }

    fn next_kind(&mut self) -> Kind {
        let Some(b) = self.peek(0) else {
            return Kind::Space;
        };
        match b {
            b' ' | b'\t' | b'\n' | b'\r' | 0x0c => {
                while matches!(self.peek(0), Some(b' ' | b'\t' | b'\n' | b'\r' | 0x0c)) {
                    self.at += 1;
                }
                Kind::Space
            }
            b'-' if self.peek(1) == Some(b'-') => {
                while self.peek(0).is_some_and(|b| b != b'\n') {
                    self.at += 1;
                }
                Kind::Comment
            }
            b'/' if self.peek(1) == Some(b'*') => {
                self.block_comment();
                Kind::Comment
            }
            b'\'' => {
                self.at += 1;
                self.quoted(b'\'', false);
                Kind::String
            }
            b'"' => {
                self.at += 1;
                self.quoted(b'"', false);
                Kind::QuotedIdent
            }
            b'$' => self.dollar(),
            b'0'..=b'9' => {
                self.number();
                Kind::Number
            }
            b'.' if self.peek(1).is_some_and(|b| b.is_ascii_digit()) => {
                self.number();
                Kind::Number
            }
            b';' => {
                self.at += 1;
                Kind::Semicolon
            }
            b'(' => {
                self.at += 1;
                Kind::OpenParen
            }
            b')' => {
                self.at += 1;
                Kind::CloseParen
            }
            b'.' => {
                self.at += 1;
                Kind::Dot
            }
            b if is_ident_start(b) => self.word(),
            _ => {
                self.at += 1;
                Kind::Punct
            }
        }
    }

    fn word(&mut self) -> Kind {
        let start = self.at;
        while self.peek(0).is_some_and(is_ident_char) {
            self.at += 1;
        }
        let word = &self.bytes[start..self.at];
        match (word, self.peek(0), self.peek(1)) {
            // E'text with \' escapes'
            ([b'e' | b'E'], Some(b'\''), _) => {
                self.at += 1;
                self.quoted(b'\'', true);
                Kind::String
            }
            // B'0101', X'1F', N'text'
            ([b'b' | b'B' | b'x' | b'X' | b'n' | b'N'], Some(b'\''), _) => {
                self.at += 1;
                self.quoted(b'\'', false);
                Kind::String
            }
            // U&'text' and U&"identifier"
            ([b'u' | b'U'], Some(b'&'), Some(quote @ (b'\'' | b'"'))) => {
                self.at += 2;
                self.quoted(quote, false);
                if quote == b'"' {
                    Kind::QuotedIdent
                } else {
                    Kind::String
                }
            }
            _ => Kind::Word,
        }
    }

    /// Advances until the quotes close. Two in a row are a written quote.
    fn quoted(&mut self, quote: u8, backslash: bool) {
        while let Some(b) = self.peek(0) {
            self.at += 1;
            if backslash && b == b'\\' {
                self.at += 1;
            } else if b == quote {
                if self.peek(0) == Some(quote) {
                    self.at += 1;
                } else {
                    return;
                }
            }
        }
        self.at = self.at.min(self.bytes.len());
    }

    /// Block comments can be nested.
    fn block_comment(&mut self) {
        let mut depth = 0usize;
        while self.at < self.bytes.len() {
            match (self.peek(0), self.peek(1)) {
                (Some(b'/'), Some(b'*')) => {
                    depth += 1;
                    self.at += 2;
                }
                (Some(b'*'), Some(b'/')) => {
                    depth -= 1;
                    self.at += 2;
                    if depth == 0 {
                        return;
                    }
                }
                _ => self.at += 1,
            }
        }
    }

    /// `$1`, `$$text$$`, `$tag$text$tag$` or a lone `$`.
    fn dollar(&mut self) -> Kind {
        if self.peek(1).is_some_and(|b| b.is_ascii_digit()) {
            self.at += 1;
            while self.peek(0).is_some_and(|b| b.is_ascii_digit()) {
                self.at += 1;
            }
            return Kind::Param;
        }
        let mut end = self.at + 1;
        if self.bytes.get(end).is_some_and(|b| is_ident_start(*b)) {
            while self
                .bytes
                .get(end)
                .is_some_and(|b| is_ident_char(*b) && *b != b'$')
            {
                end += 1;
            }
        }
        if self.bytes.get(end) != Some(&b'$') {
            self.at += 1;
            return Kind::Punct;
        }
        let tag = &self.bytes[self.at..=end];
        self.at = end + 1;
        match find(&self.bytes[self.at..], tag) {
            Some(n) => self.at += n + tag.len(),
            None => self.at = self.bytes.len(),
        }
        Kind::String
    }

    fn number(&mut self) {
        let start = self.at;
        while let Some(b) = self.peek(0) {
            let hex = matches!(&self.bytes[start..], [b'0', b'x' | b'X', ..]);
            let exponent_sign = matches!(b, b'+' | b'-')
                && self.at > start
                && matches!(self.bytes[self.at - 1], b'e' | b'E')
                && !hex;
            let decimal = b == b'.' && self.peek(1) != Some(b'.');
            if b.is_ascii_alphanumeric() || b == b'_' || exponent_sign || decimal {
                self.at += 1;
            } else {
                break;
            }
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// A statement of the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Statement {
    /// From the first non-whitespace token to the last one before the `;`.
    pub range: Range<usize>,
    /// Up to after the `;`, if there is one.
    pub end: usize,
}

/// Splits the statements at `;`, not counting the ones inside quotes, comments,
/// parentheses or the `BEGIN ATOMIC … END` body of a function. Skips the ones that only have
/// comments.
pub fn split(text: &str) -> Vec<Statement> {
    let mut out = Vec::new();
    let mut current: Option<Range<usize>> = None;
    let mut has_code = false;
    let mut parens = 0usize;
    let mut words: Vec<String> = Vec::new();
    let mut begins = 0usize;
    for token in tokenize(text) {
        if token.kind == Kind::Semicolon && parens == 0 && begins == 0 {
            if let Some(range) = current.take()
                && has_code
            {
                out.push(Statement {
                    range,
                    end: token.range.end,
                });
            }
            has_code = false;
            words.clear();
            continue;
        }
        if token.kind == Kind::Space {
            continue;
        }
        match &mut current {
            Some(range) => range.end = token.range.end,
            None => current = Some(token.range.clone()),
        }
        if token.kind == Kind::Comment {
            continue;
        }
        has_code = true;
        match token.kind {
            Kind::OpenParen => parens += 1,
            Kind::CloseParen => parens = parens.saturating_sub(1),
            Kind::Word => {
                let word = text[token.range].to_ascii_lowercase();
                // Like psql: BEGIN and CASE open a block only in a function's body.
                if matches!(word.as_str(), "begin" | "case") && is_routine(&words) {
                    begins += 1;
                } else if word == "end" {
                    begins = begins.saturating_sub(1);
                }
                if words.len() < 4 {
                    words.push(word);
                }
            }
            _ => {}
        }
    }
    if let Some(range) = current
        && has_code
    {
        let end = range.end;
        out.push(Statement { range, end });
    }
    out
}

fn is_routine(words: &[String]) -> bool {
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    matches!(
        w.as_slice(),
        ["create", "function" | "procedure", ..]
            | ["create", "or", "replace", "function" | "procedure", ..]
    )
}

/// The statement the cursor is in (in bytes).
///
/// In the gap between two statements, the next one if it starts on the same line; otherwise, the previous one.
pub fn statement_at(text: &str, cursor: usize) -> Option<Range<usize>> {
    let all = split(text);
    if let Some(s) = all
        .iter()
        .find(|s| s.range.start <= cursor && cursor <= s.end)
    {
        return Some(s.range.clone());
    }
    let next = all.iter().find(|s| s.range.start > cursor);
    if let Some(next) = next
        && !text[cursor.min(next.range.start)..next.range.start].contains('\n')
    {
        return Some(next.range.clone());
    }
    all.iter()
        .rev()
        .find(|s| s.end <= cursor)
        .or(next)
        .map(|s| s.range.clone())
}

/// Coloured stretches. Words are marked only if they're keywords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Highlight {
    Keyword,
    String,
    Number,
    Comment,
}

pub fn highlight(text: &str) -> Vec<(Range<usize>, Highlight)> {
    tokenize(text)
        .into_iter()
        .filter_map(|t| {
            let style = match t.kind {
                Kind::Word if is_keyword(&text[t.range.clone()]) => Highlight::Keyword,
                Kind::String => Highlight::String,
                Kind::Number | Kind::Param => Highlight::Number,
                Kind::Comment => Highlight::Comment,
                _ => return None,
            };
            Some((t.range, style))
        })
        .collect()
}

pub fn is_keyword(word: &str) -> bool {
    word.len() <= 17
        && KEYWORDS
            .binary_search_by(|k| k.bytes().cmp(word.bytes().map(|b| b.to_ascii_uppercase())))
            .is_ok()
}

/// Keywords that are coloured and suggested. Sorted, in upper case.
pub const KEYWORDS: &[&str] = &[
    "ABORT",
    "ADD",
    "AFTER",
    "AGGREGATE",
    "ALL",
    "ALTER",
    "ANALYZE",
    "AND",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "ASYMMETRIC",
    "ATOMIC",
    "AUTHORIZATION",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BIGINT",
    "BIGSERIAL",
    "BOOLEAN",
    "BOTH",
    "BY",
    "BYTEA",
    "CALL",
    "CASCADE",
    "CASE",
    "CAST",
    "CHAR",
    "CHECK",
    "CLUSTER",
    "COALESCE",
    "COLLATE",
    "COLUMN",
    "COMMENT",
    "COMMIT",
    "CONCURRENTLY",
    "CONFLICT",
    "CONSTRAINT",
    "COPY",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "CURSOR",
    "DATABASE",
    "DATE",
    "DEALLOCATE",
    "DECIMAL",
    "DECLARE",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DELETE",
    "DESC",
    "DISCARD",
    "DISTINCT",
    "DO",
    "DOMAIN",
    "DOUBLE",
    "DROP",
    "EACH",
    "ELSE",
    "END",
    "ENUM",
    "ESCAPE",
    "EXCEPT",
    "EXCLUDE",
    "EXECUTE",
    "EXISTS",
    "EXPLAIN",
    "EXTENSION",
    "EXTRACT",
    "FALSE",
    "FETCH",
    "FILTER",
    "FIRST",
    "FLOAT",
    "FOLLOWING",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "FUNCTION",
    "GENERATED",
    "GRANT",
    "GROUP",
    "GROUPING",
    "HAVING",
    "IF",
    "ILIKE",
    "IMMEDIATE",
    "IN",
    "INDEX",
    "INHERITS",
    "INITIALLY",
    "INNER",
    "INSERT",
    "INSTEAD",
    "INT",
    "INTEGER",
    "INTERSECT",
    "INTERVAL",
    "INTO",
    "IS",
    "ISNULL",
    "JOIN",
    "JSON",
    "JSONB",
    "KEY",
    "LANGUAGE",
    "LAST",
    "LATERAL",
    "LEADING",
    "LEFT",
    "LIKE",
    "LIMIT",
    "LISTEN",
    "LOCAL",
    "LOCK",
    "MATERIALIZED",
    "MERGE",
    "NATURAL",
    "NOT",
    "NOTHING",
    "NOTIFY",
    "NOTNULL",
    "NOWAIT",
    "NULL",
    "NULLIF",
    "NULLS",
    "NUMERIC",
    "OF",
    "OFFSET",
    "ON",
    "ONLY",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "OVERLAPS",
    "OWNER",
    "PARTITION",
    "PLACING",
    "POLICY",
    "PRECEDING",
    "PRECISION",
    "PREPARE",
    "PRIMARY",
    "PROCEDURE",
    "PUBLICATION",
    "RANGE",
    "REAL",
    "RECURSIVE",
    "REFERENCES",
    "REFRESH",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REPEATABLE",
    "REPLACE",
    "RESET",
    "RESTRICT",
    "RETURN",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "ROLE",
    "ROLLBACK",
    "ROW",
    "ROWS",
    "SAVEPOINT",
    "SCHEMA",
    "SELECT",
    "SEQUENCE",
    "SERIAL",
    "SESSION_USER",
    "SET",
    "SETOF",
    "SHOW",
    "SIMILAR",
    "SMALLINT",
    "SOME",
    "STABLE",
    "START",
    "STRICT",
    "SYMMETRIC",
    "TABLE",
    "TABLESAMPLE",
    "TABLESPACE",
    "TEMP",
    "TEMPORARY",
    "TEXT",
    "THEN",
    "TIES",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "TO",
    "TRAILING",
    "TRANSACTION",
    "TRIGGER",
    "TRUE",
    "TRUNCATE",
    "TYPE",
    "UNBOUNDED",
    "UNION",
    "UNIQUE",
    "UNLISTEN",
    "UNLOGGED",
    "UPDATE",
    "USER",
    "USING",
    "UUID",
    "VACUUM",
    "VALUES",
    "VARCHAR",
    "VARIADIC",
    "VARYING",
    "VERBOSE",
    "VIEW",
    "VOLATILE",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
    "WITHIN",
    "WITHOUT",
    "WORK",
    "ZONE",
];

/// Identifier ready to write in SQL: quoted if it needs to be.
pub fn quote_ident(name: &str) -> String {
    let plain = name
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !is_keyword(name);
    if plain {
        name.to_owned()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

/// SQL string literal. With backslashes `E''` is used so they mean the same whatever
/// the server's `standard_conforming_strings` is.
pub fn quote_literal(value: &str) -> String {
    let quoted = value.replace('\'', "''");
    if value.contains('\\') {
        format!("E'{}'", quoted.replace('\\', "\\\\"))
    } else {
        format!("'{quoted}'")
    }
}

/// An identifier's name the way PostgreSQL stores it: unquoted it's lower-cased.
pub fn ident_value(token: &str) -> String {
    match token.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"').unwrap_or(rest).replace("\"\"", "\""),
        None => token.to_lowercase(),
    }
}

/// Byte position of a character (PostgreSQL counts characters from 1).
pub fn char_to_byte(text: &str, position: usize) -> usize {
    text.char_indices()
        .nth(position.saturating_sub(1))
        .map_or(text.len(), |(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(text: &str) -> Vec<&str> {
        split(text).into_iter().map(|s| &text[s.range]).collect()
    }

    #[test]
    fn literals() {
        assert_eq!(quote_literal("it's"), "'it''s'");
        assert_eq!(quote_literal(r"a\b'"), r"E'a\\b'''");
        assert_eq!(quote_literal(""), "''");
    }

    #[test]
    fn keywords_are_sorted() {
        assert!(KEYWORDS.windows(2).all(|w| w[0] < w[1]));
        assert!(is_keyword("select") && is_keyword("Where") && !is_keyword("ventas"));
    }

    #[test]
    fn tokens_cover_everything() {
        let text =
            "SELECT 'a''b', E'c\\'d', \"x\"\"y\", $1, 1.5e-3 -- fin\n/* a /* b */ c */ ñandú;";
        let tokens = tokenize(text);
        let joined: String = tokens.iter().map(|t| &text[t.range.clone()]).collect();
        assert_eq!(joined, text);
        let kinds: Vec<_> = tokens
            .iter()
            .filter(|t| t.kind != Kind::Space)
            .map(|t| (t.kind, &text[t.range.clone()]))
            .collect();
        assert_eq!(
            kinds,
            [
                (Kind::Word, "SELECT"),
                (Kind::String, "'a''b'"),
                (Kind::Punct, ","),
                (Kind::String, "E'c\\'d'"),
                (Kind::Punct, ","),
                (Kind::QuotedIdent, "\"x\"\"y\""),
                (Kind::Punct, ","),
                (Kind::Param, "$1"),
                (Kind::Punct, ","),
                (Kind::Number, "1.5e-3"),
                (Kind::Comment, "-- fin"),
                (Kind::Comment, "/* a /* b */ c */"),
                (Kind::Word, "ñandú"),
                (Kind::Semicolon, ";"),
            ]
        );
    }

    #[test]
    fn splits_respecting_quotes_and_comments() {
        let text = "select 'a;b'; select \"c;d\" -- e;f\n; /* g; */ select $x$ h; $x$;\n\n  select E'\\';' ";
        assert_eq!(
            pieces(text),
            [
                "select 'a;b'",
                "select \"c;d\" -- e;f",
                "/* g; */ select $x$ h; $x$",
                "select E'\\';'"
            ]
        );
    }

    #[test]
    fn splits_dollar_quoted_bodies() {
        let text = "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;\nselect f();";
        let got = pieces(text);
        assert_eq!(got.len(), 2);
        assert!(got[0].ends_with("plpgsql"));
        // `a$$b` is an identifier, not the start of a string.
        assert_eq!(pieces("select a$$b; select 2"), ["select a$$b", "select 2"]);
        // Unclosed, it runs to the end.
        assert_eq!(pieces("select $$ a; b"), ["select $$ a; b"]);
    }

    #[test]
    fn splits_sql_standard_bodies() {
        let text = "CREATE OR REPLACE FUNCTION f(a int) RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT CASE WHEN a > 0 THEN 1 ELSE 0 END; SELECT 2; END; BEGIN; SELECT 1; COMMIT;";
        let got = pieces(text);
        assert_eq!(got.len(), 4, "{got:?}");
        assert!(got[0].ends_with("SELECT 2; END"));
        assert_eq!(&got[1..], ["BEGIN", "SELECT 1", "COMMIT"]);
    }

    #[test]
    fn parentheses_keep_rules_together() {
        let text = "CREATE RULE r AS ON INSERT TO t DO ALSO (INSERT INTO a VALUES (1); INSERT INTO b VALUES (2)); select 1";
        assert_eq!(pieces(text).len(), 2);
    }

    #[test]
    fn skips_empty_statements() {
        assert_eq!(pieces(" ;; -- nada\n;select 1;;"), ["select 1"]);
        assert!(pieces("  -- only a comment").is_empty());
    }

    #[test]
    fn finds_the_statement_at_the_cursor() {
        let text = "select 1;\nselect 2;   \n\nselect 3";
        let at = |cursor| statement_at(text, cursor).map(|r| &text[r]);
        assert_eq!(at(0), Some("select 1"));
        assert_eq!(at(9), Some("select 1")); // right after the ;
        assert_eq!(at(12), Some("select 2"));
        assert_eq!(at(22), Some("select 2")); // spaces after the ;
        assert_eq!(at(23), Some("select 2")); // empty line
        assert_eq!(at(text.len()), Some("select 3"));
        // In front of a statement, on its same line.
        assert_eq!(statement_at("  select 1", 0), Some(2..10));
        assert_eq!(statement_at("", 0), None);
    }

    #[test]
    fn quotes_identifiers_only_when_needed() {
        assert_eq!(quote_ident("ventas_2024"), "ventas_2024");
        assert_eq!(quote_ident("Ventas"), "\"Ventas\"");
        assert_eq!(quote_ident("order"), "\"order\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(ident_value("\"Mi\"\"Tabla\""), "Mi\"Tabla");
        assert_eq!(ident_value("Ventas"), "ventas");
    }

    #[test]
    fn converts_server_positions() {
        assert_eq!(char_to_byte("ñu x", 1), 0);
        assert_eq!(char_to_byte("ñu x", 3), 3);
        assert_eq!(char_to_byte("ab", 10), 2);
    }
}
