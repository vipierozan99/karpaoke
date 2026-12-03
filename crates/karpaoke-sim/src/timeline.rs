//! Debug timeline: the parts the analysis heard in the song, each on its own
//! lane, then what the selected fish was meant to do and what its motors
//! actually did, scrolling past the present.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use egui::Color32;
use egui_plot::{GridMark, Line, Plot, PlotBounds, PlotPoints, PlotUi, VLine};
use karpaoke_choreography::{Choreographer, Part};
use karpaoke_core::Joint;

use crate::audio::panel::AudioPanel;
use crate::camera::SceneArea;
use crate::panel::fish_colour;
use crate::rig::{HISTORY_SECS, Rig};

/// Seconds between points on the drawn curves.
const CURVE_STEP: f32 = 0.01;
/// Share of the window that lies before the present.
const PAST_SHARE: f32 = 0.67;
const LANE_HEIGHT: f32 = 24.0;
const JOINT_ROW_HEIGHT: f32 = 50.0;
/// Same on every row, so their time axes line up.
const Y_AXIS_WIDTH: f32 = 52.0;
/// Where in its lane a part's baseline lies, and how much of the lane its
/// level and events can rise above it.
const LANE_BASE: f32 = 0.12;
const LANE_REACH: f32 = 0.8;
/// The order of the lanes, top to bottom. Parts not named here come last.
const LANE_ORDER: [&str; 11] = [
    "lead", "backing", "vocals", "drums", "kick", "snare", "hihat", "bass", "guitar", "piano",
    "other",
];

/// A part no fish has as its own.
const UNCAST: Color32 = Color32::from_rgb(125, 125, 125);
const BEAT: Color32 = Color32::from_rgb(80, 80, 115);
const DOWNBEAT: Color32 = Color32::from_rgb(170, 170, 255);
const WANTED: Color32 = Color32::from_rgb(160, 160, 160);
const NOW: Color32 = Color32::from_rgb(235, 235, 235);
const JOINT_COLOURS: [Color32; Joint::COUNT] = [
    Color32::from_rgb(255, 200, 80),
    Color32::from_rgb(120, 220, 140),
    Color32::from_rgb(230, 130, 230),
];

pub struct Settings {
    open: bool,
    /// Seconds of song across the width of the timeline.
    window: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            open: true,
            window: 8.0,
        }
    }
}

pub fn draw(
    mut contexts: EguiContexts,
    rig: Res<Rig>,
    mut audio: ResMut<AudioPanel>,
    mut scene: ResMut<SceneArea>,
    mut settings: Local<Settings>,
) -> Result {
    // A panel is laid out inside a parent; this one spans the whole window.
    let ctx = contexts.ctx_mut()?;
    let mut window = egui::Ui::new(
        ctx.clone(),
        "timeline_window".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    let panel = egui::Panel::bottom("timeline").show(&mut window, |ui| {
        ui.horizontal(|ui| {
            ui.toggle_value(&mut settings.open, "Timeline");
            if !settings.open {
                return;
            }
            ui.add(
                egui::Slider::new(&mut settings.window, 2.0..=HISTORY_SECS)
                    .suffix(" s")
                    .text("shown"),
            );
            ui.separator();
            for (colour, text) in [
                (BEAT, "beat"),
                (DOWNBEAT, "first beat of a bar"),
                (WANTED, "wanted position"),
            ] {
                ui.colored_label(colour, text);
            }
            ui.label("· coloured lines: where the motor got to")
                .on_hover_text(
                    "Each lane is one part of the song: its level, a bar where it plays and \
                     a stem at each notable moment, in the colour of the fish cast for it.",
                );
        });
        if !settings.open {
            return;
        }

        let song = audio.song.as_mut().and_then(|song| {
            let heard = song.player.heard_secs();
            Some((heard, song.choreographer.as_mut()?))
        });
        let Some((now, choreographer)) = song else {
            ui.label("Open an audio file that has an analysis to see its timeline.");
            return;
        };

        let start = now - settings.window * PAST_SHARE;
        let end = start + settings.window;
        draw_parts(ui, choreographer, now, start, end);
        for joint in Joint::ALL {
            let last = joint.index() == Joint::COUNT - 1;
            draw_joint(ui, &rig, choreographer, joint, now, start, end, last);
        }
    });
    scene.bottom_panel = panel.response.rect.height();
    Ok(())
}

/// A row of the timeline: fixed to the window, not draggable or zoomable.
fn row(name: &str, height: f32, show_time_axis: bool) -> Plot<'_> {
    Plot::new(name)
        .height(height)
        .y_axis_min_width(Y_AXIS_WIDTH)
        .show_axes([show_time_axis, true])
        .x_axis_formatter(clock)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .allow_double_click_reset(false)
        .show_x(false)
        .show_y(false)
}

/// One lane per part of the song, top to bottom.
fn draw_parts(ui: &mut egui::Ui, choreographer: &Choreographer, now: f32, start: f32, end: f32) {
    let analysis = choreographer.analysis();
    let mut lanes: Vec<(&str, &Part)> = analysis.present_parts().collect();
    lanes.sort_by_key(|(name, _)| {
        LANE_ORDER
            .iter()
            .position(|known| known == name)
            .unwrap_or(LANE_ORDER.len())
    });
    let count = lanes.len();
    // Lane `i` from the top spans this height upwards from its floor.
    let floor = |lane: usize| (count - 1 - lane) as f32;
    let names: Vec<String> = lanes.iter().map(|(name, _)| (*name).to_owned()).collect();

    row("parts", LANE_HEIGHT * count.max(1) as f32, false)
        .show_grid([false, false])
        .y_grid_spacer(move |_| {
            // One mark in the middle of each lane, to hang its name on.
            (0..count)
                .map(|lane| GridMark {
                    value: lane as f64 + 0.5,
                    step_size: 1.0,
                })
                .collect()
        })
        .y_axis_formatter(move |mark, _| {
            let lane = count
                .wrapping_sub(1)
                .wrapping_sub(mark.value.floor() as usize);
            names.get(lane).cloned().unwrap_or_default()
        })
        .show(ui, |plot| {
            set_bounds(plot, start, end, 0.0, count.max(1) as f64);

            let in_window = |time: f32| time >= start && time <= end;
            // Beats first, so everything else is drawn over the grid they make.
            for beat in choreographer.beats() {
                if in_window(beat.time) {
                    let colour = if beat.downbeat { DOWNBEAT } else { BEAT };
                    plot.vline(VLine::new("", beat.time as f64).color(colour).width(1.0));
                }
            }

            for (lane, (name, part)) in lanes.iter().enumerate() {
                // The first fish cast for the part gives the lane its colour.
                let colour = choreographer
                    .cast()
                    .iter()
                    .position(|role| role.main_part() == Some(name))
                    .map_or(UNCAST, fish_colour);
                let base = floor(lane) + LANE_BASE;
                let lift = |amount: f32| (base + LANE_REACH * amount.clamp(0.0, 1.0)) as f64;

                plot.line(
                    curve("", start, end, |t| lift(analysis.level(name, t)) as f32)
                        .color(colour.gamma_multiply(0.45)),
                );
                for &(span_start, span_end) in &part.spans {
                    if span_end >= start && span_start <= end {
                        let bar = vec![
                            [span_start as f64, base as f64],
                            [span_end as f64, base as f64],
                        ];
                        plot.line(Line::new("", bar).color(colour).width(3.0));
                    }
                }
                // Stems as tall as the moment is notable.
                for event in part.events.iter().filter(|event| in_window(event.time)) {
                    let stem = vec![
                        [event.time as f64, base as f64],
                        [event.time as f64, lift(event.salience)],
                    ];
                    plot.line(Line::new("", stem).color(colour).width(1.5));
                }
            }

            plot.vline(VLine::new("", now as f64).color(NOW));
        });
}

#[expect(clippy::too_many_arguments)]
fn draw_joint(
    ui: &mut egui::Ui,
    rig: &Rig,
    choreographer: &mut Choreographer,
    joint: Joint,
    now: f32,
    start: f32,
    end: f32,
    show_time_axis: bool,
) {
    row(joint.name(), JOINT_ROW_HEIGHT, show_time_axis)
        .y_axis_label(joint.name().to_lowercase())
        .show(ui, |plot| {
            set_bounds(plot, start, end, -0.08, 1.08);

            let fish = rig.selected;
            plot.line(
                curve("wanted", start, end, |t| {
                    choreographer.target(fish, joint, t)
                })
                .color(WANTED),
            );
            let moved: Vec<[f64; 2]> = rig
                .fish
                .get(fish)
                .into_iter()
                .flat_map(|fish| &fish.history)
                .filter(|sample| sample.time >= start)
                .map(|sample| [sample.time as f64, sample.positions[joint.index()] as f64])
                .collect();
            plot.line(
                Line::new("moved", moved)
                    .color(JOINT_COLOURS[joint.index()])
                    .width(2.0),
            );
            plot.vline(VLine::new("", now as f64).color(NOW));
        });
}

fn set_bounds(plot: &mut PlotUi<'_>, start: f32, end: f32, bottom: f64, top: f64) {
    plot.set_plot_bounds(PlotBounds::from_min_max(
        [start as f64, bottom],
        [end as f64, top],
    ));
}

/// `value` sampled across the window, as a line.
fn curve<'a>(name: &str, start: f32, end: f32, mut value: impl FnMut(f32) -> f32) -> Line<'a> {
    let count = ((end - start) / CURVE_STEP) as usize + 1;
    let points: PlotPoints<'_> = (0..count)
        .map(|i| {
            let time = start + i as f32 * CURVE_STEP;
            [time as f64, value(time) as f64]
        })
        .collect();
    Line::new(name, points)
}

/// Song time for the axis, like `1:23.5`. Blank before the song starts.
fn clock(mark: GridMark, _range: &RangeInclusive<f64>) -> String {
    if mark.value < 0.0 {
        return String::new();
    }
    let minutes = (mark.value / 60.0).floor();
    format!("{minutes}:{:04.1}", mark.value - minutes * 60.0)
}
