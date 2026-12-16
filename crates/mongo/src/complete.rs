//! Suggestions while typing a filter, a projection, a sort or an aggregation: the
//! collection's fields, operators with their template and aggregation stages.
//!
//! Only the text is looked at: none of this queries the server.

use std::ops::Range;

use thunderdb_core::Text;

/// Where it's being typed: changes what is suggested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Filter,
    Projection,
    Sort,
    Pipeline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    Field,
    Operator,
    Stage,
    Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    /// What replaces what was typed.
    pub insert: String,
    /// Where the cursor ends up inside `insert` (in bytes).
    pub cursor: usize,
    pub kind: ItemKind,
    pub detail: Option<Text>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub replace: Range<usize>,
    pub items: Vec<Item>,
}

/// Operator, template (with `|` where the cursor goes) and description.
type Op = (&'static str, &'static str, Text);

pub const QUERY_OPERATORS: &[Op] = &[
    ("$eq", "|", Text::new("Igual a", "Igual a", "Equal to")),
    (
        "$ne",
        "|",
        Text::new("Distinto de", "Diferent de", "Not equal to"),
    ),
    (
        "$gt",
        "|",
        Text::new("Mayor que", "Més gran que", "Greater than"),
    ),
    (
        "$gte",
        "|",
        Text::new(
            "Mayor o igual que",
            "Més gran o igual que",
            "Greater than or equal to",
        ),
    ),
    (
        "$lt",
        "|",
        Text::new("Menor que", "Més petit que", "Less than"),
    ),
    (
        "$lte",
        "|",
        Text::new(
            "Menor o igual que",
            "Més petit o igual que",
            "Less than or equal to",
        ),
    ),
    (
        "$in",
        "[|]",
        Text::new(
            "Alguno de la lista",
            "Algun de la llista",
            "Any of the list",
        ),
    ),
    (
        "$nin",
        "[|]",
        Text::new(
            "Ninguno de la lista",
            "Cap de la llista",
            "None of the list",
        ),
    ),
    (
        "$exists",
        "true|",
        Text::new(
            "El campo existe (true) o no (false)",
            "El camp existeix (true) o no (false)",
            "The field exists (true) or not (false)",
        ),
    ),
    (
        "$type",
        "\"|\"",
        Text::new(
            "Tipo BSON: \"string\", \"number\", \"date\"…",
            "Tipus BSON: \"string\", \"number\", \"date\"…",
            "BSON type: \"string\", \"number\", \"date\"…",
        ),
    ),
    (
        "$regex",
        "\"|\", \"$options\": \"i\"",
        Text::new(
            "Expresión regular (i: sin distinguir mayúsculas)",
            "Expressió regular (i: sense distingir majúscules)",
            "Regular expression (i: case-insensitive)",
        ),
    ),
    (
        "$and",
        "[{ | }]",
        Text::new(
            "Se cumplen todas",
            "Es compleixen totes",
            "All of them match",
        ),
    ),
    (
        "$or",
        "[{ | }]",
        Text::new(
            "Se cumple alguna",
            "Se'n compleix alguna",
            "Any of them matches",
        ),
    ),
    (
        "$nor",
        "[{ | }]",
        Text::new(
            "No se cumple ninguna",
            "No se'n compleix cap",
            "None of them matches",
        ),
    ),
    (
        "$not",
        "{ | }",
        Text::new(
            "Niega un operador",
            "Nega un operador",
            "Negates an operator",
        ),
    ),
    (
        "$all",
        "[|]",
        Text::new(
            "La lista los tiene todos",
            "La llista els té tots",
            "The array has all of them",
        ),
    ),
    (
        "$elemMatch",
        "{ | }",
        Text::new(
            "Algún elemento de la lista cumple",
            "Algun element de la llista compleix",
            "Some array element matches",
        ),
    ),
    (
        "$size",
        "|",
        Text::new(
            "La lista tiene n elementos",
            "La llista té n elements",
            "The array has n elements",
        ),
    ),
    (
        "$mod",
        "[|2, 0]",
        Text::new(
            "Resto de la división: [divisor, resto]",
            "Residu de la divisió: [divisor, residu]",
            "Division remainder: [divisor, remainder]",
        ),
    ),
    (
        "$expr",
        "{ | }",
        Text::new(
            "Expresión de agregación",
            "Expressió d'agregació",
            "Aggregation expression",
        ),
    ),
    (
        "$text",
        "{ \"$search\": \"|\" }",
        Text::new(
            "Búsqueda de texto (necesita índice de texto)",
            "Cerca de text (necessita índex de text)",
            "Text search (needs a text index)",
        ),
    ),
];

/// Most used expression operators inside an aggregation.
pub const EXPRESSION_OPERATORS: &[Op] = &[
    ("$sum", "|", Text::new("Suma", "Suma", "Sum")),
    ("$avg", "|", Text::new("Media", "Mitjana", "Average")),
    ("$min", "|", Text::new("Mínimo", "Mínim", "Minimum")),
    ("$max", "|", Text::new("Máximo", "Màxim", "Maximum")),
    (
        "$first",
        "|",
        Text::new("Primero del grupo", "Primer del grup", "First of the group"),
    ),
    (
        "$last",
        "|",
        Text::new("Último del grupo", "Últim del grup", "Last of the group"),
    ),
    (
        "$push",
        "|",
        Text::new(
            "Lista con todos",
            "Llista amb tots",
            "Array with all of them",
        ),
    ),
    (
        "$addToSet",
        "|",
        Text::new(
            "Lista sin repetidos",
            "Llista sense repetits",
            "Array without duplicates",
        ),
    ),
    (
        "$concat",
        "[|]",
        Text::new("Une textos", "Uneix textos", "Joins strings"),
    ),
    (
        "$cond",
        "{ \"if\": |, \"then\": , \"else\":  }",
        Text::new(
            "Si… entonces… si no…",
            "Si… llavors… si no…",
            "If… then… else…",
        ),
    ),
    (
        "$ifNull",
        "[|, ]",
        Text::new("Valor si es nulo", "Valor si és nul", "Value if null"),
    ),
    (
        "$dateToString",
        "{ \"format\": \"%Y-%m-%d\", \"date\": \"$|\" }",
        Text::new("Fecha como texto", "Data com a text", "Date as text"),
    ),
    (
        "$toUpper",
        "|",
        Text::new("En mayúsculas", "En majúscules", "Upper case"),
    ),
    (
        "$toLower",
        "|",
        Text::new("En minúsculas", "En minúscules", "Lower case"),
    ),
    (
        "$size",
        "|",
        Text::new(
            "Elementos de una lista",
            "Elements d'una llista",
            "Array length",
        ),
    ),
];

/// Aggregation stages with their template and description.
pub const STAGES: &[Op] = &[
    (
        "$match",
        "{ | }",
        Text::new(
            "Filtra los documentos, como el filtro de Buscar",
            "Filtra els documents, com el filtre de Cerca",
            "Filters documents, like the Find filter",
        ),
    ),
    (
        "$project",
        "{ |\"field\": 1 }",
        Text::new(
            "Elige, quita o calcula campos",
            "Tria, treu o calcula camps",
            "Picks, removes or computes fields",
        ),
    ),
    (
        "$addFields",
        "{ |\"new\": \"$field\" }",
        Text::new(
            "Añade campos calculados o sustituye los que hay",
            "Afegeix camps calculats o substitueix els que hi ha",
            "Adds computed fields or replaces existing ones",
        ),
    ),
    (
        "$set",
        "{ |\"new\": \"$field\" }",
        Text::new(
            "Igual que $addFields",
            "Igual que $addFields",
            "Same as $addFields",
        ),
    ),
    (
        "$unset",
        "[\"|\"]",
        Text::new("Quita campos", "Treu camps", "Removes fields"),
    ),
    (
        "$group",
        "{ \"_id\": \"$|\", \"total\": { \"$sum\": 1 } }",
        Text::new(
            "Agrupa por una clave y calcula totales",
            "Agrupa per una clau i calcula totals",
            "Groups by a key and computes totals",
        ),
    ),
    (
        "$sort",
        "{ |\"field\": -1 }",
        Text::new(
            "Ordena (1 ascendente, -1 descendente)",
            "Ordena (1 ascendent, -1 descendent)",
            "Sorts (1 ascending, -1 descending)",
        ),
    ),
    (
        "$limit",
        "|10",
        Text::new(
            "Se queda con los n primeros",
            "Es queda amb els n primers",
            "Keeps the first n",
        ),
    ),
    (
        "$skip",
        "|10",
        Text::new(
            "Se salta los n primeros",
            "Se salta els n primers",
            "Skips the first n",
        ),
    ),
    (
        "$count",
        "\"|total\"",
        Text::new(
            "Cuenta los documentos en un campo",
            "Compta els documents en un camp",
            "Counts the documents into a field",
        ),
    ),
    (
        "$unwind",
        "\"$|\"",
        Text::new(
            "Un documento por cada elemento de una lista",
            "Un document per cada element d'una llista",
            "One document per array element",
        ),
    ),
    (
        "$lookup",
        "{ \"from\": \"|\", \"localField\": \"\", \"foreignField\": \"\", \"as\": \"\" }",
        Text::new(
            "Une con otra colección",
            "Uneix amb una altra col·lecció",
            "Joins another collection",
        ),
    ),
    (
        "$bucket",
        "{ \"groupBy\": \"$|\", \"boundaries\": [0, 100], \"default\": \"otros\" }",
        Text::new(
            "Agrupa en tramos con límites fijos",
            "Agrupa en trams amb límits fixos",
            "Groups into ranges with fixed boundaries",
        ),
    ),
    (
        "$bucketAuto",
        "{ \"groupBy\": \"$|\", \"buckets\": 5 }",
        Text::new(
            "Agrupa en n tramos parecidos",
            "Agrupa en n trams semblants",
            "Groups into n similar ranges",
        ),
    ),
    (
        "$facet",
        "{ |\"name\": [] }",
        Text::new(
            "Varias agregaciones a la vez sobre lo mismo",
            "Diverses agregacions alhora sobre el mateix",
            "Several pipelines at once over the same input",
        ),
    ),
    (
        "$sortByCount",
        "\"$|\"",
        Text::new(
            "Agrupa, cuenta y ordena por el recuento",
            "Agrupa, compta i ordena pel recompte",
            "Groups, counts and sorts by the count",
        ),
    ),
    (
        "$sample",
        "{ \"size\": |10 }",
        Text::new(
            "n documentos al azar",
            "n documents a l'atzar",
            "n random documents",
        ),
    ),
    (
        "$replaceRoot",
        "{ \"newRoot\": \"$|\" }",
        Text::new(
            "Sustituye el documento por un subdocumento",
            "Substitueix el document per un subdocument",
            "Replaces the document with a subdocument",
        ),
    ),
    (
        "$collStats",
        "{ \"storageStats\": {} }|",
        Text::new(
            "Estadísticas de la colección",
            "Estadístiques de la col·lecció",
            "Collection statistics",
        ),
    ),
    (
        "$indexStats",
        "{}|",
        Text::new(
            "Uso de cada índice",
            "Ús de cada índex",
            "Usage of each index",
        ),
    ),
    (
        "$out",
        "\"|\"",
        Text::new(
            "Escribe el resultado en una colección (la sustituye)",
            "Escriu el resultat en una col·lecció (la substitueix)",
            "Writes the result to a collection (replaces it)",
        ),
    ),
    (
        "$merge",
        "{ \"into\": \"|\" }",
        Text::new(
            "Mezcla el resultado en una colección",
            "Barreja el resultat en una col·lecció",
            "Merges the result into a collection",
        ),
    ),
];

const VALUES: &[Op] = &[
    (
        "ObjectId",
        "{ \"$oid\": \"|\" }",
        Text::new(
            "Identificador de MongoDB",
            "Identificador de MongoDB",
            "MongoDB identifier",
        ),
    ),
    (
        "Date",
        "{ \"$date\": \"|2026-01-01T00:00:00Z\" }",
        Text::new("Fecha", "Data", "Date"),
    ),
    ("true", "true|", Text::new("Verdadero", "Cert", "True")),
    ("false", "false|", Text::new("Falso", "Fals", "False")),
    ("null", "null|", Text::new("Nulo", "Nul", "Null")),
];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$')
}

/// Stack of `{` and `[` opened before `at`, not counting the ones inside a string.
fn nesting(text: &str) -> Vec<char> {
    let mut stack = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_string {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' | '[' => stack.push(c),
            '}' | ']' => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack
}

/// Is `at` inside a quoted string?
fn inside_string(text: &str) -> bool {
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        match (in_string, escaped, c) {
            (true, true, _) => escaped = false,
            (true, false, '\\') => escaped = true,
            (_, false, '"') => in_string = !in_string,
            _ => {}
        }
    }
    in_string
}

fn template(insert_key: Option<&str>, value: &str, quote_key: bool) -> (String, usize) {
    let mut out = String::new();
    if let Some(key) = insert_key {
        if quote_key {
            out.push('"');
        }
        out.push_str(key);
        if quote_key {
            out.push('"');
        }
        out.push_str(": ");
    }
    let cursor = value.find('|').unwrap_or(value.len());
    out.push_str(&value[..cursor]);
    let at = out.len();
    out.push_str(&value[(cursor + 1).min(value.len())..]);
    (out, at)
}

/// Suggestions for what is typed at `cursor` (in bytes). With `explicit` (Ctrl+Space)
/// it suggests even if nothing was typed.
pub fn suggest(
    target: Target,
    text: &str,
    cursor: usize,
    fields: &[String],
    explicit: bool,
    max: usize,
) -> Option<Completion> {
    let cursor = cursor.min(text.len());
    if !text.is_char_boundary(cursor) {
        return None;
    }
    let before = &text[..cursor];
    let word_start = before
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(cursor, |(i, _)| i);
    let prefix = &text[word_start..cursor];
    let quoted = before[..word_start].ends_with('"');
    let start = if quoted { word_start - 1 } else { word_start };
    // What's before the quote can't be inside a string: if it is, it's a value.
    if inside_string(&text[..start]) {
        return None;
    }
    let mut end = cursor;
    let after = &text[cursor..];
    let rest = after
        .chars()
        .take_while(|c| is_word(*c))
        .map(char::len_utf8)
        .sum::<usize>();
    end += rest;
    if quoted && text[end..].starts_with('"') {
        end += 1;
    }
    let previous = text[..start].trim_end().chars().last();
    let stack = nesting(&text[..start]);
    let key_position = matches!(previous, Some('{' | ',')) && stack.last() == Some(&'{')
        || previous.is_none() && target != Target::Pipeline;
    let value_position = matches!(previous, Some(':'))
        || matches!(previous, Some('[' | ',')) && stack.last() == Some(&'[');
    if !explicit && prefix.is_empty() && !quoted {
        return None;
    }
    // No braces yet: the first one is written.
    let bare = previous.is_none();
    let lower = prefix.to_lowercase();
    let matches = |name: &str| prefix.is_empty() || name.to_lowercase().starts_with(&lower);
    let mut items = Vec::new();
    let wrap = |s: String| if bare { format!("{{ {s} }}") } else { s };
    let push_ops = |items: &mut Vec<Item>, ops: &[Op], kind: ItemKind| {
        for (name, value, detail) in ops {
            if matches(name) {
                let (insert, at) = template(Some(name), value, true);
                let shift = usize::from(bare) * 2;
                items.push(Item {
                    label: (*name).to_owned(),
                    insert: wrap(insert),
                    cursor: at + shift,
                    kind,
                    detail: Some(*detail),
                });
            }
        }
    };
    if key_position {
        let stage_level = target == Target::Pipeline && stack.len() == 2 && stack[0] == '[';
        if stage_level || target == Target::Pipeline && stack.len() <= 1 {
            push_ops(&mut items, STAGES, ItemKind::Stage);
        } else {
            if target != Target::Pipeline || !prefix.starts_with('$') {
                let value = match target {
                    Target::Projection | Target::Sort => "1|",
                    _ => "|",
                };
                for field in fields.iter().filter(|f| matches(f)) {
                    let (insert, at) = template(Some(field), value, true);
                    let shift = usize::from(bare) * 2;
                    items.push(Item {
                        label: field.clone(),
                        insert: wrap(insert),
                        cursor: at + shift,
                        kind: ItemKind::Field,
                        detail: None,
                    });
                }
            }
            if matches!(target, Target::Filter | Target::Pipeline)
                && (prefix.starts_with('$') || explicit || quoted)
            {
                push_ops(&mut items, QUERY_OPERATORS, ItemKind::Operator);
                if target == Target::Pipeline {
                    push_ops(&mut items, EXPRESSION_OPERATORS, ItemKind::Operator);
                }
            }
        }
    } else if value_position && !quoted {
        if target == Target::Pipeline && prefix.starts_with('$') {
            for (name, value, detail) in EXPRESSION_OPERATORS {
                if matches(name) {
                    let (insert, at) = template(Some(name), value, true);
                    items.push(Item {
                        label: (*name).to_owned(),
                        insert: format!("{{ {insert} }}"),
                        cursor: at + 2,
                        kind: ItemKind::Operator,
                        detail: Some(*detail),
                    });
                }
            }
        }
        for (name, value, detail) in VALUES {
            if matches(name) {
                let (insert, at) = template(None, value, false);
                items.push(Item {
                    label: (*name).to_owned(),
                    insert,
                    cursor: at,
                    kind: ItemKind::Value,
                    detail: Some(*detail),
                });
            }
        }
    }
    // What is already typed in full isn't suggested: Enter still runs the query.
    let mut seen = std::collections::HashSet::new();
    items.retain(|i| i.label != prefix && seen.insert(i.label.clone()));
    items.truncate(max);
    (!items.is_empty()).then_some(Completion {
        replace: start..end,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Vec<String> {
        ["_id", "nombre", "edad", "direccion.ciudad"]
            .map(String::from)
            .to_vec()
    }

    fn labels(c: &Option<Completion>) -> Vec<&str> {
        c.as_ref()
            .map(|c| c.items.iter().map(|i| i.label.as_str()).collect())
            .unwrap_or_default()
    }

    fn apply(text: &str, c: &Completion, n: usize) -> (String, usize) {
        let mut out = text.to_owned();
        out.replace_range(c.replace.clone(), &c.items[n].insert);
        (out, c.replace.start + c.items[n].cursor)
    }

    #[test]
    fn fields_in_key_position() {
        let text = r#"{ "ed"}"#;
        let c = suggest(Target::Filter, text, 5, &fields(), false, 20);
        assert_eq!(labels(&c), ["edad"]);
        let (out, at) = apply(text, c.as_ref().unwrap(), 0);
        assert_eq!(out, r#"{ "edad": }"#);
        assert_eq!(&out[at..], "}");
    }

    #[test]
    fn operators_with_templates() {
        let text = r#"{ "edad": { "$g" } }"#;
        let c = suggest(Target::Filter, text, 15, &fields(), false, 20);
        assert_eq!(labels(&c), ["$gt", "$gte"]);
        let (out, _) = apply(text, c.as_ref().unwrap(), 1);
        assert_eq!(out, r#"{ "edad": { "$gte":  } }"#);
        let text = r#"{ "edad": { $i } }"#;
        let c = suggest(Target::Filter, text, 14, &fields(), false, 20).unwrap();
        assert_eq!(c.items[0].label, "$in");
        let (out, at) = apply(text, &c, 0);
        assert_eq!(out, r#"{ "edad": { "$in": [] } }"#);
        assert_eq!(&out[at..], "] } }");
    }

    #[test]
    fn empty_filter_gets_braces() {
        let c = suggest(Target::Filter, "nom", 3, &fields(), false, 20).unwrap();
        let (out, at) = apply("nom", &c, 0);
        assert_eq!(out, r#"{ "nombre":  }"#);
        assert_eq!(&out[at..], " }");
    }

    #[test]
    fn nothing_inside_values_or_without_typing() {
        assert!(suggest(Target::Filter, r#"{ "a": "ed" }"#, 10, &fields(), false, 20).is_none());
        assert!(suggest(Target::Filter, "{ ", 2, &fields(), false, 20).is_none());
        assert!(suggest(Target::Filter, "{ ", 2, &fields(), true, 20).is_some());
    }

    #[test]
    fn values_after_a_colon() {
        let c = suggest(
            Target::Filter,
            r#"{ "_id": Obj }"#,
            12,
            &fields(),
            false,
            20,
        )
        .unwrap();
        let (out, at) = apply(r#"{ "_id": Obj }"#, &c, 0);
        assert_eq!(out, r#"{ "_id": { "$oid": "" } }"#);
        assert_eq!(&out[at..], "\" } }");
    }

    #[test]
    fn stages_in_a_pipeline() {
        let text = "[\n  { \"$gr\" }\n]";
        let at = text.find("$gr").unwrap() + 3;
        let c = suggest(Target::Pipeline, text, at, &fields(), false, 20);
        assert_eq!(labels(&c), ["$group"]);
        let text = r#"[{ "$group": { "_id": "$x", "n": { "$su" } } }]"#;
        let at = text.find("$su").unwrap() + 3;
        let c = suggest(Target::Pipeline, text, at, &fields(), false, 20);
        assert!(labels(&c).contains(&"$sum"));
    }

    #[test]
    fn projection_fields_get_one() {
        let c = suggest(Target::Projection, r#"{ "nom" }"#, 6, &fields(), false, 20).unwrap();
        let (out, _) = apply(r#"{ "nom" }"#, &c, 0);
        assert_eq!(out, r#"{ "nombre": 1 }"#);
    }
}
