//! Filter of a table's data built without writing SQL: conditions on columns, joined with
//! `AND` or `OR`, and a quick search over the text columns.
//!
//! The operators offered depend on the column's type. Identifiers go through `quote_ident` and
//! values through `quote_literal`: nothing written in a value can change the statement. A
//! condition that is not complete (a comparison without a value) is left out.

use serde::{Deserialize, Serialize};
use thunderdb_core::search::{fold, marked};

use crate::edit::TableMeta;
use crate::sql::{quote_ident, quote_literal};

/// How a column is compared, from its type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypeClass {
    Text,
    Number,
    /// Dates, times and intervals: compared like numbers.
    Time,
    Bool,
    /// Anything else (json, arrays, uuid, geometry, enums…): compared as its text.
    Other,
}

/// Class of a type as `format_type` writes it: `character varying(20)`, `numeric(10,2)`,
/// `timestamp with time zone`, `integer[]`…
pub fn classify(type_name: &str) -> TypeClass {
    let name = type_name.trim().to_ascii_lowercase();
    if name.ends_with("[]") {
        return TypeClass::Other;
    }
    // Without the modifiers: `numeric(10,2)` → `numeric`, `time(3) with time zone` → `time with time zone`.
    let base: String = {
        let mut out = String::with_capacity(name.len());
        let mut depth = 0usize;
        for c in name.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                c if depth == 0 => out.push(c),
                _ => {}
            }
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    match base.as_str() {
        "text" | "character varying" | "varchar" | "character" | "char" | "bpchar" | "name"
        | "\"char\"" | "citext" => TypeClass::Text,
        "smallint" | "integer" | "bigint" | "int2" | "int4" | "int8" | "numeric" | "decimal"
        | "real" | "double precision" | "float4" | "float8" | "money" | "oid" => TypeClass::Number,
        "date"
        | "timestamp"
        | "timestamp without time zone"
        | "timestamp with time zone"
        | "timestamptz"
        | "time"
        | "time without time zone"
        | "time with time zone"
        | "timetz"
        | "interval" => TypeClass::Time,
        "boolean" | "bool" => TypeClass::Bool,
        _ if base.starts_with("interval") => TypeClass::Time,
        _ => TypeClass::Other,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    #[default]
    Equals,
    NotEquals,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Between,
    IsTrue,
    IsFalse,
    IsNull,
    IsNotNull,
    /// Values separated by commas.
    InList,
}

const TEXT_OPS: &[Op] = &[
    Op::Contains,
    Op::Equals,
    Op::NotEquals,
    Op::NotContains,
    Op::StartsWith,
    Op::EndsWith,
    Op::InList,
    Op::IsNull,
    Op::IsNotNull,
];

const ORDERED_OPS: &[Op] = &[
    Op::Equals,
    Op::NotEquals,
    Op::Greater,
    Op::GreaterOrEqual,
    Op::Less,
    Op::LessOrEqual,
    Op::Between,
    Op::InList,
    Op::IsNull,
    Op::IsNotNull,
];

const BOOL_OPS: &[Op] = &[
    Op::IsTrue,
    Op::IsFalse,
    Op::NotEquals,
    Op::IsNull,
    Op::IsNotNull,
];

impl Op {
    /// The operators that make sense for a class, the usual one first.
    pub fn for_class(class: TypeClass) -> &'static [Op] {
        match class {
            TypeClass::Text | TypeClass::Other => TEXT_OPS,
            TypeClass::Number | TypeClass::Time => ORDERED_OPS,
            TypeClass::Bool => BOOL_OPS,
        }
    }

    /// How many values it needs: none, one or two (`Between`).
    pub fn values(self) -> usize {
        match self {
            Op::IsTrue | Op::IsFalse | Op::IsNull | Op::IsNotNull => 0,
            Op::Between => 2,
            _ => 1,
        }
    }
}

/// `column op value`. The column goes by name, so a saved filter still means the same if the
/// table's columns change order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub column: String,
    pub op: Op,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
    /// Upper end of `Between`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value2: String,
}

impl Condition {
    /// A new condition on a column, with its class's usual operator.
    pub fn new(meta: &TableMeta, column: usize) -> Self {
        let name = meta
            .columns
            .get(column)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        Self {
            op: Op::for_class(column_class(meta, &name))[0],
            column: name,
            ..Self::default()
        }
    }

    /// The condition that keeps the rows with this value in a column (or, with `exclude`,
    /// the ones without it). `value` is the cell as it was read; `None` is NULL.
    pub fn matching(
        meta: &TableMeta,
        column: usize,
        value: Option<&str>,
        exclude: bool,
    ) -> Option<Self> {
        let name = meta.columns.get(column)?.name.clone();
        let class = column_class(meta, &name);
        let (op, value) = match (value, exclude) {
            (None, false) => (Op::IsNull, ""),
            (None, true) => (Op::IsNotNull, ""),
            (Some("t"), false) if class == TypeClass::Bool => (Op::IsTrue, ""),
            (Some("f"), false) if class == TypeClass::Bool => (Op::IsFalse, ""),
            (Some(value), false) => (Op::Equals, value),
            (Some(value), true) => (Op::NotEquals, value),
        };
        Some(Self {
            column: name,
            op,
            value: value.to_owned(),
            value2: String::new(),
        })
    }

    /// Whether the condition is complete enough to filter.
    pub fn is_complete(&self, meta: &TableMeta) -> bool {
        self.sql(meta).is_some()
    }

    /// The condition in SQL, or `None` if it's not complete or the column no longer exists.
    pub fn sql(&self, meta: &TableMeta) -> Option<String> {
        let column = meta.columns.iter().find(|c| c.name == self.column)?;
        let class = classify(&column.type_name);
        let name = quote_ident(&column.name);
        // Types without useful comparisons are compared by their text.
        let expr = if class == TypeClass::Other {
            format!("{name}::text")
        } else {
            name
        };
        let text = matches!(class, TypeClass::Text | TypeClass::Other);
        // Text accepts the empty value; other types need something to compare with.
        let value = |v: &str| (text || !v.trim().is_empty()).then(|| quote_literal(v));
        let pattern = |prefix: &str, suffix: &str| {
            (!self.value.is_empty())
                .then(|| quote_literal(&format!("{prefix}{}{suffix}", like_escape(&self.value))))
        };
        Some(match self.op {
            Op::Equals => format!("{expr} = {}", value(&self.value)?),
            // NULL is also "not equal": that's what someone who doesn't know SQL expects.
            Op::NotEquals => format!("{expr} IS DISTINCT FROM {}", value(&self.value)?),
            Op::Contains => format!("{expr} ILIKE {}", pattern("%", "%")?),
            Op::NotContains => {
                format!(
                    "({expr} NOT ILIKE {} OR {expr} IS NULL)",
                    pattern("%", "%")?
                )
            }
            Op::StartsWith => format!("{expr} ILIKE {}", pattern("", "%")?),
            Op::EndsWith => format!("{expr} ILIKE {}", pattern("%", "")?),
            Op::Greater => format!("{expr} > {}", value(&self.value)?),
            Op::GreaterOrEqual => format!("{expr} >= {}", value(&self.value)?),
            Op::Less => format!("{expr} < {}", value(&self.value)?),
            Op::LessOrEqual => format!("{expr} <= {}", value(&self.value)?),
            Op::Between => format!(
                "{expr} BETWEEN {} AND {}",
                value(&self.value)?,
                value(&self.value2)?
            ),
            Op::IsTrue => format!("{expr} IS TRUE"),
            Op::IsFalse => format!("{expr} IS FALSE"),
            Op::IsNull => format!("{expr} IS NULL"),
            Op::IsNotNull => format!("{expr} IS NOT NULL"),
            Op::InList => {
                let items: Vec<String> = split_list(&self.value)
                    .into_iter()
                    .map(quote_literal)
                    .collect();
                if items.is_empty() {
                    return None;
                }
                format!("{expr} IN ({})", items.join(", "))
            }
        })
    }
}

/// The values of "is in the list": separated by commas, without spaces around, the empty ones left out.
pub fn split_list(text: &str) -> Vec<&str> {
    text.split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .collect()
}

/// Escapes `%`, `_` and the escape itself (`\`, `LIKE`'s default) so they match themselves.
pub fn like_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 4);
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Class of a column by its name; `Other` if it no longer exists.
pub fn column_class(meta: &TableMeta, column: &str) -> TypeClass {
    meta.columns
        .iter()
        .find(|c| c.name == column)
        .map_or(TypeClass::Other, |c| classify(&c.type_name))
}

/// Conditions joined with `AND` (all) or `OR` (any).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    /// Any condition is enough (`OR`); otherwise all of them must hold (`AND`).
    #[serde(default)]
    pub any: bool,
    #[serde(default)]
    pub conditions: Vec<Condition>,
}

impl Filter {
    /// The `WHERE` without the word, or empty if no condition is complete.
    pub fn sql(&self, meta: &TableMeta) -> String {
        let parts: Vec<String> = self.conditions.iter().filter_map(|c| c.sql(meta)).collect();
        let joiner = if self.any { " OR " } else { " AND " };
        parts.join(joiner)
    }

    /// Conditions that are left out because they are not complete.
    pub fn incomplete(&self, meta: &TableMeta) -> usize {
        self.conditions
            .iter()
            .filter(|c| !c.is_complete(meta))
            .count()
    }
}

/// Positions of the columns the quick search looks in: the text ones.
pub fn search_columns(meta: &TableMeta) -> Vec<usize> {
    meta.columns
        .iter()
        .enumerate()
        .filter(|(_, c)| classify(&c.type_name) == TypeClass::Text)
        .map(|(i, _)| i)
        .collect()
}

/// A regular expression that matches the text with any capitals and accents. The letters with
/// accents go as escapes: a database whose encoding lacks one would refuse the whole query.
fn any_accent(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let folded = fold(c.encode_utf8(&mut [0; 4]));
        let plain = folded.chars().next().unwrap_or(c);
        let set: String = marked(plain)
            .filter(|c| *c <= '\u{ff}')
            .map(|c| format!("\\u{:04x}", u32::from(c)))
            .collect();
        if set.is_empty() {
            if r"\^$.|?*+()[]{}".contains(c) {
                out.push('\\');
            }
            out.push(c);
        } else if c.is_ascii() {
            out.push_str(&format!("[{plain}{set}]"));
        } else {
            // As written too: without an encoding (`SQL_ASCII`) it is not a single letter.
            out.push_str(&format!("(?:[{plain}{set}]|{c})"));
        }
    }
    out
}

/// Quick search: some text column contains the text, without caring about case or accents. Empty if
/// there's nothing to search or no text column.
pub fn search_sql(meta: &TableMeta, text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        return String::new();
    }
    let pattern = quote_literal(&any_accent(text));
    let parts: Vec<String> = search_columns(meta)
        .into_iter()
        .map(|c| format!("{} ~* {pattern}", quote_ident(&meta.columns[c].name)))
        .collect();
    match parts.len() {
        0 => String::new(),
        1 => parts.into_iter().collect(),
        _ => format!("({})", parts.join(" OR ")),
    }
}

/// Several conditions that must all hold. Each goes in brackets, so an `OR` inside one
/// doesn't spill over to the others; the empty ones are left out.
pub fn all_of(parts: &[&str]) -> String {
    let parts: Vec<&str> = parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    match parts.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        _ => parts
            .iter()
            .map(|p| format!("({p})"))
            .collect::<Vec<_>>()
            .join(" AND "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::MetaColumn;

    fn meta() -> TableMeta {
        let column = |name: &str, type_name: &str| MetaColumn {
            name: name.into(),
            type_name: type_name.into(),
            nullable: true,
            ..MetaColumn::default()
        };
        TableMeta {
            schema: "public".into(),
            name: "clientes".into(),
            columns: vec![
                column("id", "integer"),
                column("Nombre Completo", "character varying(80)"),
                column("nota", "text"),
                column("alta", "timestamp with time zone"),
                column("activo", "boolean"),
                column("datos", "jsonb"),
                column("saldo", "numeric(10,2)"),
                column("etiquetas", "text[]"),
                column("order", "text"),
            ],
            primary_key: vec![0],
            editable: true,
            estimate: 0,
        }
    }

    fn sql(column: &str, op: Op, value: &str) -> Option<String> {
        Condition {
            column: column.into(),
            op,
            value: value.into(),
            value2: String::new(),
        }
        .sql(&meta())
    }

    fn one(column: &str, op: Op, value: &str) -> String {
        sql(column, op, value).unwrap()
    }

    #[test]
    fn types_are_classified() {
        assert_eq!(classify("text"), TypeClass::Text);
        assert_eq!(classify("character varying(20)"), TypeClass::Text);
        assert_eq!(classify("character(3)"), TypeClass::Text);
        assert_eq!(classify("citext"), TypeClass::Text);
        assert_eq!(classify("integer"), TypeClass::Number);
        assert_eq!(classify("numeric(10,2)"), TypeClass::Number);
        assert_eq!(classify("double precision"), TypeClass::Number);
        assert_eq!(classify("date"), TypeClass::Time);
        assert_eq!(classify("timestamp(3) without time zone"), TypeClass::Time);
        assert_eq!(classify("time with time zone"), TypeClass::Time);
        assert_eq!(classify("interval day to second"), TypeClass::Time);
        assert_eq!(classify("boolean"), TypeClass::Bool);
        assert_eq!(classify("jsonb"), TypeClass::Other);
        assert_eq!(classify("integer[]"), TypeClass::Other);
        assert_eq!(classify("uuid"), TypeClass::Other);
        assert_eq!(classify("geometry(Point,4326)"), TypeClass::Other);
        assert_eq!(classify("\"Estado\""), TypeClass::Other);
    }

    #[test]
    fn operators_depend_on_the_type() {
        assert!(Op::for_class(TypeClass::Text).contains(&Op::Contains));
        assert!(!Op::for_class(TypeClass::Text).contains(&Op::Greater));
        assert!(Op::for_class(TypeClass::Number).contains(&Op::Between));
        assert!(!Op::for_class(TypeClass::Number).contains(&Op::Contains));
        assert_eq!(Op::for_class(TypeClass::Bool)[0], Op::IsTrue);
        for class in [
            TypeClass::Text,
            TypeClass::Number,
            TypeClass::Time,
            TypeClass::Bool,
            TypeClass::Other,
        ] {
            let ops = Op::for_class(class);
            assert!(ops.contains(&Op::IsNull) && ops.contains(&Op::IsNotNull));
        }
        let m = meta();
        assert_eq!(Condition::new(&m, 2).op, Op::Contains);
        assert_eq!(Condition::new(&m, 0).op, Op::Equals);
        assert_eq!(Condition::new(&m, 4).op, Op::IsTrue);
    }

    #[test]
    fn text_operators() {
        assert_eq!(one("nota", Op::Equals, "Ana"), "nota = 'Ana'");
        assert_eq!(
            one("nota", Op::NotEquals, "Ana"),
            "nota IS DISTINCT FROM 'Ana'"
        );
        assert_eq!(one("nota", Op::Contains, "an"), "nota ILIKE '%an%'");
        assert_eq!(
            one("nota", Op::NotContains, "an"),
            "(nota NOT ILIKE '%an%' OR nota IS NULL)"
        );
        assert_eq!(one("nota", Op::StartsWith, "an"), "nota ILIKE 'an%'");
        assert_eq!(one("nota", Op::EndsWith, "an"), "nota ILIKE '%an'");
        assert_eq!(
            one("nota", Op::InList, " a, b ,, c "),
            "nota IN ('a', 'b', 'c')"
        );
        assert_eq!(one("nota", Op::IsNull, "ignored"), "nota IS NULL");
        assert_eq!(one("nota", Op::IsNotNull, ""), "nota IS NOT NULL");
    }

    #[test]
    fn ordered_operators() {
        assert_eq!(one("id", Op::Equals, "7"), "id = '7'");
        assert_eq!(one("id", Op::NotEquals, "7"), "id IS DISTINCT FROM '7'");
        assert_eq!(one("id", Op::Greater, "7"), "id > '7'");
        assert_eq!(one("id", Op::GreaterOrEqual, "7"), "id >= '7'");
        assert_eq!(one("id", Op::Less, "7"), "id < '7'");
        assert_eq!(one("id", Op::LessOrEqual, "7"), "id <= '7'");
        assert_eq!(one("id", Op::InList, "1,2"), "id IN ('1', '2')");
        let between = Condition {
            column: "alta".into(),
            op: Op::Between,
            value: "2024-01-01".into(),
            value2: "2024-12-31 23:59".into(),
        };
        assert_eq!(
            between.sql(&meta()).unwrap(),
            "alta BETWEEN '2024-01-01' AND '2024-12-31 23:59'"
        );
        assert_eq!(one("saldo", Op::Less, "0.5"), "saldo < '0.5'");
    }

    #[test]
    fn booleans() {
        assert_eq!(one("activo", Op::IsTrue, ""), "activo IS TRUE");
        assert_eq!(one("activo", Op::IsFalse, ""), "activo IS FALSE");
        assert_eq!(
            one("activo", Op::NotEquals, "true"),
            "activo IS DISTINCT FROM 'true'"
        );
    }

    #[test]
    fn other_types_are_compared_as_text() {
        assert_eq!(
            one("datos", Op::Contains, "\"a\""),
            "datos::text ILIKE '%\"a\"%'"
        );
        assert_eq!(
            one("etiquetas", Op::Equals, "{a,b}"),
            "etiquetas::text = '{a,b}'"
        );
    }

    #[test]
    fn values_cannot_escape_their_quotes() {
        assert_eq!(
            one("nota", Op::Equals, "x'; drop table t; --"),
            "nota = 'x''; drop table t; --'"
        );
        assert_eq!(one("nota", Op::Equals, r"a\b"), r"nota = E'a\\b'");
        assert_eq!(one("nota", Op::InList, "o'neil"), "nota IN ('o''neil')");
    }

    #[test]
    fn like_wildcards_match_themselves() {
        assert_eq!(one("nota", Op::Contains, "50%"), r"nota ILIKE E'%50\\%%'");
        assert_eq!(one("nota", Op::StartsWith, "a_b"), r"nota ILIKE E'a\\_b%'");
        assert_eq!(one("nota", Op::EndsWith, r"c:\"), r"nota ILIKE E'%c:\\\\'");
        assert_eq!(like_escape(r"%_\x"), r"\%\_\\x");
    }

    #[test]
    fn names_are_quoted() {
        assert_eq!(
            one("Nombre Completo", Op::Equals, "Ana"),
            "\"Nombre Completo\" = 'Ana'"
        );
        assert_eq!(one("order", Op::IsNull, ""), "\"order\" IS NULL");
    }

    #[test]
    fn incomplete_conditions_are_left_out() {
        // Text may be compared with the empty string, but nothing contains "nothing".
        assert_eq!(one("nota", Op::Equals, ""), "nota = ''");
        assert_eq!(sql("nota", Op::Contains, ""), None);
        assert_eq!(sql("nota", Op::InList, " , "), None);
        assert_eq!(sql("id", Op::Equals, " "), None);
        assert_eq!(sql("id", Op::Between, "1"), None);
        assert_eq!(sql("missing", Op::IsNull, ""), None);
        let filter = Filter {
            any: false,
            conditions: vec![
                Condition {
                    column: "id".into(),
                    op: Op::Greater,
                    value: String::new(),
                    value2: String::new(),
                },
                Condition {
                    column: "nota".into(),
                    op: Op::IsNull,
                    ..Condition::default()
                },
            ],
        };
        assert_eq!(filter.sql(&meta()), "nota IS NULL");
        assert_eq!(filter.incomplete(&meta()), 1);
        assert_eq!(Filter::default().sql(&meta()), "");
    }

    #[test]
    fn all_or_any() {
        let conditions = vec![
            Condition {
                column: "id".into(),
                op: Op::Greater,
                value: "1".into(),
                value2: String::new(),
            },
            Condition {
                column: "nota".into(),
                op: Op::NotContains,
                value: "x".into(),
                value2: String::new(),
            },
        ];
        let all = Filter {
            any: false,
            conditions: conditions.clone(),
        };
        assert_eq!(
            all.sql(&meta()),
            "id > '1' AND (nota NOT ILIKE '%x%' OR nota IS NULL)"
        );
        let any = Filter {
            any: true,
            conditions,
        };
        assert_eq!(
            any.sql(&meta()),
            "id > '1' OR (nota NOT ILIKE '%x%' OR nota IS NULL)"
        );
        assert_eq!(
            all_of(&[&any.sql(&meta()), "", "nota ILIKE '%a%'"]),
            "(id > '1' OR (nota NOT ILIKE '%x%' OR nota IS NULL)) AND (nota ILIKE '%a%')"
        );
        assert_eq!(all_of(&["a = 1", " "]), "a = 1");
        assert_eq!(all_of(&[]), "");
    }

    #[test]
    fn from_a_cell() {
        let m = meta();
        let c = |column, value, exclude| Condition::matching(&m, column, value, exclude).unwrap();
        assert_eq!(c(2, Some("Ana"), false).sql(&m).unwrap(), "nota = 'Ana'");
        assert_eq!(
            c(2, Some("Ana"), true).sql(&m).unwrap(),
            "nota IS DISTINCT FROM 'Ana'"
        );
        assert_eq!(c(2, None, false).sql(&m).unwrap(), "nota IS NULL");
        assert_eq!(c(2, None, true).sql(&m).unwrap(), "nota IS NOT NULL");
        assert_eq!(c(4, Some("t"), false).sql(&m).unwrap(), "activo IS TRUE");
        assert_eq!(c(4, Some("f"), false).sql(&m).unwrap(), "activo IS FALSE");
        assert_eq!(
            c(4, Some("t"), true).sql(&m).unwrap(),
            "activo IS DISTINCT FROM 't'"
        );
        assert_eq!(
            c(5, Some("{\"a\": 1}"), false).sql(&m).unwrap(),
            "datos::text = '{\"a\": 1}'"
        );
        // An empty string is a value, not NULL.
        assert_eq!(c(2, Some(""), false).sql(&m).unwrap(), "nota = ''");
        assert!(Condition::matching(&m, 99, None, false).is_none());
    }

    #[test]
    fn quick_search() {
        let m = meta();
        assert_eq!(search_columns(&m), vec![1, 2, 8]);
        assert_eq!(
            search_sql(&m, " 50%_ "),
            r#"("Nombre Completo" ~* '50%_' OR nota ~* '50%_' OR "order" ~* '50%_')"#
        );
        assert_eq!(any_accent("y.b"), r"[y\u00fd\u00dd\u00ff]\.b");
        assert_eq!(any_accent("Ý"), r"(?:[y\u00fd\u00dd\u00ff]|Ý)");
        assert_eq!(search_sql(&m, "  "), "");
        let numbers = TableMeta {
            columns: vec![m.columns[0].clone()],
            ..m.clone()
        };
        assert_eq!(search_sql(&numbers, "x"), "");
    }

    #[test]
    fn saved_and_read_back() {
        let filter = Filter {
            any: true,
            conditions: vec![Condition {
                column: "id".into(),
                op: Op::GreaterOrEqual,
                value: "3".into(),
                value2: String::new(),
            }],
        };
        let text = serde_json::to_string(&filter).unwrap();
        assert_eq!(
            text,
            r#"{"any":true,"conditions":[{"column":"id","op":"greater_or_equal","value":"3"}]}"#
        );
        assert_eq!(serde_json::from_str::<Filter>(&text).unwrap(), filter);
        assert_eq!(
            serde_json::from_str::<Filter>("{}").unwrap(),
            Filter::default()
        );
    }
}
