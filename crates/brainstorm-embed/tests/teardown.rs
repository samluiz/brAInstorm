//! Creates and destroys views with connected clients, over and over. It needs a Wayland
//! compositor of its own, so it does nothing unless tests/headless.sh runs it.
//! The binary is also the client it starts inside the views.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use brainstorm_embed::{AppCommand, AppEvent, AppView};
use gtk::glib;
use gtk::prelude::*;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("client") {
        client();
    } else if std::env::var_os("BRAINSTORM_EMBED_TEST").is_none() {
        println!("teardown: skipped, run crates/brainstorm-embed/tests/headless.sh");
    } else {
        teardown();
    }
}

/// A window with a popup open and a dialog, so that all of them are torn down.
fn client() {
    gtk::init().expect("GTK");
    let button = gtk::MenuButton::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .popover(
            &gtk::Popover::builder()
                .child(&gtk::Label::new(Some("popup")))
                .build(),
        )
        .build();
    let window = gtk::Window::builder().child(&button).build();
    window.present();
    let parent = window.clone();
    glib::timeout_add_local_once(Duration::from_millis(100), move || {
        button.popup();
        gtk::Window::builder()
            .transient_for(&parent)
            .default_width(100)
            .default_height(80)
            .build()
            .present();
    });
    let main = glib::MainLoop::new(None, false);
    let quit = main.clone();
    window.connect_close_request(move |_| {
        quit.quit();
        glib::Propagation::Proceed
    });
    main.run();
}

fn pump(time: Duration) {
    let end = Instant::now() + time;
    while Instant::now() < end {
        glib::MainContext::default().iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        pump(Duration::from_millis(10));
    }
}

struct Embedded {
    view: AppView,
    window: gtk::Window,
    shown: Rc<Cell<u32>>,
    exits: Rc<RefCell<Vec<bool>>>,
}

fn embedded() -> Embedded {
    let view = AppView::new().expect("view");
    let window = gtk::Window::builder()
        .default_width(400)
        .default_height(300)
        .child(view.widget())
        .build();
    window.present();
    let shown = Rc::new(Cell::new(0));
    let exits = Rc::new(RefCell::new(Vec::new()));
    let (count, ended) = (shown.clone(), exits.clone());
    view.connect_event(move |event| match event {
        AppEvent::Shown => count.set(count.get() + 1),
        AppEvent::Exited(status) => ended.borrow_mut().push(status.success()),
        AppEvent::Hidden => {}
    });
    Embedded {
        view,
        window,
        shown,
        exits,
    }
}

fn start(app: &Embedded) {
    let program = std::env::current_exe().expect("own path");
    app.view
        .start(&AppCommand {
            argv: vec![program.into(), "client".into()],
            env: Vec::new(),
        })
        .expect("start");
}

fn close(app: &Embedded) {
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    app.view.close(move || flag.set(true));
    wait("close()", || done.get());
}

/// Destroys the view in one of several orders and checks that the widget is finalized.
fn destroy(app: Embedded, way: u32) {
    let widget: gtk::Widget = app.view.widget().as_ref().clone();
    let weak = widget.downgrade();
    drop(widget);
    let Embedded { view, window, .. } = app;
    // Let the window settle: GTK only lets go of a focused child after a turn of the loop.
    pump(Duration::from_millis(100));
    match way % 3 {
        // Out of the window first, as the canvas does it.
        0 => {
            window.set_child(None::<&gtk::Widget>);
            pump(Duration::from_millis(100));
            drop(view);
        }
        // The view first, the widget still on screen for a while.
        1 => {
            drop(view);
            pump(Duration::from_millis(100));
            window.set_child(None::<&gtk::Widget>);
        }
        // The window goes with the widget in it.
        _ => {
            window.destroy();
            drop(view);
        }
    }
    pump(Duration::from_millis(100));
    window.destroy();
    // A destroyed window keeps its child until the last reference to it is gone.
    drop(window);
    wait("the widget to be finalized", || weak.upgrade().is_none());
}

fn teardown() {
    gtk::init().expect("GTK");
    // A view that never ran anything.
    destroy(embedded(), 0);

    for round in 0..9 {
        let (first, second) = (embedded(), embedded());
        start(&first);
        start(&second);
        wait("both apps", || {
            first.shown.get() > 0 && second.shown.get() > 0
        });
        pump(Duration::from_millis(400));
        let (dying, living) = if round % 2 == 0 {
            (first, second)
        } else {
            (second, first)
        };
        match round / 3 {
            // Destroyed while the client is connected.
            0 => destroy(dying, round),
            // Closed first.
            1 => {
                close(&dying);
                destroy(dying, round);
            }
            // Closed, started again, then destroyed.
            _ => {
                close(&dying);
                wait("exit", || !dying.exits.borrow().is_empty());
                start(&dying);
                wait("the restarted app", || dying.shown.get() > 1);
                destroy(dying, round);
            }
        }
        // The other one must not have noticed.
        pump(Duration::from_millis(300));
        assert!(
            living.exits.borrow().is_empty(),
            "the other app exited in round {round}"
        );
        close(&living);
        wait("exit", || !living.exits.borrow().is_empty());
        destroy(living, round + 1);
        println!("teardown: round {round} ok");
    }
    pump(Duration::from_secs(1));
    println!("teardown: ok");
}
