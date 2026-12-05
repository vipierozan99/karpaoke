//! Debug timeline: the parts of the song the fish act on, each on its own
//! lane (the voices they sing, and the kick and snare they dance to, read
//! as rhythm, with each phrase start, the dancers' figure for it and how
//! intense it is), then
//! what the selected fish was meant to do and what its motors actually did,
//! scrolling past the present.

use std::ops::RangeInclusive;

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use egui::Color32;
use egui_plot::{GridMark, Line, Plot, PlotBounds, PlotPoint, PlotPoints, PlotUi, Text, VLine};
use karpaoke_choreography::{Choreographer, Hit, HitKind, Part};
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

/// The stretch of the song the timeline shows, in seconds.
#[derive(Clone, Copy)]
struct View {
    start: f32,
    end: f32,
    /// What is being heard.
    now: f32,
}

impl View {
    fn shows(self, time: f32) -> bool {
        time >= self.start && time <= self.end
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
                (
                    PHRASE,
                    "phrase start, how the dancers share it, how intense it is, and whether it is at half time",
                ),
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
        let view = View {
            start,
            end: start + settings.window,
            now,
        };
        draw_parts(ui, choreographer, view);
        for joint in Joint::ALL {
            let last = joint.index() == Joint::COUNT - 1;
            draw_joint(ui, &rig, choreographer, joint, view, last);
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
fn draw_parts(ui: &mut egui::Ui, choreographer: &Choreographer, view: View) {
    let lanes = lanes(choreographer);
    let count = lanes.len();
    let names: Vec<String> = lanes.iter().map(|(name, ..)| (*name).to_owned()).collect();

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
            let top = count.max(1) as f64;
            set_bounds(plot, view, 0.0, top);
            // The grid first, so everything else is drawn over it.
            draw_grid(plot, choreographer, view, top);
            for (lane, (name, part, kind)) in lanes.iter().enumerate() {
                // Lane 0 is at the top.
                let base = (count - 1 - lane) as f32 + LANE_BASE;
                match kind {
                    Lane::Voice => draw_voice(plot, choreographer, name, part, base, view),
                    Lane::Drum(joint) => {
                        draw_drum(plot, choreographer.rhythm().hits(name), *joint, base, view);
                    }
                }
            }
            plot.vline(VLine::new("", f64::from(view.now)).color(NOW));
        });
}

/// How high in the plot something `amount` of the way up a lane is, for a
/// lane whose baseline is at `base`.
fn lift(base: f32, amount: f32) -> f64 {
    f64::from(base + LANE_REACH * amount.clamp(0.0, 1.0))
}

/// The beats, and each phrase start with the figure the dancers take from
/// it and its intensity, written at height `top`.
fn draw_grid(plot: &mut PlotUi<'_>, choreographer: &Choreographer, view: View, top: f64) {
    for beat in choreographer.beats() {
        if view.shows(beat.time) {
            let colour = if beat.downbeat { DOWNBEAT } else { BEAT };
            plot.vline(
                VLine::new("", f64::from(beat.time))
                    .color(colour)
                    .width(1.0),
            );
        }
    }
    for &phrase in choreographer.rhythm().phrases() {
        if view.shows(phrase) {
            plot.vline(VLine::new("", f64::from(phrase)).color(PHRASE).width(2.0));
            let (figure, _) = choreographer.figure_at(phrase);
            let intensity = choreographer.intensity_at(phrase);
            let corner = PlotPoint::new(f64::from(phrase), top);
            let half = if choreographer.rhythm().half_time_at(phrase) {
                ", half time"
            } else {
                ""
            };
            let label = format!(" {} {:.0}%{half}", figure.name(), intensity * 100.0);
            plot.text(
                Text::new("", corner, label)
                    .anchor(egui::Align2::LEFT_TOP)
                    .color(PHRASE),
            );
        }
    }
}

/// A voice: its level, and a bar along the baseline where it sings, in the
/// colour of the first fish cast for it.
fn draw_voice(
    plot: &mut PlotUi<'_>,
    choreographer: &Choreographer,
    name: &str,
    part: &Part,
    base: f32,
    view: View,
) {
    let analysis = choreographer.analysis();
    let colour = choreographer
        .cast()
        .iter()
        .position(|role| role.main_part() == Some(name))
        .map_or(UNCAST, fish_colour);
    plot.line(
        curve("", view, |t| lift(base, analysis.level(name, t)) as f32)
            .color(colour.gamma_multiply(0.6)),
    );
    for &(start, end) in &part.spans {
        if end >= view.start && start <= view.end {
            let bar = vec![
                [f64::from(start), f64::from(base)],
                [f64::from(end), f64::from(base)],
            ];
            plot.line(Line::new("", bar).color(colour).width(3.0));
        }
    }
}

/// A drum: a stem at each hit, as tall as its move is big.
fn draw_drum(plot: &mut PlotUi<'_>, hits: &[Hit], joint: Joint, base: f32, view: View) {
    let colour = JOINT_COLOURS[joint.index()];
    for hit in hits.iter().filter(|hit| view.shows(hit.time)) {
        let (colour, width) = match hit.kind {
            HitKind::Groove => (colour, 2.0),
            HitKind::Extra => (EXTRA_HIT, 2.0),
            HitKind::Dropped => (colour.gamma_multiply(0.3), 1.0),
        };
        let stem = vec![
            [f64::from(hit.time), f64::from(base)],
            [f64::from(hit.time), lift(base, hit.reach())],
        ];
        plot.line(Line::new("", stem).color(colour).width(width));
    }
}

fn draw_joint(
    ui: &mut egui::Ui,
    rig: &Rig,
    choreographer: &mut Choreographer,
    joint: Joint,
    view: View,
    show_time_axis: bool,
) {
    row(joint.name(), JOINT_ROW_HEIGHT, show_time_axis)
        .y_axis_label(joint.name().to_lowercase())
        .show(ui, |plot| {
            set_bounds(plot, view, -0.08, 1.08);

            let fish = rig.selected;
            plot.line(
                curve("wanted", view, |t| choreographer.target(fish, joint, t)).color(WANTED),
            );
            let moved: Vec<[f64; 2]> = rig
                .fish
                .get(fish)
                .into_iter()
                .flat_map(|fish| &fish.history)
                .filter(|sample| sample.time >= view.start)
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
            plot.vline(VLine::new("", f64::from(view.now)).color(NOW));
        });
}

fn set_bounds(plot: &mut PlotUi<'_>, view: View, bottom: f64, top: f64) {
    plot.set_plot_bounds(PlotBounds::from_min_max(
        [f64::from(view.start), bottom],
        [f64::from(view.end), top],
    ));
}

/// `value` sampled across the view, as a line.
fn curve<'a>(name: &str, view: View, mut value: impl FnMut(f32) -> f32) -> Line<'a> {
    let count = ((view.end - view.start) / CURVE_STEP) as usize + 1;
    let points: PlotPoints<'_> = (0..count)
        .map(|i| {
            let time = view.start + i as f32 * CURVE_STEP;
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
