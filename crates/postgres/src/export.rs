//! Export results to CSV, JSON or INSERT statements row by row, without holding them all in
//! memory.

use std::io::{self, Write};

use tokio_postgres::types::{Kind, Type};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    /// One `INSERT` per row, to load them into another database.
    Insert,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Csv, Format::Json, Format::Insert];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Insert => "sql",
        }
    }

    /// Name in the export menu.
    pub fn label(self) -> &'static str {
        match self {
            Format::Csv => "CSV",
            Format::Json => "JSON",
            Format::Insert => "SQL (INSERT)",
        }
    }
}

/// Table a query reads from (`FROM schema.table`), for the exported INSERTs. If it isn't
/// known (there's no FROM, or it's a subquery), `table`.
pub fn insert_table(sql: &str) -> String {
    use crate::sql::{Kind as Tok, tokenize};
    let tokens: Vec<_> = tokenize(sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, Tok::Space | Tok::Comment))
        .collect();
    let mut depth = 0i32;
    for (i, token) in tokens.iter().enumerate() {
        match token.kind {
            Tok::OpenParen => depth += 1,
            Tok::CloseParen => depth -= 1,
            Tok::Word if depth == 0 && sql[token.range.clone()].eq_ignore_ascii_case("from") => {
                let mut name = String::new();
                for t in &tokens[i + 1..] {
                    match t.kind {
                        Tok::Word | Tok::QuotedIdent
                            if !name.ends_with('.') && !name.is_empty() =>
                        {
                            break;
                        }
                        Tok::Word | Tok::QuotedIdent | Tok::Dot => {
                            name.push_str(&sql[t.range.clone()])
                        }
                        _ => break,
                    }
                }
                if !name.is_empty() && !name.ends_with('.') {
                    return name;
                }
                break;
            }
            _ => {}
        }
    }
    "tabla".into()
}

/// How a column's value is shown and exported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ValueKind {
    #[default]
    Text,
    Number,
    Bool,
    Json,
    Bytea,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnInfo {
    pub name: String,
    /// Type name as a person would write it: `int4`, `text[]`, `timestamptz`.
    pub type_name: String,
    pub kind: ValueKind,
}

impl ColumnInfo {
    pub fn untyped(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            ..Self::default()
        }
    }

    pub fn typed(name: &str, ty: &Type) -> Self {
        let kind = match *ty {
            Type::INT2
            | Type::INT4
            | Type::INT8
            | Type::FLOAT4
            | Type::FLOAT8
            | Type::NUMERIC
            | Type::OID => ValueKind::Number,
            Type::BOOL => ValueKind::Bool,
            Type::JSON | Type::JSONB => ValueKind::Json,
            Type::BYTEA => ValueKind::Bytea,
            _ => ValueKind::Text,
        };
        let type_name = match ty.kind() {
            Kind::Array(inner) => format!("{}[]", inner.name()),
            _ => ty.name().to_owned(),
        };
        Self {
            name: name.to_owned(),
            type_name,
            kind,
        }
    }
}

/// Writes the rows in the chosen format. The values are the server's text.
pub struct Exporter<W: Write> {
    format: Format,
    out: W,
    columns: Vec<ColumnInfo>,
    rows: u64,
    /// `INSERT INTO table (columns) VALUES `, already written, for the INSERT format.
    insert: String,
}

impl<W: Write> Exporter<W> {
    pub fn new(format: Format, out: W, columns: Vec<ColumnInfo>) -> io::Result<Self> {
        let mut exporter = Self {
            format,
            out,
            columns,
            rows: 0,
            insert: String::new(),
        };
        match format {
            Format::Csv => {
                let names: Vec<Option<&str>> = exporter
                    .columns
                    .iter()
                    .map(|c| Some(c.name.as_str()))
                    .collect();
                write_csv_line(&mut exporter.out, &names)?;
            }
            Format::Json => exporter.out.write_all(b"[")?,
            Format::Insert => exporter.set_table("tabla"),
        }
        Ok(exporter)
    }

    /// Table for the INSERTs (by default, `table`).
    pub fn set_table(&mut self, table: &str) {
        let columns: Vec<String> = self
            .columns
            .iter()
            .map(|c| crate::sql::quote_ident(&c.name))
            .collect();
        self.insert = format!("INSERT INTO {table} ({}) VALUES (", columns.join(", "));
    }

    pub fn row(&mut self, values: &[Option<&str>]) -> io::Result<()> {
        match self.format {
            Format::Csv => write_csv_line(&mut self.out, values)?,
            Format::Json => {
                self.out
                    .write_all(if self.rows == 0 { b"\n{" } else { b",\n{" })?;
                for (i, column) in self.columns.iter().enumerate() {
                    if i > 0 {
                        self.out.write_all(b", ")?;
                    }
                    serde_json::to_writer(&mut self.out, &column.name)?;
                    self.out.write_all(b": ")?;
                    let value = values.get(i).copied().flatten();
                    write_json_value(&mut self.out, column.kind, value)?;
                }
                self.out.write_all(b"}")?;
            }
            Format::Insert => {
                self.out.write_all(self.insert.as_bytes())?;
                for (i, column) in self.columns.iter().enumerate() {
                    if i > 0 {
                        self.out.write_all(b", ")?;
                    }
                    write_sql_value(&mut self.out, column.kind, values.get(i).copied().flatten())?;
                }
                self.out.write_all(b");\n")?;
            }
        }
        self.rows += 1;
        Ok(())
    }

    /// Closes the document and returns how many rows were written.
    pub fn finish(mut self) -> io::Result<u64> {
        if self.format == Format::Json {
            self.out
                .write_all(if self.rows == 0 { b"]\n" } else { b"\n]\n" })?;
        }
        self.out.flush()?;
        Ok(self.rows)
    }
}

/// RFC 4180. NULL stays empty and the empty string is quoted, to tell them apart.
fn write_csv_line(out: &mut impl Write, values: &[Option<&str>]) -> io::Result<()> {
    for (i, value) in values.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        match value {
            None => {}
            Some(text)
                if text.is_empty()
                    || text
                        .bytes()
                        .any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r')) =>
            {
                // Quotes are doubled without copying the value.
                out.write_all(b"\"")?;
                for (n, part) in text.split('"').enumerate() {
                    if n > 0 {
                        out.write_all(b"\"\"")?;
                    }
                    out.write_all(part.as_bytes())?;
                }
                out.write_all(b"\"")?;
            }
            Some(text) => out.write_all(text.as_bytes())?,
        }
    }
    out.write_all(b"\r\n")
}

/// SQL literal. Strings go in single quotes, doubled (with
/// `standard_conforming_strings`, the backslash escapes nothing).
fn write_sql_value(out: &mut impl Write, kind: ValueKind, value: Option<&str>) -> io::Result<()> {
    let Some(text) = value else {
        return out.write_all(b"NULL");
    };
    match kind {
        ValueKind::Number if is_json_number(text) => out.write_all(text.as_bytes()),
        ValueKind::Bool if text == "t" => out.write_all(b"TRUE"),
        ValueKind::Bool if text == "f" => out.write_all(b"FALSE"),
        _ => {
            out.write_all(b"'")?;
            for (n, part) in text.split('\'').enumerate() {
                if n > 0 {
                    out.write_all(b"''")?;
                }
                out.write_all(part.as_bytes())?;
            }
            out.write_all(b"'")?;
            if kind == ValueKind::Bytea {
                out.write_all(b"::bytea")?;
            }
            Ok(())
        }
    }
}

fn write_json_value(out: &mut impl Write, kind: ValueKind, value: Option<&str>) -> io::Result<()> {
    let Some(text) = value else {
        return out.write_all(b"null");
    };
    match kind {
        // `NaN` or `Infinity` aren't JSON numbers: they go as text.
        ValueKind::Number if is_json_number(text) => out.write_all(text.as_bytes()),
        ValueKind::Bool if text == "t" => out.write_all(b"true"),
        ValueKind::Bool if text == "f" => out.write_all(b"false"),
        // The server already sends it as valid JSON.
        ValueKind::Json => out.write_all(text.as_bytes()),
        _ => Ok(serde_json::to_writer(out, text)?),
    }
}

/// `-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?`
pub fn is_json_number(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let start = i;
    let n = digits(&mut i);
    if n == 0 || (n > 1 && b[start] == b'0') {
        return false;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if digits(&mut i) == 0 {
            return false;
        }
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(b.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// Bytes of a `bytea` in the server's `\x…` format.
pub fn decode_bytea(text: &str) -> Option<Vec<u8>> {
    let hex = text.strip_prefix("\\x")?;
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns() -> Vec<ColumnInfo> {
        vec![
            ColumnInfo::typed("id", &Type::INT4),
            ColumnInfo::typed("nombre", &Type::TEXT),
            ColumnInfo::typed("activo", &Type::BOOL),
            ColumnInfo::typed("datos", &Type::JSONB),
            ColumnInfo::typed("precio", &Type::NUMERIC),
        ]
    }

    #[test]
    fn csv() {
        let mut out = Vec::new();
        let mut e = Exporter::new(Format::Csv, &mut out, columns()).unwrap();
        e.row(&[Some("1"), Some("a,\"b\""), Some("t"), None, Some("1.50")])
            .unwrap();
        e.row(&[Some("2"), Some(""), Some("f"), Some("{}"), Some("NaN")])
            .unwrap();
        assert_eq!(e.finish().unwrap(), 2);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "id,nombre,activo,datos,precio\r\n1,\"a,\"\"b\"\"\",t,,1.50\r\n2,\"\",f,{},NaN\r\n"
        );
    }

    #[test]
    fn json() {
        let mut out = Vec::new();
        let mut e = Exporter::new(Format::Json, &mut out, columns()).unwrap();
        e.row(&[
            Some("1"),
            Some("dijo \"hola\"\n"),
            Some("t"),
            Some(r#"{"a": [1]}"#),
            Some("NaN"),
        ])
        .unwrap();
        e.row(&[Some("2"), None, Some("f"), None, Some("-0.5e3")])
            .unwrap();
        e.finish().unwrap();
        let text = String::from_utf8(out).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value[0]["id"], 1);
        assert_eq!(value[0]["nombre"], "dijo \"hola\"\n");
        assert_eq!(value[0]["activo"], true);
        assert_eq!(value[0]["datos"]["a"][0], 1);
        assert_eq!(value[0]["precio"], "NaN");
        assert_eq!(value[1]["nombre"], serde_json::Value::Null);
        assert_eq!(value[1]["precio"], -500.0);

        let mut out = Vec::new();
        Exporter::new(Format::Json, &mut out, columns())
            .unwrap()
            .finish()
            .unwrap();
        assert_eq!(out, b"[]\n");
    }

    #[test]
    fn numbers_types_and_bytes() {
        for ok in [
            "0",
            "-1",
            "1.5",
            "10e3",
            "1E-2",
            "123456789012345678901234567890",
        ] {
            assert!(is_json_number(ok), "{ok}");
        }
        for bad in ["", "-", "01", "1.", ".5", "1e", "NaN", "Infinity", "1 "] {
            assert!(!is_json_number(bad), "{bad}");
        }
        assert_eq!(
            ColumnInfo::typed("a", &Type::INT4_ARRAY).type_name,
            "int4[]"
        );
        assert_eq!(
            ColumnInfo::typed("a", &Type::INT4_ARRAY).kind,
            ValueKind::Text
        );
        assert_eq!(decode_bytea("\\x00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(decode_bytea("\\x0"), None);
        assert_eq!(decode_bytea("hola"), None);
    }

    #[test]
    fn insert_statements_and_table_name() {
        let columns = vec![
            ColumnInfo {
                name: "id".into(),
                type_name: "int4".into(),
                kind: ValueKind::Number,
            },
            ColumnInfo {
                name: "Nombre".into(),
                type_name: "text".into(),
                kind: ValueKind::Text,
            },
            ColumnInfo {
                name: "ok".into(),
                type_name: "bool".into(),
                kind: ValueKind::Bool,
            },
            ColumnInfo {
                name: "b".into(),
                type_name: "bytea".into(),
                kind: ValueKind::Bytea,
            },
        ];
        let mut out = Vec::new();
        let mut e = Exporter::new(Format::Insert, &mut out, columns).unwrap();
        e.set_table("public.gente");
        e.row(&[Some("1"), Some("O'Brien"), Some("t"), Some("\\x00ff")])
            .unwrap();
        e.row(&[Some("NaN"), None, Some("f"), None]).unwrap();
        assert_eq!(e.finish().unwrap(), 2);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "INSERT INTO public.gente (id, \"Nombre\", ok, b) VALUES (1, 'O''Brien', TRUE, '\\x00ff'::bytea);\n\
             INSERT INTO public.gente (id, \"Nombre\", ok, b) VALUES ('NaN', NULL, FALSE, NULL);\n"
        );
        assert_eq!(
            insert_table("select * from public.gente where x = 1"),
            "public.gente"
        );
        assert_eq!(insert_table("SELECT a FROM \"Mi Tabla\" t"), "\"Mi Tabla\"");
        assert_eq!(insert_table("select (select 1 from x) from y"), "y");
        assert_eq!(insert_table("select 1"), "tabla");
    }
}
