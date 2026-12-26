//! What is opened outside the window on Linux: links, folders, files and terminals. Each desktop
//! has its own programs for it, and WSL has none: there it is Windows that opens them.
//!
//! Nothing here waits. What can't be opened is shown in a dialog, with its address to copy it:
//! without that, a click would do nothing.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use eframe::egui::{Context, OpenUrl, OutputCommand, RichText};

use crate::i18n::{self, tr};
use crate::theme::{dialog, palette};

/// A program that fails later than this had already opened something.
const FAILS_WITHIN: Duration = Duration::from_secs(10);

static WINDOW: OnceLock<Context> = OnceLock::new();
/// The dialog on screen, until the user closes it.
static NOTICE: Mutex<Option<Notice>> = Mutex::new(None);

#[derive(Clone)]
struct Notice {
    title: &'static str,
    help: &'static str,
    /// What there is to copy.
    text: String,
}

/// To be able to show the dialog from the threads that wait for the programs.
pub fn init(ctx: &Context) {
    let _ = WINDOW.set(ctx.clone());
    if wsl().is_some() {
        tell_the_screen();
    }
}

/// The keyring asks for its password in a window of another program, which the system starts.
/// Desktops tell it the screen when the session starts; on WSL nobody does, and it fails.
fn tell_the_screen() {
    let Some(program) = which("dbus-update-activation-environment") else {
        return;
    };
    let mut command = Command::new(program);
    command.arg("--systemd").args(
        ["DISPLAY", "WAYLAND_DISPLAY"]
            .into_iter()
            .filter(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty())),
    );
    if let Err(e) = start(command, None) {
        log::warn!("the system was not told the screen: {e}");
    }
}

fn failed(what: String) {
    notice(
        tr(i18n::OPEN_FAILED_OUTSIDE),
        tr(i18n::OPEN_FAILED_HELP),
        what,
    );
}

/// Shows a dialog with a text to copy.
pub fn notice(title: &'static str, help: &'static str, text: String) {
    let notice = Notice { title, help, text };
    *NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = Some(notice);
    if let Some(ctx) = WINDOW.get() {
        ctx.request_repaint();
    }
}

/// Opens the links clicked in this frame, instead of egui, and shows the dialog if one failed.
pub fn ui(ctx: &Context) {
    let mut links = Vec::new();
    ctx.output_mut(|output| {
        output.commands.retain(|command| match command {
            OutputCommand::OpenUrl(OpenUrl { url, .. }) => {
                links.push(url.clone());
                false
            }
            _ => true,
        });
    });
    for link in links {
        open_link(&link);
    }
    let mut shown = NOTICE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(Notice { title, help, text }) = shown.clone() else {
        return;
    };
    let mut close = false;
    let modal = dialog(ctx, "not opened").show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading(title);
        ui.add_space(6.0);
        ui.label(RichText::new(help).color(palette(ui).muted));
        ui.add_space(6.0);
        ui.label(RichText::new(&text).monospace());
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button(tr(i18n::COPY)).clicked() {
                ui.ctx().copy_text(text.clone());
                close = true;
            }
            close |= ui.button(tr(i18n::CLOSE)).clicked();
        });
    });
    if close || modal.should_close() {
        *shown = None;
    }
}

/// The WSL distribution this runs in, if it is one.
fn wsl() -> Option<OsString> {
    std::env::var_os("WSL_DISTRO_NAME").filter(|name| !name.is_empty())
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| p.is_file())
}

/// A program of Windows, seen from WSL. It may not be in the `PATH`: that can be turned off.
fn windows_program(name: &str) -> Option<Command> {
    let exe = which(name).or_else(|| {
        ["/mnt/c/Windows/System32", "/mnt/c/Windows"]
            .iter()
            .map(|dir| Path::new(dir).join(name))
            .find(|p| p.is_file())
    })?;
    let mut command = Command::new(&exe);
    // A folder of Linux isn't one that every program of Windows can start in.
    if let Some(dir) = exe.parent() {
        command.current_dir(dir);
    }
    Some(command)
}

/// How Windows calls a path of WSL: `/mnt/c/x` is `C:\x`, and the rest is in a network folder.
fn windows_path(path: &Path, distro: &OsStr) -> String {
    let path = path.to_string_lossy();
    let mut parts = path.trim_start_matches('/').splitn(3, '/');
    if let (Some("mnt"), Some(drive)) = (parts.next(), parts.next())
        && drive.len() == 1
        && drive.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        let rest = parts.next().unwrap_or_default().replace('/', "\\");
        return format!("{}:\\{rest}", drive.to_ascii_uppercase());
    }
    let distro = distro.to_string_lossy();
    format!("\\\\wsl.localhost\\{distro}{}", path.replace('/', "\\"))
}

fn missing() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, tr(i18n::NOTHING_TO_OPEN_WITH))
}

/// Starts a program and waits for it in another thread, which also takes it off the process
/// list when it ends. `what` is shown if it fails.
fn start(mut command: Command, what: Option<String>) -> io::Result<()> {
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let ok = child.wait().is_ok_and(|status| status.success());
        if let Some(what) = what
            && !ok
            && started.elapsed() < FAILS_WITHIN
        {
            log::warn!("{:?} could not open {what}", command.get_program());
            failed(what);
        }
    });
    Ok(())
}

/// Opens a web page in the browser.
fn open_link(url: &str) {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        log::warn!("not a web address: {url}");
        return;
    }
    let shown = Some(url.to_owned());
    let result = match browser() {
        Some(mut command) => {
            command.arg(url);
            start(command, shown)
        }
        None => Err(missing()),
    };
    if let Err(e) = result {
        log::warn!("could not open {url}: {e}");
        failed(url.to_owned());
    }
}

/// `$BROWSER`, the one of Windows on WSL, the desktop's, or any that is installed.
fn browser() -> Option<Command> {
    if let Some(chosen) = std::env::var_os("BROWSER") {
        let chosen = chosen.to_string_lossy().into_owned();
        // It can be a list, and each one a command with arguments: only simple ones are used.
        let first = chosen
            .split(':')
            .find(|name| !name.is_empty() && (which(name).is_some() || Path::new(name).is_file()));
        if let Some(program) = first {
            return Some(Command::new(program));
        }
    }
    if wsl().is_some()
        && let Some(mut command) = windows_program("rundll32.exe")
    {
        // Not `cmd /c start`: that one would read the `&` of the address as another command.
        command.arg("url.dll,FileProtocolHandler");
        return Some(command);
    }
    [
        "xdg-open",
        "sensible-browser",
        "x-www-browser",
        "firefox",
        "chromium",
        "google-chrome",
    ]
    .into_iter()
    .find_map(which)
    .map(Command::new)
}

/// Opens a folder in the file explorer.
pub fn open_folder(dir: &Path) -> io::Result<()> {
    if let Some(distro) = wsl()
        && let Some(mut command) = windows_program("explorer.exe")
    {
        command.arg(windows_path(dir, &distro));
        // It returns 1 even when it works.
        return start(command, None);
    }
    xdg_open(dir)
}

/// Shows a file selected in the file explorer, or at least its folder.
pub fn reveal(path: &Path) -> io::Result<()> {
    if let Some(distro) = wsl()
        && let Some(mut command) = windows_program("explorer.exe")
    {
        // Apart: together, a path with spaces would put the quotes around both, and it opens Documents.
        command.arg("/select,").arg(windows_path(path, &distro));
        return start(command, None);
    }
    open_folder(path.parent().unwrap_or(path))
}

/// Opens a file with the system's default program for it.
pub fn open_file(path: &Path) -> io::Result<()> {
    if let Some(distro) = wsl()
        && let Some(mut command) = windows_program("rundll32.exe")
    {
        command
            .arg("shell32.dll,ShellExec_RunDLL")
            .arg(windows_path(path, &distro));
        return start(command, None);
    }
    xdg_open(path)
}

fn xdg_open(path: &Path) -> io::Result<()> {
    let mut command = Command::new(which("xdg-open").ok_or_else(missing)?);
    command.arg(path);
    start(command, Some(path.display().to_string()))
}

/// The terminals known, with what each wants before the command to run.
const TERMINALS: [(&str, Option<&str>); 13] = [
    ("x-terminal-emulator", Some("-e")),
    ("ptyxis", Some("--")),
    ("gnome-terminal", Some("--")),
    ("kgx", Some("-e")),
    ("konsole", Some("-e")),
    ("xfce4-terminal", Some("-e")),
    ("mate-terminal", Some("-e")),
    ("tilix", Some("-e")),
    ("alacritty", Some("-e")),
    ("ghostty", Some("-e")),
    ("kitty", None),
    ("foot", None),
    ("xterm", Some("-e")),
];

/// Opens a terminal in a folder.
pub fn open_terminal(dir: &Path) -> io::Result<()> {
    if let Some(command) = windows_terminal(|wsl| {
        wsl.arg("--cd").arg(dir);
    }) {
        return start(command, None);
    }
    let name = TERMINALS.iter().find_map(|(name, _)| which(name));
    let mut command = Command::new(name.ok_or_else(missing)?);
    command.current_dir(dir);
    start(command, None)
}

/// Runs a script in a terminal of its own, for what has to be asked to the user there.
pub fn run_in_terminal(script: &Path) -> io::Result<()> {
    if let Some(command) = windows_terminal(|wsl| {
        wsl.arg("-e").arg(script);
    }) {
        return start(command, None);
    }
    let (terminal, flag) = TERMINALS
        .iter()
        .find_map(|(name, flag)| Some((which(name)?, *flag)))
        .ok_or_else(missing)?;
    let mut command = Command::new(terminal);
    command.args(flag).arg(script);
    start(command, None)
}

/// On WSL, a console window of Windows with this same distribution and user. `conhost` is given
/// the command as it is; other ways go through a shell that would read the `&` or `;` of a path.
/// It isn't started directly: as it would get our input and output, it would show no window and
/// end at once. Through `rundll32` it starts as from the desktop.
fn windows_terminal(rest: impl FnOnce(&mut Command)) -> Option<Command> {
    let distro = wsl()?;
    let mut command = windows_program("rundll32.exe")?;
    command
        .arg("shell32.dll,ShellExec_RunDLL")
        .args(["conhost.exe", "wsl.exe", "-d"])
        .arg(distro);
    if let Some(user) = std::env::var_os("USER").filter(|user| !user.is_empty()) {
        command.arg("-u").arg(user);
    }
    rest(&mut command);
    Some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_as_windows_calls_them() {
        let path = |p: &str| windows_path(Path::new(p), OsStr::new("Ubuntu-24.04"));
        assert_eq!(path("/mnt/c/Users/me/a b"), "C:\\Users\\me\\a b");
        assert_eq!(path("/mnt/d"), "D:\\");
        assert_eq!(
            path("/home/me/repo"),
            "\\\\wsl.localhost\\Ubuntu-24.04\\home\\me\\repo"
        );
        // Not a drive.
        assert_eq!(
            path("/mnt/data/x"),
            "\\\\wsl.localhost\\Ubuntu-24.04\\mnt\\data\\x"
        );
    }
}
