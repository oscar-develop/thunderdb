//! Whether the system can show a window to choose files. On Linux it is the desktop portal that
//! opens it, or `zenity` without one. With neither (a WSL just installed, a minimal desktop) the
//! dialog library answers the same as if the user had cancelled, and nothing would be seen.

use std::path::{Path, PathBuf};

/// There is nothing in the system to open the window with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoChooser;

/// What was chosen, or `None` if it was cancelled.
pub type Answer = Result<Option<PathBuf>, NoChooser>;

/// A dialog that starts in a folder, with a name for the file. Without them, where the system
/// wants and with none.
pub async fn dialog(dir: Option<PathBuf>, name: &str) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new();
    // The library gives `zenity` only the name: with the whole path there, it starts in its
    // folder. The portal wouldn't take one.
    #[cfg(target_os = "linux")]
    if portal().await.is_err() {
        let home = || std::env::var_os("HOME").map(PathBuf::from);
        return match dir.or_else(home) {
            Some(dir) => dialog.set_file_name(dir.join(name).to_string_lossy()),
            None => dialog.set_file_name(name),
        };
    }
    if let Some(dir) = dir {
        dialog = dialog.set_directory(dir);
    }
    if !name.is_empty() {
        dialog = dialog.set_file_name(name);
    }
    dialog
}

/// Tells a cancelled dialog from one that was never shown.
pub async fn answer(picked: Option<rfd::FileHandle>) -> Answer {
    match picked {
        Some(file) => Ok(Some(file.path().to_owned())),
        None if available().await => Ok(None),
        None => Err(NoChooser),
    }
}

/// Where to save, with the extension of the `name` proposed if the user wrote none: some versions
/// of `zenity` don't show that name. Not over a file that the dialog hasn't asked about.
pub async fn answer_to_save(picked: Option<rfd::FileHandle>, name: &str) -> Answer {
    Ok(answer(picked).await?.map(|path| complete(path, name)))
}

fn complete(path: PathBuf, name: &str) -> PathBuf {
    match Path::new(name).extension() {
        Some(extension) if path.extension().is_none() => {
            let whole = path.with_extension(extension);
            if whole.exists() { path } else { whole }
        }
        _ => path,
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

#[cfg(test)]
mod tests {
    use super::complete;

    #[test]
    fn the_extension_is_added_if_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        assert_eq!(complete(at("a"), "b.zip"), at("a.zip"));
        assert_eq!(complete(at("a.tar"), "b.zip"), at("a.tar"));
        assert_eq!(complete(at("a"), "b"), at("a"));
        std::fs::write(at("c.zip"), "").unwrap();
        assert_eq!(complete(at("c"), "b.zip"), at("c"));
    }
}
