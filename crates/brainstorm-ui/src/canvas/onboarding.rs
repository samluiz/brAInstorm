//! The three steps of a first run, said quietly above the room until they are done.
use super::state::Scene;
use crate::i18n::{bind, mark, tr};
use gtk::prelude::*;

const STEPS: [&str; 3] = [
    mark("Open app"),
    mark("Turn on voice mode"),
    mark("Just talk"),
];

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
            let name = gtk::Label::new(None);
            bind(&name, move |l| l.set_label(tr(STEPS[i])));
            step.append(&name);
            row.append(&step);
            (step, number)
        });
        let note = gtk::Label::builder()
            .css_classes(["note"])
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        bind(&note, |l| {
            l.set_label(tr(
                "While brAInstorm is open it takes over the audio of these apps.",
            ));
        });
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
            i if i < current => tr("done"),
            i if i == current => tr("next"),
            _ => tr("later"),
        };
        let spoken: Vec<String> = (0..3)
            .map(|i| format!("{}: {}", tr(STEPS[i]), state(i)))
            .collect();
        self.root
            .update_property(&[gtk::accessible::Property::Label(&spoken.join(", "))]);
    }
}
