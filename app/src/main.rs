// No console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod chooser;
mod connections;
// The same file as in ThunderGit: not everything in it is used here.
#[cfg(target_os = "linux")]
#[allow(dead_code)]
mod desktop;
mod devtools;
#[cfg(target_os = "linux")]
mod display;
mod help;
mod i18n;
mod modules;
mod perf;
mod preferences;
mod registry;
mod shell;
mod theme;
mod update;
mod widgets;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, IconData, ViewportBuilder};
use thunderdb_core::secrets::KeyringStore;
use thunderdb_core::storage;

use crate::modules::gallery::{SCENES, Scene};
use crate::shell::Shell;

#[derive(Default)]
struct Args {
    /// Adds the components module and opens it.
    gallery: Option<Scene>,
    /// Measures the cost of each frame with a million rows and exits.
    bench: bool,
    /// Saves a screenshot of the window and exits.
    screenshot: Option<PathBuf>,
    config_dir: Option<PathBuf>,
    /// Window size, so screenshots always come out the same.
    window: Option<[f32; 2]>,
    /// Clicks and text simulated before the screenshot.
    steps: Vec<devtools::Step>,
}

const USAGE: &str = "Usage: thunderdb [--gallery] [--scene Table|List|Tree|Value|Editor|Console] [--bench] [--screenshot <file.png> [--click x,y | --double-click x,y | --right-click x,y | --type text | --drag x,y,x,y | --enter | --key ctrl+enter | --wait]...] [--window 1580x980] [--config-dir <folder>]";

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> anyhow::Result<Self> {
        let mut parsed = Self::default();
        while let Some(arg) = args.next() {
            let mut path = || {
                args.next()
                    .map(PathBuf::from)
                    .ok_or_else(|| anyhow::anyhow!("missing value for {arg}\n{USAGE}"))
            };
            match arg.as_str() {
                "--gallery" => {
                    parsed.gallery.get_or_insert(Scene::Table);
                }
                "--scene" => {
                    let name = args.next().unwrap_or_default();
                    let scene = SCENES.iter().find(|(_, n)| *n == name);
                    parsed.gallery = Some(
                        scene
                            .ok_or_else(|| anyhow::anyhow!("escena desconocida: {name}\n{USAGE}"))?
                            .0,
                    );
                }
                "--bench" => parsed.bench = true,
                "--screenshot" => parsed.screenshot = Some(path()?),
                "--click" => {
                    let at = args.next().unwrap_or_default();
                    parsed.steps.push(devtools::Step::click(&at)?);
                }
                "--type" => {
                    let text = args.next().unwrap_or_default();
                    parsed.steps.push(devtools::Step::Type(text));
                }
                "--enter" => parsed.steps.push(devtools::Step::Enter),
                "--wait" => parsed.steps.push(devtools::Step::Wait),
                "--drag" => {
                    let at = args
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--drag x,y,x,y"))?;
                    parsed.steps.push(devtools::Step::drag(&at)?);
                }
                "--double-click" => {
                    let at = args
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--double-click x,y"))?;
                    parsed.steps.push(devtools::Step::double_click(&at)?);
                }
                "--right-click" => {
                    let at = args
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--right-click x,y"))?;
                    parsed.steps.push(devtools::Step::right_click(&at)?);
                }
                "--key" => {
                    let combo = args.next().unwrap_or_default();
                    parsed.steps.push(devtools::Step::key(&combo)?);
                }
                "--config-dir" => parsed.config_dir = Some(path()?),
                "--window" => {
                    let size = args.next().unwrap_or_default();
                    let parsed_size = size
                        .split_once('x')
                        .and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?]))
                        .ok_or_else(|| anyhow::anyhow!("--window 1580x980"))?;
                    parsed.window = Some(parsed_size);
                }
                _ => anyhow::bail!("unknown option: {arg}\n{USAGE}"),
            }
        }
        Ok(parsed)
    }
}

fn app_icon() -> Option<IconData> {
    eframe::icon_data::from_png_bytes(include_bytes!("../../assets/brand/icon-256.png"))
        .inspect_err(|e| log::error!("the icon cannot be read: {e}"))
        .ok()
}

/// Portable mode: if there's a `data` folder next to the executable, the settings go there
/// instead of the user's folder. Passwords stay in the system keyring.
fn portable_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("data");
    dir.is_dir().then_some(dir)
}

/// The command line. On Linux a path may not be valid text, and `std::env::args` would panic.
fn arguments() -> impl Iterator<Item = String> {
    std::env::args_os().map(|arg| arg.to_string_lossy().into_owned())
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    display::ensure();
    let started = Instant::now();
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,thunderdb=info"),
    )
    .init();
    let args = Args::parse(arguments().skip(1))?;

    let mut viewport = ViewportBuilder::default()
        .with_title("ThunderDB")
        .with_app_id("thunderdb")
        .with_inner_size(args.window.unwrap_or([1280.0, 800.0]))
        .with_min_inner_size([760.0, 480.0]);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "ThunderDB",
        options,
        Box::new(move |cc| {
            if args.bench {
                return Ok(Box::new(devtools::Bench::new(&cc.egui_ctx, started)?));
            }
            let dir = match args.config_dir {
                Some(dir) => dir,
                None => match portable_dir() {
                    Some(dir) => dir,
                    None => storage::default_dir()?,
                },
            };
            #[cfg(target_os = "linux")]
            desktop::init(&cc.egui_ctx);
            let secrets = Arc::new(KeyringStore::new("ThunderDB"));
            let mut shell = Shell::new(&cc.egui_ctx, dir, secrets, args.gallery)?;
            if args.gallery.is_some() {
                shell.open_gallery();
            }
            // Screenshots and the gallery are for development: no requests to the internet.
            shell.check_updates = args.gallery.is_none() && args.screenshot.is_none();
            Ok(Box::new(ThunderApp {
                shell,
                started: Some(started),
                screenshot: args
                    .screenshot
                    .map(|path| devtools::Screenshot::new(path, args.steps)),
                title_bar: theme::TitleBar::default(),
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("the window could not be opened: {e}"))
}

struct ThunderApp {
    shell: Shell,
    /// Consumed on the first frame, to record the startup time.
    started: Option<Instant>,
    screenshot: Option<devtools::Screenshot>,
    title_bar: theme::TitleBar,
}

impl eframe::App for ThunderApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.shell.logic(ctx);
        self.title_bar.sync(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.shell.perf.record(frame.info().cpu_usage);
        self.shell.ui(ui);
        #[cfg(target_os = "linux")]
        desktop::ui(ui.ctx());
        if let Some(started) = self.started.take() {
            log::info!("first frame in {} ms", started.elapsed().as_millis());
        }
        if let Some(screenshot) = &mut self.screenshot {
            screenshot.step(ui.ctx());
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(screenshot) = &mut self.screenshot {
            screenshot.simulate(input);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shell.shutdown();
    }
}
