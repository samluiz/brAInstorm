//! The three steps of a first run, said quietly above the room until they are done.
use super::state::Scene;
use gtk::prelude::*;

const STEPS: [&str; 3] = ["Open app", "Turn on voice mode", "Just talk"];

pub struct Onboarding {
    pub root: gtk::Box,
    steps: [(gtk::Box, gtk::Label); 3],
}

/// The first step still to be taken; 3 when there is none left. `live`: the AIs whose app
/// is running inside the room.
pub fn step(scene: &Scene, live: &[&str]) -> usize {
    let mut ais = scene.blocks.iter().filter(|b| b.is_ai).peekable();
    if ais.peek().is_none() {
        return 0;
    }
    let ais: Vec<_> = ais.collect();
    if ais
        .iter()
        .any(|b| b.show_open_app && !live.contains(&b.id.as_str()))
    {
        0
    } else if ais.iter().any(|b| !b.in_voice) {
        1
    } else if !scene.talked {
        2
    } else {
        3
    }
}

impl Onboarding {
    pub fn new() -> Self {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 20);
        row.set_halign(gtk::Align::Center);
        let steps = std::array::from_fn(|i| {
            let number = gtk::Label::builder()
                .css_classes(["step-number"])
                .valign(gtk::Align::Center)
                .build();
            let step = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            step.add_css_class("step");
            step.append(&number);
            step.append(&gtk::Label::new(Some(STEPS[i])));
            row.append(&step);
            (step, number)
        });
        let note = gtk::Label::builder()
            .label("While brAInstorm is open it takes over the audio of these apps.")
            .css_classes(["note"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        let root = gtk::Box::new(gtk::Orientation::Vertical, 10);
        root.add_css_class("onboarding");
        root.set_can_target(false);
        root.append(&row);
        root.append(&note);
        let onboarding = Self { root, steps };
        onboarding.show(0);
        onboarding
    }

    pub fn show(&self, current: usize) {
        for (i, (step, number)) in self.steps.iter().enumerate() {
            let done = i < current;
            number.set_label(&if done {
                "✓".to_string()
            } else {
                (i + 1).to_string()
            });
            for (class, on) in [("done", done), ("current", i == current)] {
                if on {
                    step.add_css_class(class);
                } else {
                    step.remove_css_class(class);
                }
            }
        }
        let state = |i| match i {
            i if i < current => "done",
            i if i == current => "next",
            _ => "later",
        };
        let spoken: Vec<String> = (0..3)
            .map(|i| format!("{}: {}", STEPS[i], state(i)))
            .collect();
        self.root
            .update_property(&[gtk::accessible::Property::Label(&spoken.join(", "))]);
    }
}
