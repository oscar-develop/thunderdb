//! Filters built without writing a query: conditions `[field] [operator] [value]` joined with
//! `$and` or `$or`, turned into the `find` filter the user would have typed.

use std::collections::HashMap;

use mongodb::bson::{Bson, DateTime, Document, doc, oid::ObjectId};
use serde::{Deserialize, Serialize};

/// What a field holds, which decides the operators offered and how the value is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Text,
    Number,
    Date,
    Bool,
    /// `ObjectId`.
    Id,
    /// Documents, mixed or rare types: the value is written as JSON.
    #[default]
    Other,
}

impl Class {
    /// A value's class. Arrays aren't classified: their elements are.
    pub fn of(value: &Bson) -> Option<Class> {
        Some(match value {
            Bson::String(_) => Class::Text,
            Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
                Class::Number
            }
            Bson::DateTime(_) => Class::Date,
            Bson::Boolean(_) => Class::Bool,
            Bson::ObjectId(_) => Class::Id,
            Bson::Null | Bson::Undefined | Bson::Array(_) => return None,
            _ => Class::Other,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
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
    InList,
    IsNull,
    Exists,
    NotExists,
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
    Op::Exists,
    Op::NotExists,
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
    Op::Exists,
    Op::NotExists,
];
const BOOL_OPS: &[Op] = &[
    Op::IsTrue,
    Op::IsFalse,
    Op::NotEquals,
    Op::IsNull,
    Op::Exists,
    Op::NotExists,
];
const ID_OPS: &[Op] = &[
    Op::Equals,
    Op::NotEquals,
    Op::InList,
    Op::Exists,
    Op::NotExists,
];
const OTHER_OPS: &[Op] = &[
    Op::Equals,
    Op::NotEquals,
    Op::IsNull,
    Op::Exists,
    Op::NotExists,
];

impl Op {
    /// The operators that make sense for a class, the most useful first.
    pub fn for_class(class: Class) -> &'static [Op] {
        match class {
            Class::Text => TEXT_OPS,
            Class::Number | Class::Date => ORDERED_OPS,
            Class::Bool => BOOL_OPS,
            Class::Id => ID_OPS,
            Class::Other => OTHER_OPS,
        }
    }

    /// How many values it takes.
    pub fn values(self) -> usize {
        match self {
            Op::IsTrue | Op::IsFalse | Op::IsNull | Op::Exists | Op::NotExists => 0,
            Op::Between => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    /// Dotted path, as in a filter: `address.city`.
    pub field: String,
    pub class: Class,
    pub op: Op,
    pub value: String,
    #[serde(default)]
    pub value2: String,
}

/// Why a condition can't be turned into a filter yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    NoField,
    /// The value is missing or isn't of the field's class.
    BadValue,
}

impl Condition {
    pub fn new(field: &str, class: Class) -> Self {
        Self {
            field: field.to_owned(),
            class,
            op: Op::for_class(class)[0],
            ..Self::default()
        }
    }

    /// The condition of "filter by this value" (or "exclude it") on a cell. `None` is a field
    /// the document doesn't have.
    pub fn matching(field: &str, value: Option<&Bson>, exclude: bool) -> Self {
        let condition = |class: Class, op: Op, value: String| Self {
            field: field.to_owned(),
            class,
            op,
            value,
            value2: String::new(),
        };
        let equals = if exclude { Op::NotEquals } else { Op::Equals };
        match value {
            None => condition(
                Class::Other,
                if exclude { Op::Exists } else { Op::NotExists },
                String::new(),
            ),
            Some(Bson::Null) if exclude => condition(Class::Other, Op::NotEquals, "null".into()),
            Some(Bson::Null) => condition(Class::Other, Op::IsNull, String::new()),
            // Excluding `true` keeps the documents without the field, as excluding any value does.
            Some(Bson::Boolean(b)) if exclude => {
                condition(Class::Bool, Op::NotEquals, b.to_string())
            }
            Some(Bson::Boolean(b)) => condition(
                Class::Bool,
                if *b { Op::IsTrue } else { Op::IsFalse },
                String::new(),
            ),
            Some(Bson::String(s)) => condition(Class::Text, equals, s.clone()),
            Some(Bson::Int32(n)) => condition(Class::Number, equals, n.to_string()),
            Some(Bson::Int64(n)) => condition(Class::Number, equals, n.to_string()),
            Some(Bson::Double(n)) if n.is_finite() => {
                condition(Class::Number, equals, n.to_string())
            }
            Some(Bson::DateTime(d)) => match d.try_to_rfc3339_string() {
                Ok(text) => condition(Class::Date, equals, text),
                Err(_) => condition(Class::Other, equals, json(&Bson::DateTime(*d))),
            },
            Some(Bson::ObjectId(id)) => condition(Class::Id, equals, id.to_hex()),
            // Decimals, documents, arrays and the rest: exactly that value, as JSON.
            Some(other) => condition(Class::Other, equals, json(other)),
        }
    }

    pub fn is_complete(&self) -> bool {
        self.query().is_ok()
    }

    /// The condition as a filter: `{ "edad": { "$gt": 30 } }`.
    pub fn query(&self) -> Result<Document, Problem> {
        let field = self.field.trim();
        if field.is_empty() {
            return Err(Problem::NoField);
        }
        let value = |text: &str| read(self.class, text).ok_or(Problem::BadValue);
        let pattern = |text: String| doc! { "$regex": text, "$options": "i" };
        let text = || match self.class {
            // Containing nothing says nothing. Otherwise the text is taken as it is, spaces
            // included: they may matter.
            Class::Text if !self.value.is_empty() => Ok(self.value.clone()),
            _ => Err(Problem::BadValue),
        };
        let condition: Bson = match self.op {
            Op::Equals => match (self.class, value(&self.value)?) {
                // A day on its own is the whole day.
                (Class::Date, Bson::DateTime(start)) if is_day(&self.value) => {
                    doc! { "$gte": start, "$lt": next_day(start) }.into()
                }
                (_, value) => value,
            },
            Op::NotEquals => match (self.class, value(&self.value)?) {
                (Class::Date, Bson::DateTime(start)) if is_day(&self.value) => doc! {
                    "$not": { "$gte": start, "$lt": next_day(start) }
                }
                .into(),
                (_, value) => doc! { "$ne": value }.into(),
            },
            Op::Contains => pattern(escape_regex(&text()?)).into(),
            Op::NotContains => doc! { "$not": pattern(escape_regex(&text()?)) }.into(),
            Op::StartsWith => pattern(format!("^{}", escape_regex(&text()?))).into(),
            Op::EndsWith => pattern(format!("{}$", escape_regex(&text()?))).into(),
            Op::Greater | Op::GreaterOrEqual | Op::Less | Op::LessOrEqual => {
                let mut bound = value(&self.value)?;
                // With a day on its own, "after the 1st" starts on the 2nd, and "until the 1st"
                // takes all of it.
                let whole_day = self.class == Class::Date && is_day(&self.value);
                let (key, next) = match self.op {
                    Op::Greater if whole_day => ("$gte", true),
                    Op::Greater => ("$gt", false),
                    Op::GreaterOrEqual => ("$gte", false),
                    Op::Less => ("$lt", false),
                    Op::LessOrEqual if whole_day => ("$lt", true),
                    _ => ("$lte", false),
                };
                if let (true, Bson::DateTime(d)) = (next, &bound) {
                    bound = Bson::DateTime(next_day(*d));
                }
                doc! { key: bound }.into()
            }
            Op::Between => {
                let low = value(&self.value)?;
                let mut high = value(&self.value2)?;
                if let (Class::Date, Bson::DateTime(d)) = (self.class, &high)
                    && is_day(&self.value2)
                {
                    high = Bson::DateTime(next_day(*d));
                    doc! { "$gte": low, "$lt": high }.into()
                } else {
                    doc! { "$gte": low, "$lte": high }.into()
                }
            }
            Op::IsTrue => true.into(),
            Op::IsFalse => false.into(),
            Op::InList => {
                let items = split_list(&self.value);
                if items.is_empty() {
                    return Err(Problem::BadValue);
                }
                let values = items
                    .iter()
                    .map(|item| value(item))
                    .collect::<Result<Vec<_>, _>>()?;
                doc! { "$in": values }.into()
            }
            // Only `null`: `{ field: null }` would also take the documents without the field.
            Op::IsNull => doc! { "$type": "null" }.into(),
            Op::Exists => doc! { "$exists": true }.into(),
            Op::NotExists => doc! { "$exists": false }.into(),
        };
        Ok(doc! { field: condition })
    }
}

/// The conditions, all of them or any of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Filter {
    pub any: bool,
    pub conditions: Vec<Condition>,
}

impl Filter {
    /// The `find` filter. The conditions that aren't complete are left out, as the
    /// interface says.
    pub fn query(&self) -> Document {
        let mut parts: Vec<Document> = self
            .conditions
            .iter()
            .filter_map(|c| c.query().ok())
            .collect();
        match parts.len() {
            0 => Document::new(),
            1 => parts.remove(0),
            _ if self.any => doc! { "$or": parts },
            _ => doc! { "$and": parts },
        }
    }

    /// The filter as the user would write it, or empty without conditions.
    pub fn text(&self) -> String {
        let query = self.query();
        if query.is_empty() {
            String::new()
        } else {
            to_text(&query)
        }
    }
}

/// A value typed for a class. `None` if it isn't one.
fn read(class: Class, text: &str) -> Option<Bson> {
    let trimmed = text.trim();
    match class {
        Class::Text => Some(Bson::String(text.to_owned())),
        Class::Number => {
            if let Ok(n) = trimmed.parse::<i64>() {
                return Some(match i32::try_from(n) {
                    Ok(small) => Bson::Int32(small),
                    Err(_) => Bson::Int64(n),
                });
            }
            let n = trimmed.replace(',', ".").parse::<f64>().ok()?;
            n.is_finite().then_some(Bson::Double(n))
        }
        Class::Date => date(trimmed).map(Bson::DateTime),
        Class::Bool => match trimmed.to_lowercase().as_str() {
            "true" | "t" | "1" => Some(Bson::Boolean(true)),
            "false" | "f" | "0" => Some(Bson::Boolean(false)),
            _ => None,
        },
        Class::Id => ObjectId::parse_str(
            trimmed
                .trim_start_matches("ObjectId(")
                .trim_end_matches(')')
                .trim_matches('"'),
        )
        .ok()
        .map(Bson::ObjectId),
        Class::Other => {
            if trimmed.is_empty() {
                return None;
            }
            // JSON (with Extended JSON), and otherwise the text as it is.
            let parsed = serde_json::from_str::<serde_json::Value>(trimmed)
                .ok()
                .and_then(|json| Bson::try_from(json).ok());
            Some(parsed.unwrap_or_else(|| Bson::String(text.to_owned())))
        }
    }
}

/// `2024-05-01`, `2024-05-01 10:30`, `2024-05-01T10:30:00Z`… Without a zone it is UTC, as the
/// cells show them.
fn date(text: &str) -> Option<DateTime> {
    let text = text.replacen(' ', "T", 1);
    let full = match text.len() {
        10 => format!("{text}T00:00:00Z"),
        16 => format!("{text}:00Z"),
        _ if has_zone(&text) => text,
        _ => format!("{text}Z"),
    };
    DateTime::parse_rfc3339_str(&full).ok()
}

fn has_zone(text: &str) -> bool {
    text.ends_with('Z') || text.ends_with('z') || {
        // An offset after the time: `+02:00` or `-05:00`.
        let tail = text.get(text.len().saturating_sub(6)..).unwrap_or("");
        tail.starts_with('+') || (tail.starts_with('-') && text.contains('T'))
    }
}

/// A day without a time: it means the whole day.
fn is_day(text: &str) -> bool {
    text.trim().len() == 10
}

fn next_day(day: DateTime) -> DateTime {
    DateTime::from_millis(day.timestamp_millis() + 86_400_000)
}

/// The value as relaxed Extended JSON.
fn json(value: &Bson) -> String {
    serde_json::to_string(&value.clone().into_relaxed_extjson()).unwrap_or_default()
}

/// A regular expression that matches the text exactly, with no special characters.
pub fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `a, b, "c, d"`: commas separate, and double quotes keep one together.
pub fn split_list(text: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut was_quoted = false;
    for c in text.chars() {
        match c {
            '"' => {
                // The spaces before an opening quote aren't part of the value.
                if !quoted && !was_quoted && current.trim().is_empty() {
                    current.clear();
                }
                quoted = !quoted;
                was_quoted = true;
            }
            ',' if !quoted => {
                let item = std::mem::take(&mut current);
                if was_quoted || !item.trim().is_empty() {
                    items.push(if was_quoted {
                        item
                    } else {
                        item.trim().to_owned()
                    });
                }
                was_quoted = false;
            }
            _ if !quoted && was_quoted => {}
            _ => current.push(c),
        }
    }
    if was_quoted || !current.trim().is_empty() {
        items.push(if was_quoted {
            current
        } else {
            current.trim().to_owned()
        });
    }
    items
}

/// A filter on one line, with spaces, as in the field's example: `{ "a": { "$gt": 1 } }`.
pub fn to_text(doc: &Document) -> String {
    fn write(value: &serde_json::Value, out: &mut String) {
        match value {
            serde_json::Value::Object(map) if map.is_empty() => out.push_str("{}"),
            serde_json::Value::Object(map) => {
                out.push_str("{ ");
                for (i, (key, value)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    out.push_str(&serde_json::Value::String(key.clone()).to_string());
                    out.push_str(": ");
                    write(value, out);
                }
                out.push_str(" }");
            }
            serde_json::Value::Array(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    write(item, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    write(
        &Bson::Document(doc.clone()).into_relaxed_extjson(),
        &mut out,
    );
    out
}

/// The class of each field path, from the values seen in some documents: the most frequent one,
/// without counting `null`. Fields with values of several kinds that are close are `Other`.
pub fn classes<'a>(docs: impl IntoIterator<Item = &'a Document>, paths: &[String]) -> Vec<Class> {
    let mut counts: Vec<HashMap<Class, usize>> = vec![HashMap::new(); paths.len()];
    for doc in docs {
        for (path, counts) in paths.iter().zip(&mut counts) {
            let mut values = Vec::new();
            lookup(doc, path, &mut values);
            for value in values {
                if let Some(class) = Class::of(value) {
                    *counts.entry(class).or_default() += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .map(|counts| {
            let total: usize = counts.values().sum();
            let best = counts
                .into_iter()
                .max_by_key(|(class, n)| (*n, *class as u8));
            match best {
                // Most of them, so the filter finds most of the documents.
                Some((class, n)) if n * 10 >= total * 8 => class,
                _ => Class::Other,
            }
        })
        .collect()
}

/// The values at a dotted path. Through arrays, as a filter goes: each element.
fn lookup<'a>(doc: &'a Document, path: &str, out: &mut Vec<&'a Bson>) {
    let (head, rest) = match path.split_once('.') {
        Some((head, rest)) => (head, Some(rest)),
        None => (path, None),
    };
    let Some(value) = doc.get(head) else {
        return;
    };
    fn walk<'a>(value: &'a Bson, rest: Option<&str>, out: &mut Vec<&'a Bson>) {
        match (value, rest) {
            (Bson::Array(items), _) => {
                for item in items.iter().take(50) {
                    if !matches!(item, Bson::Array(_)) {
                        walk(item, rest, out);
                    }
                }
            }
            (value, None) => out.push(value),
            (Bson::Document(sub), Some(rest)) => lookup(sub, rest, out),
            _ => {}
        }
    }
    walk(value, rest, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition(field: &str, class: Class, op: Op, value: &str) -> Condition {
        Condition {
            field: field.into(),
            class,
            op,
            value: value.into(),
            value2: String::new(),
        }
    }

    fn text(c: &Condition) -> String {
        to_text(&c.query().unwrap())
    }

    #[test]
    fn text_operators() {
        let c = |op, value| text(&condition("nombre", Class::Text, op, value));
        assert_eq!(c(Op::Equals, "Ana"), r#"{ "nombre": "Ana" }"#);
        assert_eq!(c(Op::NotEquals, "Ana"), r#"{ "nombre": { "$ne": "Ana" } }"#);
        assert_eq!(
            c(Op::Contains, "a.b"),
            r#"{ "nombre": { "$regex": "a\\.b", "$options": "i" } }"#
        );
        assert_eq!(
            c(Op::NotContains, "x"),
            r#"{ "nombre": { "$not": { "$regex": "x", "$options": "i" } } }"#
        );
        assert_eq!(
            c(Op::StartsWith, "(1)"),
            r#"{ "nombre": { "$regex": "^\\(1\\)", "$options": "i" } }"#
        );
        assert_eq!(
            c(Op::EndsWith, "$"),
            r#"{ "nombre": { "$regex": "\\$$", "$options": "i" } }"#
        );
        // Spaces are kept, and an empty text is a value too.
        assert_eq!(c(Op::Equals, " a "), r#"{ "nombre": " a " }"#);
        assert_eq!(c(Op::Equals, ""), r#"{ "nombre": "" }"#);
        for op in [
            Op::Contains,
            Op::NotContains,
            Op::StartsWith,
            Op::EndsWith,
            Op::InList,
        ] {
            assert!(
                !condition("nombre", Class::Text, op, "").is_complete(),
                "{op:?}"
            );
        }
        assert_eq!(
            c(Op::InList, r#"Ana, "Pérez, Juan", O'Neil"#),
            r#"{ "nombre": { "$in": ["Ana", "Pérez, Juan", "O'Neil"] } }"#
        );
        // Quotes and backslashes go into the JSON escaped.
        assert_eq!(c(Op::Equals, r#"a"b\c"#), r#"{ "nombre": "a\"b\\c" }"#);
    }

    #[test]
    fn regular_expressions_take_the_text_literally() {
        assert_eq!(escape_regex(r"a.b*c\d[e]"), r"a\.b\*c\\d\[e\]");
        assert_eq!(escape_regex("año ñ"), "año ñ");
    }

    #[test]
    fn number_operators() {
        let c = |op, value| text(&condition("edad", Class::Number, op, value));
        assert_eq!(c(Op::Equals, "30"), r#"{ "edad": 30 }"#);
        assert_eq!(c(Op::Greater, " 30 "), r#"{ "edad": { "$gt": 30 } }"#);
        assert_eq!(
            c(Op::GreaterOrEqual, "1.5"),
            r#"{ "edad": { "$gte": 1.5 } }"#
        );
        assert_eq!(c(Op::Less, "1,5"), r#"{ "edad": { "$lt": 1.5 } }"#);
        assert_eq!(c(Op::LessOrEqual, "-2"), r#"{ "edad": { "$lte": -2 } }"#);
        assert_eq!(c(Op::NotEquals, "0"), r#"{ "edad": { "$ne": 0 } }"#);
        assert_eq!(
            c(Op::InList, "1, 2,3"),
            r#"{ "edad": { "$in": [1, 2, 3] } }"#
        );
        let big = condition("n", Class::Number, Op::Equals, "5000000000");
        assert_eq!(
            big.query().unwrap().get("n"),
            Some(&Bson::Int64(5_000_000_000))
        );
        let mut between = condition("edad", Class::Number, Op::Between, "18");
        between.value2 = "65".into();
        assert_eq!(text(&between), r#"{ "edad": { "$gte": 18, "$lte": 65 } }"#);
        // What isn't a number can't be run.
        for bad in ["", "treinta", "1e999", "NaN"] {
            assert_eq!(
                condition("edad", Class::Number, Op::Equals, bad).query(),
                Err(Problem::BadValue),
                "{bad}"
            );
        }
        between.value2.clear();
        assert!(!between.is_complete());
    }

    #[test]
    fn dates_take_whole_days() {
        let c = |op, value| text(&condition("alta", Class::Date, op, value));
        assert_eq!(
            c(Op::Equals, "2024-05-01"),
            r#"{ "alta": { "$gte": { "$date": "2024-05-01T00:00:00Z" }, "$lt": { "$date": "2024-05-02T00:00:00Z" } } }"#
        );
        assert_eq!(
            c(Op::Greater, "2024-05-31"),
            r#"{ "alta": { "$gte": { "$date": "2024-06-01T00:00:00Z" } } }"#
        );
        assert_eq!(
            c(Op::LessOrEqual, "2024-12-31"),
            r#"{ "alta": { "$lt": { "$date": "2025-01-01T00:00:00Z" } } }"#
        );
        assert_eq!(
            c(Op::Less, "2024-05-01"),
            r#"{ "alta": { "$lt": { "$date": "2024-05-01T00:00:00Z" } } }"#
        );
        // With the time, the exact moment.
        assert_eq!(
            c(Op::Greater, "2024-05-01 10:30"),
            r#"{ "alta": { "$gt": { "$date": "2024-05-01T10:30:00Z" } } }"#
        );
        assert_eq!(
            c(Op::Equals, "2024-05-01T10:30:00.250Z"),
            r#"{ "alta": { "$date": "2024-05-01T10:30:00.25Z" } }"#
        );
        assert_eq!(
            c(Op::GreaterOrEqual, "2024-05-01T10:30:00+02:00"),
            r#"{ "alta": { "$gte": { "$date": "2024-05-01T08:30:00Z" } } }"#
        );
        let mut between = condition("alta", Class::Date, Op::Between, "2024-01-01");
        between.value2 = "2024-01-31".into();
        assert_eq!(
            text(&between),
            r#"{ "alta": { "$gte": { "$date": "2024-01-01T00:00:00Z" }, "$lt": { "$date": "2024-02-01T00:00:00Z" } } }"#
        );
        assert_eq!(
            c(Op::NotEquals, "2024-05-01"),
            r#"{ "alta": { "$not": { "$gte": { "$date": "2024-05-01T00:00:00Z" }, "$lt": { "$date": "2024-05-02T00:00:00Z" } } } }"#
        );
        for bad in ["ayer", "2024-13-01", "2024-02-30"] {
            assert!(
                !condition("alta", Class::Date, Op::Equals, bad).is_complete(),
                "{bad}"
            );
        }
    }

    #[test]
    fn booleans_ids_and_existence() {
        let c = |class, op, value| text(&condition("f", class, op, value));
        assert_eq!(c(Class::Bool, Op::IsTrue, ""), r#"{ "f": true }"#);
        assert_eq!(c(Class::Bool, Op::IsFalse, ""), r#"{ "f": false }"#);
        assert_eq!(
            c(Class::Id, Op::Equals, "65f1a2b3c4d5e6f708192a3b"),
            r#"{ "f": { "$oid": "65f1a2b3c4d5e6f708192a3b" } }"#
        );
        // As the cells show it, too.
        assert_eq!(
            c(
                Class::Id,
                Op::NotEquals,
                r#"ObjectId("65f1a2b3c4d5e6f708192a3b")"#
            ),
            r#"{ "f": { "$ne": { "$oid": "65f1a2b3c4d5e6f708192a3b" } } }"#
        );
        assert!(!condition("f", Class::Id, Op::Equals, "123").is_complete());
        assert_eq!(
            c(Class::Text, Op::IsNull, ""),
            r#"{ "f": { "$type": "null" } }"#
        );
        assert_eq!(
            c(Class::Other, Op::Exists, ""),
            r#"{ "f": { "$exists": true } }"#
        );
        assert_eq!(
            c(Class::Number, Op::NotExists, ""),
            r#"{ "f": { "$exists": false } }"#
        );
    }

    #[test]
    fn other_values_are_json() {
        let c = |value| text(&condition("d", Class::Other, Op::Equals, value));
        assert_eq!(c(r#"{"a": 1}"#), r#"{ "d": { "a": 1 } }"#);
        assert_eq!(c("[1, 2]"), r#"{ "d": [1, 2] }"#);
        assert_eq!(
            c(r#"{"$numberDecimal": "1.50"}"#),
            r#"{ "d": { "$numberDecimal": "1.50" } }"#
        );
        // Not JSON: the text.
        assert_eq!(c("hola"), r#"{ "d": "hola" }"#);
        assert!(!condition("d", Class::Other, Op::Equals, " ").is_complete());
    }

    #[test]
    fn nested_fields_and_missing_ones() {
        let c = condition("direccion.ciudad", Class::Text, Op::Equals, "Lleida");
        assert_eq!(text(&c), r#"{ "direccion.ciudad": "Lleida" }"#);
        assert_eq!(
            condition(" ", Class::Text, Op::Equals, "x").query(),
            Err(Problem::NoField)
        );
    }

    #[test]
    fn all_or_any() {
        let a = condition("a", Class::Number, Op::Equals, "1");
        let b = condition("b", Class::Text, Op::Equals, "x");
        let mut filter = Filter {
            any: false,
            conditions: vec![],
        };
        assert_eq!(filter.text(), "");
        filter.conditions.push(a.clone());
        assert_eq!(filter.text(), r#"{ "a": 1 }"#);
        filter.conditions.push(b);
        assert_eq!(filter.text(), r#"{ "$and": [{ "a": 1 }, { "b": "x" }] }"#);
        filter.any = true;
        assert_eq!(filter.text(), r#"{ "$or": [{ "a": 1 }, { "b": "x" }] }"#);
        // Two conditions on the same field don't overwrite each other.
        filter.any = false;
        filter.conditions[1] = condition("a", Class::Number, Op::Less, "5");
        assert_eq!(
            filter.text(),
            r#"{ "$and": [{ "a": 1 }, { "a": { "$lt": 5 } }] }"#
        );
        // An incomplete condition is left out.
        filter
            .conditions
            .push(condition("c", Class::Number, Op::Equals, "x"));
        assert_eq!(
            filter.text(),
            r#"{ "$and": [{ "a": 1 }, { "a": { "$lt": 5 } }] }"#
        );
    }

    #[test]
    fn the_filter_of_a_cell_finds_that_value() {
        let id = ObjectId::parse_str("65f1a2b3c4d5e6f708192a3b").unwrap();
        let date = DateTime::parse_rfc3339_str("2024-05-01T10:30:00.250Z").unwrap();
        let cases: Vec<(Option<Bson>, &str, &str)> = vec![
            (
                Some("Ana".into()),
                r#"{ "f": "Ana" }"#,
                r#"{ "f": { "$ne": "Ana" } }"#,
            ),
            (
                Some(Bson::Int32(3)),
                r#"{ "f": 3 }"#,
                r#"{ "f": { "$ne": 3 } }"#,
            ),
            (
                Some(Bson::Double(2.5)),
                r#"{ "f": 2.5 }"#,
                r#"{ "f": { "$ne": 2.5 } }"#,
            ),
            (
                Some(true.into()),
                r#"{ "f": true }"#,
                r#"{ "f": { "$ne": true } }"#,
            ),
            (
                Some(id.into()),
                r#"{ "f": { "$oid": "65f1a2b3c4d5e6f708192a3b" } }"#,
                r#"{ "f": { "$ne": { "$oid": "65f1a2b3c4d5e6f708192a3b" } } }"#,
            ),
            (
                Some(date.into()),
                r#"{ "f": { "$date": "2024-05-01T10:30:00.25Z" } }"#,
                r#"{ "f": { "$ne": { "$date": "2024-05-01T10:30:00.25Z" } } }"#,
            ),
            (
                Some(Bson::Null),
                r#"{ "f": { "$type": "null" } }"#,
                r#"{ "f": { "$ne": null } }"#,
            ),
            (
                None,
                r#"{ "f": { "$exists": false } }"#,
                r#"{ "f": { "$exists": true } }"#,
            ),
            (
                Some(doc! { "a": [1, "x"] }.into()),
                r#"{ "f": { "a": [1, "x"] } }"#,
                r#"{ "f": { "$ne": { "a": [1, "x"] } } }"#,
            ),
        ];
        for (value, filter, exclude) in cases {
            let matching = Condition::matching("f", value.as_ref(), false);
            assert_eq!(text(&matching), filter, "{value:?}");
            let excluding = Condition::matching("f", value.as_ref(), true);
            assert_eq!(text(&excluding), exclude, "{value:?}");
        }
        // Trailing spaces of a text are kept.
        let spaced = Condition::matching("f", Some(&"a ".into()), false);
        assert_eq!(text(&spaced), r#"{ "f": "a " }"#);
    }

    #[test]
    fn classes_come_from_the_documents() {
        let docs = [
            doc! { "n": 1, "s": "a", "d": { "c": "x" }, "t": ["a", "b"], "m": 1, "z": null },
            doc! { "n": 2.5, "s": "b", "d": { "c": "y" }, "t": [], "m": "uno", "z": null },
            doc! { "s": null, "o": ObjectId::new(), "b": true, "f": DateTime::now() },
        ];
        let paths: Vec<String> = ["n", "s", "d", "d.c", "t", "m", "z", "o", "b", "f", "x"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            classes(&docs, &paths),
            [
                Class::Number,
                Class::Text,
                Class::Other,
                Class::Text,
                Class::Text,
                Class::Other,
                Class::Other,
                Class::Id,
                Class::Bool,
                Class::Date,
                Class::Other,
            ]
        );
    }

    #[test]
    fn saved_filters_are_read_back() {
        let filter = Filter {
            any: true,
            conditions: vec![condition("a.b", Class::Date, Op::Between, "2024-01-01")],
        };
        let json = serde_json::to_string(&filter).unwrap();
        assert!(json.contains(r#""class":"date""#), "{json}");
        assert_eq!(serde_json::from_str::<Filter>(&json).unwrap(), filter);
    }
}
