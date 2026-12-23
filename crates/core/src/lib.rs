//! ThunderDB core.
//!
//! Nothing in this crate (or in the logic crates) knows about the interface: the graphics
//! framework can be changed, or a CLI added, without touching it.

pub mod error;
pub mod folders;
pub mod history;
pub mod json;
pub mod layout;
pub mod link;
pub mod module;
pub mod profile;
pub mod search;
pub mod secrets;
pub mod settings;
pub mod storage;
pub mod store;
pub mod text;
pub mod tree;
pub mod url;
pub mod value;

pub use error::{CoreError, UiError};
pub use module::{Module, ModuleId};
pub use profile::{Profile, ProfileId};
pub use text::{Lang, Text};
