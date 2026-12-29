//! The canvas fed with made-up snapshots. Run it only in a private compositor:
//!
//!     canvas shots DIR    save a PNG of each scene into DIR, then exit
//!     canvas demo         one maximized window that prints what the canvas reports
#[path = "../src/canvas.rs"]
mod canvas;

use adw::prelude::*;
use brainstorm_protocol::{Participant, Snapshot, Turn, VoiceLink};
use canvas::{Canvas, Layout, Panel};
use gtk::glib;
use std::path::Path;
use std::time::Duration;

fn participant(id: &str, name: &str) -> Participant {
    Participant {
        id: id.into(),
        name: name.into(),
        level: -120.0,
        speaking: false,
        output_captured: true,
        mic_captured: true,
        audible: true,
    }
}

fn room(turn: Turn, links: &[(&str, &str)]) -> Snapshot {
    Snapshot {
        ready: true,
        echo_cancel: true,
        turn,
        participants: vec![
            participant("user", "You"),
            participant("claude", "Claude"),
            participant("gpt", "ChatGPT"),
        ],
        links: links
            .iter()
            .map(|(from, to)| VoiceLink {
                from: (*from).into(),
                to: (*to).into(),
            })
            .collect(),
    }
}

fn speak(s: &mut Snapshot, index: usize, level: f32) {
    s.participants[index].speaking = true;
    s.participants[index].level = level;
}

fn talking() -> Snapshot {
    let target = Some("claude".into());
    let mut s = room(Turn::User { target }, &[("user", "claude")]);
    speak(&mut s, 0, -14.0);
    s
}

fn conversation() -> Snapshot {
    let turn = Turn::Conversation {
        floor: Some("claude".into()),
        started: true,
    };
    let links = [("user", "claude"), ("user", "gpt"), ("claude", "gpt")];
    let mut s = room(turn, &links);
    speak(&mut s, 1, -18.0);
    s
}

/// An app open in its block shrinks when its voice mode turns on, and comes back when asked.
fn voice_mode(dir: &Path) {
    let canvas = Canvas::new(None);
    canvas.set_onboarded(true);
    let mut s = room(Turn::User { target: None }, &[]);
    let set = |s: &mut Snapshot, index: usize, on: bool| {
        s.participants[index].output_captured = on;
        s.participants[index].mic_captured = on;
    };
    set(&mut s, 1, false);
    set(&mut s, 2, false);
    canvas.set_snapshot(Some(&s));
    let window = window(&canvas, 1280, 800);
    let views = ["claude", "gpt"].map(|id| {
        let view = gtk::Label::new(Some(&format!("the app of {id}")));
        let panel = Panel {
            live: true,
            view: Some(view.clone().upcast()),
            shown: true,
            notice: None,
        };
        canvas.set_panel(id, panel);
        canvas.reveal_app(id);
        wait(300);
        view
    });
    let expect = |step: &str, shown: [bool; 2]| {
        save(&window, &dir.join(format!("voice-{step}.png")));
        assert_eq!([0, 1].map(|i| views[i].is_mapped()), shown, "{step}");
    };
    expect("1-both-open", [true, true]);
    set(&mut s, 1, true);
    canvas.set_snapshot(Some(&s));
    wait(300);
    expect("2-just-on", [true, true]);
    wait(1300);
    expect("3-claude-on", [false, true]);
    set(&mut s, 2, true);
    canvas.set_snapshot(Some(&s));
    wait(1600);
    expect("4-both-on", [false, false]);
    canvas.reveal_app("claude");
    wait(300);
    expect("5-shown-again", [true, false]);
    // A replaced stream leaves it alone.
    set(&mut s, 1, false);
    canvas.set_snapshot(Some(&s));
    wait(200);
    set(&mut s, 1, true);
    canvas.set_snapshot(Some(&s));
    wait(1600);
    expect("6-stream-replaced", [true, false]);
    window.destroy();
}

/// Links in both directions, which the daemon never makes today, to check they stay apart.
fn both_ways() -> Snapshot {
    let mut s = conversation();
    s.links.push(VoiceLink {
        from: "gpt".into(),
        to: "claude".into(),
    });
    s
}

fn all_held_back() -> Snapshot {
    let leader = Some("claude".into());
    let mut s = room(Turn::All { leader }, &[("user", "claude"), ("user", "gpt")]);
    speak(&mut s, 1, -20.0);
    speak(&mut s, 2, -26.0);
    s.participants[2].audible = false;
    s
}

fn waiting() -> Snapshot {
    let mut s = room(Turn::User { target: None }, &[]);
    s.participants[2].output_captured = false;
    s.participants[2].mic_captured = false;
    s
}

fn crowd() -> Snapshot {
    let mut s = all_held_back();
    for (id, name) in [
        ("gemini", "Gemini"),
        ("long", "An assistant with a very long name"),
    ] {
        s.participants.push(participant(id, name));
        s.links.push(VoiceLink {
            from: "user".into(),
            to: id.into(),
        });
    }
    s.links.push(VoiceLink {
        from: "claude".into(),
        to: "long".into(),
    });
    s
}

fn wait(ms: u64) {
    let main_loop = glib::MainLoop::new(None, false);
    let quit = main_loop.clone();
    glib::timeout_add_local_once(Duration::from_millis(ms), move || quit.quit());
    main_loop.run();
}

fn window(canvas: &Canvas, width: i32, height: i32) -> gtk::Window {
    let window = gtk::Window::builder()
        .default_width(width)
        .default_height(height)
        .decorated(false)
        .child(canvas)
        .build();
    window.present();
    wait(250);
    window
}

fn save(window: &gtk::Window, file: &Path) {
    let (w, h) = (f64::from(window.width()), f64::from(window.height()));
    let paintable = gtk::WidgetPaintable::new(Some(window));
    wait(100);
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, w, h);
    let node = snapshot.to_node().expect("nothing was drawn");
    let texture = window
        .renderer()
        .expect("no renderer")
        .render_texture(node, None);
    texture.save_to_png(file).expect("cannot save");
    println!("{} ({w}x{h})", file.display());
}

fn shots(dir: &Path) {
    voice_mode(dir);
    type Scene = (&'static str, fn() -> Snapshot);
    let scenes: [Scene; 6] = [
        ("talking", talking),
        ("conversation", conversation),
        ("both-ways", both_ways),
        ("all", all_held_back),
        ("waiting", waiting),
        ("crowd", crowd),
    ];
    let style = adw::StyleManager::default();
    for (scheme, suffix) in [
        (adw::ColorScheme::ForceLight, "light"),
        (adw::ColorScheme::ForceDark, "dark"),
    ] {
        style.set_color_scheme(scheme);
        for (width, height) in [(1280, 800), (800, 500)] {
            for (name, scene) in scenes {
                let canvas = Canvas::new(None);
                canvas.set_snapshot(Some(&scene()));
                let window = window(&canvas, width, height);
                save(
                    &window,
                    &dir.join(format!("{name}-{suffix}-{width}x{height}.png")),
                );
                if name == "talking" {
                    canvas.set_snapshot(None);
                    wait(250);
                    save(
                        &window,
                        &dir.join(format!("disconnected-{suffix}-{width}x{height}.png")),
                    );
                }
                window.destroy();
            }
        }
    }

    // A saved layout, zoomed in; then fit() brings everything back.
    style.set_color_scheme(adw::ColorScheme::ForceLight);
    let canvas = Canvas::new(Some(Layout {
        positions: [
            ("user", (40.0, 260.0)),
            ("claude", (320.0, 40.0)),
            ("gpt", (340.0, 300.0)),
        ]
        .map(|(id, p)| (id.to_string(), p))
        .into(),
        zoom: 1.7,
        pan: (-60.0, -20.0),
        arranged: true,
        apps: Default::default(),
    }));
    canvas.set_snapshot(Some(&conversation()));
    let window = window(&canvas, 800, 500);
    save(&window, &dir.join("saved-zoomed.png"));
    canvas.fit();
    wait(500);
    save(&window, &dir.join("saved-fit.png"));
    window.destroy();
}

fn demo() {
    let canvas = Canvas::new(None);
    canvas.connect_give_turn(|id| println!("give-turn {id}"));
    canvas.connect_app_request(|id, request| println!("app {id} {request:?}"));
    canvas.connect_layout_changed(|l| {
        println!("layout {}", serde_json::to_string(l).expect("serializable"));
    });
    canvas.set_snapshot(Some(&waiting()));
    let window = window(&canvas, 1280, 800);
    // Where the pointer really is, for whoever drives it from outside.
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    motion.connect_motion(|_, x, y| println!("pointer {x:.0} {y:.0}"));
    window.add_controller(motion);
    window.fullscreen();
    wait(600);
    println!("ready {}x{}", window.width(), window.height());
    wait(60_000);
}

fn main() {
    adw::init().expect("no display");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["shots", dir] => shots(Path::new(dir)),
        ["demo"] => demo(),
        _ => eprintln!("usage: canvas shots DIR | canvas demo (only in a private compositor)"),
    }
}
