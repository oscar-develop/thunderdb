//! Logic of the Redis module. It depends on no interface.

pub mod command;
pub mod complete;
pub mod conn;
mod console;
pub mod detail;
pub mod edit;
pub mod explorer;
pub mod filter;
pub mod info;
pub mod keys;
mod lane;
pub mod memory;
pub mod ops;
pub mod pubsub;
pub mod resp;
pub mod safety;
pub mod session;

use thunderdb_core::module::{ConnectionKind, Field, FieldKind, Icon, ProfileSchema};
use thunderdb_core::{Module, ModuleId, Profile, Text};

pub const ID: ModuleId = ModuleId::new("redis");

pub struct RedisModule;

impl Module for RedisModule {
    fn id(&self) -> ModuleId {
        ID
    }

    fn name(&self) -> &'static str {
        "Redis"
    }

    fn icon(&self) -> Icon {
        // Three stacked layers.
        Icon {
            strokes: &[
                &[
                    (12.0, 3.5),
                    (21.0, 8.0),
                    (12.0, 12.5),
                    (3.0, 8.0),
                    (12.0, 3.5),
                ],
                &[(3.0, 12.0), (12.0, 16.5), (21.0, 12.0)],
                &[(3.0, 16.0), (12.0, 20.5), (21.0, 16.0)],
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
        format!("{}:{}", profile.str("host"), profile.int("port"))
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
                    ("url", Text::same("URL")),
                ],
            },
        ),
        // The URL usually carries the password inside: all of it is treated as a secret.
        Field::new("url", Text::same("URL"), FieldKind::Secret)
            .required()
            .visible_if("mode", "url")
            .help(Text::new(
                "redis://usuario:contraseña@host:6379/0 (rediss:// para TLS)",
                "redis://usuari:contrasenya@host:6379/0 (rediss:// per a TLS)",
                "redis://user:password@host:6379/0 (rediss:// for TLS)",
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
                default: 6379,
                min: 1,
                max: 65535,
            },
        )
        .visible_if("mode", "fields"),
        Field::new(
            "username",
            Text::new("Usuario (ACL)", "Usuari (ACL)", "User (ACL)"),
            FieldKind::Text { default: "" },
        )
        .visible_if("mode", "fields"),
        Field::new(
            "password",
            Text::new("Contraseña", "Contrasenya", "Password"),
            FieldKind::Secret,
        )
        .visible_if("mode", "fields"),
        Field::new(
            "database",
            Text::new("Base de datos", "Base de dades", "Database"),
            FieldKind::Number {
                default: 0,
                min: 0,
                max: 100_000,
            },
        )
        .visible_if("mode", "fields"),
        Field::new("tls", Text::same("TLS"), FieldKind::Bool { default: false })
            .visible_if("mode", "fields"),
        Field::new(
            "read_only",
            Text::new("Solo lectura", "Només lectura", "Read-only"),
            FieldKind::Bool { default: false },
        )
        .help(Text::new(
            "Bloquea cualquier comando que modifique datos",
            "Bloqueja qualsevol ordre que modifiqui dades",
            "Blocks any command that changes data",
        )),
        Field::new(
            "separator",
            Text::new(
                "Separador del árbol",
                "Separador de l'arbre",
                "Tree separator",
            ),
            FieldKind::Text { default: ":" },
        )
        .advanced(),
        Field::new(
            "scan_limit",
            Text::new(
                "Pausar al llegar a (claves)",
                "Posa en pausa en arribar a (claus)",
                "Pause after (keys)",
            ),
            FieldKind::Number {
                default: 5_000_000,
                min: 1_000,
                max: 1_000_000_000,
            },
        )
        .advanced(),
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
            "command_timeout",
            Text::new(
                "Tiempo máximo por comando (s)",
                "Temps màxim per ordre (s)",
                "Command timeout (s)",
            ),
            FieldKind::Number {
                default: 30,
                min: 1,
                max: 86_400,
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
