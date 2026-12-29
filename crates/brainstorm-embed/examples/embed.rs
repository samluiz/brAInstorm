//! Test host and test client for the embedded app view.
//!
//!     embed host [ZOOM] -- PROGRAM ARGS...   run PROGRAM inside a scaled view
//!     embed client                           a window that prints what it receives
//!
//! The host prints events and what its own shortcuts and gestures receive. Writing
//! `shot`, `resize`, `restart`, `close`, `drop` or `quit` to the file $EMBED_CMD acts on it; `shot` saves a
//! PNG of the window to $EMBED_SHOT.

use std::cell::RefCell;
use std::rc::Rc;

use brainstorm_embed::{AppCommand, AppEvent, AppView};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, gsk};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    gtk::init()?;
    match args.first().map(String::as_str) {
        Some("client") => client(),
        Some("host") => host(&args[1..])?,
        _ => anyhow::bail!("usage: embed host [ZOOM] -- PROGRAM ARGS... | embed client"),
    }
    Ok(())
}

fn host(args: &[String]) -> anyhow::Result<()> {
    let split = args.iter().position(|a| a == "--").map_or(0, |i| i + 1);
    let zoom: f32 = args.first().and_then(|a| a.parse().ok()).unwrap_or(1.0);
    let command = AppCommand {
        argv: args[split..].iter().map(Into::into).collect(),
        env: Vec::new(),
    };

    let view = AppView::new()?;
    let widget: gtk::Widget = view.widget().as_ref().clone();
    let (width, height) = ((1200.0 / zoom) as i32, (700.0 / zoom) as i32);
    widget.set_size_request(width, height);
    // The canvas scales its blocks the same way, with a child transform.
    let fixed = gtk::Fixed::new();
    fixed.put(&widget, 0.0, 0.0);
    let transform = gsk::Transform::new()
        .translate(&gtk::graphene::Point::new(40.0, 80.0))
        .scale(zoom, zoom);
    fixed.set_child_transform(&widget, Some(&transform));

    let drag = gtk::GestureDrag::new();
    drag.connect_drag_update(|_, x, y| println!("HOST drag {x:.0},{y:.0}"));
    fixed.add_controller(drag);

    let entry = gtk::Entry::builder()
        .placeholder_text("outside the view")
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .build();
    entry.connect_changed(|e| println!("HOST entry {:?}", e.text()));
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&fixed));
    overlay.add_overlay(&entry);

    let window = gtk::Window::builder().child(&overlay).build();
    let shortcuts = gtk::ShortcutController::new();
    shortcuts.set_propagation_phase(gtk::PropagationPhase::Capture);
    shortcuts.set_scope(gtk::ShortcutScope::Global);
    for accel in ["<Control>q", "Escape", "F10", "Tab"] {
        shortcuts.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string(accel),
            Some(gtk::CallbackAction::new(move |_, _| {
                println!("HOST shortcut {accel}");
                glib::Propagation::Stop
            })),
        ));
    }
    window.add_controller(shortcuts);
    window.fullscreen();
    window.present();

    view.connect_event(|event| match event {
        AppEvent::Shown => println!("HOST event Shown"),
        AppEvent::Hidden => println!("HOST event Hidden"),
        AppEvent::Exited(status) => println!("HOST event Exited {status}"),
    });
    if let Err(error) = view.start(&command) {
        println!("HOST start failed: {error:#}");
    }

    let view = Rc::new(RefCell::new(Some(view)));
    let main = glib::MainLoop::new(None, false);
    let again = command.clone();
    // Commands appear in the file named by $EMBED_CMD, one at a time.
    let commands = std::env::var_os("EMBED_CMD");
    glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
        let Some(path) = &commands else {
            return glib::ControlFlow::Break;
        };
        let Ok(command) = std::fs::read_to_string(path) else {
            return glib::ControlFlow::Continue;
        };
        let _ = std::fs::remove_file(path);
        match command.trim() {
            "shot" => screenshot_after_paint(&window),
            "active" => println!("HOST window active: {}", window.is_active()),
            // Another window takes the keyboard focus, then gives it back.
            "away" => {
                let other = gtk::Window::builder()
                    .default_width(200)
                    .default_height(100)
                    .child(&gtk::Button::with_label("elsewhere"))
                    .build();
                other.present();
                glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                    other.destroy();
                });
                let window = window.clone();
                glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
                    println!("HOST window active while away: {}", window.is_active());
                });
            }
            // As a collapsed block: the view stays, but is not mapped.
            "hide" => widget.set_visible(false),
            "unhide" => widget.set_visible(true),
            "resize" => widget.set_size_request(width / 2, height / 2),
            "restart" => {
                if let Some(view) = view.borrow().as_ref()
                    && let Err(error) = view.start(&again)
                {
                    println!("HOST start failed: {error:#}");
                }
            }
            "close" => {
                if let Some(view) = view.borrow().as_ref() {
                    view.close(|| println!("HOST close done"));
                }
            }
            "drop" => {
                view.borrow_mut().take();
                println!("HOST view dropped");
            }
            "quit" => std::process::exit(0),
            other => println!("HOST unknown command {other}"),
        }
        glib::ControlFlow::Continue
    });
    println!("HOST ready {width}x{height} zoom {zoom}");
    main.run();
    Ok(())
}

fn screenshot_after_paint(window: &gtk::Window) {
    let Some(clock) = window.frame_clock() else {
        return;
    };
    let handler = Rc::new(RefCell::new(None));
    let (window, taken) = (window.clone(), handler.clone());
    let id = clock.connect_after_paint(move |clock| {
        if let Some(id) = taken.borrow_mut().take() {
            clock.disconnect(id);
            screenshot(&window);
        }
    });
    handler.replace(Some(id));
    clock.request_phase(gdk::FrameClockPhase::PAINT);
}

fn screenshot(window: &gtk::Window) {
    let Some(path) = std::env::var_os("EMBED_SHOT") else {
        return;
    };
    let (width, height) = (window.width(), window.height());
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(window)).snapshot(&snapshot, width.into(), height.into());
    if let (Some(node), Some(renderer)) = (snapshot.to_node(), window.renderer()) {
        let area = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
        match renderer.render_texture(node, Some(&area)).save_to_png(path) {
            Ok(()) => println!("HOST screenshot"),
            Err(error) => println!("HOST screenshot failed: {error}"),
        }
    }
}

fn client() {
    let entry = gtk::Entry::new();
    entry.connect_changed(|e| println!("APP text {:?}", e.text()));

    let menu = gio::Menu::new();
    for i in 1..=12 {
        menu.append(Some(&format!("Menu item {i}")), Some("app.none"));
    }
    let button = gtk::MenuButton::builder()
        .label("menu")
        .menu_model(&menu)
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .vexpand(true)
        .build();
    let dialog = gtk::Button::with_label("dialog");
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    for i in 1..=100 {
        list.append(&gtk::Label::new(Some(&format!("line {i}"))));
    }
    let scroller = gtk::ScrolledWindow::builder()
        .height_request(150)
        .child(&list)
        .build();
    scroller
        .vadjustment()
        .connect_value_changed(|a| println!("APP scroll {:.0}", a.value()));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&entry);
    content.append(&dialog);
    content.append(&scroller);
    content.append(&button);
    let window = gtk::Window::builder()
        .title("embed client")
        .child(&content)
        .build();
    // Ctrl+H hides the window for a while, as an app that stays in the background does.
    let hide = gtk::EventControllerKey::new();
    let hidden = window.clone();
    hide.connect_key_pressed(move |_, key, _, state| {
        if key == gdk::Key::h && state.contains(gdk::ModifierType::CONTROL_MASK) {
            let window = hidden.clone();
            window.set_visible(false);
            glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                window.present();
            });
        }
        glib::Propagation::Proceed
    });
    window.add_controller(hide);
    let size = RefCell::new((0, 0));
    let watched = window.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
        let now = (watched.width(), watched.height());
        if size.replace(now) != now {
            println!("APP size {}x{}", now.0, now.1);
        }
        glib::ControlFlow::Continue
    });

    let parent = window.clone();
    dialog.connect_clicked(move |_| {
        println!("APP dialog opened");
        let close = gtk::Button::with_label("close dialog");
        let dialog = gtk::Window::builder()
            .transient_for(&parent)
            .modal(true)
            .default_width(300)
            .default_height(150)
            .child(&close)
            .build();
        let this = dialog.clone();
        close.connect_clicked(move |_| this.close());
        dialog.present();
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(|_, key, _, state| {
        println!("APP key {} {:?}", key.name().unwrap_or_default(), state);
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    let pointer = gtk::EventControllerLegacy::new();
    pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
    pointer.connect_event(|controller, event| {
        if let (Some(event), Some(widget)) = (
            event.downcast_ref::<gdk::ButtonEvent>(),
            controller.widget(),
        ) && let Some((x, y)) = event.position()
        {
            let name = if event.event_type() == gdk::EventType::ButtonPress {
                "press"
            } else {
                "release"
            };
            println!(
                "APP {name} {} at {x:.0},{y:.0} in {}x{}",
                event.button(),
                widget.width(),
                widget.height()
            );
        }
        glib::Propagation::Proceed
    });
    window.add_controller(pointer);
    let main = glib::MainLoop::new(None, false);
    let quit = main.clone();
    window.connect_close_request(move |_| {
        println!("APP close requested");
        quit.quit();
        glib::Propagation::Proceed
    });
    window.present();
    main.run();
}
