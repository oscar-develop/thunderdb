//! Measurement of each frame's cost and a panel to see it (F12).

use std::collections::VecDeque;
use std::time::Instant;

use eframe::egui::{Align2, Area, Context, Frame, Id, RichText, vec2};

use crate::i18n::{self, tr};
use crate::theme::palette;

const SAMPLES: usize = 600;

#[derive(Default)]
pub struct Perf {
    pub visible: bool,
    pub continuous: bool,
    /// CPU milliseconds per frame (logic, layout and sending to the GPU).
    cpu: VecDeque<f32>,
    /// Milliseconds between consecutive frames.
    interval: VecDeque<f32>,
    last: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub average: f32,
    pub p99: f32,
    pub max: f32,
}

impl Perf {
    pub fn record(&mut self, cpu_seconds: Option<f32>) {
        let now = Instant::now();
        if let Some(cpu) = cpu_seconds {
            push(&mut self.cpu, cpu * 1000.0);
        }
        if let Some(last) = self.last.replace(now) {
            push(&mut self.interval, (now - last).as_secs_f32() * 1000.0);
        }
    }

    pub fn reset(&mut self) {
        self.cpu.clear();
        self.interval.clear();
        self.last = None;
    }

    pub fn cpu(&self) -> Stats {
        stats(&self.cpu)
    }

    pub fn interval(&self) -> Stats {
        stats(&self.interval)
    }

    pub fn show(&mut self, ctx: &Context) {
        if self.continuous {
            ctx.request_repaint();
        }
        if !self.visible {
            return;
        }
        let (cpu, interval) = (self.cpu(), self.interval());
        Area::new(Id::unique("perf"))
            .anchor(Align2::RIGHT_TOP, vec2(-12.0, 44.0))
            .show(ctx, |ui| {
                let p = palette(ui);
                Frame::new()
                    .fill(p.raised)
                    .corner_radius(8.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr(i18n::PERF)).font(crate::theme::semibold(13.5)));
                        let mut text = format!(
                            "CPU/frame  {:5.2} ms\np99        {:5.2} ms\nmax        {:5.2} ms",
                            cpu.average, cpu.p99, cpu.max
                        );
                        // Without continuous repainting, the interval measures the user's pauses.
                        if self.continuous && interval.average > 0.0 {
                            text += &format!("\nfps        {:5.0}", 1000.0 / interval.average);
                        }
                        ui.label(RichText::new(text).monospace());
                        let toggle = crate::widgets::controls::toggle(
                            ui,
                            &mut self.continuous,
                            tr(i18n::PERF_CONTINUOUS),
                        );
                        if toggle.changed() {
                            self.reset();
                        }
                    });
            });
    }
}

fn push(samples: &mut VecDeque<f32>, value: f32) {
    if samples.len() == SAMPLES {
        samples.pop_front();
    }
    samples.push_back(value);
}

fn stats(samples: &VecDeque<f32>) -> Stats {
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let Some(max) = sorted.last().copied() else {
        return Stats::default();
    };
    Stats {
        average: sorted.iter().sum::<f32>() / sorted.len() as f32,
        p99: sorted[(sorted.len() - 1) * 99 / 100],
        max,
    }
}
