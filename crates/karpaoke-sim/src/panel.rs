//! Tuning panel: how many fish there are and what each one does, the
//! choreography style, and the servo parameters.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use egui::Color32;
use karpaoke_choreography::{CASTABLE, Choreographer, Role, Style};
use karpaoke_core::Joint;

use crate::audio::panel::AudioPanel;
use crate::fish::FISH_COLOURS;
use crate::rig::{MAX_FISH, Rig};

/// The colour that stands for fish number `index` in the panels: its body
/// colour, brightened to read on a dark background.
pub fn fish_colour(index: usize) -> Color32 {
    let [r, g, b] = FISH_COLOURS[index % MAX_FISH].map(|c| (c * 1.6).min(1.0) * 255.0);
    Color32::from_rgb(r as u8, g as u8, b as u8)
}

pub fn draw(
    mut contexts: EguiContexts,
    mut rig: ResMut<Rig>,
    mut audio: ResMut<AudioPanel>,
) -> Result {
    let rig = &mut *rig;
    let mut song = audio.song.as_mut().and_then(|song| {
        let heard = song.player.heard_secs();
        Some((heard, song.choreographer.as_mut()?))
    });
    let following = rig.follow_song && song.is_some();

    egui::Window::new("Fish")
        .default_pos([24.0, 24.0])
        .show(contexts.ctx_mut()?, |ui| {
            ui.add_enabled_ui(song.is_some(), |ui| {
                ui.checkbox(&mut rig.follow_song, "Follow the song")
                    .on_disabled_hover_text("Open an audio file that has an analysis.");
                ui.add(
                    egui::Slider::new(&mut rig.sync_offset, -0.3..=0.3)
                        .suffix(" s")
                        .text("fish earlier"),
                );
            });
            ui.add(egui::Slider::new(&mut rig.fish_count, 1..=MAX_FISH).text("fish"));
            ui.separator();

            match &mut song {
                Some((heard, choreographer)) => {
                    draw_cast(ui, rig, choreographer, *heard);
                    ui.collapsing("Style", |ui| draw_style(ui, &mut choreographer.style));
                }
                None => draw_fish_picker(ui, rig),
            }
            ui.separator();

            // Closed by default: with a cast above it, the window would
            // otherwise cover the timeline.
            ui.collapsing("Joints", |ui| draw_joints(ui, rig, following));
        });
    Ok(())
}

/// Which fish the joints below and the timeline show, when there is no cast
/// to list them with.
fn draw_fish_picker(ui: &mut egui::Ui, rig: &mut Rig) {
    ui.horizontal(|ui| {
        for index in 0..rig.fish_count {
            let name = egui::RichText::new(format!("Fish {}", index + 1)).color(fish_colour(index));
            ui.selectable_value(&mut rig.selected, index, name);
        }
    });
}

/// One line per fish: its part, and what it is doing right now.
fn draw_cast(ui: &mut egui::Ui, rig: &mut Rig, choreographer: &mut Choreographer, heard: f32) {
    // The voices; everything else in the song is danced to, not sung.
    let parts: Vec<String> = choreographer
        .analysis()
        .present_parts()
        .map(|(name, _)| name.to_owned())
        .filter(|name| CASTABLE.contains(&name.as_str()))
        .collect();
    let spotlight = choreographer.spotlight(heard);
    let mut recast = None;

    egui::Grid::new("cast").num_columns(3).show(ui, |ui| {
        for (index, role) in choreographer.cast().iter().enumerate() {
            let name = egui::RichText::new(format!("Fish {}", index + 1)).color(fish_colour(index));
            ui.selectable_value(&mut rig.selected, index, name)
                .on_hover_text("Show this fish's joints below and on the timeline.");

            let main = role.main_part().unwrap_or("nothing");
            egui::ComboBox::from_id_salt(("cast", index))
                .selected_text(main)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(role.sings.is_empty(), "nothing")
                        .clicked()
                    {
                        recast = Some((index, Role::dancer()));
                    }
                    for part in &parts {
                        if ui.selectable_label(part == main, part).clicked() && part != main {
                            recast = Some((index, Role::of(part)));
                        }
                    }
                })
                .response
                .on_hover_text(describe(role));

            let doing = match choreographer.singing(index, heard) {
                Some(part) if spotlight == Some(index) => format!("★ {part}"),
                Some(part) => format!("♪ {part}"),
                None => "dancing".to_owned(),
            };
            ui.label(doing);
            ui.end_row();
        }
    });

    if ui
        .button("Cast automatically")
        .on_hover_text("Share the song's parts out among the fish again.")
        .clicked()
    {
        choreographer.cast_automatically(rig.fish_count);
    } else if let Some((index, role)) = recast {
        let mut cast = choreographer.cast().to_vec();
        cast[index] = role;
        choreographer.set_cast(cast);
    }
}

/// A role in words, for a tooltip.
fn describe(role: &Role) -> String {
    let also = match role.sings.get(1..) {
        Some(rest) if !rest.is_empty() => format!(" When that is silent: {}.", rest.join(", ")),
        _ => String::new(),
    };
    match role.main_part() {
        Some(part) => format!("Sings {part}.{also} Dances the rest of the time."),
        None => "Only dances.".to_owned(),
    }
}

fn draw_joints(ui: &mut egui::Ui, rig: &mut Rig, following: bool) {
    let selected = rig.selected;
    for joint in Joint::ALL {
        let i = joint.index();
        ui.horizontal(|ui| {
            ui.strong(joint.name());
            if rig.fish_count > 1 {
                ui.colored_label(fish_colour(selected), format!("fish {}", selected + 1));
            }
        });
        if following {
            // Show what the song is asking for; it is not ours to set.
            let mut target = rig.fish.get(selected).map_or(0.0, |fish| fish.targets[i]);
            ui.add_enabled(
                false,
                egui::Slider::new(&mut target, 0.0..=1.0).text("target"),
            );
        } else {
            let manual = &mut rig.manual[i];
            ui.add(egui::Slider::new(&mut manual.target, 0.0..=1.0).text("target"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut manual.wave.enabled, "square wave");
                ui.add(egui::Slider::new(&mut manual.wave.hz, 0.5..=20.0).suffix(" Hz"));
            });
        }
        let position = rig
            .fish
            .get(selected)
            .map_or(0.0, |fish| fish.position(joint));
        ui.add(egui::ProgressBar::new(position).text("position"));
        ui.push_id(i, |ui| {
            ui.collapsing("Servo", |ui| {
                let servo = &mut rig.servo[i];
                ui.add(
                    egui::Slider::new(&mut servo.delay, 0.0..=0.3)
                        .suffix(" s")
                        .text("delay"),
                );
                ui.add(
                    egui::Slider::new(&mut servo.limits.max_speed, 1.0..=30.0)
                        .logarithmic(true)
                        .suffix(" travels/s")
                        .text("top speed"),
                );
                ui.add(
                    egui::Slider::new(&mut servo.limits.max_accel, 10.0..=3000.0)
                        .logarithmic(true)
                        .suffix(" travels/s²")
                        .text("acceleration"),
                );
                ui.label(format!(
                    "full travel in {:.0} ms",
                    servo.limits.time_for(1.0) * 1000.0
                ));
                // How long the joint may be held past half its travel, as a
                // DC motor against its spring would need.
                let mut limited = servo.limits.max_hold.is_some();
                let mut hold = servo.limits.max_hold.unwrap_or(10.0);
                ui.horizontal(|ui| {
                    ui.checkbox(&mut limited, "hold limit");
                    if limited {
                        ui.add(egui::Slider::new(&mut hold, 1.0..=60.0).suffix(" s"));
                    }
                });
                servo.limits.max_hold = limited.then_some(hold);
            });
        });
        ui.separator();
    }
}

fn draw_style(ui: &mut egui::Ui, style: &mut Style) {
    let mut slider = |value: &mut f32, max: f32, suffix: &'static str, text: &'static str| {
        ui.add(
            egui::Slider::new(value, 0.0..=max)
                .suffix(suffix)
                .text(text),
        );
    };
    slider(
        &mut style.mouth_closed_level,
        0.5,
        "",
        "mouth shut below level",
    );
    slider(&mut style.mouth_open_level, 1.5, "", "mouth wide at level");
    slider(&mut style.mouth_curve, 2.0, "", "mouth curve");
    slider(&mut style.mouth_smoothing, 0.5, " s", "mouth smoothing");
    slider(
        &mut style.head_turn_early,
        1.0,
        " s",
        "head turns out early",
    );
    slider(&mut style.head_linger, 2.0, " s", "head lingers");
    slider(
        &mut style.head_support,
        1.0,
        "",
        "head turn, out of the spotlight",
    );
    slider(&mut style.head_nod, 1.0, "", "head nod size");
    slider(&mut style.head_nod_length, 0.5, " s", "head nod length");
    slider(
        &mut style.head_fastest,
        1.0,
        " s",
        "snare faster than this: head, then tail",
    );
    slider(&mut style.head_bump, 1.0, "", "head bump, singing");
    slider(
        &mut style.head_bump_standout,
        1.0,
        "",
        "bump when a beat stands out by",
    );
    slider(&mut style.tail_flap, 1.0, "", "tail flap, dancing");
    slider(&mut style.tail_flap_singing, 1.0, "", "tail flap, singing");
    slider(&mut style.tail_flap_length, 0.5, " s", "tail flap length");
    slider(
        &mut style.hit_salience,
        1.0,
        "",
        "hits outside the groove above salience",
    );
    slider(
        &mut style.soft_hit,
        1.0,
        "",
        "move on a weak beat, share of a strong one",
    );
    slider(
        &mut style.entry_breath,
        8.0,
        " beats",
        "stillness after the drums come in",
    );
    slider(
        &mut style.quiet_beat,
        1.0,
        "",
        "movement in a song with no drums",
    );
    slider(
        &mut style.section_dynamics,
        1.0,
        "",
        "smaller dancing in thinner sections",
    );
    slider(
        &mut style.half_time_above,
        250.0,
        " bpm",
        "half time above this tempo (0: never)",
    );
    ui.checkbox(
        &mut style.figures,
        "dancers change figure with the phrase and pass fills around",
    );
    if ui.button("Reset style").clicked() {
        *style = Style::default();
    }
}
