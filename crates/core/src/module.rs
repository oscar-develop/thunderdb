//! The modules' common contract.
//!
//! A module describes itself (name, icon, connection fields). The part that draws
//! lives in the application, so that this crate depends on no interface.

use std::borrow::Cow;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::profile::Profile;
use crate::text::Text;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModuleId(Cow<'static, str>);

impl ModuleId {
    pub const fn new(id: &'static str) -> Self {
        Self(Cow::Borrowed(id))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What the module works with. The interface uses it to word its texts ("connection", "folder").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionKind {
    Server,
    Folder,
}

/// Icon as strokes on a 24×24 canvas. Being data, a new module brings its own without touching
/// the core or the interface.
#[derive(Clone, Copy, Debug)]
pub struct Icon {
    pub strokes: &'static [&'static [(f32, f32)]],
}

pub trait Module: Send + Sync {
    fn id(&self) -> ModuleId;
    fn name(&self) -> &'static str;
    fn icon(&self) -> Icon;
    fn connection_kind(&self) -> ConnectionKind;
    fn profile_schema(&self) -> &'static ProfileSchema;
    /// Short line that identifies the connection in lists (e.g. `localhost:6379`).
    fn summary(&self, profile: &Profile) -> String;
}

/// A profile's configuration, without secrets.
pub type Config = Map<String, Value>;

/// Description of a module's connection data. The form is generated from it.
#[derive(Debug)]
pub struct ProfileSchema {
    pub fields: &'static [Field],
}

#[derive(Debug)]
pub struct Field {
    pub key: &'static str,
    pub label: Text,
    pub help: Option<Text>,
    pub kind: FieldKind,
    pub required: bool,
    pub section: Section,
    /// The field is only shown (and validated) if another field has this value.
    pub visible_if: Option<(&'static str, &'static str)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Main,
    Advanced,
}

#[derive(Debug)]
pub enum FieldKind {
    Text {
        default: &'static str,
    },
    /// Kept in the system keyring, never in the profiles file.
    Secret,
    Number {
        default: i64,
        min: i64,
        max: i64,
    },
    Bool {
        default: bool,
    },
    Choice {
        default: &'static str,
        options: &'static [(&'static str, Text)],
    },
}

impl Field {
    pub const fn new(key: &'static str, label: Text, kind: FieldKind) -> Self {
        Self {
            key,
            label,
            help: None,
            kind,
            required: false,
            section: Section::Main,
            visible_if: None,
        }
    }

    pub const fn required(mut self) -> Self {
        self.required = true;
        self
    }

    pub const fn advanced(mut self) -> Self {
        self.section = Section::Advanced;
        self
    }

    pub const fn help(mut self, help: Text) -> Self {
        self.help = Some(help);
        self
    }

    pub const fn visible_if(mut self, key: &'static str, value: &'static str) -> Self {
        self.visible_if = Some((key, value));
        self
    }

    pub const fn is_secret(&self) -> bool {
        matches!(self.kind, FieldKind::Secret)
    }

    fn default_value(&self) -> Option<Value> {
        match &self.kind {
            FieldKind::Text { default } | FieldKind::Choice { default, .. } => {
                Some(Value::from(*default))
            }
            FieldKind::Number { default, .. } => Some(Value::from(*default)),
            FieldKind::Bool { default } => Some(Value::from(*default)),
            FieldKind::Secret => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError {
    pub key: &'static str,
    pub message: Text,
}

impl ProfileSchema {
    pub fn defaults(&self) -> Config {
        self.fields
            .iter()
            .filter_map(|f| Some((f.key.to_owned(), f.default_value()?)))
            .collect()
    }

    /// Fills in what is missing (profiles saved by older versions) and drops any
    /// secret that slipped into the configuration.
    pub fn normalize(&self, config: &mut Config) {
        for field in self.fields {
            match field.default_value() {
                Some(default) => {
                    let valid = config
                        .get(field.key)
                        .is_some_and(|v| same_type(v, &default));
                    if !valid {
                        config.insert(field.key.to_owned(), default);
                    }
                }
                None => {
                    config.remove(field.key);
                }
            }
        }
    }

    pub fn is_visible(&self, field: &Field, config: &Config) -> bool {
        field
            .visible_if
            .is_none_or(|(key, value)| config.get(key).and_then(Value::as_str) == Some(value))
    }

    /// `has_secret` says whether a secret field has a value, typed now or saved before.
    pub fn validate(
        &self,
        config: &Config,
        has_secret: impl Fn(&'static str) -> bool,
    ) -> Vec<FieldError> {
        const REQUIRED: Text = Text::new(
            "Este campo es obligatorio",
            "Aquest camp és obligatori",
            "This field is required",
        );
        const RANGE: Text = Text::new(
            "Valor fuera de rango",
            "Valor fora de rang",
            "Value out of range",
        );
        const CHOICE: Text = Text::new("Opción no válida", "Opció no vàlida", "Invalid option");
        let mut errors = Vec::new();
        for field in self.fields {
            if !self.is_visible(field, config) {
                continue;
            }
            let value = config.get(field.key);
            let message = match &field.kind {
                FieldKind::Text { .. } => {
                    let empty = value
                        .and_then(Value::as_str)
                        .is_none_or(|s| s.trim().is_empty());
                    (field.required && empty).then_some(REQUIRED)
                }
                FieldKind::Secret => (field.required && !has_secret(field.key)).then_some(REQUIRED),
                FieldKind::Number { min, max, .. } => value
                    .and_then(Value::as_i64)
                    .is_none_or(|n| n < *min || n > *max)
                    .then_some(RANGE),
                FieldKind::Choice { options, .. } => value
                    .and_then(Value::as_str)
                    .is_none_or(|v| !options.iter().any(|(id, _)| *id == v))
                    .then_some(CHOICE),
                FieldKind::Bool { .. } => None,
            };
            if let Some(message) = message {
                errors.push(FieldError {
                    key: field.key,
                    message,
                });
            }
        }
        errors
    }
}

fn same_type(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(_)) => a.is_i64(),
        _ => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SCHEMA: ProfileSchema = ProfileSchema {
        fields: &[
            Field::new(
                "mode",
                Text::same("mode"),
                FieldKind::Choice {
                    default: "fields",
                    options: &[("fields", Text::same("f")), ("url", Text::same("u"))],
                },
            ),
            Field::new("host", Text::same("host"), FieldKind::Text { default: "" })
                .required()
                .visible_if("mode", "fields"),
            Field::new("url", Text::same("url"), FieldKind::Secret)
                .required()
                .visible_if("mode", "url"),
            Field::new(
                "port",
                Text::same("port"),
                FieldKind::Number {
                    default: 1,
                    min: 1,
                    max: 65535,
                },
            ),
        ],
    };

    #[test]
    fn validates_only_visible_fields() {
        let mut config = SCHEMA.defaults();
        let keys = |c: &Config, secret: bool| {
            SCHEMA
                .validate(c, |_| secret)
                .iter()
                .map(|e| e.key)
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&config, false), ["host"]);
        config.insert("mode".into(), "url".into());
        assert_eq!(keys(&config, false), ["url"]);
        assert!(keys(&config, true).is_empty());
        config.insert("port".into(), 70000.into());
        assert_eq!(keys(&config, true), ["port"]);
    }

    #[test]
    fn normalize_fills_gaps_and_drops_secrets() {
        let mut config = Config::new();
        config.insert("port".into(), "texto".into());
        config.insert("url".into(), "redis://:secret@host".into());
        config.insert("host".into(), "db".into());
        SCHEMA.normalize(&mut config);
        assert_eq!(config["port"], 1);
        assert_eq!(config["host"], "db");
        assert!(!config.contains_key("url"));
    }
}
