//! Tuning panel: joint targets and servo parameters.

use bevy::prelude::*;
use bevy_egui::{EguiContexts, egui};
use karpaoke_actuator::Actuator;
use karpaoke_core::Joint;

use crate::rig::Rig;

pub fn draw(mut contexts: EguiContexts, mut rig: ResMut<Rig>) -> Result {
    egui::Window::new("Joints")
        .default_pos([24.0, 24.0])
        .show(contexts.ctx_mut()?, |ui| {
            for joint in Joint::ALL {
                let state = &mut rig.joints[joint.index()];
                ui.heading(joint.name());
                ui.add(egui::Slider::new(&mut state.manual_target, 0.0..=1.0).text("target"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.wave.enabled, "square wave");
                    ui.add(egui::Slider::new(&mut state.wave.hz, 0.5..=20.0).suffix(" Hz"));
                });
                ui.add(
                    egui::Slider::new(&mut state.servo.params.delay, 0.0..=0.3)
                        .suffix(" s")
                        .text("delay"),
                );
                ui.add(
                    egui::Slider::new(&mut state.servo.params.travel_time, 0.0..=1.0)
                        .suffix(" s")
                        .text("full travel time"),
                );
                ui.add(egui::ProgressBar::new(state.servo.position()).text("position"));
                ui.separator();
            }
        });
    Ok(())
}
