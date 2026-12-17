//! Module registry and the contract of their views.

use std::collections::HashMap;
use std::future::Future;
use std::time::Duration;

use eframe::egui;
use thunderdb_core::history::History;
use thunderdb_core::layout::Layout;
use thunderdb_core::link::Waker;
use thunderdb_core::secrets::Secret;
use thunderdb_core::{Module, Profile, UiError};
use tokio::sync::oneshot;

use crate::i18n;
use crate::modules::{
    gallery::{GalleryUi, Scene},
    mongo::MongoUi,
    postgres::PostgresUi,
    redis::RedisUi,
};

/// The application's modules, in sidebar order. Adding one is adding a line.
pub fn modules(gallery: Option<Scene>) -> Vec<Box<dyn ModuleUi>> {
    let mut modules: Vec<Box<dyn ModuleUi>> =
        vec![Box::new(RedisUi), Box::new(PostgresUi), Box::new(MongoUi)];
    if let Some(scene) = gallery {
        modules.push(Box::new(GalleryUi { scene }));
    }
    modules
}

/// What a module needs from the application to work in the background.
#[derive(Clone)]
pub struct AppCx {
    pub runtime: tokio::runtime::Handle,
    pub waker: Waker,
}

/// Connection test in progress: server version or error. Dropping it cancels it.
pub type Probe = oneshot::Receiver<Result<String, UiError>>;

pub fn spawn_probe(
    cx: &AppCx,
    work: impl Future<Output = Result<String, UiError>> + Send + 'static,
) -> Probe {
    let (mut tx, rx) = oneshot::channel();
    let waker = cx.waker.clone();
    cx.runtime.spawn(async move {
        tokio::select! {
            result = work => {
                let _ = tx.send(result);
                waker();
            }
            () = tx.closed() => {}
        }
    });
    rx
}

/// Visual part of a module. Its logic and its description are in `module()`.
pub trait ModuleUi {
    fn module(&self) -> &dyn Module;

    /// Opens a connection. It must not block: connecting is the job of a tokio task.
    fn open(
        &self,
        profile: &Profile,
        secrets: HashMap<String, Secret>,
        cx: &AppCx,
    ) -> Box<dyn ConnectionView>;

    /// Tests the data without opening a tab.
    fn probe(&self, _profile: &Profile, _secrets: HashMap<String, Secret>, cx: &AppCx) -> Probe {
        spawn_probe(cx, async { Err(UiError::new(i18n::NOT_YET, "")) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnStatus {
    Idle,
    Busy,
    Connected,
}

/// An open connection tab. Dropping it closes the connection.
pub trait ConnectionView {
    /// Reads pending events within the given time. `true` if there are more left.
    fn poll(&mut self, budget: Duration) -> bool;

    fn ui(&mut self, ui: &mut egui::Ui);

    fn status(&self) -> ConnStatus;

    /// For the tests: whatever the connection opens on its own is connected and idle.
    #[cfg(test)]
    fn settled(&self) -> bool {
        true
    }

    /// Reason to ask for confirmation before closing (unsaved changes or an unfinished transaction).
    fn close_guard(&self) -> Option<String> {
        None
    }

    /// Hands over the connection's saved history and the maximum number of entries.
    fn set_history(&mut self, _saved: History, _limit: usize) {}

    /// History to save, if it changed since last time.
    fn take_history(&mut self) -> Option<History> {
        None
    }

    /// Hands over the profile's saved interface preferences.
    fn set_layout(&mut self, _saved: Layout) {}

    /// Preferences to save, if they changed.
    fn take_layout(&mut self) -> Option<Layout> {
        None
    }
}
