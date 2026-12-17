//! Logic of the PostgreSQL module. It depends on no interface.

pub mod analyze;
pub mod catalog;
pub mod complete;
pub mod conn;
pub mod ddl;
pub mod edit;
pub mod explain;
pub mod export;
pub mod filter;
pub mod format;
pub mod query;
pub mod session;
pub mod sql;
pub mod tree;

use thunderdb_core::module::{ConnectionKind, Field, FieldKind, Icon, ProfileSchema};
use thunderdb_core::{Module, ModuleId, Profile, Text};

pub const ID: ModuleId = ModuleId::new("postgres");

pub struct PostgresModule;

impl Module for PostgresModule {
    fn id(&self) -> ModuleId {
        ID
    }

    fn name(&self) -> &'static str {
        "PostgreSQL"
    }

    fn icon(&self) -> Icon {
        // A table with a header.
        Icon {
            strokes: &[
                &[
                    (3.5, 4.5),
                    (20.5, 4.5),
                    (20.5, 19.5),
                    (3.5, 19.5),
                    (3.5, 4.5),
                ],
                &[(3.5, 9.5), (20.5, 9.5)],
                &[(3.5, 14.5), (20.5, 14.5)],
                &[(10.0, 9.5), (10.0, 19.5)],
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
        format!(
            "{}:{}/{}",
            profile.str("host"),
            profile.int("port"),
            profile.str("database")
        )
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
                    (
                        "url",
                        Text::new(
                            "Cadena de conexión",
                            "Cadena de connexió",
                            "Connection string",
                        ),
                    ),
                ],
            },
        ),
        // The string usually carries the password inside: all of it is treated as a secret.
        Field::new(
            "url",
            Text::new(
                "Cadena de conexión",
                "Cadena de connexió",
                "Connection string",
            ),
            FieldKind::Secret,
        )
        .required()
        .visible_if("mode", "url")
        .help(Text::new(
            "postgresql://usuario:contraseña@host:5432/base?sslmode=require",
            "postgresql://usuari:contrasenya@host:5432/base?sslmode=require",
            "postgresql://user:password@host:5432/database?sslmode=require",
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
                default: 5432,
                min: 1,
                max: 65535,
            },
        )
        .visible_if("mode", "fields"),
        Field::new(
            "database",
            Text::new("Base de datos", "Base de dades", "Database"),
            FieldKind::Text {
                default: "postgres",
            },
        )
        .required()
        .visible_if("mode", "fields"),
        Field::new(
            "username",
            Text::new("Usuario", "Usuari", "User"),
            FieldKind::Text {
                default: "postgres",
            },
        )
        .required()
        .visible_if("mode", "fields"),
        Field::new(
            "password",
            Text::new("Contraseña", "Contrasenya", "Password"),
            FieldKind::Secret,
        )
        .visible_if("mode", "fields"),
        Field::new(
            "ssl_mode",
            Text::same("SSL"),
            FieldKind::Choice {
                default: "prefer",
                options: &[
                    (
                        "disable",
                        Text::new("Desactivado", "Desactivat", "Disabled"),
                    ),
                    (
                        "prefer",
                        Text::new("Si está disponible", "Si està disponible", "If available"),
                    ),
                    (
                        "require",
                        Text::new("Obligatorio", "Obligatori", "Required"),
                    ),
                    (
                        "verify-full",
                        Text::new(
                            "Obligatorio y verificado",
                            "Obligatori i verificat",
                            "Required and verified",
                        ),
                    ),
                ],
            },
        )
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
            "row_limit",
            Text::new(
                "Filas que se cargan de una vez",
                "Files que es carreguen de cop",
                "Rows loaded at once",
            ),
            FieldKind::Number {
                default: 10_000,
                min: 100,
                max: 10_000_000,
            },
        )
        .advanced(),
        Field::new(
            "pause_minutes",
            Text::new(
                "Minutos que un resultado espera a \"Seguir cargando\"",
                "Minuts que un resultat espera a \"Continua carregant\"",
                "Minutes a result waits for \"Load more\"",
            ),
            FieldKind::Number {
                default: 5,
                min: 1,
                max: 1_440,
            },
        )
        .advanced()
        .help(Text::new(
            "Mientras espera, el servidor mantiene abierta su transacción",
            "Mentre espera, el servidor manté oberta la seva transacció",
            "While it waits, the server keeps its transaction open",
        )),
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
