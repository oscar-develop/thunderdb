//! New versions: checking for them and installing them, when this copy was installed in a way that
//! allows it.
//!
//! The check asks GitHub for the latest published release (without user data): first the
//! releases page, which tells it with a redirect and has no hourly limit, and the API if that
//! fails. Nothing is downloaded until the user asks for it. Then the file of the new version is
//! downloaded, checked against the release's `SHA256SUMS.txt` and installed:
//!
//! - Windows: the installer runs in silent mode; it closes ThunderDB, updates it and opens it again.
//! - `.deb`: `apt-get` installs it. The system asks for the password in its own window or, if
//!   there is nothing for that (WSL), `sudo` does in a terminal. It never goes through here.
//! - AppImage and macOS: the file or the app is replaced by the new one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use sha2::{Digest, Sha256};
use thunderdb_core::link::Waker;
use tokio::sync::oneshot;

use crate::i18n::{self, tr};

/// The program's name, as in the files of a release.
const APP: &str = "ThunderDB";
/// Its executable, and its package on Linux.
const BIN: &str = "thunderdb";
/// Public repository the releases come from.
pub const REPO: &str = "oscar-develop/thunderdb";
/// The repository's page.
pub const REPO_URL: &str = "https://github.com/oscar-develop/thunderdb";
/// Page with all the ways to download.
pub const DOWNLOAD_PAGE: &str = "https://thundercode.es/thunderdb";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Without the tag's `v`: `0.2.0`.
    pub version: String,
    /// The release's page on GitHub, with what's new.
    pub notes_url: String,
}

/// Version of this executable.
pub fn current() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// What a check found: `Ok(None)` is "you have the latest one"; `Err` says why it couldn't be
/// checked (no connection, GitHub limit…).
pub type Checked = Result<Option<Release>, String>;

/// Asks for the latest release in the background.
pub fn check(runtime: &tokio::runtime::Handle, waker: Waker) -> oneshot::Receiver<Checked> {
    let (tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let found = match latest(REPO).await {
            Ok(found) => {
                let mut newer = found.filter(|r| is_newer(&r.version, current()));
                if let Some(release) = &newer
                    && let Some(file) = Install::detect().file()
                    && !is_published(&release.version, &file).await
                {
                    log::info!("{} doesn't have {file} yet", release.version);
                    newer = None;
                }
                Ok(newer)
            }
            Err(e) => {
                log::info!("could not check for a new version: {e:#}");
                Err(format!("{e:#}"))
            }
        };
        let _ = tx.send(found);
        waker();
    });
    rx
}

/// Whether a release has a file. The macOS one is added some time after the others. If it can't
/// be known, it is taken as there.
async fn is_published(version: &str, file: &str) -> bool {
    let sums = async {
        client(reqwest::redirect::Policy::limited(10))?
            .get(format!(
                "{REPO_URL}/releases/download/v{version}/SHA256SUMS.txt"
            ))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await
    };
    sums.await
        .map_or(true, |sums| expected_hash(&sums, file).is_some())
}

fn client(redirects: reqwest::redirect::Policy) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("ThunderDB/", env!("CARGO_PKG_VERSION")))
        .redirect(redirects)
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30))
        .build()
}

async fn latest(repo: &str) -> anyhow::Result<Option<Release>> {
    match latest_from_page(repo).await {
        Ok(found) => Ok(found),
        Err(e) => {
            log::info!("the releases page didn't answer ({e:#}), asking the API");
            latest_from_api(repo).await
        }
    }
}

/// `github.com/<repo>/releases/latest` redirects to the latest release's page, or to the list
/// of releases if none has been published.
async fn latest_from_page(repo: &str) -> anyhow::Result<Option<Release>> {
    let response = client(reqwest::redirect::Policy::none())?
        .get(format!("https://github.com/{repo}/releases/latest"))
        .send()
        .await?;
    if !response.status().is_redirection() {
        bail!("unexpected answer {}", response.status());
    }
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow!("no address in the redirect"))?;
    Ok(release_from_location(location))
}

fn release_from_location(location: &str) -> Option<Release> {
    let tag = location.rsplit_once("/releases/tag/")?.1;
    let tag = tag.split(['?', '#']).next().unwrap_or_default();
    if tag.is_empty() {
        return None;
    }
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        notes_url: location.to_owned(),
    })
}

async fn latest_from_api(repo: &str) -> anyhow::Result<Option<Release>> {
    let response = client(reqwest::redirect::Policy::limited(5))?
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    // No release has been published yet.
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let body = response.error_for_status()?.text().await?;
    Ok(parse_release(&body))
}

fn parse_release(body: &str) -> Option<Release> {
    let json: serde_json::Value = serde_json::from_str(body).ok()?;
    let tag = json.get("tag_name")?.as_str()?;
    let notes_url = json
        .get("html_url")
        .and_then(|u| u.as_str())
        .unwrap_or_default()
        .to_owned();
    Some(Release {
        version: tag.trim_start_matches(['v', 'V']).to_owned(),
        notes_url,
    })
}

/// `1.10.0` is newer than `1.9.3`. A pre-release (`1.2.0-beta.1`) is never offered.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    if candidate.contains('-') {
        return false;
    }
    match (numbers(candidate), numbers(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let core = version.trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next().unwrap_or_default();
    let mut out = [0; 3];
    for (i, part) in core.split('.').enumerate() {
        *out.get_mut(i)? = part.parse().ok()?;
    }
    Some(out)
}

/// How this copy was installed, which decides how it can update itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
    /// With the Windows installer: for this user, or for everyone (in Program Files).
    Installer { all_users: bool },
    /// With the package of Debian and Ubuntu.
    Deb,
    /// This AppImage.
    AppImage(PathBuf),
    /// This `.app` of macOS.
    MacApp(PathBuf),
    /// MSI, portable ZIP, `.tar.gz` or a development build: the download page is opened.
    Other,
}

impl Install {
    pub fn detect() -> Self {
        let Ok(exe) = std::env::current_exe() else {
            return Self::Other;
        };
        if cfg!(windows) {
            Self::on_windows(&exe)
        } else if cfg!(target_os = "macos") {
            mac_app(&exe).map_or(Self::Other, Self::MacApp)
        } else {
            let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
            Self::on_linux(&exe, var("APPIMAGE"), var("APPDIR"), Path::is_file)
        }
    }

    fn on_windows(exe: &Path) -> Self {
        // Inno Setup leaves its uninstaller next to the program; the MSI doesn't.
        let Some(dir) = exe
            .parent()
            .filter(|dir| dir.join("unins000.exe").is_file())
        else {
            return Self::Other;
        };
        let per_user = std::env::var_os("LOCALAPPDATA").is_some_and(|local| dir.starts_with(local));
        Self::Installer {
            all_users: !per_user,
        }
    }

    fn on_linux(
        exe: &Path,
        image: Option<PathBuf>,
        mounted: Option<PathBuf>,
        is_file: impl Fn(&Path) -> bool,
    ) -> Self {
        // Another AppImage may have started this program: it has to be the one that holds it.
        if let (Some(image), Some(mounted)) = (image, mounted)
            && exe.starts_with(&mounted)
            && is_file(&image)
        {
            return Self::AppImage(image);
        }
        let package = Path::new("/var/lib/dpkg/info").join(format!("{BIN}.list"));
        if exe == installed() && is_file(&package) {
            return Self::Deb;
        }
        Self::Other
    }

    /// The file of a release that updates this copy, for this processor.
    pub fn file(&self) -> Option<String> {
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        match self {
            Self::Installer { .. } => Some(format!("{APP}-Setup-{arch}.exe")),
            Self::Deb => Some(format!("{APP}-linux-{arch}.deb")),
            Self::AppImage(_) => Some(format!("{APP}-linux-{arch}.AppImage")),
            Self::MacApp(_) => Some(format!("{APP}-macos-universal.dmg")),
            Self::Other => None,
        }
    }
}

/// Where the package leaves the program.
fn installed() -> PathBuf {
    Path::new("/usr/bin").join(BIN)
}

/// The `.app` an executable of macOS is in, if it can be replaced: not from the `.dmg` itself nor
/// from the hidden place macOS runs downloads from until they are moved.
fn mac_app(exe: &Path) -> Option<PathBuf> {
    let app = exe.ancestors().nth(3)?;
    let inside = exe.strip_prefix(app).ok()?;
    let fixed = app.starts_with("/Volumes") || app.to_string_lossy().contains("/AppTranslocation/");
    (app.extension()? == "app" && inside.starts_with("Contents/MacOS") && !fixed)
        .then(|| app.to_owned())
}

/// Bytes downloaded so far, and the total if known (else 0).
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Downloaded already: the system is installing it, maybe waiting for the password.
    pub installing: AtomicBool,
}

impl Progress {
    /// From 0 to 1, or `None` while the size is unknown.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| self.done.load(Ordering::Relaxed) as f32 / total as f32)
    }
}

/// Downloads and checks `version`, and installs it unless it has to be done with the program
/// closed. Gives what `finish` needs.
pub fn download(
    runtime: &tokio::runtime::Handle,
    waker: Waker,
    install: Install,
    version: String,
    progress: Arc<Progress>,
) -> oneshot::Receiver<Result<PathBuf, String>> {
    let (tx, rx) = oneshot::channel();
    runtime.spawn(async move {
        let result = async {
            let name = install
                .file()
                .ok_or_else(|| anyhow!("this copy cannot update itself"))?;
            let bytes = download_file(&version, &name, &progress, &waker).await?;
            progress.installing.store(true, Ordering::Relaxed);
            waker();
            match &install {
                Install::Deb => install_deb(&name, &bytes).await,
                Install::AppImage(image) => replace_image(image, &bytes).await,
                Install::MacApp(app) => replace_app(app, &bytes).await,
                Install::Installer { .. } | Install::Other => {
                    let path = std::env::temp_dir().join(format!("{APP}-{version}-{name}"));
                    write(&path, &bytes).await?;
                    Ok(path)
                }
            }
        };
        let result = result.await.map_err(|e| {
            log::warn!("could not update to version {version}: {e:#}");
            format!("{e:#}")
        });
        let _ = tx.send(result);
        waker();
    });
    rx
}

async fn write(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    tokio::fs::write(path, bytes)
        .await
        .with_context(|| format!("cannot write {}", path.display()))
}

async fn download_file(
    version: &str,
    name: &str,
    progress: &Progress,
    waker: &Waker,
) -> anyhow::Result<Vec<u8>> {
    let base = format!("{REPO_URL}/releases/download/v{version}");
    let client = client(reqwest::redirect::Policy::limited(10))?;
    let sums = client
        .get(format!("{base}/SHA256SUMS.txt"))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let expected = expected_hash(&sums, name)
        .ok_or_else(|| anyhow!("{name} is not in the release's SHA256SUMS.txt"))?;
    let mut response = client
        .get(format!("{base}/{name}"))
        .send()
        .await?
        .error_for_status()?;
    progress
        .total
        .store(response.content_length().unwrap_or(0), Ordering::Relaxed);
    let mut hasher = Sha256::new();
    let mut bytes = Vec::new();
    let mut shown = 0;
    while let Some(chunk) = response.chunk().await? {
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
        progress.done.store(bytes.len() as u64, Ordering::Relaxed);
        if bytes.len() - shown > 256 * 1024 {
            shown = bytes.len();
            waker();
        }
    }
    let found: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if found != expected {
        bail!("the download doesn't match its SHA-256");
    }
    Ok(bytes)
}

/// A new folder only this user can enter: what is installed as administrator can't be changed by
/// anyone else between checking it and installing it.
fn private_dir() -> anyhow::Result<PathBuf> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let name = format!("{BIN}-update-{}-{}", std::process::id(), now.as_nanos());
    let dir = std::env::temp_dir().join(name);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    // It fails if it exists already.
    builder
        .create(&dir)
        .with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Runs a program to the end. Its error is what it wrote.
async fn run(command: &mut tokio::process::Command) -> anyhow::Result<()> {
    let output = command.stdin(std::process::Stdio::null()).output().await?;
    if !output.status.success() {
        let text = String::from_utf8_lossy(&output.stderr);
        bail!("{}: {}", output.status, text.trim());
    }
    Ok(())
}

/// What installs the package, as administrator, with its path in `$1`. If one of the recommended
/// packages can't be downloaded, it goes without them.
const APT: &str = "export DEBIAN_FRONTEND=noninteractive; \
    apt-get install -y -o DPkg::Lock::Timeout=120 \"$1\" || \
    apt-get install -y -o DPkg::Lock::Timeout=120 --no-install-recommends \"$1\"";

async fn install_deb(name: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    let dir = private_dir()?;
    let file = dir.join(name);
    write(&file, bytes).await?;
    let asked = async {
        if !ask_in_a_window(&file).await? {
            ask_in_a_terminal(&dir, &file).await?;
        }
        anyhow::Ok(())
    };
    // The file stays, to install it by hand.
    asked
        .await
        .map_err(|e| anyhow!("{e:#}\nsudo apt install {}", file.display()))?;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    Ok(installed())
}

/// With the desktop's own window for the password. `false` if there is none.
async fn ask_in_a_window(file: &Path) -> anyhow::Result<bool> {
    let output = tokio::process::Command::new("pkexec")
        // The internal one asks in the terminal ThunderDB was started from, if any.
        .args(["--disable-internal-agent", "/bin/sh", "-c", APT, "sh"])
        .arg(file)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .await;
    let output = match output {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let text = String::from_utf8_lossy(&output.stderr);
    match output.status.code() {
        Some(0) => Ok(true),
        // No window to ask with, or no service behind it.
        Some(127) if !text.contains("Not authorized") => {
            log::info!("pkexec cannot ask for the password: {}", text.trim());
            Ok(false)
        }
        Some(126 | 127) => bail!("{}", tr(i18n::UPDATE_NOT_ALLOWED)),
        _ => bail!("{}", text.trim()),
    }
}

/// The longest the password is waited for in the terminal.
const TERMINAL_WAIT: Duration = Duration::from_secs(15 * 60);
/// A terminal that hasn't run anything by then is not going to.
const TERMINAL_START: Duration = Duration::from_secs(30);

/// With `sudo` in a terminal, which leaves its result in a file.
async fn ask_in_a_terminal(dir: &Path, file: &Path) -> anyhow::Result<()> {
    let script = dir.join("update.sh");
    let result = dir.join("result");
    let started = dir.join("started");
    let text = format!(
        "#!/bin/sh\n\
         : > {started}\n\
         code=1\n\
         finish() {{ echo $code > {result}.new; mv {result}.new {result}; }}\n\
         trap finish EXIT\n\
         trap 'exit 1' HUP INT TERM\n\
         echo {title}\necho\n\
         if sudo /bin/sh -c {apt} sh {file}; then code=0; else\n\
         echo; echo {failed}; read -r _\nfi\n",
        started = quoted(&started.to_string_lossy()),
        result = quoted(&result.to_string_lossy()),
        title = quoted(tr(i18n::UPDATE_TITLE)),
        apt = quoted(APT),
        file = quoted(&file.to_string_lossy()),
        failed = quoted(tr(i18n::UPDATE_ENTER)),
    );
    write(&script, text.as_bytes()).await?;
    make_executable(&script)?;
    open_terminal(&script)?;
    let start = std::time::Instant::now();
    loop {
        if let Ok(done) = tokio::fs::read_to_string(&result).await {
            if done.trim() == "0" {
                return Ok(());
            }
            bail!("{}", tr(i18n::UPDATE_NOT_ALLOWED));
        }
        let elapsed = start.elapsed();
        if elapsed > TERMINAL_WAIT || (elapsed > TERMINAL_START && !started.exists()) {
            bail!("{}", tr(i18n::UPDATE_NOT_ALLOWED));
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

#[cfg(target_os = "linux")]
fn open_terminal(script: &Path) -> std::io::Result<()> {
    crate::desktop::run_in_terminal(script)
}

#[cfg(not(target_os = "linux"))]
fn open_terminal(_script: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// For the shell to take it as it is.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// Puts the new AppImage where the old one is, whatever it is called. The old one stays open
/// until ThunderDB closes.
async fn replace_image(image: &Path, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    // It may be a link to the real file.
    let image = tokio::fs::canonicalize(image).await?;
    // In the same folder, so that it is replaced at once and never left halfway.
    let new = image.with_file_name(format!(".{BIN}-update"));
    write(&new, bytes).await?;
    let replaced = make_executable(&new).and_then(|()| std::fs::rename(&new, &image));
    if replaced.is_err() {
        let _ = tokio::fs::remove_file(&new).await;
    }
    replaced.with_context(|| format!("cannot replace {}", image.display()))?;
    Ok(image)
}

/// Replaces the `.app` by the one inside the `.dmg`.
async fn replace_app(app: &Path, bytes: &[u8]) -> anyhow::Result<PathBuf> {
    use tokio::process::Command;

    let dir = private_dir()?;
    let image = dir.join("update.dmg");
    let mounted = dir.join("mounted");
    // Next to the old one, to change them with a rename. They aren't `.app` yet, so that macOS
    // doesn't take them for more copies.
    let new = app.with_file_name(format!(".{BIN}-new"));
    let old = app.with_file_name(format!(".{BIN}-old"));
    write(&image, bytes).await?;
    let result = async {
        run(Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mounted)
            .arg(&image))
        .await
        .context("hdiutil")?;
        let _ = tokio::fs::remove_dir_all(&new).await;
        let copied = run(Command::new("/usr/bin/ditto")
            .arg(mounted.join(format!("{APP}.app")))
            .arg(&new))
        .await;
        let _ = run(Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&mounted))
        .await;
        copied.with_context(|| format!("cannot write next to {}", app.display()))?;
        run(Command::new("/usr/bin/codesign")
            .args(["--verify", "--strict"])
            .arg(&new))
        .await
        .context("codesign")?;
        let _ = tokio::fs::remove_dir_all(&old).await;
        tokio::fs::rename(app, &old)
            .await
            .with_context(|| format!("cannot replace {}", app.display()))?;
        if let Err(e) = tokio::fs::rename(&new, app).await {
            // The old one goes back to its place.
            let _ = tokio::fs::rename(&old, app).await;
            return Err(e).with_context(|| format!("cannot replace {}", app.display()));
        }
        Ok(app.to_owned())
    };
    let result = result.await;
    let _ = tokio::fs::remove_dir_all(&new).await;
    if result.is_ok() {
        let _ = tokio::fs::remove_dir_all(&old).await;
    }
    let _ = tokio::fs::remove_dir_all(&dir).await;
    result
}

/// The SHA-256 of `name` in a `SHA256SUMS.txt` (`<hash>  <name>` per line), in lower case.
fn expected_hash(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        (file.trim().trim_start_matches('*') == name).then(|| hash.to_ascii_lowercase())
    })
}

/// The last step, with ThunderDB closing: runs the installer, or opens the new version if it is
/// already installed. `path` is what `download` gave.
pub fn finish(install: &Install, path: &Path) -> std::io::Result<()> {
    let mut command = match install {
        Install::Installer { all_users } => {
            let mut command = std::process::Command::new(path);
            command.args([
                "/SILENT",
                "/SP-",
                "/SUPPRESSMSGBOXES",
                "/NORESTART",
                "/CLOSEAPPLICATIONS",
                // It opens it again, see `thunderdb.iss`.
                "/RELAUNCH=1",
                if *all_users {
                    "/ALLUSERS"
                } else {
                    "/CURRENTUSER"
                },
            ]);
            command
        }
        Install::MacApp(_) => {
            let mut command = std::process::Command::new("/usr/bin/open");
            // Another one, although this one hasn't finished closing.
            command.arg("-n").arg(path);
            command
        }
        Install::Deb | Install::AppImage(_) | Install::Other => {
            let mut command = std::process::Command::new(path);
            command
                .args(std::env::args_os().skip(1))
                // The old AppImage's.
                .env_remove("APPIMAGE")
                .env_remove("APPDIR")
                .env_remove("ARGV0")
                .env_remove("OWD")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            // Closing the terminal the old one was started from doesn't close the new one.
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut command, 0);
            command
        }
    };
    command.spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    use super::replace_image;
    #[cfg(target_os = "macos")]
    use super::{APP, BIN, replace_app};
    use super::{
        Install, Progress, download_file, expected_hash, is_newer, latest, mac_app, parse_release,
        release_from_location,
    };

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("1.10.0", "1.9.3"));
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("0.3.0-beta.1", "0.1.0"));
        assert!(!is_newer("nada", "0.1.0"));
        assert!(!is_newer("1.2.3.4", "0.1.0"));
    }

    #[test]
    fn release_from_github() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/o/r/releases/tag/v0.2.0","draft":false}"#;
        let release = parse_release(body).unwrap();
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.notes_url,
            "https://github.com/o/r/releases/tag/v0.2.0"
        );
        assert_eq!(parse_release("{}"), None);
    }

    #[test]
    fn release_from_the_redirect() {
        let release = release_from_location("https://github.com/o/r/releases/tag/v1.2.0").unwrap();
        assert_eq!(release.version, "1.2.0");
        assert_eq!(
            release.notes_url,
            "https://github.com/o/r/releases/tag/v1.2.0"
        );
        // Without releases it goes to the list.
        assert_eq!(
            release_from_location("https://github.com/o/r/releases"),
            None
        );
    }

    #[test]
    fn hash_of_a_file() {
        let sums = "AB12  ThunderDB-Setup-arm64.exe\ncd34  ThunderDB-Setup-x64.exe\r\n";
        assert_eq!(
            expected_hash(sums, "ThunderDB-Setup-x64.exe").as_deref(),
            Some("cd34")
        );
        assert_eq!(
            expected_hash(sums, "ThunderDB-Setup-arm64.exe").as_deref(),
            Some("ab12")
        );
        assert_eq!(expected_hash(sums, "ThunderDB-x64.msi"), None);
    }

    /// Against the real GitHub, with a repository that always has releases.
    #[test]
    #[ignore = "needs internet"]
    fn latest_from_github() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let release = runtime.block_on(latest("rust-lang/rust")).unwrap().unwrap();
        assert!(is_newer(&release.version, "0.1.0"), "{release:?}");
        assert!(release.notes_url.starts_with("https://github.com/"));
    }

    /// Downloads a published installer and checks it against the release's SHA-256.
    #[test]
    #[ignore = "needs internet"]
    fn installer_from_github() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let progress = Progress::default();
        let waker: thunderdb_core::link::Waker = std::sync::Arc::new(|| {});
        let name = "ThunderDB-Setup-x64.exe";
        let bytes = runtime
            .block_on(download_file("1.1.0", name, &progress, &waker))
            .unwrap();
        assert!(bytes.len() > 1_000_000, "{}", bytes.len());
        assert_eq!(progress.fraction(), Some(1.0));
    }

    #[test]
    fn how_it_was_installed_on_linux() {
        let is = |exe: &str, image: Option<&str>, files: &[&str]| {
            Install::on_linux(
                Path::new(exe),
                image.map(PathBuf::from),
                image.map(|_| PathBuf::from("/tmp/.mount_x")),
                |p| files.iter().any(|f| Path::new(f) == p),
            )
        };
        let package = "/var/lib/dpkg/info/thunderdb.list";
        let bin = "/usr/bin/thunderdb";
        assert_eq!(is(bin, None, &[package]), Install::Deb);
        // From another kind of package, or on its own.
        assert_eq!(is(bin, None, &[]), Install::Other);
        assert_eq!(is("/home/me/thunderdb", None, &[package]), Install::Other);
        let image = "/home/me/ThunderDB.AppImage";
        let inside = "/tmp/.mount_x/usr/bin/thunderdb";
        assert_eq!(
            is(inside, Some(image), &[image]),
            Install::AppImage(image.into())
        );
        // Started from another program that is an AppImage.
        assert_eq!(is(bin, Some(image), &[image, package]), Install::Deb);
    }

    #[test]
    fn the_app_of_macos() {
        let app = |exe: &str| mac_app(Path::new(exe));
        let inside = "Contents/MacOS/thunderdb";
        assert_eq!(
            app(&format!("/Applications/ThunderDB.app/{inside}")),
            Some("/Applications/ThunderDB.app".into())
        );
        assert_eq!(
            app(&format!("/Volumes/ThunderDB/ThunderDB.app/{inside}")),
            None
        );
        let moved = "/private/var/folders/x/T/AppTranslocation/Y/d/ThunderDB.app";
        assert_eq!(app(&format!("{moved}/{inside}")), None);
        assert_eq!(app("/Users/me/target/release/thunderdb"), None);
    }

    #[cfg(unix)]
    #[test]
    fn an_app_image_is_replaced_in_its_place() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("ThunderDB 1.AppImage");
        let link = dir.path().join("link");
        std::fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(replace_image(&link, b"new")).unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        // Nothing else is left.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// With a real `.dmg`, made here.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_app_is_replaced_by_the_one_in_the_dmg() {
        let dir = tempfile::tempdir().unwrap();
        let make = |app: &Path, version: &str| {
            let macos = app.join("Contents/MacOS");
            std::fs::create_dir_all(&macos).unwrap();
            std::fs::copy("/bin/echo", macos.join(BIN)).unwrap();
            let plist = format!(
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleExecutable</key>\
                 <string>{BIN}</string><key>CFBundleIdentifier</key><string>test.{BIN}</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>"
            );
            std::fs::write(app.join("Contents/Info.plist"), plist).unwrap();
            command("codesign", &["--force", "--sign", "-"], &[app]);
        };
        fn command(program: &str, args: &[&str], paths: &[&Path]) {
            let status = std::process::Command::new(program)
                .args(args)
                .args(paths)
                .status();
            assert!(status.unwrap().success(), "{program}");
        }
        let source = dir.path().join("source");
        make(&source.join(format!("{APP}.app")), "2.0.0");
        let dmg = dir.path().join("new.dmg");
        let options = [
            "create",
            "-quiet",
            "-fs",
            "HFS+",
            "-format",
            "UDZO",
            "-srcfolder",
        ];
        command("hdiutil", &options, &[&source, &dmg]);

        let folder = dir.path().join("Applications");
        // The user may have changed its name.
        let app = folder.join("My ThunderDB.app");
        make(&app, "1.0.0");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let bytes = std::fs::read(&dmg).unwrap();
        assert_eq!(runtime.block_on(replace_app(&app, &bytes)).unwrap(), app);
        let version = || std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert!(version().contains("2.0.0"));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);

        // One that can't be read leaves everything as it was.
        runtime
            .block_on(replace_app(&app, b"not a dmg"))
            .unwrap_err();
        assert!(version().contains("2.0.0"));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    }
}
