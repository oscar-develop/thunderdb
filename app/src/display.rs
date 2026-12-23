//! Finding the screen on Linux. WSL says in `WAYLAND_DISPLAY` that there is a Wayland screen, but
//! its socket may not be in `XDG_RUNTIME_DIR`, where every program looks for it: systemd mounts
//! that folder again and hides it. Without this the window doesn't open.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where WSL really leaves the socket.
const WSLG: &str = "/mnt/wslg/runtime-dir";

/// The change `WAYLAND_DISPLAY` needs.
#[derive(Debug, PartialEq, Eq)]
enum Fix {
    /// It takes a whole path too.
    Set(PathBuf),
    /// Without it, the X11 screen is used.
    Remove,
}

fn fix(
    wayland: &Path,
    runtime_dir: Option<&Path>,
    x11: bool,
    exists: impl Fn(&Path) -> bool,
) -> Option<Fix> {
    // A whole path stays as it is when joined.
    let found = runtime_dir.is_some_and(|dir| exists(&dir.join(wayland)));
    if wayland.as_os_str().is_empty() || found || (wayland.is_absolute() && exists(wayland)) {
        return None;
    }
    let wslg = Path::new(WSLG).join(wayland.file_name()?);
    if exists(&wslg) {
        Some(Fix::Set(wslg))
    } else {
        x11.then_some(Fix::Remove)
    }
}

/// Starts the program again with the right screen if the one in the environment isn't there. It
/// only returns if there was nothing to change (or it couldn't be done).
pub fn ensure() {
    use std::os::unix::process::CommandExt;

    let var = |name: &str| std::env::var_os(name).filter(|v: &OsString| !v.is_empty());
    // An open socket handed over by another program: nothing to look for.
    if var("WAYLAND_SOCKET").is_some() {
        return;
    }
    let Some(wayland) = var("WAYLAND_DISPLAY").map(PathBuf::from) else {
        return;
    };
    let runtime_dir = var("XDG_RUNTIME_DIR").map(PathBuf::from);
    let x11 = var("DISPLAY").is_some();
    let Some(fix) = fix(&wayland, runtime_dir.as_deref(), x11, Path::exists) else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut again = std::process::Command::new(exe);
    again.args(std::env::args_os().skip(1));
    match fix {
        Fix::Set(path) => again.env("WAYLAND_DISPLAY", path),
        Fix::Remove => again.env_remove("WAYLAND_DISPLAY"),
    };
    // The same process goes on with the new environment; here only comes back an error.
    let error = again.exec();
    eprintln!("the screen could not be changed: {error}");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(wayland: &str, x11: bool, there: &[&str]) -> Option<Fix> {
        let dir = Some(Path::new("/run/user/1000/"));
        fix(Path::new(wayland), dir, x11, |p| {
            there.iter().any(|t| Path::new(t) == p)
        })
    }

    #[test]
    fn the_screen_is_looked_for_where_wsl_leaves_it() {
        let wslg = "/mnt/wslg/runtime-dir/wayland-0";
        let set = || Some(Fix::Set(wslg.into()));
        assert_eq!(fixed("wayland-0", true, &[wslg]), set());
        assert_eq!(fixed("wayland-0", false, &[wslg]), set());
        // Where it should be, or already changed: it isn't started over and over.
        assert_eq!(
            fixed("wayland-0", true, &["/run/user/1000/wayland-0", wslg]),
            None
        );
        assert_eq!(fixed(wslg, true, &[wslg]), None);
        // Nowhere: X11 if there is one, and if not, let it fail with its own message.
        assert_eq!(fixed("wayland-0", true, &[]), Some(Fix::Remove));
        assert_eq!(fixed("wayland-0", false, &[]), None);
        assert_eq!(fixed("", true, &[]), None);
    }
}
