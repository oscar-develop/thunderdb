//! Autocomplete from the cached schema. It doesn't query the server.

use std::collections::HashSet;
use std::ops::Range;

use crate::sql::{self, KEYWORDS, Kind, ident_value, quote_ident, tokenize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelKind {
    Table,
    View,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Relation {
    pub schema: String,
    pub name: String,
    pub kind: RelKind,
    pub columns: Vec<String>,
}

/// Summary of a database's schema.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub relations: Vec<Relation>,
    pub schemas: Vec<String>,
    /// Schemas where names without a schema are looked up (`search_path`).
    pub search_path: Vec<String>,
}

impl Catalog {
    fn find(&self, schema: Option<&str>, name: &str) -> Option<&Relation> {
        let matches = |r: &&Relation| r.name == name;
        match schema {
            Some(schema) => self
                .relations
                .iter()
                .find(|r| r.schema == schema && matches(r)),
            // Like the server: the first in the search_path that has it.
            None => self
                .search_path
                .iter()
                .find_map(|s| self.relations.iter().find(|r| &r.schema == s && matches(r))),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SuggestionKind {
    Column,
    /// Function: inserted with the parentheses and the cursor inside.
    Function,
    Table,
    View,
    Schema,
    Keyword,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// What is written when it's chosen.
    pub insert: String,
    pub kind: SuggestionKind,
    /// A column's table, a table's schema.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    /// Stretch of text that gets replaced (what has already been typed of the word).
    pub replace: Range<usize>,
    pub items: Vec<Suggestion>,
}

/// Suggestions for the word that ends at `cursor` (in bytes).
///
/// With `explicit` (Ctrl+Space) it suggests even if nothing was typed; otherwise, only after a
/// letter or a dot, and never inside a string or a comment.
pub fn suggest(
    catalog: &Catalog,
    text: &str,
    cursor: usize,
    explicit: bool,
    max: usize,
) -> Option<Completion> {
    let cursor = cursor.min(text.len());
    let statement = sql::statement_at(text, cursor).unwrap_or(cursor..cursor);
    let start = statement.start.min(cursor);
    let end = statement.end.max(cursor);
    let tokens = tokenize(&text[start..end]);
    let at = cursor - start;

    // Token that ends at the cursor, or that contains it.
    let current = tokens
        .iter()
        .position(|t| t.range.start < at && at <= t.range.end);
    let (prefix_range, before) = match current.map(|i| (i, &tokens[i])) {
        Some((_, t)) if matches!(t.kind, Kind::String | Kind::Comment | Kind::Number) => {
            return None;
        }
        Some((_, t)) if t.kind == Kind::QuotedIdent && at == t.range.end => {
            // Closed quotes are already a full name.
            return None;
        }
        Some((i, t)) if matches!(t.kind, Kind::Word | Kind::QuotedIdent) => (t.range.start..at, i),
        Some((i, _)) => (at..at, i + 1),
        None => (
            at..at,
            tokens.iter().take_while(|t| t.range.end <= at).count(),
        ),
    };
    let prefix = &text[start + prefix_range.start..start + prefix_range.end];
    let significant: Vec<&sql::Token> = tokens[..before]
        .iter()
        .filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment))
        .collect();
    let piece = |t: &sql::Token| &text[start + t.range.start..start + t.range.end];

    // `something.` in front: columns of that table or alias, or tables of that schema.
    let qualifier = match significant.as_slice() {
        [.., name, dot] if dot.kind == Kind::Dot => {
            matches!(name.kind, Kind::Word | Kind::QuotedIdent).then(|| ident_value(piece(name)))
        }
        _ => None,
    };
    if qualifier.is_none() && prefix.is_empty() && !explicit {
        let after_dot = significant.last().is_some_and(|t| t.kind == Kind::Dot);
        if !after_dot {
            return None;
        }
    }
    let needle = ident_value(prefix);
    let needle = needle.trim_start_matches('"');

    let sources = relations_in(catalog, &text[start..end], &tokens);
    let mut items = Vec::new();
    let after_dot = qualifier.is_some();
    if let Some(qualifier) = qualifier {
        let relation = sources
            .iter()
            .find(|(alias, _)| alias.as_deref() == Some(qualifier.as_str()))
            .map(|(_, r)| *r)
            .or_else(|| catalog.find(None, &qualifier));
        if let Some(relation) = relation {
            items.extend(relation.columns.iter().map(|c| Suggestion {
                insert: quote_ident(c),
                kind: SuggestionKind::Column,
                detail: relation.name.clone(),
            }));
        }
        items.extend(
            catalog
                .relations
                .iter()
                .filter(|r| r.schema == qualifier)
                .map(table_suggestion),
        );
    } else {
        let wants_table = significant.last().is_some_and(|t| {
            t.kind == Kind::Word
                && matches!(
                    piece(t).to_ascii_lowercase().as_str(),
                    "from" | "join" | "update" | "into" | "table" | "truncate"
                )
        });
        let mut seen = HashSet::new();
        for (_, relation) in &sources {
            for column in &relation.columns {
                if seen.insert(column.as_str()) {
                    items.push(Suggestion {
                        insert: quote_ident(column),
                        kind: SuggestionKind::Column,
                        detail: relation.name.clone(),
                    });
                }
            }
        }
        let visible = catalog
            .relations
            .iter()
            .filter(|r| catalog.search_path.contains(&r.schema));
        items.extend(visible.map(table_suggestion));
        items.extend(catalog.schemas.iter().map(|s| Suggestion {
            insert: quote_ident(s),
            kind: SuggestionKind::Schema,
            detail: String::new(),
        }));
        let lower = prefix
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase());
        items.extend(KEYWORDS.iter().map(|k| Suggestion {
            insert: if lower {
                k.to_ascii_lowercase()
            } else {
                (*k).to_owned()
            },
            kind: SuggestionKind::Keyword,
            detail: String::new(),
        }));
        // After the keywords: `nul` + Enter has to give NULL, not nullif().
        if !wants_table {
            items.extend(FUNCTIONS.iter().map(|(name, signature)| Suggestion {
                insert: format!("{name}()"),
                kind: SuggestionKind::Function,
                // Only the arguments: the name is already visible.
                detail: signature.strip_prefix(name).unwrap_or(signature).to_owned(),
            }));
        }
        if wants_table {
            // After FROM or JOIN a table is the usual thing.
            items.sort_by_key(|s| match s.kind {
                SuggestionKind::Table | SuggestionKind::View => 0,
                SuggestionKind::Schema => 1,
                _ => 2,
            });
        }
    }

    // First what starts the same; then what contains it.
    let needle = needle.to_lowercase();
    let key = |s: &Suggestion| ident_value(s.insert.trim_end_matches("()")).to_lowercase();
    let mut ranked: Vec<(u8, Suggestion)> = items
        .into_iter()
        .filter_map(|s| {
            let name = key(&s);
            if name == needle && s.kind != SuggestionKind::Keyword {
                Some((0, s))
            } else if name.starts_with(&needle) {
                Some((1, s))
            } else if needle.len() >= 2 && name.contains(&needle) {
                Some((2, s))
            } else {
                None
            }
        })
        .collect();
    // Stable: inside each group the order by type is kept.
    ranked.sort_by_key(|(rank, _)| *rank);
    let mut unique = HashSet::new();
    let items: Vec<Suggestion> = ranked
        .into_iter()
        .map(|(_, s)| s)
        .filter(|s| unique.insert((s.insert.clone(), s.kind)))
        .take(max)
        .collect();
    // Unasked, the list must not take an Enter that was a line break: it takes
    // two letters (or a dot), and it isn't shown if what was typed is already a full name.
    if !explicit
        && ((!after_dot && needle.chars().count() < 2) || items.iter().any(|s| key(s) == needle))
    {
        return None;
    }
    if items.is_empty() {
        return None;
    }
    Some(Completion {
        replace: start + prefix_range.start..start + prefix_range.end,
        items,
    })
}

/// Frequently used functions, with how they're used.
pub const FUNCTIONS: &[(&str, &str)] = &[
    ("count", "count(*) · count(expr)"),
    ("sum", "sum(expr)"),
    ("avg", "avg(expr)"),
    ("min", "min(expr)"),
    ("max", "max(expr)"),
    ("coalesce", "coalesce(a, b, …)"),
    ("nullif", "nullif(a, b)"),
    ("greatest", "greatest(a, b, …)"),
    ("least", "least(a, b, …)"),
    ("now", "now() → timestamptz"),
    ("current_date", "current_date"),
    ("date_trunc", "date_trunc('day', ts)"),
    ("date_part", "date_part('year', ts)"),
    ("extract", "extract(year FROM ts)"),
    ("age", "age(ts1, ts2)"),
    ("to_char", "to_char(value, 'YYYY-MM-DD')"),
    ("to_date", "to_date(text, 'YYYY-MM-DD')"),
    ("to_timestamp", "to_timestamp(text, format)"),
    ("make_date", "make_date(year, month, day)"),
    ("lower", "lower(text)"),
    ("upper", "upper(text)"),
    ("initcap", "initcap(text)"),
    ("length", "length(text)"),
    ("trim", "trim(text)"),
    ("btrim", "btrim(text, characters)"),
    ("substring", "substring(text FROM 1 FOR 3)"),
    ("left", "left(text, n)"),
    ("right", "right(text, n)"),
    ("position", "position('a' IN text)"),
    ("replace", "replace(text, from, to)"),
    (
        "regexp_replace",
        "regexp_replace(text, pattern, replacement)",
    ),
    ("regexp_match", "regexp_match(text, pattern)"),
    ("split_part", "split_part(text, ',', 1)"),
    ("concat", "concat(a, b, …)"),
    ("concat_ws", "concat_ws(', ', a, b, …)"),
    ("format", "format('%s = %L', a, b)"),
    ("string_agg", "string_agg(expr, ', ' ORDER BY …)"),
    ("array_agg", "array_agg(expr ORDER BY …)"),
    ("array_length", "array_length(array, 1)"),
    ("unnest", "unnest(array)"),
    ("cardinality", "cardinality(array)"),
    ("json_agg", "json_agg(expr)"),
    ("jsonb_agg", "jsonb_agg(expr)"),
    ("json_build_object", "json_build_object('key', value, …)"),
    ("jsonb_build_object", "jsonb_build_object('key', value, …)"),
    ("jsonb_object_agg", "jsonb_object_agg(key, value)"),
    (
        "jsonb_extract_path_text",
        "jsonb_extract_path_text(doc, 'a', 'b')",
    ),
    ("jsonb_array_elements", "jsonb_array_elements(doc)"),
    ("jsonb_set", "jsonb_set(doc, '{path}', value)"),
    ("jsonb_pretty", "jsonb_pretty(doc)"),
    ("to_jsonb", "to_jsonb(value)"),
    ("row_number", "row_number() OVER (…)"),
    ("rank", "rank() OVER (…)"),
    ("dense_rank", "dense_rank() OVER (…)"),
    ("lag", "lag(expr) OVER (…)"),
    ("lead", "lead(expr) OVER (…)"),
    ("first_value", "first_value(expr) OVER (…)"),
    ("round", "round(number, decimals)"),
    ("ceil", "ceil(number)"),
    ("floor", "floor(number)"),
    ("abs", "abs(number)"),
    ("random", "random() → 0..1"),
    ("gen_random_uuid", "gen_random_uuid() → uuid"),
    ("generate_series", "generate_series(start, stop, step)"),
    ("pg_size_pretty", "pg_size_pretty(bytes)"),
    ("pg_total_relation_size", "pg_total_relation_size('table')"),
    ("pg_get_viewdef", "pg_get_viewdef('view'::regclass)"),
    ("current_user", "current_user"),
    ("version", "version()"),
];

fn table_suggestion(r: &Relation) -> Suggestion {
    Suggestion {
        insert: quote_ident(&r.name),
        kind: match r.kind {
            RelKind::Table => SuggestionKind::Table,
            RelKind::View => SuggestionKind::View,
        },
        detail: r.schema.clone(),
    }
}

/// Tables the statement names (after FROM, JOIN, UPDATE, INTO), with their alias if they have one.
fn relations_in<'c>(
    catalog: &'c Catalog,
    text: &str,
    tokens: &[sql::Token],
) -> Vec<(Option<String>, &'c Relation)> {
    let words: Vec<(Kind, &str)> = tokens
        .iter()
        .filter(|t| !matches!(t.kind, Kind::Space | Kind::Comment))
        .map(|t| (t.kind, &text[t.range.clone()]))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let (kind, word) = words[i];
        i += 1;
        let opens = kind == Kind::Word
            && matches!(
                word.to_ascii_lowercase().as_str(),
                "from" | "join" | "update" | "into"
            );
        if !opens {
            continue;
        }
        // A list: FROM a x, b y
        while let Some(&(k, first)) = words.get(i) {
            if !matches!(k, Kind::Word | Kind::QuotedIdent) || sql::is_keyword(first) {
                break;
            }
            i += 1;
            let mut schema = None;
            let mut name = ident_value(first);
            if words.get(i).is_some_and(|w| w.0 == Kind::Dot)
                && let Some(&(k, second)) = words.get(i + 1)
                && matches!(k, Kind::Word | Kind::QuotedIdent)
            {
                schema = Some(name);
                name = ident_value(second);
                i += 2;
            }
            if words.get(i).is_some_and(|w| w.1.eq_ignore_ascii_case("as")) {
                i += 1;
            }
            let alias = match words.get(i) {
                Some(&(k, a))
                    if matches!(k, Kind::Word | Kind::QuotedIdent) && !sql::is_keyword(a) =>
                {
                    i += 1;
                    Some(ident_value(a))
                }
                _ => None,
            };
            if let Some(relation) = catalog.find(schema.as_deref(), &name) {
                out.push((alias.or(Some(name)), relation));
            }
            if words.get(i).is_some_and(|w| w.1 == ",") {
                i += 1;
            } else {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let rel = |schema: &str, name: &str, columns: &[&str]| Relation {
            schema: schema.into(),
            name: name.into(),
            kind: RelKind::Table,
            columns: columns.iter().map(|c| (*c).to_owned()).collect(),
        };
        Catalog {
            relations: vec![
                rel("public", "clientes", &["id", "nombre", "Email"]),
                rel("public", "pedidos", &["id", "cliente_id", "total"]),
                rel("ventas", "facturas", &["numero", "importe"]),
            ],
            schemas: vec!["public".into(), "ventas".into()],
            search_path: vec!["public".into()],
        }
    }

    fn names(text: &str, explicit: bool) -> Vec<String> {
        let cursor = text.find('|').unwrap();
        let text = text.replace('|', "");
        suggest(&catalog(), &text, cursor, explicit, 20)
            .map(|c| c.items.into_iter().map(|s| s.insert).collect())
            .unwrap_or_default()
    }

    #[test]
    fn columns_of_an_alias() {
        assert_eq!(
            names("select c.| from clientes c", false),
            ["id", "nombre", "\"Email\""]
        );
        assert_eq!(
            names(
                "select p.to| from pedidos as p join clientes c on true",
                false
            ),
            ["total"]
        );
        // The table's name works just like an alias.
        assert_eq!(
            names("select * from pedidos where pedidos.cl|", false),
            ["cliente_id"]
        );
    }

    #[test]
    fn tables_of_a_schema_and_after_from() {
        assert_eq!(names("select * from ventas.|", false), ["facturas"]);
        let after_from = names("select * from cl|", false);
        assert_eq!(after_from.first().map(String::as_str), Some("clientes"));
        // Tables outside the search_path are written with their schema.
        assert!(!names("select * from fa|", false).contains(&"facturas".to_owned()));
    }

    #[test]
    fn columns_and_keywords_by_prefix() {
        let got = names("select nom| from clientes", false);
        assert_eq!(got.first().map(String::as_str), Some("nombre"));
        assert_eq!(
            names("SEL|", false).first().map(String::as_str),
            Some("SELECT")
        );
        assert_eq!(
            names("sel|", false).first().map(String::as_str),
            Some("select")
        );
    }

    #[test]
    fn functions_by_prefix_but_not_after_from() {
        assert!(names("select str|", false).contains(&"string_agg()".to_owned()));
        assert!(names("select coa|", false).contains(&"coalesce()".to_owned()));
        assert!(
            !names("select * from co|", false)
                .iter()
                .any(|n| n.ends_with("()"))
        );
    }

    #[test]
    fn stays_quiet_where_it_would_bother() {
        assert!(names("select '|", false).is_empty());
        // A single letter (an alias) isn't enough; after a dot, it is.
        assert!(names("select * from clientes c|", false).is_empty());
        assert!(!names("select * from clientes c|", true).is_empty());
        // What was typed is already a name: Enter must be a line break.
        assert!(names("select * from pedidos order by id|", false).is_empty());
        assert!(names("select 1 -- cl|", false).is_empty());
        assert!(names("select |", false).is_empty());
        assert!(!names("select |", true).is_empty());
        // It's already typed in full.
        assert!(names("select * from clientes|", false).is_empty());
    }

    #[test]
    fn uses_the_statement_under_the_cursor() {
        assert_eq!(
            names("select * from pedidos;\nselect c.| from clientes c", false),
            ["id", "nombre", "\"Email\""]
        );
    }
}
