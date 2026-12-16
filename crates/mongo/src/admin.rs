//! Sampled schema, indexes and validation of a collection (the Schema, Indexes and
//! Validation tabs). What comes from the server is summarised here, off the interface.

use std::collections::HashMap;

use mongodb::bson::{Bson, Document, doc, spec::ElementType};
use thunderdb_core::Text;

use crate::docs;
use crate::view::{self, Kind};

/// Documents sampled by default, like Compass.
pub const DEFAULT_SAMPLE: u32 = 1000;
/// Maximum depth of the nested fields that are analysed.
const MAX_DEPTH: usize = 6;
/// Distinct sample values kept per field.
const SAMPLES: usize = 6;
/// At most this many fields: a collection with dynamic keys must not fill the memory.
const MAX_FIELDS: usize = 2000;

pub const READ_ONLY_VALIDATION: Text = Text::new(
    "Las vistas no tienen reglas de validación",
    "Les vistes no tenen regles de validació",
    "Views have no validation rules",
);

/// What is asked about a collection.
#[derive(Clone, Debug, PartialEq)]
pub enum AdminOp {
    Schema {
        sample: u32,
    },
    Indexes,
    CreateIndex {
        keys: Document,
        options: Document,
    },
    DropIndex(String),
    Validation,
    SetValidation {
        validator: Document,
        level: String,
        action: String,
    },
}

impl AdminOp {
    /// The ones that change something, which aren't allowed on a read-only connection.
    pub fn writes(&self) -> bool {
        matches!(
            self,
            AdminOp::CreateIndex { .. } | AdminOp::DropIndex(_) | AdminOp::SetValidation { .. }
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AdminReply {
    Schema(Schema),
    Indexes(Vec<IndexInfo>),
    Validation(Validation),
    /// Index created or dropped, or validation saved.
    Done,
}

/// Result of the sampling.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub sampled: u64,
    /// In order of appearance, each field followed by its subfields.
    pub fields: Vec<FieldStats>,
    /// `MAX_FIELDS` was reached and fields are missing.
    pub truncated: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldStats {
    /// Dotted path, as in a filter: `address.city`.
    pub path: String,
    pub name: String,
    pub depth: usize,
    /// Documents (or subdocuments) it appears in.
    pub count: u64,
    /// Documents (or subdocuments) it could appear in: the ones that have the parent.
    pub parent_count: u64,
    /// Types with how many times each one appears, most frequent first.
    pub types: Vec<(Kind, &'static str, u64)>,
    /// Some distinct values, already as text.
    pub samples: Vec<String>,
    /// Minimum and maximum of numbers and dates, as text.
    pub range: Option<(String, String)>,
    /// Minimum and maximum length of the arrays.
    pub array_len: Option<(usize, usize)>,
}

impl FieldStats {
    /// Percentage of documents it appears in (0-100).
    pub fn presence(&self) -> f32 {
        if self.parent_count == 0 {
            0.0
        } else {
            self.count as f32 * 100.0 / self.parent_count as f32
        }
    }
}

#[derive(Default)]
struct Acc {
    order: Vec<String>,
    fields: HashMap<String, Field>,
    truncated: bool,
}

#[derive(Default)]
struct Field {
    name: String,
    depth: usize,
    parent: Option<String>,
    count: u64,
    types: Vec<(Kind, &'static str, u64)>,
    samples: Vec<String>,
    min: Option<Bson>,
    max: Option<Bson>,
    array_len: Option<(usize, usize)>,
}

/// Type name, as Compass shows it.
pub fn type_name(value: &Bson) -> &'static str {
    match value.element_type() {
        ElementType::Double => "Double",
        ElementType::String => "String",
        ElementType::EmbeddedDocument => "Object",
        ElementType::Array => "Array",
        ElementType::Binary => "Binary",
        ElementType::ObjectId => "ObjectId",
        ElementType::Boolean => "Boolean",
        ElementType::DateTime => "Date",
        ElementType::Null => "Null",
        ElementType::RegularExpression => "RegExp",
        ElementType::JavaScriptCode | ElementType::JavaScriptCodeWithScope => "Code",
        ElementType::Int32 => "Int32",
        ElementType::Int64 => "Int64",
        ElementType::Timestamp => "Timestamp",
        ElementType::Decimal128 => "Decimal128",
        ElementType::MinKey => "MinKey",
        ElementType::MaxKey => "MaxKey",
        _ => "Other",
    }
}

fn comparable(value: &Bson) -> Option<f64> {
    match value {
        Bson::Int32(n) => Some(f64::from(*n)),
        Bson::Int64(n) => Some(*n as f64),
        Bson::Double(n) => Some(*n),
        Bson::Decimal128(d) => d.to_string().parse().ok(),
        Bson::DateTime(d) => Some(d.timestamp_millis() as f64),
        _ => None,
    }
}

impl Acc {
    fn add_doc(&mut self, doc: &Document, prefix: &str, depth: usize) {
        for (key, value) in doc {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            self.add_value(
                &path,
                key,
                value,
                (!prefix.is_empty()).then(|| prefix.to_owned()),
                depth,
            );
        }
    }

    fn add_value(
        &mut self,
        path: &str,
        name: &str,
        value: &Bson,
        parent: Option<String>,
        depth: usize,
    ) {
        if !self.fields.contains_key(path) {
            if self.fields.len() >= MAX_FIELDS {
                self.truncated = true;
                return;
            }
            self.order.push(path.to_owned());
            self.fields.insert(
                path.to_owned(),
                Field {
                    name: name.to_owned(),
                    depth,
                    parent,
                    ..Field::default()
                },
            );
        }
        let Some(field) = self.fields.get_mut(path) else {
            return;
        };
        field.count += 1;
        let (kind, ..) = view::summary(value);
        let type_name = type_name(value);
        match field.types.iter_mut().find(|(_, n, _)| *n == type_name) {
            Some(t) => t.2 += 1,
            None => field.types.push((kind, type_name, 1)),
        }
        if !matches!(value, Bson::Document(_) | Bson::Array(_)) && field.samples.len() < SAMPLES {
            let text = view::summary(value).1.into_string();
            if !field.samples.contains(&text) {
                field.samples.push(text);
            }
        }
        if let Some(n) = comparable(value) {
            let is_date = matches!(value, Bson::DateTime(_));
            let same = |b: &Bson| matches!(b, Bson::DateTime(_)) == is_date;
            if field
                .min
                .as_ref()
                .is_none_or(|m| same(m) && comparable(m).is_some_and(|m| n < m))
            {
                field.min = Some(value.clone());
            }
            if field
                .max
                .as_ref()
                .is_none_or(|m| same(m) && comparable(m).is_some_and(|m| n > m))
            {
                field.max = Some(value.clone());
            }
        }
        if depth + 1 >= MAX_DEPTH {
            return;
        }
        match value {
            Bson::Document(d) => self.add_doc(d, path, depth + 1),
            Bson::Array(items) => {
                let len = items.len();
                if let Some(field) = self.fields.get_mut(path) {
                    field.array_len = Some(match field.array_len {
                        Some((lo, hi)) => (lo.min(len), hi.max(len)),
                        None => (len, len),
                    });
                }
                // The subdocuments of arrays are analysed with the same path, which is the one that
                // works in a filter (`lines.product`).
                for item in items {
                    if let Bson::Document(d) = item {
                        self.add_doc(d, path, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }

    fn finish(mut self, sampled: u64) -> Schema {
        // Each field's parent: how many times it could appear.
        let parents: HashMap<String, u64> = self
            .fields
            .iter()
            .map(|(path, f)| {
                let objects = f
                    .types
                    .iter()
                    .filter(|(k, ..)| *k == Kind::Object)
                    .map(|t| t.2)
                    .sum::<u64>();
                (path.clone(), objects)
            })
            .collect();
        let mut fields = Vec::with_capacity(self.order.len());
        for path in std::mem::take(&mut self.order) {
            let Some(mut f) = self.fields.remove(&path) else {
                continue;
            };
            f.types.sort_by_key(|t| std::cmp::Reverse(t.2));
            let parent_count = match &f.parent {
                None => sampled,
                // Inside arrays there can be more subdocuments than parents: the larger is used.
                Some(parent) => parents.get(parent).copied().unwrap_or(0).max(f.count),
            };
            let range = match (&f.min, &f.max) {
                (Some(lo), Some(hi)) => Some((docs::cell(lo).into(), docs::cell(hi).into())),
                _ => None,
            };
            fields.push(FieldStats {
                path,
                name: f.name,
                depth: f.depth,
                count: f.count,
                parent_count,
                types: f.types,
                samples: f.samples,
                range,
                array_len: f.array_len,
            });
        }
        // Each field followed by its subfields, in the order they appeared.
        let mut sorted = Vec::with_capacity(fields.len());
        place(&mut sorted, &mut fields, None);
        sorted.append(&mut fields);
        Schema {
            sampled,
            fields: sorted,
            truncated: self.truncated,
        }
    }
}

fn place(out: &mut Vec<FieldStats>, rest: &mut Vec<FieldStats>, parent: Option<&str>) {
    let is_child = |f: &FieldStats| match parent {
        None => f.depth == 0,
        Some(p) => f
            .path
            .strip_prefix(p)
            .is_some_and(|r| r.starts_with('.') && !r[1..].contains('.')),
    };
    let mut index = 0;
    let mut children = Vec::new();
    while index < rest.len() {
        if is_child(&rest[index]) {
            children.push(rest.remove(index));
        } else {
            index += 1;
        }
    }
    for child in children {
        let path = child.path.clone();
        out.push(child);
        place(out, rest, Some(&path));
    }
}

/// Analyses the documents of the sample.
pub fn analyze(docs: &[Document]) -> Schema {
    let mut acc = Acc::default();
    for doc in docs {
        acc.add_doc(doc, "", 0);
    }
    acc.finish(docs.len() as u64)
}

/// An index of the collection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IndexInfo {
    pub name: String,
    /// Fields and direction, as one-line JSON.
    pub keys: String,
    pub unique: bool,
    pub sparse: bool,
    pub hidden: bool,
    /// `expireAfterSeconds` of TTL indexes.
    pub ttl: Option<i64>,
    /// Filter of partial indexes, as JSON.
    pub partial: Option<String>,
    /// Special type: text, 2dsphere, hashed…
    pub special: Option<String>,
    pub size: Option<u64>,
    /// Times it has been used since the server started.
    pub ops: Option<i64>,
    /// The full definition, as indented JSON.
    pub spec: String,
}

fn as_i64(value: &Bson) -> Option<i64> {
    match value {
        Bson::Int32(n) => Some(i64::from(*n)),
        Bson::Int64(n) => Some(*n),
        Bson::Double(n) => Some(*n as i64),
        _ => None,
    }
}

/// Joins the list of indexes with their sizes (`$collStats`) and their usage (`$indexStats`).
pub fn indexes(specs: &[Document], sizes: &Document, usage: &[Document]) -> Vec<IndexInfo> {
    specs
        .iter()
        .map(|spec| {
            let name = spec.get_str("name").unwrap_or_default().to_owned();
            let keys = spec.get_document("key").cloned().unwrap_or_default();
            let special = keys.values().find_map(|v| v.as_str().map(str::to_owned));
            let flag = |key: &str| spec.get_bool(key).unwrap_or(false);
            let ops = usage
                .iter()
                .find(|u| u.get_str("name") == Ok(name.as_str()))
                .and_then(|u| u.get_document("accesses").ok())
                .and_then(|a| a.get("ops"))
                .and_then(as_i64);
            IndexInfo {
                keys: docs::compact(&keys),
                unique: flag("unique"),
                sparse: flag("sparse"),
                hidden: flag("hidden"),
                ttl: spec.get("expireAfterSeconds").and_then(as_i64),
                partial: spec
                    .get_document("partialFilterExpression")
                    .ok()
                    .map(docs::compact),
                special,
                size: sizes
                    .get(&name)
                    .and_then(as_i64)
                    .and_then(|n| u64::try_from(n).ok()),
                ops,
                spec: docs::pretty(spec),
                name,
            }
        })
        .collect()
}

/// Validation rules of a collection.
#[derive(Clone, Debug, PartialEq)]
pub struct Validation {
    /// Indented JSON; empty if there are no rules.
    pub validator: String,
    /// off, strict or moderate.
    pub level: String,
    /// error or warn.
    pub action: String,
}

impl Default for Validation {
    fn default() -> Self {
        Self {
            validator: String::new(),
            level: "strict".into(),
            action: "error".into(),
        }
    }
}

/// The rules from the `listCollections` entry.
pub fn validation(info: &Document) -> Validation {
    let options = info.get_document("options").cloned().unwrap_or_default();
    let validator = options
        .get_document("validator")
        .ok()
        .filter(|v| !v.is_empty())
        .map(docs::pretty)
        .unwrap_or_default();
    let defaults = Validation::default();
    Validation {
        validator,
        level: options
            .get_str("validationLevel")
            .map_or(defaults.level, str::to_owned),
        action: options
            .get_str("validationAction")
            .map_or(defaults.action, str::to_owned),
    }
}

/// `collMod` command that saves the rules.
pub fn coll_mod(collection: &str, validator: Document, level: &str, action: &str) -> Document {
    doc! {
        "collMod": collection,
        "validator": validator,
        "validationLevel": level,
        "validationAction": action,
    }
}

/// `createIndexes` command for an index with its options (`unique`, `name`, `sparse`…).
pub fn create_index(collection: &str, keys: Document, options: Document) -> Document {
    let mut index = doc! { "key": keys.clone() };
    if !options.contains_key("name") {
        let name = keys
            .iter()
            .map(|(k, v)| format!("{k}_{}", docs::cell(v)))
            .collect::<Vec<_>>()
            .join("_");
        index.insert("name", name);
    }
    index.extend(options);
    doc! { "createIndexes": collection, "indexes": [index] }
}

/// `bsonType` name for a `type_name` type.
fn bson_type(name: &str) -> &'static str {
    match name {
        "Double" => "double",
        "String" => "string",
        "Object" => "object",
        "Array" => "array",
        "Binary" => "binData",
        "ObjectId" => "objectId",
        "Boolean" => "bool",
        "Date" => "date",
        "Null" => "null",
        "RegExp" => "regex",
        "Code" => "javascript",
        "Int32" => "int",
        "Int64" => "long",
        "Timestamp" => "timestamp",
        "Decimal128" => "decimal",
        "MinKey" => "minKey",
        "MaxKey" => "maxKey",
        _ => "object",
    }
}

/// A `$jsonSchema` that accepts the sample's documents: the types seen in each field, and
/// required the ones present in all of them. It's a starting point to edit.
pub fn json_schema(schema: &Schema) -> Document {
    doc! { "$jsonSchema": object_schema(schema, None) }
}

fn object_schema(schema: &Schema, parent: Option<&str>) -> Document {
    let children = schema.fields.iter().filter(|f| match parent {
        None => f.depth == 0,
        Some(p) => f
            .path
            .strip_prefix(p)
            .is_some_and(|r| r.starts_with('.') && !r[1..].contains('.')),
    });
    let mut properties = Document::new();
    let mut required = Vec::new();
    for field in children {
        let mut types: Vec<&str> = field.types.iter().map(|t| bson_type(t.1)).collect();
        types.dedup();
        let mut property = Document::new();
        if types.len() == 1 {
            property.insert("bsonType", types[0]);
        } else {
            property.insert("bsonType", types.clone());
        }
        if types == ["object"] {
            let nested = object_schema(schema, Some(&field.path));
            for (k, v) in nested {
                if k != "bsonType" {
                    property.insert(k, v);
                }
            }
        }
        if field.count >= field.parent_count && field.parent_count > 0 {
            required.push(Bson::String(field.name.clone()));
        }
        properties.insert(field.name.clone(), property);
    }
    let mut out = doc! { "bsonType": "object" };
    if !required.is_empty() {
        out.insert("required", required);
    }
    out.insert("properties", properties);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_counts_types_nested_fields_and_arrays() {
        let docs = vec![
            doc! { "_id": 1, "nombre": "Ana", "edad": 30, "dir": { "ciudad": "Lleida" }, "tags": ["a"] },
            doc! { "_id": 2, "nombre": "Pau", "edad": "treinta", "dir": { "ciudad": "Girona", "cp": "17001" } },
            doc! { "_id": 3, "edad": 41.5, "lineas": [{ "p": "x" }, { "p": "y", "n": 2 }], "tags": [] },
        ];
        let s = analyze(&docs);
        assert_eq!(s.sampled, 3);
        let paths: Vec<_> = s.fields.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "_id",
                "nombre",
                "edad",
                "dir",
                "dir.ciudad",
                "dir.cp",
                "tags",
                "lineas",
                "lineas.p",
                "lineas.n"
            ]
        );
        let field = |p: &str| s.fields.iter().find(|f| f.path == p).unwrap();
        assert_eq!(field("nombre").count, 2);
        assert!((field("nombre").presence() - 66.6).abs() < 1.0);
        let edad: Vec<_> = field("edad").types.iter().map(|t| t.1).collect();
        assert_eq!(edad.len(), 3);
        assert!(edad.contains(&"Int32") && edad.contains(&"String") && edad.contains(&"Double"));
        assert_eq!(field("edad").range, Some(("30".into(), "41.5".into())));
        assert_eq!(field("dir.cp").parent_count, 2);
        assert_eq!(field("dir.cp").depth, 1);
        assert_eq!(field("tags").array_len, Some((0, 1)));
        assert_eq!(field("lineas.p").count, 2);
        assert_eq!(field("nombre").samples, ["\"Ana\"", "\"Pau\""]);
    }

    #[test]
    fn index_list_with_sizes_usage_and_options() {
        let specs = [
            doc! { "v": 2, "key": { "_id": 1 }, "name": "_id_" },
            doc! { "v": 2, "key": { "email": 1 }, "name": "email_1", "unique": true, "partialFilterExpression": { "activo": true } },
            doc! { "v": 2, "key": { "texto": "text" }, "name": "texto_text", "expireAfterSeconds": 60 },
        ];
        let sizes = doc! { "_id_": 4096, "email_1": 8192_i64 };
        let usage = [doc! { "name": "email_1", "accesses": { "ops": 7_i64 } }];
        let list = indexes(&specs, &sizes, &usage);
        assert_eq!(list.len(), 3);
        assert_eq!(list[1].keys, r#"{"email":1}"#);
        assert!(list[1].unique);
        assert_eq!(list[1].partial.as_deref(), Some(r#"{"activo":true}"#));
        assert_eq!(list[1].size, Some(8192));
        assert_eq!(list[1].ops, Some(7));
        assert_eq!(list[2].special.as_deref(), Some("text"));
        assert_eq!(list[2].ttl, Some(60));
        assert_eq!(list[0].ops, None);
    }

    #[test]
    fn validation_and_commands() {
        let info = doc! { "name": "c", "options": { "validator": { "$jsonSchema": { "required": ["a"] } }, "validationAction": "warn" } };
        let v = validation(&info);
        assert!(v.validator.contains("$jsonSchema"));
        assert_eq!((v.level.as_str(), v.action.as_str()), ("strict", "warn"));
        assert_eq!(validation(&doc! { "name": "c" }), Validation::default());
        let cmd = create_index("c", doc! { "a": 1, "b": -1 }, doc! { "unique": true });
        let index = cmd.get_array("indexes").unwrap()[0]
            .as_document()
            .unwrap()
            .clone();
        assert_eq!(index.get_str("name").unwrap(), "a_1_b_-1");
        assert!(index.get_bool("unique").unwrap());
        assert!(AdminOp::DropIndex("x".into()).writes());
        let schema = analyze(&[
            doc! { "a": 1, "o": { "x": "s" } },
            doc! { "a": "dos", "o": { "x": "t", "y": true } },
        ]);
        let js = json_schema(&schema);
        let root = js.get_document("$jsonSchema").unwrap();
        assert_eq!(root.get_array("required").unwrap().len(), 2);
        let props = root.get_document("properties").unwrap();
        assert_eq!(
            props
                .get_document("a")
                .unwrap()
                .get_array("bsonType")
                .unwrap()
                .len(),
            2
        );
        let o = props.get_document("o").unwrap();
        assert_eq!(o.get_str("bsonType").unwrap(), "object");
        assert_eq!(
            o.get_array("required").unwrap(),
            &vec![Bson::String("x".into())]
        );
        assert!(!AdminOp::Indexes.writes());
    }
}
