//! The widget of one participant: compact, or holding its provider's app.
use super::panel::{Panel, Request};
use super::state::{BlockState, Status};
use super::wave::Wave;
use crate::i18n::{bind, fill, tr};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub const WIDTH: i32 = 256;
/// The user's block holds less.
const USER_WIDTH: i32 = 200;
/// Width of a compact block that has a message to show.
const NOTICE_WIDTH: i32 = 280;

/// Height of the waveform in a compact block, and beside the name over an app.
const WAVE: i32 = 40;
const EXPANDED_WAVE: i32 = 26;

/// What was pressed on a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    GiveTurn,
    /// Show the app that is running but collapsed.
    Show,
    Collapse,
    ToggleFocus,
    App(Request),
}

/// How the app area is to look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub size: (i32, i32),
    pub collapsed: bool,
    pub focused: bool,
}

pub struct Block {
    pub root: gtk::Box,
    head: gtk::Box,
    title: gtk::Box,
    name: gtk::Label,
    badge: gtk::Label,
    keyboard: gtk::Image,
    wave: Wave,
    status: gtk::Label,
    actions: gtk::Box,
    /// "Talk only to" this AI, in its menu.
    talk: gio::SimpleAction,
    open_app: Option<gtk::Button>,
    /// The app's buttons; they sit in the title when compact, at the end when expanded.
    tools: gtk::Box,
    focus: gtk::Button,
    collapse: gtk::Button,
    menu: gtk::MenuButton,
    notice: gtk::Box,
    /// Where the app is: pointer and keys over it are its own.
    pub app_area: gtk::Overlay,
    sizer: gtk::Box,
    starting: gtk::Box,
    card: gtk::Box,
    /// The corner that resizes the app.
    pub grip: gtk::Box,
    view: RefCell<Option<gtk::Widget>>,
    panel: RefCell<Panel>,
    expanded: Cell<bool>,
    on: Rc<dyn Fn(Command)>,
}

fn label(classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        // Long names must not widen the block.
        .max_width_chars(1)
        .hexpand(true)
        .css_classes(classes.to_vec())
        .build()
}

fn icon_button(icon: &str) -> gtk::Button {
    gtk::Button::builder()
        .icon_name(icon)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "tool"])
        .build()
}

fn name_button(button: &gtk::Button, text: &str) {
    button.set_tooltip_text(Some(text));
    button.update_property(&[gtk::accessible::Property::Label(text)]);
}

impl Block {
    pub fn new(state: &BlockState, on: impl Fn(Command) + 'static) -> Self {
        let on: Rc<dyn Fn(Command)> = Rc::new(on);
        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .width_request(if state.is_ai { WIDTH } else { USER_WIDTH })
            .accessible_role(gtk::AccessibleRole::Group)
            .css_classes(["participant", voice_class(&state.id)])
            .build();
        let name = label(&["name"]);
        let badge = gtk::Label::builder()
            .css_classes(["floor-badge"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let keyboard = gtk::Image::builder()
            .icon_name("input-keyboard-symbolic")
            .css_classes(["keyboard"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        bind(&badge, |b| b.set_label(tr("Floor")));
        bind(&keyboard, |k| {
            k.set_tooltip_text(Some(tr(
                "This app has the keyboard. Click the background to take it back.",
            )));
        });
        let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        title.add_css_class("header");
        title.append(&name);
        title.append(&badge);
        title.append(&keyboard);
        let wave = Wave::new();
        wave.set_valign(gtk::Align::Center);
        wave.set_height_request(WAVE);
        let status = label(&["status"]);
        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let head = gtk::Box::new(gtk::Orientation::Vertical, 10);
        head.append(&title);
        head.append(&wave);
        if state.is_ai {
            head.append(&status);
        } else {
            // The user's block is small: the word sits beside the name.
            status.set_hexpand(false);
            status.set_max_width_chars(-1);
            status.set_ellipsize(gtk::pango::EllipsizeMode::None);
            title.append(&status);
        }
        root.append(&head);

        let tool = |icon: &str, command: Command| {
            let b = icon_button(icon);
            let on = on.clone();
            b.connect_clicked(move |_| on(command));
            b
        };
        let tools = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let focus = tool("view-fullscreen-symbolic", Command::ToggleFocus);
        let collapse = tool("window-minimize-symbolic", Command::Collapse);
        bind(&collapse, |b| {
            name_button(b, tr("Collapse to a small block; the app keeps running"));
        });
        let menu = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "tool"])
            .build();
        let mut open_app = None;
        if state.is_ai {
            let open = gtk::Button::with_label(tr(Request::Open.label()));
            open.set_hexpand(true);
            open.add_css_class("open");
            actions.append(&open);
            head.append(&actions);
            tools.append(&focus);
            tools.append(&collapse);
            tools.append(&menu);
            title.append(&tools);
            open_app = Some(open);
        }

        let notice = gtk::Box::new(gtk::Orientation::Vertical, 8);
        notice.add_css_class("notice");
        notice.set_visible(false);
        root.append(&notice);

        let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let app_area = gtk::Overlay::builder()
            .child(&sizer)
            .hexpand(true)
            .vexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .css_classes(["app-area"])
            .visible(false)
            .build();
        let spinner = gtk::Spinner::builder().spinning(true).build();
        let starting = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .can_target(false)
            .build();
        starting.append(&spinner);
        let starting_text = gtk::Label::new(None);
        let app_name = state.name.clone();
        bind(&starting_text, move |l| {
            l.set_label(&fill(tr("Starting {}…"), &[&app_name]));
        });
        starting.append(&starting_text);
        app_area.add_overlay(&starting);
        let card = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .css_classes(["card", "notice", "over-app"])
            .visible(false)
            .build();
        app_area.add_overlay(&card);
        root.append(&app_area);

        let grip = gtk::Box::builder()
            .halign(gtk::Align::End)
            .width_request(12)
            .height_request(12)
            .css_classes(["grip"])
            .visible(false)
            .build();
        bind(&grip, |g| g.set_tooltip_text(Some(tr("Drag to resize"))));
        grip.set_cursor(gdk::Cursor::from_name("nwse-resize", None).as_ref());
        root.append(&grip);

        if let Some(open) = &open_app {
            let on = on.clone();
            open.connect_clicked(move |b| {
                // The same button opens the app and brings a collapsed one back.
                on(if b.has_css_class("shows") {
                    Command::Show
                } else {
                    Command::App(Request::Open)
                });
            });
        }

        let group = gio::SimpleActionGroup::new();
        for (action, command) in [
            ("open", Command::App(Request::Open)),
            ("own-window", Command::App(Request::OwnWindow)),
            ("restart", Command::App(Request::Restart)),
            ("close", Command::App(Request::Close)),
            ("show", Command::Show),
            ("collapse", Command::Collapse),
            ("focus", Command::ToggleFocus),
        ] {
            let entry = gio::SimpleAction::new(action, None);
            let on = on.clone();
            entry.connect_activate(move |_, _| on(command));
            group.add_action(&entry);
        }
        let talk = gio::SimpleAction::new("talk", None);
        let pressed = on.clone();
        talk.connect_activate(move |_, _| pressed(Command::GiveTurn));
        group.add_action(&talk);
        root.insert_action_group("block", Some(&group));

        Self {
            root,
            head,
            title,
            name,
            badge,
            keyboard,
            wave,
            status,
            actions,
            talk,
            open_app,
            tools,
            focus,
            collapse,
            menu,
            notice,
            app_area,
            sizer,
            starting,
            card,
            grip,
            view: RefCell::default(),
            panel: RefCell::default(),
            expanded: Cell::new(false),
            on,
        }
    }

    /// The app is on screen or about to be, at its full size.
    pub fn expanded(&self) -> bool {
        self.expanded.get()
    }

    pub fn update(&self, s: &BlockState, panel: &Panel, shape: Shape) {
        use gtk::accessible::Property;
        let expanded = panel.live && !shape.collapsed;
        self.arrange(expanded);
        self.set_view(panel.view.as_ref());
        if *self.panel.borrow() != *panel {
            self.fill_notice(panel);
            self.panel.replace(panel.clone());
        }
        self.app_area.set_visible(expanded);
        self.grip.set_visible(expanded && !shape.focused);
        self.notice
            .set_visible(!panel.live && panel.notice.is_some());
        self.card.set_visible(panel.live && panel.notice.is_some());
        self.starting
            .set_visible(!panel.shown && panel.notice.is_none());
        self.sizer.set_size_request(shape.size.0, shape.size.1);
        self.root
            .set_width_request(if !panel.live && panel.notice.is_some() {
                NOTICE_WIDTH
            } else if expanded {
                -1
            } else if s.is_ai {
                WIDTH
            } else {
                USER_WIDTH
            });

        let status = match s.status {
            Status::Listening if !s.is_ai => tr("Mic on"),
            Status::WaitingForApp if s.show_open_app && !panel.live => tr("Not open yet"),
            _ => tr(s.status.text_for(panel.live && panel.shown)),
        };
        let name = tr(&s.name);
        self.name.set_label(name);
        self.badge.set_visible(s.has_turn);
        self.status.set_label(status);
        for (class, on) in [
            // A held back voice is not lit: nobody hears it from the loudspeakers.
            ("speaking", s.status == Status::Speaking),
            ("has-turn", s.has_turn),
            ("held-back", s.status == Status::HeldBack),
            ("offline", !s.online),
            ("expanded", expanded),
        ] {
            if on {
                self.root.add_css_class(class);
            } else {
                self.root.remove_css_class(class);
            }
        }
        let turn = if s.has_turn { tr(", has the turn") } else { "" };
        self.root
            .update_property(&[Property::Label(&format!("{name}, {status}{turn}"))]);
        self.wave
            .update_property(&[Property::Label(&fill(tr("Voice level of {}"), &[name]))]);
        self.talk.set_enabled(s.can_give_turn);
        if let Some(b) = &self.open_app {
            let collapsed = panel.live && shape.collapsed;
            let offer = !panel.live && panel.notice.is_none() && s.show_open_app;
            b.set_visible(collapsed || offer);
            self.actions.set_visible(collapsed || offer);
            // A missing app is the next step: the brightest thing in the room.
            if offer && !collapsed {
                b.add_css_class("suggested-action");
            } else {
                b.remove_css_class("suggested-action");
            }
            let (text, spoken) = if collapsed {
                b.add_css_class("shows");
                (tr("Show app"), fill(tr("Show the {} app"), &[name]))
            } else {
                b.remove_css_class("shows");
                (
                    tr(Request::Open.label()),
                    fill(tr("Open the {} app"), &[name]),
                )
            };
            b.set_label(text);
            b.update_property(&[Property::Label(&spoken)]);
        }
        if s.is_ai {
            self.focus.set_visible(expanded);
            self.collapse.set_visible(expanded && !shape.focused);
            self.focus.set_icon_name(if shape.focused {
                "view-restore-symbolic"
            } else {
                "view-fullscreen-symbolic"
            });
            name_button(
                &self.focus,
                &if shape.focused {
                    tr("Back to the room").to_string()
                } else {
                    fill(tr("Focus on {}"), &[name])
                },
            );
            let label = fill(tr("{} menu"), &[name]);
            self.menu.set_tooltip_text(Some(&label));
            self.menu.update_property(&[Property::Label(&label)]);
            self.fill_menu(&s.name, panel, shape);
        }
    }

    /// One row of controls above the app, or the compact column.
    fn arrange(&self, expanded: bool) {
        if self.expanded.replace(expanded) == expanded {
            return;
        }
        let horizontal = expanded;
        self.head.set_orientation(if horizontal {
            gtk::Orientation::Horizontal
        } else {
            gtk::Orientation::Vertical
        });
        self.head.set_spacing(if horizontal { 12 } else { 10 });
        // The resize corner sits close under the app.
        self.root.set_spacing(if horizontal { 2 } else { 10 });
        self.head.set_margin_bottom(if horizontal { 6 } else { 0 });
        self.name.set_hexpand(!horizontal);
        self.name
            .set_max_width_chars(if horizontal { -1 } else { 1 });
        self.name.set_ellipsize(if horizontal {
            gtk::pango::EllipsizeMode::None
        } else {
            gtk::pango::EllipsizeMode::End
        });
        self.wave
            .set_width_request(if horizontal { 110 } else { -1 });
        self.wave
            .set_height_request(if horizontal { EXPANDED_WAVE } else { WAVE });
        if self.open_app.is_some() && self.tools.parent().is_some() {
            if horizontal {
                self.title.remove(&self.tools);
                self.head.append(&self.tools);
            } else {
                self.head.remove(&self.tools);
                self.title.append(&self.tools);
            }
        }
    }

    fn set_view(&self, view: Option<&gtk::Widget>) {
        if self.view.borrow().as_ref() == view {
            return;
        }
        if let Some(old) = self.view.take() {
            self.app_area.remove_overlay(&old);
        }
        if let Some(view) = view {
            view.set_hexpand(true);
            view.set_vexpand(true);
            view.set_halign(gtk::Align::Fill);
            view.set_valign(gtk::Align::Fill);
            self.app_area.add_overlay(view);
            // Messages stay on top of the app.
            for above in [&self.starting, &self.card] {
                above.insert_before(&self.app_area, None::<&gtk::Widget>);
            }
            self.view.replace(Some(view.clone()));
        }
    }

    /// Gives the keyboard to the app, if it takes it.
    pub fn focus_view(&self) {
        if let Some(view) = self.view.borrow().as_ref()
            && view.is_focusable()
            && !view.has_focus()
        {
            view.grab_focus();
        }
    }

    fn fill_notice(&self, panel: &Panel) {
        for container in [&self.notice, &self.card] {
            while let Some(child) = container.first_child() {
                container.remove(&child);
            }
        }
        let Some(notice) = &panel.notice else { return };
        let container = if panel.live { &self.card } else { &self.notice };
        let text = gtk::Label::builder()
            .label(&notice.text)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .xalign(0.0)
            // Wrap inside the block instead of widening it.
            .width_chars(20)
            .max_width_chars(30)
            .build();
        container.append(&text);
        for &request in &notice.actions {
            let button = gtk::Button::new();
            bind(&button, move |b| b.set_label(tr(request.label())));
            if request == Request::Dismiss {
                button.add_css_class("flat");
            }
            let on = self.on.clone();
            // Pressing it takes the notice, and so this button, away: let the press end first.
            button.connect_clicked(move |_| {
                let on = on.clone();
                glib::idle_add_local_once(move || on(Command::App(request)));
            });
            container.append(&button);
        }
    }

    fn fill_menu(&self, name: &str, panel: &Panel, shape: Shape) {
        let menu = gio::Menu::new();
        let talk = gio::Menu::new();
        talk.append(
            Some(&fill(tr("Talk only to {}"), &[name])),
            Some("block.talk"),
        );
        menu.append_section(None, &talk);
        let app = gio::Menu::new();
        if panel.live {
            if shape.collapsed {
                app.append(Some(tr("Show app")), Some("block.show"));
            } else {
                let focus = if shape.focused {
                    tr("Back to the room")
                } else {
                    tr("Focus on this app")
                };
                app.append(Some(focus), Some("block.focus"));
                app.append(Some(tr("Collapse")), Some("block.collapse"));
            }
            app.append(Some(tr("Restart app")), Some("block.restart"));
            app.append(Some(tr("Close app")), Some("block.close"));
        } else {
            app.append(Some(tr("Open app here")), Some("block.open"));
        }
        menu.append_section(None, &app);
        let window = gio::Menu::new();
        let text = if panel.live {
            tr("Move to its own window")
        } else {
            tr("Open in its own window")
        };
        window.append(Some(text), Some("block.own-window"));
        menu.append_section(None, &window);
        let same = self
            .menu
            .menu_model()
            .is_some_and(|old| same_menu(&old, menu.upcast_ref()));
        if !same {
            self.menu.set_menu_model(Some(&menu));
        }
    }

    pub fn set_keyboard(&self, has: bool) {
        self.keyboard.set_visible(has);
        if has {
            self.root.add_css_class("has-keyboard");
        } else {
            self.root.remove_css_class("has-keyboard");
        }
    }

    pub fn set_level(&self, fraction: f64) {
        self.wave.set_level(fraction);
    }
}

/// The style class that gives a block its participant's colour.
fn voice_class(id: &str) -> &'static str {
    match id {
        "user" => "voice-user",
        "claude" => "voice-claude",
        "gpt" => "voice-gpt",
        _ => "voice-other",
    }
}

/// Whether two menus of sections show the same items, so an open one need not be rebuilt.
fn same_menu(a: &gio::MenuModel, b: &gio::MenuModel) -> bool {
    let labels = |m: &gio::MenuModel| -> Vec<String> {
        (0..m.n_items())
            .filter_map(|i| m.item_link(i, "section"))
            .flat_map(|s| {
                (0..s.n_items())
                    .filter_map(|j| {
                        s.item_attribute_value(j, "label", None)
                            .and_then(|v| v.get::<String>())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    labels(a) == labels(b)
}
