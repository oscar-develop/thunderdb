//! Whether the system can show a window to choose files. On Linux it is the desktop portal that
//! opens it, or `zenity` without one. With neither (a WSL just installed, a minimal desktop) the
//! dialog library answers the same as if the user had cancelled, and nothing would be seen.

use std::path::PathBuf;

/// There is nothing in the system to open the window with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoChooser;

/// What was chosen, or `None` if it was cancelled.
pub type Answer = Result<Option<PathBuf>, NoChooser>;

/// Tells a cancelled dialog from one that was never shown.
pub async fn answer(picked: Option<rfd::FileHandle>) -> Answer {
    match picked {
        Some(file) => Ok(Some(file.path().to_owned())),
        None if available().await => Ok(None),
        None => Err(NoChooser),
    }
}

#[cfg(not(target_os = "linux"))]
async fn available() -> bool {
    true
}

#[cfg(target_os = "linux")]
async fn available() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    if std::env::split_paths(&path).any(|dir| dir.join("zenity").is_file()) {
        return true;
    }
    match portal().await {
        Ok(()) => true,
        Err(e) => {
            log::warn!("no window to choose files: no zenity, and the portal says: {e}");
            false
        }
    }
}

/// Asks the portal for the version of its file chooser. The portal can be there without one: it
/// needs another package, the one of each desktop.
#[cfg(target_os = "linux")]
async fn portal() -> zbus::Result<()> {
    let bus = zbus::Connection::session().await?;
    let portal = zbus::Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.DBus.Properties",
    )
    .await?;
    let _: zbus::zvariant::OwnedValue = portal
        .call("Get", &("org.freedesktop.portal.FileChooser", "version"))
        .await?;
    Ok(())
}
