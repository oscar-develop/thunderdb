//! SQL formatting: keywords in upper case, one clause per line and lists of
//! columns and conditions indented. It works on tokens, so strings, comments and
//! quoted names aren't touched, and half-typed SQL formats just the same.

use crate::sql::{self, Kind, Token, tokenize};

const INDENT: &str = "  ";

/// Clauses that start a line. Multi-word ones are recognised by the first word.
const CLAUSES: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "GROUP",
    "HAVING",
    "WINDOW",
    "ORDER",
    "LIMIT",
    "OFFSET",
    "FETCH",
    "FOR",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "VALUES",
    "SET",
    "RETURNING",
    "INSERT",
    "UPDATE",
    "DELETE",
    "WITH",
    "ON",
    "USING",
];

/// Words that open a JOIN (`LEFT JOIN`, `CROSS JOIN`…): the line starts at the first.
const JOINS: &[&str] = &["JOIN", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "NATURAL"];

/// Clauses whose contents go on indented lines, separated by commas.
const LISTS: &[&str] = &["SELECT", "SET", "GROUP", "ORDER", "RETURNING", "VALUES"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clause {
    /// Comma-separated list, one item per line.
    List,
    /// Conditions: AND and OR start a line.
    Conditions,
    Other,
}

struct Writer {
    out: String,
    /// Open parentheses and, for each one, whether it's a subquery (it indents).
    parens: Vec<bool>,
    /// Outer clause of each open subquery, to restore it when closing.
    outer: Vec<Clause>,
    /// Indentation of the current clause at each subquery level.
    clause: Clause,
    /// A space must go before the next token.
    space: bool,
}

impl Writer {
    fn depth(&self) -> usize {
        self.parens.iter().filter(|sub| **sub).count()
    }

    fn newline(&mut self, extra: usize) {
        while self.out.ends_with(' ') {
            self.out.pop();
        }
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
        for _ in 0..self.depth() + extra {
            self.out.push_str(INDENT);
        }
        self.space = false;
    }

    fn word(&mut self, text: &str) {
        if self.space && !self.out.ends_with(['\n', ' ', '(']) && !self.out.is_empty() {
            self.out.push(' ');
        }
        self.out.push_str(text);
        self.space = true;
    }
}

/// First meaningful word starting from `i`.
fn next_word<'a>(text: &'a str, tokens: &[Token], i: usize) -> Option<&'a str> {
    tokens[i..]
        .iter()
        .find(|t| !matches!(t.kind, Kind::Space | Kind::Comment))
        .filter(|t| t.kind == Kind::Word)
        .map(|t| &text[t.range.clone()])
}

/// Formats every statement in the text.
pub fn format(text: &str) -> String {
    let tokens = tokenize(text);
    let mut w = Writer {
        out: String::with_capacity(text.len() + text.len() / 4),
        parens: Vec::new(),
        outer: Vec::new(),
        clause: Clause::Other,
        space: false,
    };
    // So as not to split `BETWEEN a AND b` across two lines.
    let mut between = false;
    let mut previous_word = String::new();
    // ON and USING only start a line after a JOIN (not in ON CONFLICT or in DISTINCT ON).
    let mut joined = false;
    for (i, token) in tokens.iter().enumerate() {
        let piece = &text[token.range.clone()];
        match token.kind {
            Kind::Space => {
                // The original line breaks are replaced; two in a row separate blocks.
                if piece.matches('\n').count() >= 2 && w.parens.is_empty() {
                    w.out.push('\n');
                }
                w.space = true;
            }
            Kind::Comment => {
                w.word(piece.trim_end());
                if piece.starts_with("--") {
                    w.newline(usize::from(w.clause != Clause::Other));
                }
            }
            Kind::Word => {
                let upper = piece.to_ascii_uppercase();
                let keyword = sql::is_keyword(piece);
                let after_join_word = JOINS.contains(&previous_word.as_str());
                let conflict = upper == "ON"
                    && next_word(text, &tokens, i + 1)
                        .is_some_and(|n| n.eq_ignore_ascii_case("CONFLICT"));
                let starts_line = keyword
                    && ((CLAUSES.contains(&upper.as_str())
                        && !(matches!(upper.as_str(), "ON" | "USING") && !joined && !conflict)
                        && !(upper == "UPDATE" && previous_word == "DO"))
                        || (JOINS.contains(&upper.as_str()) && !after_join_word))
                    && !(upper == "FOR" && w.clause == Clause::List)
                    && previous_word != "DISTINCT";
                // `ORDER BY` inside an aggregate function doesn't start a line.
                let inside_call = w.parens.last() == Some(&false);
                if starts_line && !inside_call {
                    let extra = usize::from(matches!(upper.as_str(), "ON" | "USING") && !conflict);
                    joined = JOINS.contains(&upper.as_str());
                    w.newline(extra);
                    w.word(&upper);
                    w.clause = if LISTS.contains(&upper.as_str()) {
                        Clause::List
                    } else if matches!(upper.as_str(), "WHERE" | "HAVING")
                        || (upper == "ON" && !conflict)
                    {
                        Clause::Conditions
                    } else {
                        Clause::Other
                    };
                    // `GROUP BY`, `ORDER BY`: BY goes on the same line and then the list.
                    let continues = next_word(text, &tokens, i + 1).is_some_and(|n| {
                        matches!(
                            n.to_ascii_uppercase().as_str(),
                            "BY" | "ALL" | "DISTINCT" | "INTO" | "FROM" | "JOIN" | "OUTER"
                        ) || (JOINS.contains(&upper.as_str()) && upper != "JOIN")
                    });
                    let list = w.clause == Clause::List;
                    let conditions = w.clause == Clause::Conditions && upper != "ON";
                    if (list || conditions) && !continues {
                        w.newline(1);
                    }
                } else if keyword
                    && matches!(upper.as_str(), "AND" | "OR")
                    && w.clause == Clause::Conditions
                    && !inside_call
                    && !between
                {
                    w.newline(1);
                    w.word(&upper);
                } else {
                    let shown = if keyword {
                        upper.clone()
                    } else {
                        piece.to_owned()
                    };
                    w.word(&shown);
                    // After `GROUP BY` / `ORDER BY` / `SELECT DISTINCT`, the list starts below.
                    if keyword
                        && w.clause == Clause::List
                        && !inside_call
                        && (upper == "BY" || (upper == "DISTINCT" && previous_word == "SELECT"))
                        && !next_word(text, &tokens, i + 1)
                            .is_some_and(|n| n.eq_ignore_ascii_case("ON"))
                    {
                        w.newline(1);
                    }
                    if w.clause == Clause::Conditions
                        && keyword
                        && matches!(upper.as_str(), "BY" | "JOIN" | "OUTER")
                    {
                        w.newline(1);
                    }
                }
                if upper == "BETWEEN" {
                    between = true;
                } else if upper == "AND" {
                    between = false;
                }
                previous_word = if keyword { upper } else { String::new() };
                continue;
            }
            Kind::OpenParen => {
                let subquery = next_word(text, &tokens, i + 1).is_some_and(|n| {
                    matches!(
                        n.to_ascii_uppercase().as_str(),
                        "SELECT" | "WITH" | "VALUES"
                    )
                });
                // `count(`, `IN (` and `VALUES (` take no space in front in the case of a
                // function; after a keyword they do.
                let call = !previous_word.is_empty()
                    || w.out
                        .ends_with(|c: char| c.is_alphanumeric() || c == '"' || c == '_');
                if call && previous_word.is_empty() {
                    w.space = false;
                }
                w.word("(");
                w.space = false;
                w.parens.push(subquery);
                if subquery {
                    w.outer.push(w.clause);
                    w.clause = Clause::Other;
                    w.newline(0);
                }
            }
            Kind::CloseParen => {
                let subquery = w.parens.pop().unwrap_or(false);
                if subquery {
                    w.clause = w.outer.pop().unwrap_or(Clause::Other);
                    w.newline(usize::from(w.clause == Clause::List));
                }
                w.space = false;
                w.out.push(')');
                w.space = true;
            }
            Kind::Punct if piece == "," => {
                w.out.push(',');
                w.space = true;
                if w.clause == Clause::List && w.parens.last() != Some(&false) {
                    w.newline(1);
                }
            }
            Kind::Semicolon => {
                w.out.push(';');
                w.out.push('\n');
                w.parens.clear();
                w.outer.clear();
                w.clause = Clause::Other;
                w.space = false;
                // A blank line between statements.
                if tokens[i + 1..]
                    .iter()
                    .any(|t| !matches!(t.kind, Kind::Space))
                {
                    w.out.push('\n');
                }
            }
            Kind::Dot => {
                while w.out.ends_with(' ') {
                    w.out.pop();
                }
                w.out.push('.');
                w.space = false;
            }
            Kind::Punct if piece == "::" || piece == ":" => {
                while w.out.ends_with(' ') {
                    w.out.pop();
                }
                w.out.push_str(piece);
                w.space = false;
            }
            _ => {
                let after_dot = w.out.ends_with('.') || w.out.ends_with("::");
                if after_dot {
                    w.out.push_str(piece);
                    w.space = true;
                } else {
                    w.word(piece);
                }
            }
        }
        if !matches!(token.kind, Kind::Space | Kind::Comment) {
            previous_word.clear();
        }
    }
    let mut out = w.out.trim_end().to_owned();
    if text.ends_with('\n') {
        out.push('\n');
    }
    // Cleanup: no trailing spaces and no extra blank lines.
    let mut clean = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.split('\n') {
        let line = line.trim_end();
        if line.is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        clean.push_str(line);
        clean.push('\n');
    }
    if !text.ends_with('\n') {
        clean.pop();
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::format;

    #[test]
    fn clauses_lists_and_conditions() {
        let sql = "select id, nombre, count(*) as n from clientes c left join pedidos p on p.cliente = c.id where c.activo and p.total > 10 or c.vip group by id, nombre order by n desc limit 10";
        assert_eq!(
            format(sql),
            "SELECT\n  id,\n  nombre,\n  count(*) AS n\nFROM clientes c\nLEFT JOIN pedidos p\n  ON p.cliente = c.id\nWHERE\n  c.activo\n  AND p.total > 10\n  OR c.vip\nGROUP BY\n  id,\n  nombre\nORDER BY\n  n DESC\nLIMIT 10"
        );
    }

    #[test]
    fn strings_comments_casts_and_between_are_kept() {
        let sql = "select 'from x, y' as t, \"Select\" , a::text -- nota\nfrom t where a between 1 and 2;";
        assert_eq!(
            format(sql),
            "SELECT\n  'from x, y' AS t,\n  \"Select\",\n  a::TEXT -- nota\nFROM t\nWHERE\n  a BETWEEN 1 AND 2;"
        );
    }

    #[test]
    fn subqueries_and_several_statements() {
        let sql = "select * from (select id from t where x in (1,2)) s;update t set a = 1, b = 2 where id = 3;";
        assert_eq!(
            format(sql),
            "SELECT\n  *\nFROM (\n  SELECT\n    id\n  FROM t\n  WHERE\n    x IN (1, 2)\n) s;\n\nUPDATE t\nSET\n  a = 1,\n  b = 2\nWHERE\n  id = 3;"
        );
    }

    #[test]
    fn keeps_every_character() {
        let samples = [
            "insert into t (a, b) values (1, 'x'), (2, 'y') on conflict (a) do update set b = excluded.b returning *",
            "with x as (select 1 as n) select case when n > 0 then 'si' else 'no' end from x",
            "select string_agg(nombre, ', ' order by nombre) from t group by grupo having count(*) > 1",
            "create table t (id serial primary key, nombre text not null default 'a')",
            "select * from a join b using (id) cross join c where a.x is not null",
            "select $$a, b$$, /* c, d */ e from f where g = any($1)",
            "select (",
        ];
        let squash = |t: &str| -> String {
            t.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_lowercase()
        };
        for sql in samples {
            let out = format(sql);
            assert_eq!(squash(&out), squash(sql), "{out}");
            assert_eq!(format(&out), out, "no idempotente:\n{out}");
        }
    }

    #[test]
    fn is_idempotent() {
        let sql = "select a, b from t where x = 1 and y = 2 order by a";
        let once = format(sql);
        assert_eq!(format(&once), once);
    }
}
