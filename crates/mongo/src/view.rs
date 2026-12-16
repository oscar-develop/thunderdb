//! What the JSON and tree document views need, prepared without an interface.
//!
//! Each document's JSON is indented and split into lines off the interface, when the
//! page is read. The tree's lines are computed in the interface, but they only walk the fields that
//! are expanded.

use std::collections::HashSet;
use std::sync::Arc;

use mongodb::bson::{Bson, Document};

use crate::docs;

/// A huge document shows at most this many lines in the JSON view; the rest, in the viewer.
pub const MAX_JSON_LINES: usize = 400;
/// The tree's strings are cut here.
const MAX_VALUE: usize = 300;

/// Indented JSON of a document, with the start of each line.
#[derive(Clone, Debug, Default)]
pub struct JsonDoc {
    pub text: Box<str>,
    /// Byte position where each line that is shown starts.
    pub lines: Vec<u32>,
    /// Lines that aren't shown.
    pub hidden: usize,
}

impl JsonDoc {
    pub fn new(doc: &Document) -> Self {
        let text = docs::pretty(doc);
        let mut starts = vec![0u32];
        let mut total = 1;
        let mut end = text.len();
        for (at, _) in text.match_indices('\n') {
            total += 1;
            if starts.len() < MAX_JSON_LINES {
                starts.push(u32::try_from(at + 1).unwrap_or(u32::MAX));
            } else if end == text.len() {
                end = at;
            }
        }
        let mut text = text;
        text.truncate(end);
        Self {
            text: text.into(),
            hidden: total - starts.len(),
            lines: starts,
        }
    }

    pub fn line(&self, index: usize) -> &str {
        let Some(&start) = self.lines.get(index) else {
            return "";
        };
        let start = start as usize;
        let end = self
            .lines
            .get(index + 1)
            .map_or(self.text.len(), |&e| (e as usize).saturating_sub(1));
        self.text.get(start..end).unwrap_or_default()
    }
}

/// Kind of value: decides the colour and whether it can expand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    String,
    Number,
    Bool,
    Null,
    ObjectId,
    Date,
    Object,
    Array,
    Other,
}

impl Kind {
    pub fn expandable(self) -> bool {
        matches!(self, Kind::Object | Kind::Array)
    }
}

/// A tree line: a field of a document, or of an expanded subdocument.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeLine {
    pub doc: usize,
    pub depth: u16,
    pub key: Box<str>,
    pub value: Box<str>,
    pub kind: Kind,
    /// Path from the document, `a.0.b`: identifies what is expanded.
    pub path: Box<str>,
    pub open: bool,
    /// Items of an object or an array.
    pub len: usize,
}

/// What is expanded: (document, path).
pub type Open = HashSet<(usize, Box<str>)>;

/// The lines of all the documents. Top-level fields are always visible.
pub fn tree_lines(docs: &[Arc<Document>], open: &Open) -> Vec<Vec<TreeLine>> {
    docs.iter()
        .enumerate()
        .map(|(doc, d)| {
            let mut out = Vec::with_capacity(d.len());
            fields(doc, 0, "", d.iter(), open, &mut out);
            out
        })
        .collect()
}

fn fields<'a>(
    doc: usize,
    depth: u16,
    prefix: &str,
    items: impl Iterator<Item = (&'a String, &'a Bson)>,
    open: &Open,
    out: &mut Vec<TreeLine>,
) {
    for (key, value) in items {
        let path: Box<str> = if prefix.is_empty() {
            key.as_str().into()
        } else {
            format!("{prefix}.{key}").into()
        };
        let (kind, text, len) = summary(value);
        let is_open = kind.expandable() && open.contains(&(doc, path.clone()));
        out.push(TreeLine {
            doc,
            depth,
            key: key.as_str().into(),
            value: text,
            kind,
            path: path.clone(),
            open: is_open,
            len,
        });
        if !is_open {
            continue;
        }
        match value {
            Bson::Document(sub) => fields(doc, depth + 1, &path, sub.iter(), open, out),
            Bson::Array(items) => {
                let keys: Vec<String> = (0..items.len()).map(|i| i.to_string()).collect();
                fields(doc, depth + 1, &path, keys.iter().zip(items), open, out);
            }
            _ => {}
        }
    }
}

/// Kind, Compass-style text and number of items.
pub fn summary(value: &Bson) -> (Kind, Box<str>, usize) {
    let (kind, text, len) = match value {
        Bson::String(s) => (Kind::String, format!("\"{s}\""), 0),
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            (Kind::Number, docs::cell(value).into(), 0)
        }
        Bson::Boolean(b) => (Kind::Bool, b.to_string(), 0),
        Bson::Null => (Kind::Null, "null".into(), 0),
        Bson::ObjectId(id) => (Kind::ObjectId, format!("ObjectId('{id}')"), 0),
        Bson::DateTime(_) => (Kind::Date, docs::cell(value).into(), 0),
        Bson::Document(d) => (Kind::Object, format!("Object ({})", d.len()), d.len()),
        Bson::Array(a) => (Kind::Array, format!("Array ({})", a.len()), a.len()),
        other => (Kind::Other, docs::cell(other).into(), 0),
    };
    let text = if text.len() > MAX_VALUE {
        let mut end = MAX_VALUE;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &text[..end])
    } else {
        text
    };
    (kind, text.replace('\n', "↵").into(), len)
}

/// The document without `_id`, to clone it.
pub fn without_id(doc: &Document) -> Document {
    let mut copy = doc.clone();
    copy.remove("_id");
    copy
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::{doc, oid::ObjectId};

    #[test]
    fn json_is_split_in_lines() {
        let d = JsonDoc::new(&doc! { "a": 1, "b": [1, 2] });
        let lines: Vec<&str> = (0..d.lines.len()).map(|i| d.line(i)).collect();
        assert_eq!(lines[0], "{");
        assert_eq!(lines[1], "  \"a\": 1,");
        assert_eq!(*lines.last().unwrap(), "}");
        assert_eq!(d.hidden, 0);
        let mut big = Document::new();
        for i in 0..1_000 {
            big.insert(format!("k{i}"), i);
        }
        let d = JsonDoc::new(&big);
        assert_eq!(d.lines.len(), MAX_JSON_LINES);
        assert_eq!(d.hidden, 1_002 - MAX_JSON_LINES);
        assert_eq!(d.line(MAX_JSON_LINES - 1), "  \"k398\": 398,");
        assert!(!d.text.ends_with('\n'));
    }

    #[test]
    fn tree_opens_only_what_is_asked() {
        let id = ObjectId::parse_str("6ad35e8564888867c9810c98").unwrap();
        let docs = vec![Arc::new(doc! {
            "_id": id,
            "to": ["x@y.com"],
            "dir": { "ciudad": "Lleida", "cp": 25001 },
        })];
        let lines = tree_lines(&docs, &Open::new());
        let texts: Vec<_> = lines[0].iter().map(|l| (&*l.key, &*l.value)).collect();
        assert_eq!(
            texts,
            [
                ("_id", "ObjectId('6ad35e8564888867c9810c98')"),
                ("to", "Array (1)"),
                ("dir", "Object (2)")
            ]
        );
        let open: Open = [(0, "to".into()), (0, "dir".into())].into();
        let lines = tree_lines(&docs, &open);
        let paths: Vec<_> = lines[0].iter().map(|l| (&*l.path, l.depth)).collect();
        assert_eq!(
            paths,
            [
                ("_id", 0),
                ("to", 0),
                ("to.0", 1),
                ("dir", 0),
                ("dir.ciudad", 1),
                ("dir.cp", 1)
            ]
        );
        assert_eq!(lines[0][2].value.as_ref(), "\"x@y.com\"");
        assert_eq!(lines[0][5].kind, Kind::Number);
    }
}
