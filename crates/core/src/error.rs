use std::path::PathBuf;

use crate::text::Text;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("the user's configuration folder was not found")]
    NoConfigDir,
    #[error("disk error in {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the data could not be serialized: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("{path} was written by a newer version of ThunderDB (format {found})")]
    NewerFormat { path: PathBuf, found: u32 },
    #[error("system keyring: {0}")]
    Keyring(String),
}

impl CoreError {
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Error ready to show to the user: a translated title and the technical detail as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiError {
    pub title: Text,
    pub detail: String,
    /// Hint from the server (e.g. PostgreSQL's HINT).
    pub hint: Option<String>,
    /// Position of the error inside the query, in bytes.
    pub position: Option<usize>,
}

impl UiError {
    pub fn new(title: Text, detail: impl ToString) -> Self {
        Self {
            title,
            detail: detail.to_string(),
            hint: None,
            position: None,
        }
    }
}
