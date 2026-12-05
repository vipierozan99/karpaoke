//! Debug timeline: the parts of the song the fish act on, each on its own
//! lane (the voices they sing, and the kick and snare they dance to, read
//! as rhythm, with each phrase start and the dancers' figure for it), then
//! what the selected fish was meant to do and what its motors actually did,
//! scrolling past the present.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use egui::Color32;
use egui_plot::{GridMark, Line, Plot, PlotBounds, PlotPoint, PlotPoints, PlotUi, Text, VLine};
use karpaoke_choreography::{Choreographer, HitKind, Part};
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
/// The voices, top to bottom. "vocals" is every voice together, and only
/// gets a lane when a fish sings it or the song has no separate lead.
const VOICE_LANES: [&str; 3] = ["lead", "backing", "vocals"];
/// The drums the fish dance to, each with the joint it moves. A song whose
/// drums could not be told apart shows them whole, on the tail's lane.
const DRUM_LANES: [(&str, Joint); 2] = [("kick", Joint::Tail), ("snare", Joint::Head)];
const WHOLE_DRUMS: &str = "drums";

/// A drum hit outside the groove that is played anyway: a fill, a pickup.
const EXTRA_HIT: Color32 = Color32::from_rgb(245, 245, 245);
/// A part no fish has as its own.
const UNCAST: Color32 = Color32::from_rgb(125, 125, 125);
const BEAT: Color32 = Color32::from_rgb(80, 80, 115);
const DOWNBEAT: Color32 = Color32::from_rgb(170, 170, 255);
/// The first beat of a phrase.
const PHRASE: Color32 = Color32::from_rgb(255, 235, 150);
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
                (PHRASE, "phrase start, and how the dancers share it"),
                (WANTED, "wanted position"),
            ] {
                ui.colored_label(colour, text);
            }
            ui.label("· coloured lines: where the motor got to")
                .on_hover_text(
                    "A voice lane shows the voice's level and a bar where it sings, in the \
                     colour of the fish cast for it. A drum lane shows a stem at each hit, as \
                     tall as its move is big: in the colour of the joint it moves when it is \
                     part of the groove, white when it is a fill or brings the drums in, and \
                     faint when it is not played.",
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

/// What a lane shows, and in which colour.
enum Lane {
    /// Sung by the fish cast for it, if any.
    Voice,
    /// Danced to with this joint.
    Drum(Joint),
}

/// The lanes for this song, top to bottom.
fn lanes(choreographer: &Choreographer) -> Vec<(&str, &Part, Lane)> {
    let analysis = choreographer.analysis();
    let sung = |name: &str| {
        choreographer
            .cast()
            .iter()
            .any(|role| role.main_part() == Some(name))
    };
    let mut lanes = Vec::new();
    for name in VOICE_LANES {
        let Some(part) = analysis.part(name) else {
            continue;
        };
        let whole = name == "vocals";
        if !whole || sung(name) || analysis.part("lead").is_none() {
            lanes.push((name, part, Lane::Voice));
        }
    }
    let drums = lanes.len();
    for (name, joint) in DRUM_LANES {
        if let Some(part) = analysis.part(name) {
            lanes.push((name, part, Lane::Drum(joint)));
        }
    }
    if lanes.len() == drums
        && let Some(part) = analysis.part(WHOLE_DRUMS)
    {
        lanes.push((WHOLE_DRUMS, part, Lane::Drum(Joint::Tail)));
    }
    lanes
}

/// One lane per part the fish act on, top to bottom.
fn draw_parts(ui: &mut egui::Ui, choreographer: &Choreographer, now: f32, start: f32, end: f32) {
    let analysis = choreographer.analysis();
    let lanes = lanes(choreographer);
    let count = lanes.len();
    // Lane `i` from the top spans this height upwards from its floor.
    let floor = |lane: usize| (count - 1 - lane) as f32;
    let names: Vec<String> = lanes.iter().map(|(name, ..)| (*name).to_owned()).collect();
    let rhythm = choreographer.rhythm();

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
                    plot.vline(
                        VLine::new("", f64::from(beat.time))
                            .color(colour)
                            .width(1.0),
                    );
                }
            }
            // Each phrase start, with the figure the dancers take from it.
            for &phrase in rhythm.phrases() {
                if in_window(phrase) {
                    plot.vline(VLine::new("", f64::from(phrase)).color(PHRASE).width(2.0));
                    let (figure, _) = choreographer.figure_at(phrase);
                    let corner = PlotPoint::new(f64::from(phrase), count.max(1) as f64);
                    plot.text(
                        Text::new("", corner, format!(" {}", figure.name()))
                            .anchor(egui::Align2::LEFT_TOP)
                            .color(PHRASE),
                    );
                }
            }

            for (lane, (name, part, kind)) in lanes.iter().enumerate() {
                let base = floor(lane) + LANE_BASE;
                let lift = |amount: f32| f64::from(base + LANE_REACH * amount.clamp(0.0, 1.0));
                match kind {
                    Lane::Voice => {
                        // The first fish cast for the voice gives the lane
                        // its colour.
                        let colour = choreographer
                            .cast()
                            .iter()
                            .position(|role| role.main_part() == Some(name))
                            .map_or(UNCAST, fish_colour);
                        plot.line(
                            curve("", start, end, |t| lift(analysis.level(name, t)) as f32)
                                .color(colour.gamma_multiply(0.6)),
                        );
                        for &(span_start, span_end) in &part.spans {
                            if span_end >= start && span_start <= end {
                                let bar = vec![
                                    [f64::from(span_start), f64::from(base)],
                                    [f64::from(span_end), f64::from(base)],
                                ];
                                plot.line(Line::new("", bar).color(colour).width(3.0));
                            }
                        }
                    }
                    Lane::Drum(joint) => {
                        let colour = JOINT_COLOURS[joint.index()];
                        for hit in rhythm.hits(name).iter().filter(|hit| in_window(hit.time)) {
                            let size = if hit.accent { 1.0 } else { hit.size };
                            let (colour, width) = match hit.kind {
                                HitKind::Groove => (colour, 2.0),
                                HitKind::Extra => (EXTRA_HIT, 2.0),
                                HitKind::Dropped => (colour.gamma_multiply(0.3), 1.0),
                            };
                            let stem = vec![
                                [f64::from(hit.time), f64::from(base)],
                                [f64::from(hit.time), lift(size)],
                            ];
                            plot.line(Line::new("", stem).color(colour).width(width));
                        }
                    }
                }
            }

            plot.vline(VLine::new("", f64::from(now)).color(NOW));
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
                .map(|sample| {
                    [
                        f64::from(sample.time),
                        f64::from(sample.positions[joint.index()]),
                    ]
                })
                .collect();
            plot.line(
                Line::new("moved", moved)
                    .color(JOINT_COLOURS[joint.index()])
                    .width(2.0),
            );
            plot.vline(VLine::new("", f64::from(now)).color(NOW));
        });
}

fn set_bounds(plot: &mut PlotUi<'_>, start: f32, end: f32, bottom: f64, top: f64) {
    plot.set_plot_bounds(PlotBounds::from_min_max(
        [f64::from(start), bottom],
        [f64::from(end), top],
    ));
}

/// `value` sampled across the window, as a line.
fn curve<'a>(name: &str, start: f32, end: f32, mut value: impl FnMut(f32) -> f32) -> Line<'a> {
    let count = ((end - start) / CURVE_STEP) as usize + 1;
    let points: PlotPoints<'_> = (0..count)
        .map(|i| {
            let time = start + i as f32 * CURVE_STEP;
            [f64::from(time), f64::from(value(time))]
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
