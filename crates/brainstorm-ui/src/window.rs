//! The only window.
use crate::apps::{Apps, Embedded, Host};
use crate::canvas::{Canvas, Layout, Request, brand};
use crate::i18n::{self, bind, fill, mark, tr};
use crate::providers::{self, PROVIDERS};
use crate::session::{Event, Session};
use crate::shortcuts::{self, Status};
use crate::update::Updater;
use crate::{APP_ID, APP_NAME, Args, layout, text};
use adw::prelude::*;
use brainstorm_embed::AppView;
use brainstorm_protocol::Snapshot;
use gtk::{gio, glib};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGUSR1};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How long closing waits for the apps, which themselves wait up to 5 s.
const APPS_DEADLINE: Duration = Duration::from_secs(7);
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// Keys that work while this window is focused: action, key, description.
const LOCAL_KEYS: [(&str, &str, &str); 5] = [
    ("win.turn::claude", "F1", mark("Talk only to Claude")),
    ("win.turn::gpt", "F2", mark("Talk only to ChatGPT")),
    ("win.all", "F3", mark("Talk to everyone, separately")),
    ("win.conversation", "F4", mark("Start the conversation")),
    ("win.stop", "Escape", mark("Stop: nobody hears you")),
];
/// The same keys in the corner of the room: action, target, key, name, description.
const CORNER_KEYS: [(&str, Option<&str>, &str, &str, &str); 5] = [
    (
        "win.turn",
        Some("claude"),
        "F1",
        mark("Only Claude"),
        mark("Talk only to Claude"),
    ),
    (
        "win.turn",
        Some("gpt"),
        "F2",
        mark("Only ChatGPT"),
        mark("Talk only to ChatGPT"),
    ),
    (
        "win.all",
        None,
        "F3",
        mark("Separately"),
        mark("Talk to everyone without them hearing each other"),
    ),
    (
        "win.conversation",
        None,
        "F4",
        mark("Conversation"),
        mark("Hands-free: everyone hears everyone"),
    ),
    (
        "win.stop",
        None,
        "Esc",
        mark("Stop"),
        mark("Nobody hears you"),
    ),
];
/// Keys for the room itself: action, keys, description.
const VIEW_KEYS: [(&str, &[&str], &str, &str); 3] = [
    (
        "win.zoom-in",
        &["<Control>plus", "<Control>equal", "<Control>KP_Add"],
        "Ctrl++",
        mark("Zoom in"),
    ),
    (
        "win.zoom-out",
        &["<Control>minus", "<Control>KP_Subtract"],
        "Ctrl+−",
        mark("Zoom out"),
    ),
    (
        "win.zoom-actual",
        &["<Control>0", "<Control>KP_0"],
        "Ctrl+0",
        mark("Actual size"),
    ),
];
/// Height of the wordmark in the header, in application pixels.
const WORDMARK: (i32, i32) = (88, 22);
/// Actions that need a daemon.
const ROOM_ACTIONS: [&str; 4] = ["turn", "all", "conversation", "stop"];

struct Ui {
    window: adw::ApplicationWindow,
    /// What the pill says.
    sentence: gtk::Label,
    /// Start or Stop, the pill's one button.
    button: gtk::Button,
    /// The room as last heard of, and the AIs whose app is running inside it.
    last: RefCell<Option<Box<Snapshot>>>,
    live: RefCell<Vec<String>>,
    stack: gtk::Stack,
    connecting: adw::StatusPage,
    failed: adw::StatusPage,
    detail: gtk::Label,
    toasts: adw::ToastOverlay,
    canvas: Canvas,
    apps: Rc<Apps>,
    /// Said over the room when the daemon is lost while apps are inside it.
    lost: adw::Banner,
    menu_button: gtk::MenuButton,
    updater: Rc<Updater>,
    /// Start again once closed, as the version just installed.
    restart: Rc<Cell<bool>>,
    corner: [gtk::Box; 2],
    escape: gtk::ShortcutController,
    /// The sentence of the room; an app holding the keyboard is said instead.
    said: RefCell<String>,
    /// The app that has the keyboard.
    typing_in: RefCell<Option<String>>,
    asking: Cell<bool>,
    shortcuts: RefCell<Status>,
    unsaved: RefCell<Option<Layout>>,
    save_timer: RefCell<Option<glib::SourceId>>,
    closing: Cell<bool>,
}

/// `restart` is set if the program should start again after the window closes.
pub fn open(app: &adw::Application, args: Args, restart: Rc<Cell<bool>>) {
    gtk::Window::set_default_icon_name(APP_ID);
    let old = glib::user_config_dir().join("mediator");
    if let Err(e) = layout::migrate(&old, &layout::config_dir()) {
        eprintln!("brainstorm-ui: could not bring the old settings over: {e}");
    }
    i18n::set_language(layout::language(&layout::config_dir()));
    let ui = build(app, restart);

    let weak = Rc::downgrade(&ui);
    let session = Session::new(args, move |event| {
        if let Some(ui) = weak.upgrade() {
            ui.show(event);
        }
    });
    add_actions(app, &ui, &session);
    connect_canvas(&ui, &session);
    watch_signals(&ui, &session);

    // Keeps `ui` alive as long as the window.
    let held = ui.clone();
    let closer = session.clone();
    ui.window.connect_close_request(move |_| {
        held.request_close(&closer);
        glib::Propagation::Stop
    });

    let weak = Rc::downgrade(&ui);
    let presser = session.clone();
    glib::spawn_future_local(async move {
        let status_ui = weak.clone();
        shortcuts::run(
            move |status| {
                if let Some(ui) = status_ui.upgrade() {
                    ui.shortcuts.replace(status);
                }
            },
            move |id| {
                if let Some(ui) = weak.upgrade()
                    && !ui.closing.get()
                {
                    let (action, target) = match id {
                        "claude" | "gpt" => ("turn", Some(id.to_variant())),
                        other => (other, None),
                    };
                    // A disabled action (no daemon) ignores the press.
                    if ROOM_ACTIONS.contains(&action) {
                        ActionGroupExt::activate_action(&ui.window, action, target.as_ref());
                    } else {
                        presser.request(action.to_string());
                    }
                }
            },
        )
        .await;
    });

    ui.window.present();
    session.connect();
}

fn main_menu() -> gio::Menu {
    let menu = gio::Menu::new();
    let talk = gio::Menu::new();
    for provider in PROVIDERS {
        let item = gio::MenuItem::new(Some(&fill(tr("Talk only to {}"), &[provider.name])), None);
        item.set_action_and_target_value(Some("win.turn"), Some(&provider.id.to_variant()));
        talk.append_item(&item);
    }
    talk.append(
        Some(tr("Talk to everyone without them hearing each other")),
        Some("win.all"),
    );
    talk.append(Some(tr("Start the conversation")), Some("win.conversation"));
    let stop = gio::MenuItem::new(Some(tr("Stop")), Some("win.stop"));
    // Escape is not an accelerator of ours (see `add_actions`), so the menu is told.
    stop.set_attribute_value("accel", Some(&"Escape".to_variant()));
    talk.append_item(&stop);
    menu.append_section(None, &talk);
    let view_menu = gio::Menu::new();
    view_menu.append(Some(tr("Fit view")), Some("win.fit"));
    for (action, _, _, description) in VIEW_KEYS {
        view_menu.append(Some(tr(description)), Some(action));
    }
    view_menu.append(Some(tr("Rearrange blocks")), Some("win.rearrange"));
    let rest = gio::Menu::new();
    rest.append_submenu(Some(tr("View")), &view_menu);
    let languages = gio::Menu::new();
    for (code, name) in i18n::LANGUAGES {
        let item = gio::MenuItem::new(Some(name), None);
        item.set_action_and_target_value(Some("win.language"), Some(&code.to_variant()));
        languages.append_item(&item);
    }
    rest.append_submenu(Some(tr("Language")), &languages);
    rest.append(Some(tr("Keyboard shortcuts")), Some("win.shortcuts"));
    rest.append(Some(tr("Check for updates")), Some("win.check-updates"));
    rest.append(Some(tr("About brAInstorm")), Some("win.about"));
    menu.append_section(None, &rest);
    menu
}

fn build(app: &adw::Application, restart: Rc<Cell<bool>>) -> Rc<Ui> {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
        // Two apps side by side need the room.
        .default_width(1280)
        .default_height(800)
        .maximized(true)
        .width_request(360)
        .height_request(360)
        .build();

    let header = adw::HeaderBar::new();
    header.pack_start(&wordmark());
    // The wordmark stands for the title.
    header.set_title_widget(Some(&gtk::Box::new(gtk::Orientation::Horizontal, 0)));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .primary(true)
        .build();
    bind(&menu_button, |b| {
        b.set_menu_model(Some(&main_menu()));
        b.set_tooltip_text(Some(tr("Main menu")));
    });
    header.pack_end(&menu_button);
    let update = gtk::Button::builder()
        .action_name("win.update")
        .visible(false)
        .css_classes(["suggested-action"])
        .build();
    header.pack_end(&update);

    let spinner = gtk::Spinner::builder()
        .spinning(true)
        .width_request(32)
        .height_request(32)
        .halign(gtk::Align::Center)
        .build();
    let connecting = adw::StatusPage::builder()
        .title(tr("Connecting to the engine…"))
        .child(&spinner)
        .build();

    let detail = gtk::Label::builder()
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .xalign(0.0)
        .css_classes(["monospace", "card", "failure-detail"])
        .build();
    let retry = gtk::Button::builder()
        .action_name("win.retry")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "suggested-action"])
        .build();
    bind(&retry, |b| b.set_label(tr("Try again")));
    let failure = gtk::Box::new(gtk::Orientation::Vertical, 18);
    failure.append(&retry);
    failure.append(&detail);
    let failed = adw::StatusPage::builder()
        .child(&failure)
        .css_classes(["compact"])
        .build();

    let lost = adw::Banner::builder().action_name("win.retry").build();

    bind(&lost, |b| b.set_button_label(Some(tr("Try again"))));

    let dir = layout::config_dir();
    let canvas = Canvas::new(layout::load(&dir));
    canvas.set_onboarded(layout::onboarded(&dir));
    canvas.connect_onboarded(move || {
        if let Err(e) = layout::save_onboarded(&dir) {
            eprintln!("brainstorm-ui: could not remember that the first run is over: {e}");
        }
    });
    let apps = apps_in(&canvas);
    canvas.set_hexpand(true);
    canvas.set_vexpand(true);
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_named(&connecting, Some("connecting"));
    stack.add_named(&canvas, Some("room"));
    stack.add_named(&failed, Some("failed"));

    let sentence = gtk::Label::builder()
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .hexpand(true)
        .xalign(0.0)
        .accessible_role(gtk::AccessibleRole::Status)
        .build();
    let button = gtk::Button::new();
    let dock = gtk::Box::builder()
        .spacing(16)
        .css_classes(["dock"])
        .build();
    dock.append(&sentence);
    dock.append(&button);
    set_button(&button, &sentence, text::Offer::Nothing);
    canvas.set_dock(&dock);
    let corner = [true, false].map(corner_keys);
    canvas.set_shortcuts(corner.clone().map(|row| row.upcast()));

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&stack));
    let weak = toasts.downgrade();
    let updater = Updater::new(update, move |message| {
        if let Some(toasts) = weak.upgrade() {
            add_toast(&toasts, message);
        }
    });
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.add_top_bar(&lost);
    view.set_content(Some(&toasts));
    window.set_content(Some(&view));

    Rc::new(Ui {
        window,
        sentence,
        button,
        last: RefCell::default(),
        live: RefCell::default(),
        stack,
        connecting,
        failed,
        detail,
        toasts,
        canvas,
        apps,
        lost,
        menu_button,
        updater,
        restart,
        corner,
        escape: gtk::ShortcutController::new(),
        said: RefCell::default(),
        typing_in: RefCell::default(),
        asking: Cell::new(false),
        shortcuts: RefCell::new(Status::Pending),
        unsaved: RefCell::default(),
        save_timer: RefCell::default(),
        closing: Cell::new(false),
    })
}

/// The wordmark, drawn for the current style and the pixels of the screen.
fn wordmark() -> gtk::Picture {
    let picture = gtk::Picture::new();
    picture.set_size_request(WORDMARK.0, WORDMARK.1);
    picture.set_can_shrink(true);
    picture.set_valign(gtk::Align::Center);
    picture.set_halign(gtk::Align::Start);
    picture.set_margin_start(8);
    picture.set_alternative_text(Some(APP_NAME));
    let draw = |picture: &gtk::Picture| match brand::wordmark(WORDMARK.1 * picture.scale_factor()) {
        Ok(texture) => picture.set_paintable(Some(&texture)),
        Err(e) => eprintln!("brainstorm-ui: could not draw the wordmark: {e}"),
    };
    draw(&picture);
    picture.connect_scale_factor_notify(draw);
    let weak = picture.downgrade();
    adw::StyleManager::default().connect_dark_notify(move |_| {
        if let Some(picture) = weak.upgrade() {
            draw(&picture);
        }
    });
    picture
}

/// The pill's button offers to start, the one primary action, or to stop, or is not there.
fn set_button(button: &gtk::Button, sentence: &gtk::Label, offer: text::Offer) {
    let (label, action, tip) = match offer {
        text::Offer::Stop => (tr("Stop"), "win.stop", tr("Nobody hears you (Escape)")),
        _ => (
            tr("Start"),
            "win.conversation",
            tr("Hands-free: everyone hears everyone, and you can cut in by talking (F4)"),
        ),
    };
    button.set_label(label);
    button.set_action_name(Some(action));
    button.set_tooltip_text(Some(tip));
    if offer == text::Offer::Start {
        button.add_css_class("suggested-action");
    } else {
        button.remove_css_class("suggested-action");
    }
    button.set_visible(offer != text::Offer::Nothing);
    // Alone, the sentence sits in the middle of the pill.
    sentence.set_margin_end(if button.is_visible() { 0 } else { 15 });
}

/// The shortcuts as a row of buttons, with their names or only the keys.
fn corner_keys(named: bool) -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(2)
        .css_classes(["corner-keys"])
        .build();
    for (action, target, key, name, description) in CORNER_KEYS {
        let inside = gtk::Box::builder().spacing(6).build();
        let cap = gtk::Label::builder()
            .label(key)
            .css_classes(["key"])
            .build();
        inside.append(&cap);
        if named {
            let label = gtk::Label::new(None);
            bind(&label, move |l| l.set_label(tr(name)));
            inside.append(&label);
        }
        let button = gtk::Button::builder()
            .child(&inside)
            .action_name(action)
            // A click must not take the keyboard from an app.
            .focus_on_click(false)
            .css_classes(["flat"])
            .build();
        if let Some(target) = target {
            button.set_action_target_value(Some(&target.to_variant()));
        }
        bind(&button, move |b| {
            let description = tr(description);
            b.set_tooltip_text(Some(&format!("{description} ({key})")));
            b.update_property(&[gtk::accessible::Property::Label(description)]);
        });
        row.append(&button);
    }
    row
}

fn add_toast(toasts: &adw::ToastOverlay, message: &str) {
    let toast = adw::Toast::new(message);
    toast.set_use_markup(false);
    toasts.add_toast(toast);
}

/// The apps that live in this canvas.
fn apps_in(canvas: &Canvas) -> Rc<Apps> {
    let weak = canvas.downgrade();
    Apps::new(Host {
        create: Box::new(|| Ok(Rc::new(AppView::new()?) as Rc<dyn Embedded>)),
        command: Box::new(providers::command),
        elsewhere: Box::new(providers::running_elsewhere),
        later: Box::new(|delay, f| {
            glib::timeout_add_local_once(delay, f);
        }),
        name: Box::new(|id| providers::name(id).to_string()),
        changed: Box::new(move |id, panel| {
            if let Some(canvas) = weak.upgrade() {
                canvas.set_panel(id, panel);
            }
        }),
    })
}

impl Ui {
    /// Closes the window, after asking if that takes apps with it.
    fn request_close(self: &Rc<Self>, session: &Rc<Session>) {
        let running = self.apps.running();
        if running.is_empty() || self.closing.get() {
            self.quit(session);
            return;
        }
        if self.asking.replace(true) {
            return;
        }
        let dialog = adw::AlertDialog::new(
            Some(tr("Close brAInstorm?")),
            Some(&text::closing_question(&running)),
        );
        dialog.add_responses(&[("cancel", tr("Cancel")), ("close", tr("Close"))]);
        dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let (weak, session) = (Rc::downgrade(self), session.clone());
        dialog.connect_response(None, move |_, response| {
            let Some(ui) = weak.upgrade() else { return };
            ui.asking.set(false);
            if response == "close" {
                ui.quit(&session);
            } else {
                ui.restart.set(false);
            }
        });
        // The question must be answerable with the keyboard an app may hold.
        self.canvas.grab_focus();
        dialog.present(Some(&self.window));
    }

    /// Closes the apps, then stops the daemon if it is ours, then lets the window go.
    fn quit(&self, session: &Rc<Session>) {
        if self.closing.replace(true) {
            return;
        }
        self.save_layout();
        self.say(tr("Closing: returning the apps to their normal audio…"));
        self.set_room_enabled(false);
        let (window, session) = (self.window.clone(), session.clone());
        let stop = Rc::new(Cell::new(Some(move || {
            session.shutdown(move || window.destroy());
        })));
        let waiting = stop.clone();
        self.apps.close_all(move || {
            if let Some(stop) = waiting.take() {
                stop();
            }
        });
        glib::timeout_add_local_once(APPS_DEADLINE, move || {
            if let Some(stop) = stop.take() {
                stop();
            }
        });
    }

    fn show(&self, event: Event) {
        if self.closing.get() {
            return;
        }
        match event {
            Event::Connecting => {
                self.connecting.set_title(tr("Connecting to the engine…"));
                self.offline(tr("Connecting…"), "connecting");
            }
            Event::Snapshot(snapshot) => {
                self.canvas.set_snapshot(Some(&snapshot));
                self.last.replace(Some(snapshot.clone()));
                self.describe();
                self.lost.set_revealed(false);
                self.connecting.set_title(tr("Preparing the audio…"));
                // Apps inside the room stay in sight whatever happens to the audio.
                let apps = !self.apps.running().is_empty();
                self.stack
                    .set_visible_child_name(if snapshot.ready || apps {
                        "room"
                    } else {
                        "connecting"
                    });
                self.set_room_enabled(snapshot.ready);
            }
            Event::Failed { title, detail } => {
                let title = tr(title);
                self.failed.set_title(title);
                self.detail.set_text(&detail);
                self.offline(tr("Not connected"), "failed");
                if !self.apps.running().is_empty() {
                    self.lost.set_title(title);
                    self.lost.set_revealed(true);
                }
            }
            Event::RequestError(error) => self.toast(&error),
        }
    }

    fn offline(&self, title: &str, page: &str) {
        self.canvas.set_snapshot(None);
        self.last.replace(None);
        self.say(title);
        set_button(&self.button, &self.sentence, text::Offer::Nothing);
        self.lost.set_revealed(false);
        let inside = !self.apps.running().is_empty();
        self.stack
            .set_visible_child_name(if inside { "room" } else { page });
        self.set_room_enabled(false);
    }

    fn set_room_enabled(&self, enabled: bool) {
        for name in ROOM_ACTIONS {
            if let Some(action) = self.window.lookup_action(name)
                && let Ok(action) = action.downcast::<gio::SimpleAction>()
            {
                action.set_enabled(enabled);
            }
        }
    }

    fn toast(&self, message: &str) {
        add_toast(&self.toasts, message);
    }

    /// Brings the pill up to date with the room.
    fn describe(&self) {
        let last = self.last.borrow();
        let Some(snapshot) = last.as_ref() else {
            return;
        };
        let mut said = text::state_text(snapshot, &self.live.borrow());
        if !snapshot.echo_cancel {
            said.push_str(tr(" · echo cancellation is off"));
        }
        self.say(&said);
        set_button(&self.button, &self.sentence, text::offer(snapshot));
    }

    fn say(&self, sentence: &str) {
        self.said.replace(sentence.to_string());
        self.show_sentence();
    }

    fn show_sentence(&self) {
        let text = match &*self.typing_in.borrow() {
            Some(name) => fill(
                tr("Keys go to {}. Click the background to take them back."),
                &[name],
            ),
            None => self.said.borrow().clone(),
        };
        // Snapshots come many times a second; leave an unchanged sentence alone.
        if self.sentence.label() != text {
            self.sentence.set_label(&text);
            self.sentence.set_tooltip_text(Some(&text));
        }
    }

    /// While an app has the keyboard, no key is ours.
    fn set_typing_in(&self, app: Option<&str>) {
        self.typing_in.replace(app.map(String::from));
        self.show_sentence();
        if let Some(application) = self.window.application() {
            set_keys(&application, app.is_none());
        }
        self.escape.set_propagation_phase(match app {
            Some(_) => gtk::PropagationPhase::None,
            None => gtk::PropagationPhase::Bubble,
        });
        for row in &self.corner {
            // The keys go to the app now; the buttons still work.
            if app.is_some() {
                row.add_css_class("asleep");
            } else {
                row.remove_css_class("asleep");
            }
        }
        // F10 opens the primary menu.
        self.menu_button.set_primary(app.is_none());
    }

    fn open_app(&self, id: &str) {
        self.apps.open(id);
        if self.apps.is_live(id) {
            self.canvas.reveal_app(id);
        }
    }

    fn open_own_window(&self, id: &str) {
        let context = gtk::prelude::WidgetExt::display(&self.window).app_launch_context();
        match providers::open(id, context.upcast_ref()) {
            Ok(()) => self.apps.dismiss(id),
            Err(message) => self.toast(&message),
        }
    }

    fn app_request(self: &Rc<Self>, id: &str, request: Request) {
        match request {
            Request::Open | Request::Retry => self.open_app(id),
            Request::Dismiss => self.apps.dismiss(id),
            Request::Close => self.apps.close(id, || {}),
            Request::Restart | Request::OwnWindow => {
                let (weak, id) = (Rc::downgrade(self), id.to_string());
                // Only one instance can run: the one inside goes first.
                self.apps.close(&id.clone(), move || {
                    let Some(ui) = weak.upgrade() else { return };
                    if ui.closing.get() {
                    } else if request == Request::Restart {
                        ui.open_app(&id);
                    } else {
                        ui.open_own_window(&id);
                    }
                });
            }
        }
    }

    fn save_layout(&self) {
        if let Some(timer) = self.save_timer.take() {
            timer.remove();
        }
        if let Some(changed) = self.unsaved.take()
            && let Err(e) = layout::save(&layout::config_dir(), &changed)
        {
            eprintln!("brainstorm-ui: could not save the layout: {e}");
        }
    }
}

fn connect_canvas(ui: &Rc<Ui>, session: &Rc<Session>) {
    let giver = session.clone();
    ui.canvas
        .connect_give_turn(move |id| giver.request(format!("turn {id}")));
    let weak = Rc::downgrade(ui);
    ui.canvas.connect_app_request(move |id, request| {
        if let Some(ui) = weak.upgrade() {
            ui.app_request(id, request);
        }
    });
    let weak = Rc::downgrade(ui);
    ui.canvas.connect_live_changed(move |live| {
        if let Some(ui) = weak.upgrade()
            && !ui.closing.get()
        {
            ui.live.replace(live);
            ui.describe();
        }
    });
    let weak = Rc::downgrade(ui);
    ui.canvas.connect_keyboard(move |app| {
        if let Some(ui) = weak.upgrade() {
            ui.set_typing_in(app);
        }
    });
    let weak = Rc::downgrade(ui);
    ui.canvas.connect_layout_changed(move |changed| {
        let Some(ui) = weak.upgrade() else { return };
        ui.unsaved.replace(Some(changed.clone()));
        if let Some(timer) = ui.save_timer.take() {
            timer.remove();
        }
        let weak = Rc::downgrade(&ui);
        let timer = glib::timeout_add_local_once(SAVE_DELAY, move || {
            if let Some(ui) = weak.upgrade() {
                // This source is ending by itself: it must not be removed again.
                ui.save_timer.take();
                ui.save_layout();
            }
        });
        ui.save_timer.replace(Some(timer));
    });
}

/// What an action does; the text is its parameter, when it has one.
type Run = Box<dyn Fn(&Ui, Option<&str>)>;

fn add_actions(app: &adw::Application, ui: &Rc<Ui>, session: &Rc<Session>) {
    let add = |name: &str, parameter: bool, run: Run| {
        let kind = parameter.then_some(glib::VariantTy::STRING);
        let action = gio::SimpleAction::new(name, kind);
        let weak = Rc::downgrade(ui);
        action.connect_activate(move |_, value| {
            if let Some(ui) = weak.upgrade() {
                run(&ui, value.and_then(|v| v.str()));
            }
        });
        ui.window.add_action(&action);
    };
    let s = session.clone();
    add(
        "turn",
        true,
        Box::new(move |_, id| {
            if let Some(id) = id {
                s.request(format!("turn {id}"));
            }
        }),
    );
    let s = session.clone();
    add("all", false, Box::new(move |_, _| s.request("all".into())));
    let s = session.clone();
    add(
        "conversation",
        false,
        Box::new(move |_, _| s.request("conversation".into())),
    );
    let s = session.clone();
    add(
        "stop",
        false,
        Box::new(move |_, _| s.request("stop".into())),
    );
    let s = session.clone();
    let chosen = layout::language(&layout::config_dir());
    let language = gio::SimpleAction::new_stateful(
        "language",
        Some(glib::VariantTy::STRING),
        &chosen.to_variant(),
    );
    let speaker = s.clone();
    let weak = Rc::downgrade(ui);
    language.connect_activate(move |action, value| {
        let Some(code) = value.and_then(|v| v.str()) else {
            return;
        };
        action.set_state(&code.to_variant());
        i18n::set_language(code);
        if let Some(ui) = weak.upgrade() {
            ui.describe();
            ui.show_sentence();
        }
        if let Err(e) = layout::save_language(&layout::config_dir(), code) {
            eprintln!("brainstorm-ui: could not remember the language: {e}");
        }
        if speaker.connected() {
            speaker.request(format!("language {code}"));
        }
    });
    ui.window.add_action(&language);
    add("retry", false, Box::new(move |_, _| s.connect()));
    add(
        "open-app",
        true,
        Box::new(|ui, id| {
            if let Some(id) = id {
                ui.open_app(id);
            }
        }),
    );
    add(
        "zoom-in",
        false,
        Box::new(|ui, _| ui.canvas.zoom_by(Some(1.2))),
    );
    add(
        "zoom-out",
        false,
        Box::new(|ui, _| ui.canvas.zoom_by(Some(1.0 / 1.2))),
    );
    add(
        "zoom-actual",
        false,
        Box::new(|ui, _| ui.canvas.zoom_by(None)),
    );
    add("rearrange", false, Box::new(|ui, _| ui.canvas.rearrange()));
    add("fit", false, Box::new(|ui, _| ui.canvas.fit()));
    add("shortcuts", false, Box::new(|ui, _| show_shortcuts(ui)));
    add("about", false, Box::new(|ui, _| show_about(ui)));
    add(
        "check-updates",
        false,
        Box::new(|ui, _| {
            let updater = ui.updater.clone();
            glib::spawn_future_local(async move { updater.check(true).await });
        }),
    );
    let s = session.clone();
    let weak = Rc::downgrade(ui);
    let update = gio::SimpleAction::new("update", None);
    update.connect_activate(move |_, _| {
        if let Some(ui) = weak.upgrade()
            && ui.updater.press()
        {
            ui.restart.set(true);
            ui.request_close(&s);
        }
    });
    ui.window.add_action(&update);
    let s = session.clone();
    let weak = Rc::downgrade(ui);
    let close = gio::SimpleAction::new("close", None);
    close.connect_activate(move |_, _| {
        if let Some(ui) = weak.upgrade() {
            ui.request_close(&s);
        }
    });
    ui.window.add_action(&close);
    ui.set_room_enabled(false);

    set_keys(app.upcast_ref(), true);
    // Escape is taken last, so that menus and dialogs can close themselves with it.
    let escape = ui.escape.clone();
    escape.set_propagation_phase(gtk::PropagationPhase::Bubble);
    escape.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::NamedAction::new("win.stop")),
    ));
    ui.window.add_controller(escape);
}

/// Takes our keys, or lets all of them through.
fn set_keys(app: &gtk::Application, ours: bool) {
    let set = |action: &str, keys: &[&str]| {
        app.set_accels_for_action(action, if ours { keys } else { &[] });
    };
    for (action, key, _) in LOCAL_KEYS {
        // Escape has its own controller.
        if action != "win.stop" {
            set(action, &[key]);
        }
    }
    for (action, keys, _, _) in VIEW_KEYS {
        set(action, keys);
    }
    set("win.close", &["<Control>q", "<Control>w"]);
}

fn show_shortcuts(ui: &Ui) {
    let row = |title: &str, keys: &str| {
        let row = adw::ActionRow::builder()
            .title(title)
            .use_markup(false)
            .build();
        row.add_suffix(
            &gtk::Label::builder()
                .label(keys)
                .css_classes(["dim-label"])
                .build(),
        );
        row
    };
    let page = adw::PreferencesPage::new();
    let local = adw::PreferencesGroup::builder()
        .title(tr("In this window"))
        .description(tr("While an app inside a block has the keyboard, every key goes to it, these included. Click the background to take the keyboard back. The shortcuts that work from any window keep working."))
        .build();
    for (_, key, description) in LOCAL_KEYS {
        local.add(&row(tr(description), key));
    }
    for (_, _, key, description) in VIEW_KEYS {
        local.add(&row(tr(description), key));
    }
    let global = adw::PreferencesGroup::builder()
        .title(tr("From any window"))
        .build();
    match &*ui.shortcuts.borrow() {
        Status::Pending => {
            global.set_description(Some(tr("Waiting for the desktop to allow them.")));
        }
        Status::Active(shortcuts) => {
            for (description, trigger) in shortcuts {
                global.add(&row(tr(description), tr(trigger)));
            }
        }
        Status::Unavailable(reason) => {
            global.set_description(Some(&glib::markup_escape_text(reason)));
        }
    }
    page.add(&local);
    page.add(&global);
    let dialog = adw::PreferencesDialog::builder()
        .title(tr("Keyboard shortcuts"))
        .build();
    dialog.add(&page);
    dialog.present(Some(&ui.window));
}

fn show_about(ui: &Ui) {
    adw::AboutDialog::builder()
        .application_name(APP_NAME)
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .comments(tr("Talk out loud with Claude and ChatGPT, and let them hear each other.\n\nbrAInstorm is independent: it is not affiliated with or endorsed by Anthropic or OpenAI. Claude is a trademark of Anthropic and ChatGPT of OpenAI."))
        .build()
        .present(Some(&ui.window));
}

/// Ending the process by signal quits properly, so the daemon is stopped.
fn watch_signals(ui: &Rc<Ui>, session: &Rc<Session>) {
    let mut wanted = vec![SIGINT, SIGTERM, SIGHUP];
    if cfg!(debug_assertions) {
        wanted.push(SIGUSR1);
        test_size(&ui.window);
    }
    let mut signals = match signal_hook::iterator::Signals::new(wanted) {
        Ok(signals) => signals,
        Err(e) => {
            eprintln!("brainstorm-ui: could not watch signals: {e}");
            return;
        }
    };
    let (sender, receiver) = async_channel::unbounded();
    std::thread::spawn(move || {
        for signal in signals.forever() {
            if sender.send_blocking(signal).is_err() {
                break;
            }
        }
    });
    let (weak, session) = (Rc::downgrade(ui), session.clone());
    glib::spawn_future_local(async move {
        while let Ok(signal) = receiver.recv().await {
            let Some(ui) = weak.upgrade() else { break };
            if signal == SIGUSR1 {
                screenshot(&ui.window);
            } else {
                // No question, and not `window.close()`: with a dialog open that only
                // closes the dialog.
                ui.restart.set(false);
                ui.quit(&session);
            }
        }
    });
}

/// Debug builds only, for headless tests: BRAINSTORM_UI_SIZE=700x450.
fn test_size(window: &adw::ApplicationWindow) {
    let size = std::env::var("BRAINSTORM_UI_SIZE").unwrap_or_default();
    if let Some((width, height)) = size.split_once('x')
        && let (Ok(width), Ok(height)) = (width.parse(), height.parse())
    {
        window.unmaximize();
        window.set_default_size(width, height);
    }
}

/// Debug builds only, for headless tests: SIGUSR1 writes the window to BRAINSTORM_UI_SHOT.
fn screenshot(window: &adw::ApplicationWindow) {
    let Some(path) = std::env::var_os("BRAINSTORM_UI_SHOT") else {
        return;
    };
    let (width, height) = (window.width(), window.height());
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(window)).snapshot(&snapshot, width.into(), height.into());
    let saved = snapshot
        .to_node()
        .zip(window.renderer())
        .map(|(node, renderer)| renderer.render_texture(node, None).save_to_png(path));
    eprintln!("brainstorm-ui: screenshot {width}x{height}: {saved:?}");
}
