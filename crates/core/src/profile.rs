use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::module::{Config, Module, ModuleId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProfileId(Uuid);

impl ProfileId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }
}

impl std::fmt::Display for ProfileId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// Connection profile. Secrets are not here: they live in the system keyring.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: ProfileId,
    pub module: ModuleId,
    pub name: String,
    #[serde(default)]
    pub config: Config,
    /// Fields with a secret saved in the keyring (only their names).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub secrets: BTreeSet<String>,
    /// Shown first, in its own group of the sidebar.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
    /// Folder of the sidebar it is in; empty for none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

impl Profile {
    pub fn new(module: &dyn Module) -> Self {
        Self {
            id: ProfileId::random(),
            module: module.id(),
            name: String::new(),
            config: module.profile_schema().defaults(),
            secrets: BTreeSet::new(),
            favorite: false,
            folder: String::new(),
        }
    }

    pub fn str(&self, key: &str) -> &str {
        self.config
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    pub fn int(&self, key: &str) -> i64 {
        self.config
            .get(key)
            .and_then(Value::as_i64)
            .unwrap_or_default()
    }

    pub fn bool(&self, key: &str) -> bool {
        self.config
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or_default()
    }
}
