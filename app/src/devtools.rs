//! The app's own development tools: frame measurement and screenshots.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, CentralPanel, ColorImage, Context, Event, Modifiers, PointerButton, Pos2,
    ScreenshotCallback, ViewportCommand,
};

use crate::modules::gallery::{Gallery, Scene};
use crate::perf::Perf;
use crate::registry::{AppCx, ConnectionView};
use crate::theme;
use crate::widgets::console::LineKind;

const FRAMES: usize = 400;
/// Frames discarded at the start of each scene (loading fonts and caches).
const WARMUP: usize = 30;

const FIRST_STEP: usize = 40;
const STEP_FRAMES: usize = 20;

/// Simulated input to capture specific dialogs and states.
pub enum Step {
    Click(Pos2),
    DoubleClick(Pos2),
    RightClick(Pos2),
    /// Drags with the left button from one point to another.
    Drag(Pos2, Pos2),
    Type(String),
    /// Does nothing for about 0.3 s (for a server to connect, for example), however many frames
    /// the window goes through.
    Wait,
    Enter,
    /// Key with modifiers: `ctrl+enter`, `ctrl+shift+enter`, `escape`…
    Key(egui::Key, Modifiers),
}

impl Step {
    pub fn click(at: &str) -> anyhow::Result<Self> {
        let (x, y) = at
            .split_once(',')
            .ok_or_else(|| anyhow::anyhow!("--click needs x,y"))?;
        Ok(Self::Click(Pos2::new(x.parse()?, y.parse()?)))
    }

    pub fn double_click(at: &str) -> anyhow::Result<Self> {
        match Self::click(at)? {
            Self::Click(pos) => Ok(Self::DoubleClick(pos)),
            other => Ok(other),
        }
    }

    pub fn drag(at: &str) -> anyhow::Result<Self> {
        let n: Vec<f32> = at.split(',').map(str::parse).collect::<Result<_, _>>()?;
        match n[..] {
            [x1, y1, x2, y2] => Ok(Self::Drag(Pos2::new(x1, y1), Pos2::new(x2, y2))),
            _ => Err(anyhow::anyhow!("--drag needs x,y,x,y")),
        }
    }

    pub fn right_click(at: &str) -> anyhow::Result<Self> {
        match Self::click(at)? {
            Self::Click(pos) => Ok(Self::RightClick(pos)),
            other => Ok(other),
        }
    }

    pub fn key(combo: &str) -> anyhow::Result<Self> {
        let mut modifiers = Modifiers::NONE;
        let mut key = None;
        for part in combo.split('+') {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" => modifiers |= Modifiers::COMMAND,
                "shift" => modifiers |= Modifiers::SHIFT,
                "alt" => modifiers |= Modifiers::ALT,
                name => {
                    // egui names them with a capital letter: "Enter", "Escape", "ArrowDown".
                    let mut chars = name.chars();
                    let capital: String = chars
                        .next()
                        .map(|c| c.to_ascii_uppercase())
                        .into_iter()
                        .chain(chars)
                        .collect();
                    key = egui::Key::from_name(part).or_else(|| egui::Key::from_name(&capital));
                }
            }
        }
        let key = key.ok_or_else(|| anyhow::anyhow!("tecla desconocida: {combo}"))?;
        Ok(Self::Key(key, modifiers))
    }
}

/// Saves the window to a PNG once it has settled and closes the app.
pub struct Screenshot {
    path: PathBuf,
    frame: usize,
    steps: Vec<Step>,
}

impl Screenshot {
    pub fn new(path: PathBuf, steps: Vec<Step>) -> Self {
        Self {
            path,
            frame: 0,
            steps,
        }
    }

    /// Injects the simulated input due in this frame.
    pub fn simulate(&self, input: &mut egui::RawInput) {
        let Some(since) = self.frame.checked_sub(FIRST_STEP) else {
            return;
        };
        let Some(step) = self.steps.get(since / STEP_FRAMES) else {
            return;
        };
        match (step, since % STEP_FRAMES) {
            (Step::Click(pos) | Step::DoubleClick(pos) | Step::RightClick(pos), 0) => {
                input.events.push(Event::PointerMoved(*pos));
            }
            (Step::DoubleClick(pos), phase @ (2 | 4 | 6 | 8)) => {
                input.events.push(Event::PointerButton {
                    pos: *pos,
                    button: PointerButton::Primary,
                    pressed: phase == 2 || phase == 6,
                    modifiers: Modifiers::NONE,
                });
            }
            (Step::Drag(from, to), phase) => {
                let at = |t: f32| *from + (*to - *from) * t;
                match phase {
                    0 => input.events.push(Event::PointerMoved(*from)),
                    2 | 16 => input.events.push(Event::PointerButton {
                        pos: if phase == 2 { *from } else { *to },
                        button: PointerButton::Primary,
                        pressed: phase == 2,
                        modifiers: Modifiers::NONE,
                    }),
                    3..=15 => {
                        input
                            .events
                            .push(Event::PointerMoved(at((phase - 3) as f32 / 12.0)));
                    }
                    _ => {}
                }
            }
            (Step::RightClick(pos), phase @ (2 | 4)) => input.events.push(Event::PointerButton {
                pos: *pos,
                button: PointerButton::Secondary,
                pressed: phase == 2,
                modifiers: Modifiers::NONE,
            }),
            (Step::Click(pos), phase @ (2 | 4)) => input.events.push(Event::PointerButton {
                pos: *pos,
                button: PointerButton::Primary,
                pressed: phase == 2,
                modifiers: Modifiers::NONE,
            }),
            (Step::Enter, phase @ (0 | 2)) => input.events.push(Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: phase == 0,
                repeat: false,
                modifiers: Modifiers::NONE,
            }),
            (Step::Type(text), 0) => input.events.push(Event::Text(text.clone())),
            (Step::Key(key, modifiers), phase @ (0 | 2)) => {
                input.events.push(Event::Key {
                    key: *key,
                    physical_key: None,
                    pressed: phase == 0,
                    repeat: false,
                    modifiers: *modifiers,
                });
            }
            _ => {}
        }
    }

    pub fn step(&mut self, ctx: &Context) {
        ctx.request_repaint();
        let current = self
            .frame
            .checked_sub(FIRST_STEP)
            .and_then(|since| self.steps.get(since / STEP_FRAMES));
        if matches!(current, Some(Step::Wait)) {
            std::thread::sleep(Duration::from_millis(15));
        }
        self.frame += 1;
        if self.frame != FIRST_STEP + (self.steps.len() + 2) * STEP_FRAMES {
            return;
        }
        let path = self.path.clone();
        let ctx_close = ctx.clone();
        let callback = ScreenshotCallback::new(move |image: Arc<ColorImage>| {
            if let Err(e) = save_png(&path, &image) {
                log::error!("{} could not be saved: {e}", path.display());
            }
            ctx_close.send_viewport_cmd(ViewportCommand::Close);
        });
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(callback));
    }
}

fn save_png(path: &std::path::Path, image: &ColorImage) -> anyhow::Result<()> {
    let [width, height] = image.resolution();
    let rgba: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_array()).collect();
    image::save_buffer(
        path,
        &rgba,
        u32::try_from(width)?,
        u32::try_from(height)?,
        image::ColorType::Rgba8,
    )?;
    Ok(())
}

/// Walks the lists with a million rows and writes the cost of each frame.
pub struct Bench {
    gallery: Gallery,
    _runtime: tokio::runtime::Runtime,
    perf: Perf,
    started: Instant,
    first_frame: Option<Duration>,
    scenes: Vec<(Scene, &'static str)>,
    frame: usize,
    expand_time: Option<Duration>,
    /// Appending the largest reply allowed to the console.
    push_time: Duration,
}

impl Bench {
    pub fn new(ctx: &Context, started: Instant) -> anyhow::Result<Self> {
        theme::install(ctx);
        let runtime = tokio::runtime::Runtime::new()?;
        let waker = {
            let ctx = ctx.clone();
            Arc::new(move || ctx.request_repaint())
        };
        let mut gallery = Gallery::new(&AppCx {
            runtime: runtime.handle().clone(),
            waker,
        });
        gallery.table.pinned.extend([0, 1]);
        let line = format!("1) \"{}\"\n", "value ".repeat(66));
        let reply = line.repeat(10_000);
        for _ in 0..9 {
            gallery.console.push(LineKind::Output, &reply);
        }
        let start = Instant::now();
        gallery.console.push(LineKind::Output, &reply);
        let push_time = start.elapsed();
        Ok(Self {
            gallery,
            _runtime: runtime,
            perf: Perf::default(),
            started,
            first_frame: None,
            scenes: vec![
                (Scene::Table, "table, 1,000,000 rows x 30 columns, 2 pinned"),
                (Scene::List, "list, 1,000,000 keys"),
                (Scene::Tree, "arbol desplegado, 1.010.010 nodos"),
                (Scene::Console, "consola, 100.000 lineas"),
            ],
            frame: 0,
            expand_time: None,
            push_time,
        })
    }

    /// Jumps to a new area every frame: no row is cached, it's the worst case.
    fn scroll(&mut self, scene: Scene) {
        let g = &mut self.gallery;
        let scroll = match scene {
            Scene::Table => &mut g.table.list.scroll,
            Scene::List => &mut g.list.scroll,
            Scene::Console => g.console.scroll(),
            _ => &mut g.tree_state.scroll,
        };
        scroll.set_top(self.frame as f64 * 2_399.37);
    }
}

impl eframe::App for Bench {
    fn logic(&mut self, _ctx: &Context, _frame: &mut eframe::Frame) {
        self.gallery.poll(Duration::from_millis(4));
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        ui.ctx().request_repaint();
        let Some((scene, name)) = self.scenes.first().copied() else {
            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            return;
        };
        self.gallery.scene = scene;
        if scene == Scene::Tree && self.expand_time.is_none() {
            let start = Instant::now();
            if self.gallery.expand_all() {
                self.expand_time = Some(start.elapsed());
            } else {
                // The tree data is still being generated.
                self.frame = 0;
            }
        }
        if self.frame == WARMUP {
            self.perf.reset();
        } else if self.frame > WARMUP {
            self.perf.record(frame.info().cpu_usage);
        }
        self.scroll(scene);
        CentralPanel::no_frame().show(ui, |ui| self.gallery.ui(ui));
        self.first_frame
            .get_or_insert_with(|| self.started.elapsed());
        self.frame += 1;

        if self.frame == FRAMES {
            let (cpu, interval) = (self.perf.cpu(), self.perf.interval());
            println!(
                "{name}: CPU/frame media {:.2} ms, p99 {:.2} ms, max {:.2} ms; {:.0} fps",
                cpu.average,
                cpu.p99,
                cpu.max,
                1000.0 / interval.average
            );
            self.scenes.remove(0);
            self.frame = 0;
            if self.scenes.is_empty() {
                println!(
                    "first frame: {} ms; expand the whole tree: {} ms; 4 MB reply to the console: {} ms",
                    self.first_frame.unwrap_or_default().as_millis(),
                    self.expand_time.unwrap_or_default().as_millis(),
                    self.push_time.as_millis()
                );
            }
        }
    }
}
