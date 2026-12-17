//! Documents: JSON typed by the user (relaxed Extended JSON), the columns of a page and the
//! text of each cell.

use std::sync::Arc;
use std::time::Duration;

use mongodb::bson::{Bson, Document};
use thunderdb_core::{Text, UiError};

pub const BAD_JSON: Text = Text::new(
    "El JSON no es válido",
    "El JSON no és vàlid",
    "The JSON is not valid",
);
pub const NOT_A_DOCUMENT: Text = Text::new(
    "Tiene que ser un documento: { … }",
    "Ha de ser un document: { … }",
    "It must be a document: { … }",
);
pub const NOT_A_PIPELINE: Text = Text::new(
    "Tiene que ser una lista de etapas: [ { … }, … ]",
    "Ha de ser una llista d'etapes: [ { … }, … ]",
    "It must be a list of stages: [ { … }, … ]",
);

/// Cells longer than this are cut; the whole document is in the viewer.
pub const CELL_LIMIT: usize = 2_000;
/// Pages with very different documents stop at this many columns.
pub const MAX_COLUMNS: usize = 300;

pub type Cells = Box<[Option<Box<str>>]>;

/// A page of documents ready to draw.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub columns: Vec<String>,
    /// Column with only numbers: aligned to the right.
    pub numeric: Vec<bool>,
    pub docs: Vec<Arc<Document>>,
    /// `None`: the document doesn't have that field (not the same as `null`).
    pub cells: Vec<Cells>,
    /// Fields seen in the page, with the nested ones (`address.city`), to suggest them.
    pub fields: Vec<String>,
    /// What each of `fields` holds, for the visual filter.
    pub classes: Vec<crate::filter::Class>,
    /// Indented JSON of each document, for the JSON view.
    pub json: Vec<crate::view::JsonDoc>,
    /// There are more documents after this page.
    pub more: bool,
    pub elapsed: Duration,
}

impl Page {
    pub fn new(docs: Vec<Document>, more: bool, elapsed: Duration) -> Self {
        let columns = columns(&docs);
        let mut numeric = vec![true; columns.len()];
        let mut seen = vec![false; columns.len()];
        let cells = docs
            .iter()
            .map(|doc| {
                columns
                    .iter()
                    .enumerate()
                    .map(|(c, name)| {
                        let value = doc.get(name)?;
                        seen[c] = true;
                        numeric[c] &= is_number(value);
                        Some(cell(value))
                    })
                    .collect()
            })
            .collect();
        for (n, s) in numeric.iter_mut().zip(seen) {
            *n &= s;
        }
        let json = docs.iter().map(crate::view::JsonDoc::new).collect();
        let fields = field_paths(&docs);
        Self {
            classes: crate::filter::classes(&docs, &fields),
            fields,
            columns,
            numeric,
            json,
            docs: docs.into_iter().map(Arc::new).collect(),
            cells,
            more,
            elapsed,
        }
    }
}

/// Maximum number of fields remembered for suggestions.
const MAX_FIELDS: usize = 1_000;

/// Paths of the documents' fields, up to three levels, without repeats and in order of
/// appearance. Arrays aren't walked: `$elemMatch` and numeric indexes are typed by hand.
pub fn field_paths(docs: &[Document]) -> Vec<String> {
    fn walk(
        prefix: &str,
        doc: &Document,
        depth: usize,
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<String>,
    ) {
        for (key, value) in doc {
            if out.len() >= MAX_FIELDS {
                return;
            }
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            if seen.insert(path.clone()) {
                out.push(path.clone());
            }
            if let Bson::Document(sub) = value
                && depth < 3
            {
                walk(&path, sub, depth + 1, seen, out);
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for doc in docs.iter().take(200) {
        walk("", doc, 1, &mut seen, &mut out);
    }
    out
}

/// `_id` first and then the fields in order of appearance.
pub fn columns(docs: &[Document]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut known = std::collections::HashSet::new();
    if docs.iter().any(|d| d.contains_key("_id")) {
        out.push("_id".into());
        known.insert("_id".to_owned());
    }
    for doc in docs {
        for key in doc.keys() {
            if out.len() >= MAX_COLUMNS {
                return out;
            }
            if known.insert(key.clone()) {
                out.push(key.clone());
            }
        }
    }
    out
}

fn is_number(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_)
    )
}

/// Text of a cell: strings as they are, numbers without decoration and the rest as compact JSON.
pub fn cell(value: &Bson) -> Box<str> {
    let text = match value {
        Bson::String(s) => s.clone(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(n) => n.to_string(),
        Bson::Decimal128(n) => n.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".into(),
        Bson::ObjectId(id) => format!("ObjectId(\"{id}\")"),
        Bson::DateTime(dt) => dt
            .try_to_rfc3339_string()
            .unwrap_or_else(|_| dt.timestamp_millis().to_string()),
        other => serde_json::to_string(&other.clone().into_relaxed_extjson()).unwrap_or_default(),
    };
    cut(text)
}

fn cut(text: String) -> Box<str> {
    if text.len() <= CELL_LIMIT {
        return text.into();
    }
    let mut end = CELL_LIMIT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end]).into()
}

/// Indented JSON of a document, for the viewer and the editor.
pub fn pretty(doc: &Document) -> String {
    let json = Bson::Document(doc.clone()).into_relaxed_extjson();
    serde_json::to_string_pretty(&json).unwrap_or_default()
}

/// One-line JSON, for export.
pub fn compact(doc: &Document) -> String {
    let json = Bson::Document(doc.clone()).into_relaxed_extjson();
    serde_json::to_string(&json).unwrap_or_default()
}

fn parse_value(text: &str) -> Result<Bson, UiError> {
    let json: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        let mut error = UiError::new(BAD_JSON, e.to_string());
        error.position = Some(offset(text, e.line(), e.column()));
        error
    })?;
    Bson::try_from(json).map_err(|e| UiError::new(BAD_JSON, e))
}

/// A document typed by the user. Empty text is `{}`.
pub fn parse(text: &str) -> Result<Document, UiError> {
    if text.trim().is_empty() {
        return Ok(Document::new());
    }
    match parse_value(text)? {
        Bson::Document(doc) => Ok(doc),
        _ => Err(UiError::new(NOT_A_DOCUMENT, "")),
    }
}

/// A list of aggregation stages. A single document is taken as one stage.
pub fn parse_pipeline(text: &str) -> Result<Vec<Document>, UiError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    match parse_value(text)? {
        Bson::Document(doc) => Ok(vec![doc]),
        Bson::Array(stages) => stages
            .into_iter()
            .map(|s| match s {
                Bson::Document(doc) => Ok(doc),
                _ => Err(UiError::new(NOT_A_PIPELINE, "")),
            })
            .collect(),
        _ => Err(UiError::new(NOT_A_PIPELINE, "")),
    }
}

/// Byte position of a serde_json line and column (counting from 1).
fn offset(text: &str, line: usize, column: usize) -> usize {
    let start: usize = text
        .split_inclusive('\n')
        .take(line.saturating_sub(1))
        .map(str::len)
        .sum();
    let rest = &text[start.min(text.len())..];
    let within = rest
        .char_indices()
        .nth(column.saturating_sub(1))
        .map_or(rest.len(), |(i, _)| i);
    start + within
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    #[test]
    fn pages_have_id_first_and_missing_fields() {
        let docs = vec![
            doc! { "nombre": "ana", "_id": 1, "edad": 30 },
            doc! { "_id": 2, "nombre": "bea", "ciudad": { "nombre": "Lleida" } },
        ];
        let page = Page::new(docs, true, Duration::ZERO);
        assert_eq!(page.columns, ["_id", "nombre", "edad", "ciudad"]);
        assert_eq!(page.numeric, [true, false, true, false]);
        assert_eq!(page.cells[1][2], None);
        assert_eq!(page.cells[1][3].as_deref(), Some(r#"{"nombre":"Lleida"}"#));
        assert!(page.more);
        assert_eq!(
            page.fields,
            ["nombre", "_id", "edad", "ciudad", "ciudad.nombre"]
        );
    }

    #[test]
    fn cells_by_type() {
        let id = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        assert_eq!(
            &*cell(&Bson::ObjectId(id)),
            r#"ObjectId("65a1b2c3d4e5f60718293a4b")"#
        );
        assert_eq!(&*cell(&Bson::Int64(7)), "7");
        assert_eq!(&*cell(&Bson::Null), "null");
        assert_eq!(
            &*cell(&Bson::Array(vec![1.into(), "a".into()])),
            r#"[1,"a"]"#
        );
        let long = cell(&Bson::String("x".repeat(5_000)));
        assert!(long.ends_with('…') && long.len() < 2_100);
    }

    #[test]
    fn extended_json_in_and_out() {
        let doc = parse(r#"{"_id": {"$oid": "65a1b2c3d4e5f60718293a4b"}, "n": 1, "f": {"$date": "2026-01-01T00:00:00Z"}}"#).unwrap();
        assert!(matches!(doc.get("_id"), Some(Bson::ObjectId(_))));
        assert!(matches!(doc.get("f"), Some(Bson::DateTime(_))));
        assert_eq!(doc.get("n"), Some(&Bson::Int32(1)));
        let back = pretty(&doc);
        assert!(back.contains("\"$oid\"") && back.contains("\"$date\""));
        assert_eq!(parse(" ").unwrap(), Document::new());
        assert_eq!(parse("[1]").unwrap_err().title, NOT_A_DOCUMENT);
        let error = parse("{\n  \"a\": ,\n}").unwrap_err();
        assert_eq!(error.title, BAD_JSON);
        assert_eq!(error.position, Some(9));
        assert_eq!(parse_pipeline(r#"{"$match": {}}"#).unwrap().len(), 1);
        assert_eq!(
            parse_pipeline(r#"[{"$match": {}}, {"$limit": 3}]"#)
                .unwrap()
                .len(),
            2
        );
        assert!(parse_pipeline("[1]").is_err());
    }
}
