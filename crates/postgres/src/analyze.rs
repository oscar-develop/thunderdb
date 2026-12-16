//! What a statement does, without running it: whether it returns rows without changing anything (and so
//! can be read in parts with a cursor) or whether it's dangerous and must be confirmed.
//!
//! Only the tokens are looked at, so it's a cautious approximation: when in doubt, a statement
//! is treated as if it changed data.

use crate::sql::{Kind, Token, tokenize};

/// Keywords in upper case, with their parenthesis depth.
struct Word {
    text: String,
    depth: usize,
    /// Previous meaningful token (no whitespace or comments).
    after: Prev,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Prev {
    Start,
    OpenParen,
    CloseParen,
    Comma,
    Word,
    Other,
}

fn words(sql: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut prev = Prev::Start;
    for Token { kind, range } in tokenize(sql) {
        match kind {
            Kind::Space | Kind::Comment => continue,
            Kind::OpenParen => {
                depth += 1;
                prev = Prev::OpenParen;
            }
            Kind::CloseParen => {
                depth = depth.saturating_sub(1);
                prev = Prev::CloseParen;
            }
            Kind::Word => {
                out.push(Word {
                    text: sql[range].to_ascii_uppercase(),
                    depth,
                    after: prev,
                });
                prev = Prev::Word;
            }
            Kind::Punct if &sql[range.clone()] == "," => prev = Prev::Comma,
            _ => prev = Prev::Other,
        }
    }
    out
}

/// First word of the statement, in upper case: `SELECT`, `INSERT`…
pub fn verb(sql: &str) -> String {
    tokenize(sql)
        .into_iter()
        .find(|t| t.kind == Kind::Word)
        .map(|t| sql[t.range].to_ascii_uppercase())
        .unwrap_or_default()
}

const WRITES: &[&str] = &["INSERT", "UPDATE", "DELETE", "MERGE"];

/// `true` if the statement returns rows without changing anything: `SELECT`, `VALUES`, `TABLE` or a
/// `WITH` without writes. These are the ones that can be read with `DECLARE … CURSOR`.
pub fn is_read_query(sql: &str) -> bool {
    let words = words(sql);
    let Some(first) = words.first() else {
        return false;
    };
    match first.text.as_str() {
        // `SELECT … INTO table` creates a table.
        "SELECT" | "VALUES" | "TABLE" => !words.iter().any(|w| w.text == "INTO" && w.depth == 0),
        "WITH" => !words
            .iter()
            .any(|w| WRITES.contains(&w.text.as_str()) || w.text == "INTO"),
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Danger {
    Drop,
    Truncate,
    Alter,
    UpdateWithoutWhere,
    DeleteWithoutWhere,
}

/// What must be confirmed before running: `DROP`, `TRUNCATE`, `ALTER`, and `UPDATE` or
/// `DELETE` without `WHERE` (inside a `WITH` too).
pub fn danger(sql: &str) -> Option<Danger> {
    let words = words(sql);
    match words.first().map(|w| w.text.as_str()) {
        Some("DROP") => return Some(Danger::Drop),
        Some("TRUNCATE") => return Some(Danger::Truncate),
        Some("ALTER") => return Some(Danger::Alter),
        _ => {}
    }
    for (i, word) in words.iter().enumerate() {
        let kind = match word.text.as_str() {
            "UPDATE" => Danger::UpdateWithoutWhere,
            "DELETE" => Danger::DeleteWithoutWhere,
            _ => continue,
        };
        // `FOR UPDATE`, `ON DELETE CASCADE`, `DO UPDATE`… don't start a statement.
        if !matches!(
            word.after,
            Prev::Start | Prev::OpenParen | Prev::CloseParen | Prev::Comma
        ) {
            continue;
        }
        let depth = word.depth;
        let mut has_where = false;
        for next in &words[i + 1..] {
            if next.depth < depth {
                break;
            }
            if next.depth == depth && next.text == "WHERE" {
                has_where = true;
                break;
            }
        }
        if !has_where {
            return Some(kind);
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_queries() {
        assert!(is_read_query("select 1"));
        assert!(is_read_query("  -- x\n (select 1) union select 2"));
        assert!(is_read_query("values (1), (2)"));
        assert!(is_read_query("table t"));
        // Cautious: any write keyword in a WITH rules it out.
        assert!(!is_read_query(
            "with a as (select 1) select * from a for update"
        ));
        assert!(is_read_query("with a as (select 1) select * from a"));
        assert!(!is_read_query(
            "with d as (delete from t returning *) select * from d"
        ));
        assert!(!is_read_query("select * into nueva from t"));
        assert!(is_read_query("select (select x into y) from t"));
        assert!(!is_read_query("insert into t values (1) returning *"));
        assert!(!is_read_query("explain select 1"));
        assert!(!is_read_query(""));
    }

    #[test]
    fn dangerous_statements() {
        assert_eq!(danger("drop table t"), Some(Danger::Drop));
        assert_eq!(danger("TRUNCATE t"), Some(Danger::Truncate));
        assert_eq!(danger("alter table t add c int"), Some(Danger::Alter));
        assert_eq!(
            danger("update t set a = 1"),
            Some(Danger::UpdateWithoutWhere)
        );
        assert_eq!(danger("update t set a = 1 where id = 2"), None);
        assert_eq!(
            danger("update t set a = (select 1 from u where u.x = 1)"),
            Some(Danger::UpdateWithoutWhere)
        );
        assert_eq!(danger("delete from t"), Some(Danger::DeleteWithoutWhere));
        assert_eq!(danger("delete from t where true"), None);
        assert_eq!(
            danger("with d as (delete from t returning *) select * from d"),
            Some(Danger::DeleteWithoutWhere)
        );
        assert_eq!(
            danger("with a as (select 1), b as (select 2) delete from t"),
            Some(Danger::DeleteWithoutWhere)
        );
        assert_eq!(danger("select * from t for update"), None);
        assert_eq!(
            danger("insert into t values (1) on conflict (id) do update set a = 1"),
            None
        );
        assert_eq!(
            danger("create table t (a int references u on delete cascade on update cascade)"),
            None
        );
        assert_eq!(danger("select 'drop table t'"), None);
    }

    #[test]
    fn literals_and_verbs() {
        assert_eq!(quote_literal("it's"), "'it''s'");
        assert_eq!(quote_literal(r"a\b'"), r"E'a\\b'''");
        assert_eq!(verb(" /* x */ select 1"), "SELECT");
    }
}
