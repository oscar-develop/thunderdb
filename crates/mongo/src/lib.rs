//! Logic of the MongoDB module. It depends on no interface.

pub mod admin;
pub mod complete;
pub mod conn;
pub mod docs;
pub mod filter;
pub mod safety;
pub mod session;
pub mod tree;
pub mod view;

/// The interface uses the BSON types without depending on the driver.
pub use mongodb::bson;

use thunderdb_core::module::{ConnectionKind, Field, FieldKind, Icon, ProfileSchema};
use thunderdb_core::{Module, ModuleId, Profile, Text};

pub const ID: ModuleId = ModuleId::new("mongodb");

pub struct MongoModule;

impl Module for MongoModule {
    fn id(&self) -> ModuleId {
        ID
    }

    fn name(&self) -> &'static str {
        "MongoDB"
    }

    fn icon(&self) -> Icon {
        // A leaf with its vein.
        Icon {
            strokes: &[
                &[
                    (12.0, 2.5),
                    (16.5, 8.0),
                    (17.0, 13.0),
                    (14.5, 17.5),
                    (12.0, 19.5),
                    (9.5, 17.5),
                    (7.0, 13.0),
                    (7.5, 8.0),
                    (12.0, 2.5),
                ],
                &[(12.0, 6.0), (12.0, 21.5)],
            ],
        }
    }

    fn connection_kind(&self) -> ConnectionKind {
        ConnectionKind::Server
    }

    fn profile_schema(&self) -> &'static ProfileSchema {
        &SCHEMA
    }

    fn summary(&self, profile: &Profile) -> String {
        if profile.str("mode") == "url" {
            return "URL".into();
        }
        let database = profile.str("database");
        let at = format!("{}:{}", profile.str("host"), profile.int("port"));
        if database.is_empty() {
            at
        } else {
            format!("{at}/{database}")
        }
    }
}

static SCHEMA: ProfileSchema = ProfileSchema {
    fields: &[
        Field::new(
            "mode",
            Text::new("Conectar con", "Connectar amb", "Connect with"),
            FieldKind::Choice {
                default: "fields",
                options: &[
                    (
                        "fields",
                        Text::new("Datos del servidor", "Dades del servidor", "Server details"),
                    ),
                    ("url", Text::new("Cadena de conexión", "Cadena de connexió", "Connection string")),
                ],
            },
        ),
        // The string usually carries the password inside: all of it is treated as a secret.
        Field::new(
            "url",
            Text::new("Cadena de conexión", "Cadena de connexió", "Connection string"),
            FieldKind::Secret,
        )
        .required()
        .visible_if("mode", "url")
        .help(Text::new(
            "mongodb://usuario:contraseña@host:27017/?authSource=admin o mongodb+srv://…",
            "mongodb://usuari:contrasenya@host:27017/?authSource=admin o mongodb+srv://…",
            "mongodb://user:password@host:27017/?authSource=admin or mongodb+srv://…",
        )),
        Field::new(
            "host",
            Text::new("Servidor", "Servidor", "Server"),
            FieldKind::Text {
                default: "localhost",
            },
        )
        .required()
        .visible_if("mode", "fields"),
        Field::new(
            "port",
            Text::new("Puerto", "Port", "Port"),
            FieldKind::Number {
                default: 27017,
                min: 1,
                max: 65535,
            },
        )
        .visible_if("mode", "fields"),
        Field::new(
            "username",
            Text::new("Usuario", "Usuari", "User"),
            FieldKind::Text { default: "" },
        )
        .visible_if("mode", "fields")
        .help(Text::new(
            "Vacío si el servidor no pide autenticación",
            "Buit si el servidor no demana autenticació",
            "Empty if the server does not require authentication",
        )),
        Field::new(
            "password",
            Text::new("Contraseña", "Contrasenya", "Password"),
            FieldKind::Secret,
        )
        .visible_if("mode", "fields"),
        Field::new(
            "auth_source",
            Text::new(
                "Base de datos de autenticación",
                "Base de dades d'autenticació",
                "Authentication database",
            ),
            FieldKind::Text { default: "admin" },
        )
        .visible_if("mode", "fields"),
        Field::new(
            "database",
            Text::new("Base de datos", "Base de dades", "Database"),
            FieldKind::Text { default: "" },
        )
        .help(Text::new(
            "La que se despliega al conectar. Si el usuario no puede ver la lista de bases de datos, la única que se enseña",
            "La que es desplega en connectar. Si l'usuari no pot veure la llista de bases de dades, l'única que es mostra",
            "Expanded on connect. If the user cannot list databases, it is the only one shown",
        )),
        Field::new("tls", Text::same("TLS"), FieldKind::Bool { default: false })
            .visible_if("mode", "fields"),
        Field::new(
            "read_only",
            Text::new("Solo lectura", "Només lectura", "Read-only"),
            FieldKind::Bool { default: false },
        )
        .help(Text::new(
            "La garantía completa es un usuario sin permisos de escritura",
            "La garantia completa és un usuari sense permisos d'escriptura",
            "For a full guarantee, use a user without write permissions",
        )),
        Field::new(
            "connect_timeout",
            Text::new(
                "Tiempo máximo de conexión (s)",
                "Temps màxim de connexió (s)",
                "Connection timeout (s)",
            ),
            FieldKind::Number {
                default: 10,
                min: 1,
                max: 600,
            },
        )
        .advanced(),
        Field::new(
            "query_timeout",
            Text::new(
                "Tiempo máximo por consulta (s, 0 = sin límite)",
                "Temps màxim per consulta (s, 0 = sense límit)",
                "Query timeout (s, 0 = no limit)",
            ),
            FieldKind::Number {
                default: 0,
                min: 0,
                max: 86_400,
            },
        )
        .advanced(),
        Field::new(
            "page_size",
            Text::new("Documentos por página", "Documents per pàgina", "Documents per page"),
            FieldKind::Number {
                default: 100,
                min: 10,
                max: 10_000,
            },
        )
        .advanced(),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_profile_is_valid() {
        assert!(SCHEMA.validate(&SCHEMA.defaults(), |_| false).is_empty());
    }
}
