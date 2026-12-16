//! Which commands can be sent when read-only and which ask for confirmation.
//!
//! MongoDB has no read-only mode per session: here it's decided with an
//! allow-list, as in Redis. Anything unknown is blocked.

use mongodb::bson::{Bson, Document};
use thunderdb_core::Text;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Danger {
    DropCollection,
    DropDatabase,
    DropIndexes,
    Rename,
    /// `delete` or `deleteMany` with an empty filter: deletes everything.
    DeleteAll,
    /// `update` with `multi` and an empty filter: changes everything.
    UpdateAll,
    /// `$out` or `$merge`: writes (or replaces) another collection.
    Writes,
    Shutdown,
    Users,
}

impl Danger {
    pub fn text(self) -> Text {
        match self {
            Danger::DropCollection => Text::new(
                "Borra una colección",
                "Esborra una col·lecció",
                "Drops a collection",
            ),
            Danger::DropDatabase => Text::new(
                "Borra la base de datos entera",
                "Esborra la base de dades sencera",
                "Drops the whole database",
            ),
            Danger::DropIndexes => Text::new("Borra índices", "Esborra índexs", "Drops indexes"),
            Danger::Rename => Text::new(
                "Renombra una colección",
                "Reanomena una col·lecció",
                "Renames a collection",
            ),
            Danger::DeleteAll => Text::new(
                "Filtro vacío: borra todos los documentos",
                "Filtre buit: esborra tots els documents",
                "Empty filter: deletes every document",
            ),
            Danger::UpdateAll => Text::new(
                "Filtro vacío: cambia todos los documentos",
                "Filtre buit: canvia tots els documents",
                "Empty filter: changes every document",
            ),
            Danger::Writes => Text::new(
                "$out o $merge: escribe en otra colección",
                "$out o $merge: escriu en una altra col·lecció",
                "$out or $merge: writes to another collection",
            ),
            Danger::Shutdown => Text::new(
                "Apaga el servidor",
                "Apaga el servidor",
                "Shuts the server down",
            ),
            Danger::Users => Text::new(
                "Borra usuarios o roles",
                "Esborra usuaris o rols",
                "Deletes users or roles",
            ),
        }
    }
}

/// Commands that only read. The document's first key is the command name.
const READ_ONLY: &[&str] = &[
    "aggregate",
    "buildinfo",
    "collstats",
    "connectionstatus",
    "count",
    "currentop",
    "datasize",
    "dbhash",
    "dbstats",
    "distinct",
    "explain",
    "find",
    "getcmdlineopts",
    "getlog",
    "getmore",
    "getparameter",
    "hello",
    "hostinfo",
    "ismaster",
    "killcursors",
    "listcollections",
    "listcommands",
    "listdatabases",
    "listindexes",
    "ping",
    "profile",
    "replsetgetconfig",
    "replsetgetstatus",
    "rolesinfo",
    "serverstatus",
    "top",
    "usersinfo",
    "validate",
    "whatsmyuri",
];

/// Command name (the first key), in lower case.
pub fn command_name(command: &Document) -> Option<String> {
    command.keys().next().map(|k| k.to_ascii_lowercase())
}

fn writes_in_pipeline(pipeline: Option<&Bson>) -> bool {
    let Some(Bson::Array(stages)) = pipeline else {
        return false;
    };
    stages.iter().any(|stage| {
        matches!(stage, Bson::Document(d) if d.contains_key("$out") || d.contains_key("$merge"))
    })
}

/// An aggregation stage that writes.
pub fn pipeline_writes(pipeline: &[Document]) -> bool {
    pipeline
        .iter()
        .any(|d| d.contains_key("$out") || d.contains_key("$merge"))
}

/// It can be sent with a read-only profile.
pub fn is_read_only(command: &Document) -> bool {
    let Some(name) = command_name(command) else {
        return false;
    };
    if !READ_ONLY.contains(&name.as_str()) {
        return false;
    }
    match name.as_str() {
        "aggregate" => !writes_in_pipeline(command.get("pipeline")),
        // `explain` wraps another command: it's allowed if that one is too.
        "explain" => match command.get(command.keys().next().map_or("", String::as_str)) {
            Some(Bson::Document(inner)) => is_read_only(inner),
            _ => false,
        },
        // `profile` with a level changes the configuration; `-1` only reads it.
        "profile" => matches!(
            command.get("profile"),
            Some(Bson::Int32(-1) | Bson::Int64(-1))
        ),
        _ => true,
    }
}

fn empty(value: Option<&Bson>) -> bool {
    match value {
        Some(Bson::Document(d)) => d.is_empty(),
        None => true,
        _ => false,
    }
}

/// What must be confirmed before sending a command.
pub fn danger(command: &Document) -> Option<Danger> {
    let name = command_name(command)?;
    match name.as_str() {
        "drop" => Some(Danger::DropCollection),
        "dropdatabase" => Some(Danger::DropDatabase),
        "dropindexes" | "deleteindexes" => Some(Danger::DropIndexes),
        "renamecollection" => Some(Danger::Rename),
        "shutdown" => Some(Danger::Shutdown),
        "dropuser" | "dropallusersfromdatabase" | "droprole" | "dropallrolesfromdatabase" => {
            Some(Danger::Users)
        }
        "delete" => {
            let Some(Bson::Array(deletes)) = command.get("deletes") else {
                return None;
            };
            deletes
                .iter()
                .any(|d| matches!(d, Bson::Document(d) if empty(d.get("q"))))
                .then_some(Danger::DeleteAll)
        }
        "update" => {
            let Some(Bson::Array(updates)) = command.get("updates") else {
                return None;
            };
            updates
                .iter()
                .any(|u| {
                    matches!(u, Bson::Document(u)
                        if empty(u.get("q")) && u.get_bool("multi").unwrap_or(false))
                })
                .then_some(Danger::UpdateAll)
        }
        "aggregate" if writes_in_pipeline(command.get("pipeline")) => Some(Danger::Writes),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::doc;

    #[test]
    fn read_only_commands() {
        assert!(is_read_only(&doc! { "listCollections": 1 }));
        assert!(is_read_only(&doc! { "find": "gente", "filter": {} }));
        assert!(is_read_only(
            &doc! { "aggregate": "gente", "pipeline": [{ "$match": {} }], "cursor": {} }
        ));
        assert!(!is_read_only(
            &doc! { "aggregate": "gente", "pipeline": [{ "$out": "copia" }], "cursor": {} }
        ));
        assert!(!is_read_only(
            &doc! { "insert": "gente", "documents": [{}] }
        ));
        assert!(!is_read_only(&doc! { "comandoInventado": 1 }));
        assert!(is_read_only(&doc! { "explain": { "find": "gente" } }));
        assert!(!is_read_only(&doc! { "explain": { "delete": "gente" } }));
        assert!(!is_read_only(&doc! { "profile": 2 }));
        assert!(!is_read_only(&doc! {}));
    }

    #[test]
    fn dangerous_commands() {
        assert_eq!(
            danger(&doc! { "drop": "gente" }),
            Some(Danger::DropCollection)
        );
        assert_eq!(
            danger(&doc! { "dropDatabase": 1 }),
            Some(Danger::DropDatabase)
        );
        assert_eq!(
            danger(&doc! { "delete": "gente", "deletes": [{ "q": {}, "limit": 0 }] }),
            Some(Danger::DeleteAll)
        );
        assert_eq!(
            danger(&doc! { "delete": "gente", "deletes": [{ "q": { "a": 1 }, "limit": 0 }] }),
            None
        );
        assert_eq!(
            danger(
                &doc! { "update": "g", "updates": [{ "q": {}, "u": { "$set": { "a": 1 } }, "multi": true }] }
            ),
            Some(Danger::UpdateAll)
        );
        assert_eq!(
            danger(&doc! { "update": "g", "updates": [{ "q": {}, "u": { "$set": { "a": 1 } } }] }),
            None
        );
        assert_eq!(
            danger(&doc! { "aggregate": "g", "pipeline": [{ "$merge": "otra" }] }),
            Some(Danger::Writes)
        );
        assert_eq!(danger(&doc! { "find": "g" }), None);
        assert!(pipeline_writes(&[doc! { "$out": "x" }]));
    }
}
