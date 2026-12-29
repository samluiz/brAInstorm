//! The room: one draggable block per participant and an arrow per live voice link.
use brainstorm_protocol::Snapshot;
use gtk::glib;
use gtk::prelude::{Cast, WidgetExt};
use gtk::subclass::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::rc::Rc;

#[path = "canvas/block.rs"]
mod block;
#[path = "canvas/brand.rs"]
pub mod brand;
#[path = "canvas/geometry.rs"]
mod geometry;
#[path = "canvas/onboarding.rs"]
mod onboarding;
#[path = "canvas/panel.rs"]
mod panel;
#[path = "canvas/state.rs"]
mod state;
#[path = "canvas/wave.rs"]
mod wave;

// The canvas example feeds no notices.
#[allow(unused_imports)]
pub use panel::{Notice, Panel, Request};

/// Where the user left things; saved between runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    /// Top-left corner of each block in plane coordinates, by participant id.
    pub positions: BTreeMap<String, (f64, f64)>,
    pub zoom: f64,
    pub pan: (f64, f64),
    /// The user has placed blocks, so their positions are kept. Otherwise the room
    /// arranges itself. Files from before this field had positions that are kept.
    #[serde(default = "yes")]
    pub arranged: bool,
    /// The user chose the view; otherwise the room frames itself.
    #[serde(default)]
    pub manual_view: bool,
    /// Size and state of the blocks that have held an app.
    #[serde(default)]
    pub apps: BTreeMap<String, AppBox>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppBox {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub collapsed: bool,
}

pub const DEFAULT_APP: (f64, f64) = (960.0, 640.0);
pub const MIN_APP: (f64, f64) = (480.0, 360.0);
const MAX_APP: (f64, f64) = (2400.0, 1600.0);

impl Default for AppBox {
    fn default() -> Self {
        Self {
            width: DEFAULT_APP.0,
            height: DEFAULT_APP.1,
            collapsed: false,
        }
    }
}

impl AppBox {
    /// The default size, smaller if a view of this size could not show it whole.
    fn within(width: f64, height: f64) -> Self {
        let room = |view: f64, chrome: f64, or: f64| {
            if view > 0.0 {
                (view - chrome).min(or)
            } else {
                or
            }
        };
        Self {
            width: room(width, 40.0, DEFAULT_APP.0),
            height: room(height, 84.0, DEFAULT_APP.1),
            collapsed: false,
        }
        .sanitized()
    }

    /// From saved or dragged numbers, which may be out of range.
    fn sanitized(self) -> Self {
        let fit = |v: f64, or: f64, low: f64, high: f64| {
            if v.is_finite() {
                v.clamp(low, high).round()
            } else {
                or
            }
        };
        Self {
            width: fit(self.width, DEFAULT_APP.0, MIN_APP.0, MAX_APP.0),
            height: fit(self.height, DEFAULT_APP.1, MIN_APP.1, MAX_APP.1),
            ..self
        }
    }
}

glib::wrapper! {
    pub struct Canvas(ObjectSubclass<imp::Canvas>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Canvas {
    pub fn new(layout: Option<Layout>) -> Self {
        let canvas: Self = glib::Object::new();
        if let Some(layout) = layout {
            canvas.imp().restore(layout);
        }
        canvas
    }
    /// None = the daemon is not connected: blocks stay, dimmed and inactive.
    pub fn set_snapshot(&self, snapshot: Option<&Snapshot>) {
        self.imp().set_snapshot(snapshot);
    }
    /// The widget that floats at the bottom, which the room keeps clear of.
    pub fn set_dock(&self, dock: &impl gtk::prelude::IsA<gtk::Widget>) {
        self.imp().set_dock(dock.upcast_ref());
    }
    /// The shortcuts for the bottom corner: with their names, and the keys alone for when
    /// there is less space.
    pub fn set_shortcuts(&self, rows: [gtk::Widget; 2]) {
        self.imp().set_shortcuts(rows);
    }
    /// Whether the first run is over, so that its steps are not shown.
    pub fn set_onboarded(&self, onboarded: bool) {
        self.imp().onboarded.set(onboarded);
        self.queue_allocate();
    }
    /// Called once, when the first run's last step is done.
    pub fn connect_onboarded(&self, f: impl Fn() + 'static) {
        self.imp().onboarded_callback.replace(Some(Rc::new(f)));
    }
    /// Called with the AIs whose app is running inside the room, when an app changes.
    pub fn connect_live_changed(&self, f: impl Fn(Vec<String>) + 'static) {
        self.imp().live_changed.replace(Some(Rc::new(f)));
    }
    /// "Talk only to" chosen in an AI's menu.
    pub fn connect_give_turn(&self, f: impl Fn(&str) + 'static) {
        self.imp().give_turn.borrow_mut().push(Rc::new(f));
    }
    /// Something was asked about the app of an AI.
    pub fn connect_app_request(&self, f: impl Fn(&str, Request) + 'static) {
        self.imp().app_request.borrow_mut().push(Rc::new(f));
    }
    /// What the block of this AI holds now.
    pub fn set_panel(&self, id: &str, panel: Panel) {
        self.imp().set_panel(id, panel);
    }
    /// Expands the block of this AI and brings it into sight.
    pub fn reveal_app(&self, id: &str) {
        self.imp().reveal_app(id);
    }
    /// Called with the name of the app that has the keyboard, or None.
    pub fn connect_keyboard(&self, f: impl Fn(Option<&str>) + 'static) {
        self.imp().keyboard_changed.borrow_mut().push(Rc::new(f));
    }
    /// Called after a drag, pan or zoom ends.
    pub fn connect_layout_changed(&self, f: impl Fn(&Layout) + 'static) {
        self.imp().layout_changed.borrow_mut().push(Rc::new(f));
    }
    /// Zoom and pan so every block is visible and centred.
    pub fn fit(&self) {
        self.imp().leave_focus();
        self.imp().fit();
    }
    /// Zooms around the middle; `None` goes to the actual size.
    pub fn zoom_by(&self, factor: Option<f64>) {
        self.imp().zoom_by(factor);
    }
    /// Forgets where blocks were put and arranges the room again.
    pub fn rearrange(&self) {
        self.imp().rearrange();
    }
}

mod imp {
    use super::block::{self, Block, Command, Shape};
    use super::brand;
    use super::geometry::{self, Curve, Picture, Point, Rect, View};
    use super::onboarding::{self, Onboarding};
    use super::panel::{Panel, Request};
    use super::state::{Arrow, BlockState, Scene, USER, VoiceWatch, meter_fraction};
    use super::{AppBox, Layout, MIN_APP};
    use crate::i18n::{bind, fill, tr};
    use adw::prelude::*;
    use brainstorm_protocol::Snapshot;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib, graphene, gsk};
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, HashMap};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    const GRID: f64 = 24.0;
    /// Space between the dock and the bottom edge.
    const DOCK_MARGIN: i32 = 10;
    /// Space between the steps of the first run and the top edge.
    const STEPS_TOP: i32 = 20;
    /// Space between an arrow and the blocks it joins.
    const GAP: f64 = 8.0;
    const FIT_PADDING: f64 = 32.0;
    /// Room kept between blocks that would overlap.
    const APART: f64 = 24.0;
    /// Margin around a focused app.
    const FOCUS_PADDING: f64 = 8.0;
    /// Below this zoom the text of an app is hard to read, and focusing on it is offered.
    const SMALL_ZOOM: f64 = 0.85;
    /// How long the room takes to arrange itself anew, in µs.
    const GLIDE: f64 = 280_000.0;
    /// The most one frame advances it, in µs: laying out an app that opens is slow, and
    /// must delay the glide instead of skipping its start.
    const GLIDE_STEP: i64 = 34_000;
    /// How long an app stays in sight once in voice mode, so that it is seen to be on.
    const VOICE_SETTLES: Duration = Duration::from_millis(1200);
    /// Shortest time between two animation frames, in µs: at most 30 per second.
    const FRAME: i64 = 32_000;

    type IdCallback = Rc<dyn Fn(&str)>;
    type LayoutCallback = Rc<dyn Fn(&Layout)>;

    type KeyboardCallback = Rc<dyn Fn(Option<&str>)>;
    type AppCallback = Rc<dyn Fn(&str, Request)>;
    type LiveCallback = Rc<dyn Fn(Vec<String>)>;

    /// A change of the room being shown.
    struct Glide {
        from: Picture,
        /// From 0 to 1, before easing.
        done: f64,
        /// Time of the last frame, in µs.
        last: i64,
    }

    #[derive(Clone)]
    enum Drag {
        Block { id: String, origin: Point },
        Resize { id: String, origin: (Point, AppBox) },
        Pan { origin: Point },
    }

    #[derive(Default)]
    pub struct Canvas {
        pub give_turn: RefCell<Vec<IdCallback>>,
        pub app_request: RefCell<Vec<AppCallback>>,
        pub keyboard_changed: RefCell<Vec<KeyboardCallback>>,
        pub layout_changed: RefCell<Vec<LayoutCallback>>,
        scene: RefCell<Scene>,
        blocks: RefCell<HashMap<String, Block>>,
        /// Where each block belongs.
        positions: RefCell<BTreeMap<String, Point>>,
        /// Where each block is drawn: its place, moved if it would overlap another.
        places: RefCell<HashMap<String, Point>>,
        arranged: Cell<bool>,
        /// The viewport the room is arranged around.
        frame: Cell<Option<(f64, f64)>>,
        panels: RefCell<HashMap<String, Panel>>,
        boxes: RefCell<BTreeMap<String, AppBox>>,
        voices: RefCell<HashMap<String, VoiceWatch>>,
        /// The app filling the view, and the view to go back to.
        focus: RefCell<Option<(String, View)>>,
        keyboard: RefCell<Option<String>>,
        keyboard_handler: RefCell<Option<(gtk::Window, glib::SignalHandlerId)>>,
        /// "Show at full size", floating over a room zoomed out.
        pill: RefCell<Option<gtk::Button>>,
        pill_target: RefCell<Option<String>>,
        /// Block sizes from the last allocation, in plane units.
        sizes: RefCell<HashMap<String, (f64, f64)>>,
        view: Cell<View>,
        /// The room frames itself. Moving it by hand ends that, until an app opens or closes.
        follow: Cell<bool>,
        /// The viewport of the last allocation.
        viewport: Cell<Option<(f64, f64)>>,
        /// Where the last allocation wanted everything, and what was drawn of it.
        aim: RefCell<Picture>,
        drawn: RefCell<Picture>,
        /// The change under way.
        glide: RefCell<Option<Glide>>,
        /// The next change of view is to be seen happening even if the user asked for it.
        smooth: Cell<bool>,
        glide_ticks: Cell<bool>,
        pointer: Cell<Option<Point>>,
        drag: RefCell<Option<Drag>>,
        /// The current drag has moved something.
        moved: Cell<bool>,
        dock: RefCell<Option<gtk::Widget>>,
        shortcuts: RefCell<Vec<gtk::Widget>>,
        /// Height at the bottom that the dock covers; nothing is arranged under it.
        inset: Cell<f64>,
        steps: RefCell<Option<Onboarding>>,
        pub onboarded: Cell<bool>,
        pub live_changed: RefCell<Option<LiveCallback>>,
        pub onboarded_callback: RefCell<Option<Rc<dyn Fn()>>>,
        tick: RefCell<Option<gtk::TickCallbackId>>,
        last_frame: Cell<i64>,
        /// Animation clock in µs.
        time: Cell<i64>,
        save_timeout: RefCell<Option<glib::SourceId>>,
        style_handlers: RefCell<Vec<glib::SignalHandlerId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Canvas {
        const NAME: &'static str = "BrainstormCanvas";
        type Type = super::Canvas;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("brainstormcanvas");
            klass.set_accessible_role(gtk::AccessibleRole::Group);
        }
    }

    impl ObjectImpl for Canvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            if let Some(display) = gdk::Display::default() {
                brand::install(&display);
            }
            self.follow.set(true);
            obj.set_overflow(gtk::Overflow::Hidden);
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            // So that a click on the background takes the keyboard from an app.
            obj.set_focusable(true);
            bind(&*obj, |canvas| {
                canvas
                    .update_property(&[gtk::accessible::Property::Label(tr("Conversation room"))]);
                let imp = canvas.imp();
                let ids: Vec<String> = imp.blocks.borrow().keys().cloned().collect();
                ids.iter().for_each(|id| imp.refresh(id));
            });

            let steps = Onboarding::new();
            steps.root.set_parent(&*obj);
            self.steps.replace(Some(steps));

            let pill = gtk::Button::builder()
                .css_classes(["pill", "full-size"])
                .build();
            pill.set_parent(&*obj);
            pill.connect_clicked(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let target = obj.imp().pill_target.borrow().clone();
                    if let Some(id) = target {
                        obj.imp().enter_focus(&id);
                    }
                }
            ));
            self.pill.replace(Some(pill));

            self.add_gestures();

            let style = adw::StyleManager::default();
            let handlers = ["dark", "high-contrast"].map(|name| {
                let weak = obj.downgrade();
                style.connect_notify_local(Some(name), move |_, _| {
                    if let Some(c) = weak.upgrade() {
                        c.queue_draw();
                    }
                })
            });
            self.style_handlers.replace(handlers.into());
            obj.settings()
                .connect_gtk_enable_animations_notify(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        obj.imp().update_tick();
                        obj.queue_draw();
                    }
                ));
        }

        fn dispose(&self) {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
            if let Some(id) = self.save_timeout.take() {
                id.remove();
                self.emit_layout();
            }
            let style = adw::StyleManager::default();
            for id in self.style_handlers.take() {
                style.disconnect(id);
            }
            self.blocks.borrow_mut().clear();
            self.panels.borrow_mut().clear();
            self.pill.take();
            self.dock.take();
            self.shortcuts.take();
            self.steps.take();
            while let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for Canvas {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            for child in self.children() {
                // GTK wants every child measured before it is allocated.
                child.measure(orientation, -1);
            }
            let natural = match orientation {
                gtk::Orientation::Horizontal => 800,
                _ => 500,
            };
            (0, natural, -1, -1)
        }

        fn size_allocate(&self, width: i32, height: i32, _baseline: i32) {
            self.place_dock(width, height);
            self.place_shortcuts(width, height);
            let mut sizes: HashMap<String, (f64, f64)> = self
                .blocks
                .borrow()
                .iter()
                .map(|(id, b)| {
                    let (_, natural) = b.root.preferred_size();
                    let size = (f64::from(natural.width()), f64::from(natural.height()));
                    (id.clone(), size)
                })
                .collect();
            self.sizes.replace(sizes.clone());
            let (w, h) = (f64::from(width), self.usable_height());
            if width > 0 && height > 0 && !sizes.is_empty() {
                self.place_blocks(w, h);
            }

            let focused = self.focus.borrow().as_ref().map(|f| f.0.clone());
            if let Some(id) = &focused
                && let Some(&(min_w, min_h)) = sizes.get(id)
                && let Some(&at) = self.places.borrow().get(id)
            {
                // It fills the view; its natural size is the smallest it can be.
                let size = (
                    (w - 2.0 * FOCUS_PADDING).max(min_w),
                    (h - 2.0 * FOCUS_PADDING).max(min_h),
                );
                sizes.insert(id.clone(), size);
                let block = Rect::new(at.0, at.1, size.0, size.1);
                let view = View::fit(block, w, h, FOCUS_PADDING);
                // Whole pixels, or the text blurs.
                let pan = (view.pan.0.round(), view.pan.1.round());
                self.view.set(View { pan, ..view });
                self.sizes.replace(sizes.clone());
            }

            let view = self.view.get();
            let mut aim = Picture {
                view,
                ..Picture::default()
            };
            for (id, &at) in self.places.borrow().iter() {
                if let Some(&(w, h)) = sizes.get(id)
                    && focused.as_ref().is_none_or(|f| f == id)
                {
                    let (x, y) = view.to_screen(at);
                    let rect = Rect::new(x, y, w * view.zoom, h * view.zoom);
                    aim.blocks.insert(id.clone(), rect);
                }
            }
            let resized = self.viewport.replace(Some((w, h))) != Some((w, h));
            let drawn = self.glide_to(aim, resized);
            for (id, block) in self.blocks.borrow().iter() {
                let (Some(rect), Some(&(w, h))) = (drawn.blocks.get(id), sizes.get(id)) else {
                    block.root.set_child_visible(false);
                    continue;
                };
                block.root.set_child_visible(true);
                // It has its final size from the start, so an app is resized only once.
                let scale = (rect.w / w.max(1.0)) as f32;
                let transform = gsk::Transform::new()
                    .translate(&graphene::Point::new(rect.x as f32, rect.y as f32))
                    .scale(scale, scale);
                block.root.allocate(w as i32, h as i32, -1, Some(transform));
            }
            self.drawn.replace(drawn);
            self.place_pill(w, h);
            self.place_steps(w);
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            self.draw_grid(snapshot);
            if self.focus.borrow().is_none() {
                self.draw_arrows(snapshot);
            }
            for child in self.children() {
                self.obj().snapshot_child(&child, snapshot);
            }
        }

        fn map(&self) {
            self.parent_map();
            self.update_tick();
            self.watch_keyboard();
        }

        fn unmap(&self) {
            if let Some((window, id)) = self.keyboard_handler.take() {
                window.disconnect(id);
            }
            self.parent_unmap();
            self.set_keyboard(None);
        }
    }

    impl Canvas {
        fn children(&self) -> impl Iterator<Item = gtk::Widget> + use<> {
            std::iter::successors(self.obj().first_child(), |c| c.next_sibling())
        }

        pub fn set_dock(&self, dock: &gtk::Widget) {
            // Above every block.
            dock.insert_after(&*self.obj(), self.pill.borrow().as_ref());
            self.dock.replace(Some(dock.clone()));
        }

        pub fn set_shortcuts(&self, rows: [gtk::Widget; 2]) {
            for row in &rows {
                row.insert_after(&*self.obj(), self.pill.borrow().as_ref());
            }
            self.shortcuts.replace(rows.into());
        }

        /// The fullest row of shortcuts that fits beside the dock, in the strip that blocks
        /// already keep clear of.
        fn place_shortcuts(&self, width: i32, height: i32) {
            let dock = self.dock.borrow();
            let dock = dock.as_ref().filter(|d| d.is_visible());
            let taken = dock.map_or(0, |d| {
                let (least, natural, ..) = d.measure(gtk::Orientation::Horizontal, -1);
                natural.min(width - 2 * DOCK_MARGIN).max(least)
            });
            let free = (width - taken) / 2 - 2 * DOCK_MARGIN;
            let strip = self.inset.get() as i32 - DOCK_MARGIN;
            let mut placed = false;
            for row in self.shortcuts.borrow().iter() {
                let (_, w, ..) = row.measure(gtk::Orientation::Horizontal, -1);
                let (_, h, ..) = row.measure(gtk::Orientation::Vertical, w);
                let shown = !placed && w <= free;
                row.set_child_visible(shown);
                if shown {
                    placed = true;
                    let y = height - DOCK_MARGIN - (strip.max(h) + h) / 2;
                    let at = graphene::Point::new(DOCK_MARGIN as f32, y as f32);
                    row.allocate(w, h, -1, Some(gsk::Transform::new().translate(&at)));
                }
            }
        }

        /// What to draw now on the way to `aim`. A change of the room is a glide; a window
        /// being resized is followed at once, and so is the user's own hand.
        fn glide_to(&self, aim: Picture, resized: bool) -> Picture {
            let now = self.obj().frame_clock().map_or(0, |c| c.frame_time());
            let changed = *self.aim.borrow() != aim;
            let own = self.smooth.replace(false) || self.follow.get();
            let still = self.drag.borrow().is_none() && self.animations();
            let seen = !self.drawn.borrow().blocks.is_empty() && self.obj().is_mapped();
            if !still {
                self.glide.replace(None);
            } else if changed && !resized && own && seen {
                self.glide.replace(Some(Glide {
                    from: self.drawn.borrow().clone(),
                    done: 0.0,
                    last: now,
                }));
                self.tick_glide();
            }
            let mut glide = self.glide.borrow_mut();
            let drawn = match &mut *glide {
                Some(g) => {
                    g.done += (now - g.last).clamp(0, GLIDE_STEP) as f64 / GLIDE;
                    g.last = now;
                    let drawn = g.from.towards(&aim, geometry::ease_out(g.done));
                    if g.done >= 1.0 {
                        glide.take();
                    }
                    drawn
                }
                None => aim.clone(),
            };
            self.aim.replace(aim);
            drawn
        }

        fn tick_glide(&self) {
            if self.glide_ticks.replace(true) {
                return;
            }
            self.obj().add_tick_callback(|canvas, _| {
                let imp = canvas.imp();
                if imp.glide.borrow().is_none() {
                    imp.glide_ticks.set(false);
                    return glib::ControlFlow::Break;
                }
                canvas.queue_allocate();
                canvas.queue_draw();
                glib::ControlFlow::Continue
            });
        }

        /// The user moves the room: it stops framing itself, from where it is seen now.
        fn take_over(&self) {
            self.follow.set(false);
            if self.glide.take().is_some() {
                self.view.set(self.drawn.borrow().view);
            }
        }

        fn frame_room(&self) {
            self.follow.set(true);
            self.obj().queue_allocate();
            self.obj().queue_draw();
        }

        /// The height of the room not covered by the dock.
        fn usable_height(&self) -> f64 {
            (f64::from(self.obj().height()) - self.inset.get()).max(0.0)
        }

        fn place_dock(&self, width: i32, height: i32) {
            let dock = self.dock.borrow();
            let Some(dock) = dock.as_ref().filter(|d| d.is_visible()) else {
                self.inset.set(0.0);
                return;
            };
            let (least, natural, ..) = dock.measure(gtk::Orientation::Horizontal, -1);
            let w = natural.min(width - 2 * DOCK_MARGIN).max(least);
            let (_, h, ..) = dock.measure(gtk::Orientation::Vertical, w);
            let at =
                graphene::Point::new(((width - w) / 2) as f32, (height - h - DOCK_MARGIN) as f32);
            dock.allocate(w, h, -1, Some(gsk::Transform::new().translate(&at)));
            self.inset.set(f64::from(h + DOCK_MARGIN));
        }

        /// Where the steps of the first run end, from the top of the room.
        fn steps_bottom(&self) -> f64 {
            self.steps.borrow().as_ref().map_or(0.0, |steps| {
                let (_, h, ..) = steps.root.measure(gtk::Orientation::Vertical, -1);
                f64::from(STEPS_TOP + h)
            })
        }

        /// Shows the steps of the first run where they cover no block.
        fn place_steps(&self, width: f64) {
            let steps = self.steps.borrow();
            let Some(steps) = steps.as_ref() else { return };
            let root = &steps.root;
            let (_, natural, ..) = root.measure(gtk::Orientation::Horizontal, -1);
            let w = natural.min(width as i32 - 24).max(0);
            let (_, h, ..) = root.measure(gtk::Orientation::Vertical, w);
            let x = (width as i32 - w) / 2;
            let area = Rect::new(f64::from(x), f64::from(STEPS_TOP), w.into(), h.into());
            let view = self.view.get();
            let covers = self.scene.borrow().blocks.iter().any(|b| {
                self.rect(&b.id).is_some_and(|r| {
                    let (x, y) = view.to_screen((r.x, r.y));
                    Rect::new(x, y, r.w * view.zoom, r.h * view.zoom).intersects(&area)
                })
            });
            let expanded = self.blocks.borrow().values().any(|b| b.expanded());
            let online = self.scene.borrow().blocks.iter().any(|b| b.online);
            let shown = !self.onboarded.get() && online && !expanded && !covers;
            root.set_child_visible(shown);
            if shown {
                let at = graphene::Point::new(x as f32, STEPS_TOP as f32);
                root.allocate(w, h, -1, Some(gsk::Transform::new().translate(&at)));
            }
        }

        /// Moves the steps of the first run on, and ends them after the last.
        fn update_steps(&self) {
            if self.onboarded.get() {
                return;
            }
            let panels = self.panels.borrow();
            let live: Vec<&str> = panels
                .iter()
                .filter(|(_, p)| p.live)
                .map(|(id, _)| id.as_str())
                .collect();
            let step = onboarding::step(&self.scene.borrow(), &live);
            if let Some(steps) = self.steps.borrow().as_ref() {
                steps.show(step);
            }
            if step == 3 {
                self.onboarded.set(true);
                let callback = self.onboarded_callback.borrow().clone();
                callback.iter().for_each(|f| f());
                self.obj().queue_allocate();
            }
        }

        pub fn restore(&self, layout: Layout) {
            let positions = layout
                .positions
                .into_iter()
                .filter(|(_, p)| p.0.is_finite() && p.1.is_finite())
                .collect();
            self.positions.replace(positions);
            self.view.set(View::sanitized(layout.zoom, layout.pan));
            self.follow.set(!layout.manual_view);
            self.arranged.set(layout.arranged);
            let boxes = layout
                .apps
                .into_iter()
                .map(|(id, b)| (id, b.sanitized()))
                .collect();
            self.boxes.replace(boxes);
        }

        pub fn set_snapshot(&self, snapshot: Option<&Snapshot>) {
            let scene = match snapshot {
                Some(s) => Scene::new(s),
                None => self.scene.borrow().offline(),
            };
            let changed = *self.scene.borrow() != scene;
            if changed {
                self.scene.replace(scene);
                self.sync_blocks();
                self.watch_voices();
            }
            // Levels change far more often than anything else and redraw only their meter.
            let blocks = self.blocks.borrow();
            match snapshot {
                Some(s) => {
                    for p in &s.participants {
                        if let Some(b) = blocks.get(&p.id) {
                            b.set_level(meter_fraction(p.level));
                        }
                    }
                }
                None => blocks.values().for_each(|b| b.set_level(0.0)),
            }
            drop(blocks);
            if changed {
                self.update_steps();
                self.update_tick();
                self.obj().queue_allocate();
                self.obj().queue_draw();
            }
        }

        /// An app in voice mode has done its part on screen: its block shrinks to the voice.
        fn watch_voices(&self) {
            let scene = self.scene.borrow();
            let mut voices = self.voices.borrow_mut();
            // Offline says nothing about the apps.
            for block in scene.blocks.iter().filter(|b| b.is_ai && b.online) {
                let watch = voices.entry(block.id.clone()).or_default();
                if !watch.update(block.in_voice, Instant::now()) {
                    continue;
                }
                let (weak, id) = (self.obj().downgrade(), block.id.clone());
                glib::timeout_add_local_once(VOICE_SETTLES, move || {
                    if let Some(canvas) = weak.upgrade() {
                        canvas.imp().shrink_to_voice(&id);
                    }
                });
            }
        }

        fn shrink_to_voice(&self, id: &str) {
            let settled = self
                .voices
                .borrow_mut()
                .get_mut(id)
                .is_some_and(|w| w.settled());
            let expanded = |id: &str| self.blocks.borrow().get(id).is_some_and(|b| b.expanded());
            if !settled || !expanded(id) {
                return;
            }
            self.collapse(id);
        }

        fn sync_blocks(&self) {
            let obj = self.obj();
            let states: Vec<BlockState> = self.scene.borrow().blocks.clone();
            let mut blocks = self.blocks.borrow_mut();
            blocks.retain(|id, b| {
                let keep = states.iter().any(|s| &s.id == id);
                if !keep {
                    b.root.unparent();
                }
                keep
            });
            for state in &states {
                if !blocks.contains_key(&state.id) {
                    let weak = obj.downgrade();
                    let id = state.id.clone();
                    let block = Block::new(state, move |command| {
                        if let Some(canvas) = weak.upgrade() {
                            canvas.imp().command(&id, command);
                        }
                    });
                    // The pill stays the last child, above every block.
                    block.root.insert_before(&*obj, self.pill.borrow().as_ref());
                    self.pan_to_keyboard_focus(&block, &state.id);
                    self.add_app_clicks(&block);
                    blocks.insert(state.id.clone(), block);
                }
            }
            drop(blocks);
            states.iter().for_each(|s| self.refresh(&s.id));
        }

        /// Redraws one block from its state, its app and its shape.
        fn refresh(&self, id: &str) {
            let Some(state) = self
                .scene
                .borrow()
                .blocks
                .iter()
                .find(|b| b.id == id)
                .cloned()
            else {
                return;
            };
            let panel = self.panels.borrow().get(id).cloned().unwrap_or_default();
            let app = self.boxes.borrow().get(id).copied().unwrap_or_default();
            let focused = self.focus.borrow().as_ref().is_some_and(|f| f.0 == id);
            // A focused app is as large as the view; its request only sets the least.
            let size = if focused {
                (MIN_APP.0, MIN_APP.1)
            } else {
                (app.width, app.height)
            };
            let shape = Shape {
                size: (size.0 as i32, size.1 as i32),
                collapsed: app.collapsed,
                focused,
            };
            let blocks = self.blocks.borrow();
            let Some(block) = blocks.get(id) else { return };
            let was = block.expanded();
            block.update(&state, &panel, shape);
            if was != block.expanded() {
                self.follow.set(true);
            }
            drop(blocks);
            self.obj().queue_allocate();
            self.obj().queue_draw();
        }

        fn command(&self, id: &str, command: Command) {
            match command {
                Command::GiveTurn => {
                    let callbacks = self.give_turn.borrow().clone();
                    callbacks.iter().for_each(|f| f(id));
                }
                Command::Show => self.reveal_app(id),
                Command::Collapse => self.collapse(id),
                Command::ToggleFocus => {
                    let focused = self.focus.borrow().as_ref().is_some_and(|f| f.0 == id);
                    if focused {
                        self.leave_focus();
                    } else {
                        self.enter_focus(id);
                    }
                }
                Command::App(request) => {
                    let callbacks = self.app_request.borrow().clone();
                    callbacks.iter().for_each(|f| f(id, request));
                }
            }
        }

        pub fn set_panel(&self, id: &str, panel: Panel) {
            let live = panel.live;
            self.panels.borrow_mut().insert(id.to_string(), panel);
            let focused = self.focus.borrow().as_ref().is_some_and(|f| f.0 == id);
            if focused && !live {
                self.leave_focus();
            }
            // Its view may be about to go: do not leave the keyboard in it.
            if !live && self.keyboard.borrow().as_deref() == Some(id) {
                self.obj().grab_focus();
                self.set_keyboard(None);
            }
            self.refresh(id);
            self.update_steps();
            let live = self
                .panels
                .borrow()
                .iter()
                .filter(|(_, p)| p.live)
                .map(|(id, _)| id.clone())
                .collect();
            let callback = self.live_changed.borrow().clone();
            if let Some(f) = callback {
                f(live);
            }
        }

        pub fn reveal_app(&self, id: &str) {
            // A first app is made to fit the window at its actual size, so it is crisp.
            let obj = self.obj();
            let mut boxes = self.boxes.borrow_mut();
            let fitted = || AppBox::within(f64::from(obj.width()), self.usable_height());
            boxes.entry(id.to_string()).or_insert_with(fitted).collapsed = false;
            drop(boxes);
            let focused_other = self.focus.borrow().as_ref().is_some_and(|f| f.0 != id);
            if focused_other {
                self.leave_focus();
            }
            self.follow.set(true);
            self.refresh(id);
            self.save_soon();
        }

        fn collapse(&self, id: &str) {
            self.leave_focus();
            if self.keyboard.borrow().as_deref() == Some(id) {
                self.obj().grab_focus();
            }
            let mut boxes = self.boxes.borrow_mut();
            boxes.entry(id.to_string()).or_default().collapsed = true;
            drop(boxes);
            self.refresh(id);
            self.save_soon();
        }

        fn enter_focus(&self, id: &str) {
            let expanded = self.blocks.borrow().get(id).is_some_and(|b| b.expanded());
            if !expanded {
                return;
            }
            self.leave_focus();
            self.focus.replace(Some((id.to_string(), self.view.get())));
            self.smooth.set(true);
            self.refresh(id);
        }

        pub fn leave_focus(&self) {
            let Some((id, view)) = self.focus.take() else {
                return;
            };
            self.view.set(view);
            self.smooth.set(true);
            self.refresh(&id);
        }

        pub fn zoom_by(&self, factor: Option<f64>) {
            self.leave_focus();
            let obj = self.obj();
            let middle = (f64::from(obj.width()) / 2.0, f64::from(obj.height()) / 2.0);
            let view = self.view.get();
            let zoom = factor.map_or(1.0, |f| view.zoom * f);
            self.follow.set(false);
            self.smooth.set(true);
            self.set_view(view.zoomed_at(middle, zoom));
            self.save_soon();
        }

        pub fn rearrange(&self) {
            self.leave_focus();
            self.arranged.set(false);
            self.positions.borrow_mut().clear();
            self.fit();
            self.obj().queue_allocate();
        }

        fn watch_keyboard(&self) {
            let Some(window) = self.obj().root().and_downcast::<gtk::Window>() else {
                return;
            };
            let weak = self.obj().downgrade();
            let id = window.connect_notify_local(Some("focus-widget"), move |window, _| {
                let Some(canvas) = weak.upgrade() else { return };
                let imp = canvas.imp();
                let focus = gtk::prelude::GtkWindowExt::focus(window);
                let holder = focus.and_then(|focus| {
                    let blocks = imp.blocks.borrow();
                    let holds = |b: &Block| {
                        focus == *b.app_area.upcast_ref::<gtk::Widget>()
                            || focus.is_ancestor(&b.app_area)
                    };
                    blocks
                        .iter()
                        .find(|(_, b)| holds(b))
                        .map(|(id, _)| id.clone())
                });
                imp.set_keyboard(holder);
            });
            self.keyboard_handler.replace(Some((window, id)));
        }

        fn set_keyboard(&self, holder: Option<String>) {
            if *self.keyboard.borrow() == holder {
                return;
            }
            self.keyboard.replace(holder.clone());
            for (id, block) in self.blocks.borrow().iter() {
                block.set_keyboard(holder.as_ref() == Some(id));
            }
            let name = holder.and_then(|id| {
                let scene = self.scene.borrow();
                scene
                    .blocks
                    .iter()
                    .find(|b| b.id == id)
                    .map(|b| b.name.clone())
            });
            let callbacks = self.keyboard_changed.borrow().clone();
            callbacks.iter().for_each(|f| f(name.as_deref()));
        }

        /// A press on an app gives it the keyboard. The press still reaches the app.
        fn add_app_clicks(&self, block: &Block) {
            let click = gtk::GestureClick::new();
            click.set_button(0);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = self.obj().downgrade();
            let area = block.app_area.downgrade();
            click.connect_pressed(move |_, _, _, _| {
                let (Some(canvas), Some(area)) = (weak.upgrade(), area.upgrade()) else {
                    return;
                };
                let blocks = canvas.imp().blocks.borrow();
                if let Some(block) = blocks.values().find(|b| b.app_area == area) {
                    block.focus_view();
                }
            });
            block.app_area.add_controller(click);
        }

        /// The app under this point of the canvas, if any.
        fn over_app(&self, x: f64, y: f64) -> bool {
            let mut widget = self.obj().pick(x, y, gtk::PickFlags::DEFAULT);
            while let Some(w) = widget {
                if w.has_css_class("app-area") {
                    return true;
                }
                widget = w.parent();
            }
            false
        }

        fn place_pill(&self, width: f64, height: f64) {
            let pill = self.pill.borrow();
            let Some(pill) = pill.as_ref() else { return };
            let view = self.view.get();
            let middle = view.to_plane((width / 2.0, height / 2.0));
            let target = (self.focus.borrow().is_none() && view.zoom < SMALL_ZOOM)
                .then(|| {
                    self.blocks
                        .borrow()
                        .iter()
                        .filter(|(_, b)| b.expanded())
                        .filter_map(|(id, _)| {
                            let (x, y) = self.rect(id)?.center();
                            Some((id.clone(), (x - middle.0).hypot(y - middle.1)))
                        })
                        .min_by(|a, b| a.1.total_cmp(&b.1))
                })
                .flatten()
                .map(|(id, _)| id);
            let name = target.as_ref().and_then(|id| {
                let scene = self.scene.borrow();
                scene
                    .blocks
                    .iter()
                    .find(|b| &b.id == id)
                    .map(|b| b.name.clone())
            });
            pill.set_child_visible(name.is_some());
            self.pill_target.replace(target);
            if let Some(name) = name {
                let text = fill(tr("Show {} at full size"), &[&name]);
                if pill.label().as_deref() != Some(text.as_str()) {
                    pill.set_label(&text);
                }
                let (_, size) = pill.preferred_size();
                let (w, h) = (size.width(), size.height());
                // In the corner, where it hides least of the room.
                let at = graphene::Point::new(
                    (width as i32 - w - 12) as f32,
                    (height as i32 - h - 12) as f32,
                );
                pill.allocate(w, h, -1, Some(gsk::Transform::new().translate(&at)));
            }
        }

        /// A block reached with Tab must come into sight.
        fn pan_to_keyboard_focus(&self, block: &Block, id: &str) {
            let root = &block.root;
            let area = block.app_area.downgrade();
            let focus = gtk::EventControllerFocus::new();
            let weak = self.obj().downgrade();
            let id = id.to_string();
            focus.connect_enter(move |_| {
                let Some(canvas) = weak.upgrade() else { return };
                // Clicking or typing in an app must not move the room.
                let in_app = area.upgrade().is_some_and(|a| a.focus_child().is_some());
                if in_app || canvas.imp().focus.borrow().is_some() {
                    return;
                }
                let keyboard = canvas
                    .root()
                    .and_downcast::<gtk::Window>()
                    .is_some_and(|w| w.gets_focus_visible());
                if keyboard {
                    canvas.imp().reveal(&id);
                }
            });
            root.add_controller(focus);
        }

        fn reveal(&self, id: &str) {
            let Some(r) = self.rect(id) else { return };
            let mut view = self.view.get();
            let shift = |low: f64, high: f64, size: f64| {
                if low < GAP {
                    GAP - low
                } else if high > size - GAP {
                    (size - GAP - high).max(GAP - low)
                } else {
                    0.0
                }
            };
            let (x0, y0) = view.to_screen((r.x, r.y));
            let (x1, y1) = view.to_screen((r.x + r.w, r.y + r.h));
            let dx = shift(x0, x1, f64::from(self.obj().width()));
            let dy = shift(y0, y1, self.usable_height());
            if dx != 0.0 || dy != 0.0 {
                view.pan = (view.pan.0 + dx, view.pan.1 + dy);
                self.follow.set(false);
                self.smooth.set(true);
                self.set_view(view);
                self.save_soon();
            }
        }

        /// Gives every block its place, and on the first time chooses the view.
        fn place_blocks(&self, width: f64, height: f64) {
            // Under the user's hand the arrangement stays that of the last frame.
            let kept = self.frame.get().filter(|_| !self.follow.get());
            let frame = kept.unwrap_or((width, height));
            self.frame.set(Some(frame));
            let dragged = match &*self.drag.borrow() {
                Some(Drag::Block { id, .. } | Drag::Resize { id, .. }) => Some(id.clone()),
                _ => None,
            };
            let sizes = self.sizes.borrow();
            let scene = self.scene.borrow();
            let blocks = self.blocks.borrow();
            let expanded = |id: &str| blocks.get(id).is_some_and(|b| b.expanded());
            let mut positions = self.positions.borrow_mut();
            let arranged = self.arranged.get();
            let missing = scene.blocks.iter().any(|b| !positions.contains_key(&b.id));
            if missing || !arranged {
                let user = scene.blocks.iter().find(|b| !b.is_ai);
                let ais: Vec<&str> = scene
                    .blocks
                    .iter()
                    .filter(|b| b.is_ai)
                    .map(|b| b.id.as_str())
                    .collect();
                let width_of = f64::from(block::WIDTH);
                let size = |id: &str| sizes.get(id).copied().unwrap_or((width_of, 150.0));
                let ai_sizes: Vec<_> = ais.iter().map(|id| size(id)).collect();
                let user_size = user.map_or((width_of, 100.0), |u| size(&u.id));
                let arrange = if ais.iter().any(|id| expanded(id)) {
                    geometry::expanded_positions
                } else {
                    geometry::default_positions
                };
                let (mut user_at, mut ai_at) = arrange(frame.0, frame.1, user_size, &ai_sizes);
                // In a short window the blocks make way for the steps of the first run.
                if !arranged && !self.onboarded.get() && !ais.iter().any(|id| expanded(id)) {
                    let top = ai_at.iter().map(|p| p.1).fold(f64::MAX, f64::min);
                    let below = frame.1 - user_at.1 - user_size.1 - GAP;
                    let down = (self.steps_bottom() + APART - top).min(below).max(0.0);
                    user_at.1 += down;
                    ai_at.iter_mut().for_each(|p| p.1 += down);
                }
                let defaults = user
                    .map(|u| (u.id.as_str(), user_at))
                    .into_iter()
                    .chain(ais.iter().copied().zip(ai_at));
                let mut taken: Vec<Rect> = positions
                    .iter()
                    .filter_map(|(id, p)| sizes.get(id).map(|s| Rect::new(p.0, p.1, s.0, s.1)))
                    .collect();
                for (id, at) in defaults {
                    if !arranged {
                        positions.insert(id.to_string(), at);
                    } else if !positions.contains_key(id) {
                        let s = size(id);
                        let at = geometry::free_spot(Rect::new(at.0, at.1, s.0, s.1), &taken);
                        positions.insert(id.to_string(), anchor(at, s.0));
                        taken.push(Rect::new(at.0, at.1, s.0, s.1));
                    }
                }
            }

            // A kept position is that of the compact block; a larger one grows from its
            // middle. The one being moved, then the apps, keep their place.
            let mut order: Vec<&str> = scene
                .blocks
                .iter()
                .map(|b| b.id.as_str())
                .filter(|id| positions.contains_key(*id) && sizes.contains_key(*id))
                .collect();
            order.sort_by_key(|id| (dragged.as_deref() != Some(*id), !expanded(id)));
            let mut rects: Vec<Rect> = order
                .iter()
                .map(|id| {
                    let (p, s) = (positions[*id], sizes[*id]);
                    let x = if arranged {
                        p.0 + (f64::from(block::WIDTH) - s.0) / 2.0
                    } else {
                        p.0
                    };
                    Rect::new(x, p.1, s.0, s.1)
                })
                .collect();
            geometry::separate(&mut rects, APART);
            let places = order
                .iter()
                .zip(&rects)
                .map(|(id, r)| (id.to_string(), (r.x, r.y)))
                .collect();
            self.places.replace(places);
            drop((positions, scene, sizes, blocks));

            self.choose_view(width, height);
        }

        fn choose_view(&self, width: f64, height: f64) {
            let old = self.view.get();
            let view = if self.follow.get() {
                self.framed(width, height).unwrap_or(old)
            } else if let Some((w, h)) = self.viewport.get() {
                // What was in the middle of the window stays there.
                let pan = (
                    old.pan.0 + (width - w) / 2.0,
                    old.pan.1 + (height - h) / 2.0,
                );
                View { pan, ..old }
            } else {
                old
            };
            if view != old {
                self.view.set(view);
                self.save_soon();
            }
        }

        /// The view that shows everything in the room.
        fn framed(&self, width: f64, height: f64) -> Option<View> {
            let bounds = self.bounds()?;
            let open = self.blocks.borrow().values().any(|b| b.expanded());
            let inside = bounds.x >= GAP
                && bounds.y >= GAP
                && bounds.x + bounds.w <= width - GAP
                && bounds.y + bounds.h <= height - GAP;
            if !open && !self.arranged.get() && inside {
                // Small blocks are arranged for this very window.
                return Some(View::default());
            }
            let view = View::fit(bounds, width, height, FIT_PADDING);
            // Whole pixels, or the text blurs.
            let pan = (view.pan.0.round(), view.pan.1.round());
            Some(View { pan, ..view })
        }

        /// Keeps blocks where they are now drawn, so that moving one starts from there.
        fn settle(&self) {
            let places = self.places.borrow();
            let sizes = self.sizes.borrow();
            let mut positions = self.positions.borrow_mut();
            for (id, &at) in places.iter() {
                if let Some(size) = sizes.get(id) {
                    positions.insert(id.clone(), anchor(at, size.0));
                }
            }
            self.arranged.set(true);
        }

        fn rect(&self, id: &str) -> Option<Rect> {
            let p = *self.places.borrow().get(id)?;
            let s = *self.sizes.borrow().get(id)?;
            Some(Rect::new(p.0, p.1, s.0, s.1))
        }

        /// Where a block is seen at this moment, in the coordinates of the drawn view.
        fn drawn_rect(&self, id: &str) -> Option<Rect> {
            let drawn = self.drawn.borrow();
            let r = drawn.blocks.get(id)?;
            let (x, y) = drawn.view.to_plane((r.x, r.y));
            let zoom = drawn.view.zoom;
            Some(Rect::new(x, y, r.w / zoom, r.h / zoom))
        }

        /// The smallest rectangle holding every block, in plane coordinates.
        fn bounds(&self) -> Option<Rect> {
            self.scene
                .borrow()
                .blocks
                .iter()
                .filter_map(|b| self.rect(&b.id))
                .reduce(|a, b| a.union(&b))
        }

        pub fn fit(&self) {
            self.frame_room();
            self.save_soon();
        }

        fn set_view(&self, view: View) {
            if view != self.view.get() {
                self.view.set(view);
                self.obj().queue_allocate();
                self.obj().queue_draw();
            }
        }

        fn emit_layout(&self) {
            // A focused view is passing; the one to go back to is what is kept.
            let view = self
                .focus
                .borrow()
                .as_ref()
                .map_or_else(|| self.view.get(), |f| f.1);
            let layout = Layout {
                positions: self.positions.borrow().clone(),
                zoom: view.zoom,
                pan: view.pan,
                arranged: self.arranged.get(),
                manual_view: !self.follow.get(),
                apps: self.boxes.borrow().clone(),
            };
            let callbacks = self.layout_changed.borrow().clone();
            callbacks.iter().for_each(|f| f(&layout));
        }

        /// Reports the layout once a burst of scrolling is over.
        fn save_soon(&self) {
            if let Some(id) = self.save_timeout.take() {
                id.remove();
            }
            let weak = self.obj().downgrade();
            let id = glib::timeout_add_local_once(Duration::from_millis(300), move || {
                if let Some(canvas) = weak.upgrade() {
                    canvas.imp().save_timeout.take();
                    canvas.imp().emit_layout();
                }
            });
            self.save_timeout.replace(Some(id));
        }

        fn add_gestures(&self) {
            let obj = self.obj();

            let motion = gtk::EventControllerMotion::new();
            motion.set_propagation_phase(gtk::PropagationPhase::Capture);
            motion.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| obj.imp().pointer.set(Some((x, y)))
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().pointer.set(None)
            ));
            obj.add_controller(motion);

            let drag = gtk::GestureDrag::new();
            drag.set_button(0);
            drag.connect_drag_begin(glib::clone!(
                #[weak]
                obj,
                move |g, x, y| {
                    let target = obj.imp().drag_target(x, y, g.current_button());
                    if target.is_none() {
                        g.set_state(gtk::EventSequenceState::Denied);
                    }
                    obj.imp().drag.replace(target);
                }
            ));
            drag.connect_drag_update(glib::clone!(
                #[weak]
                obj,
                move |g, dx, dy| {
                    let imp = obj.imp();
                    let Some(target) = imp.drag.borrow().clone() else {
                        return;
                    };
                    // Nothing moves until the pointer has: a click stays a click.
                    // A mouse has no event sequence to ask whether it was claimed.
                    if !imp.moved.get() {
                        if !obj.drag_check_threshold(0, 0, dx as i32, dy as i32) {
                            return;
                        }
                        g.set_state(gtk::EventSequenceState::Claimed);
                        imp.moved.set(true);
                        imp.leave_focus();
                        let target = imp.drag_started(&target);
                        let resize = matches!(target, Drag::Resize { .. });
                        obj.set_cursor_from_name(Some(if resize {
                            "nwse-resize"
                        } else {
                            "grabbing"
                        }));
                        imp.drag.replace(Some(target.clone()));
                        imp.drag_to(&target, dx, dy);
                        return;
                    }
                    imp.drag_to(&target, dx, dy);
                }
            ));
            let drag_over = glib::clone!(
                #[weak]
                obj,
                move || {
                    obj.set_cursor(None);
                    let target = obj.imp().drag.take();
                    if obj.imp().moved.replace(false) {
                        if !matches!(target, Some(Drag::Pan { .. })) {
                            // What was pushed out of the way stays there.
                            obj.imp().settle();
                        }
                        obj.imp().emit_layout();
                    }
                }
            );
            drag.connect_drag_end(glib::clone!(
                #[strong]
                drag_over,
                move |_, _, _| drag_over()
            ));
            drag.connect_cancel(move |_, _| drag_over());
            obj.add_controller(drag.clone());

            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            scroll.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |c, dx, dy| {
                    let imp = obj.imp();
                    // Over an app, scrolling is the app's, with any modifier.
                    if imp.pointer.get().is_some_and(|(x, y)| imp.over_app(x, y)) {
                        return glib::Propagation::Proceed;
                    }
                    imp.leave_focus();
                    imp.smooth.set(false);
                    imp.take_over();
                    let wheel = c.unit() == gdk::ScrollUnit::Wheel;
                    let modifiers = c.current_event_state();
                    let mut view = imp.view.get();
                    if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
                        let at = imp.pointer.get().unwrap_or((
                            f64::from(obj.width()) / 2.0,
                            f64::from(obj.height()) / 2.0,
                        ));
                        let rate = if wheel { 0.1 } else { 0.005 };
                        view = view.zoomed_at(at, view.zoom * (-dy * rate).exp());
                    } else {
                        let step = if wheel { 50.0 } else { 1.0 };
                        let (dx, dy) = if wheel && modifiers.contains(gdk::ModifierType::SHIFT_MASK)
                        {
                            (dy, dx)
                        } else {
                            (dx, dy)
                        };
                        view.pan = (view.pan.0 - dx * step, view.pan.1 - dy * step);
                    }
                    imp.set_view(view);
                    imp.save_soon();
                    glib::Propagation::Stop
                }
            ));
            obj.add_controller(scroll);

            let pinch = gtk::GestureZoom::new();
            // The zoom and plane point under the fingers when the pinch began.
            // None while the pinch is not ours.
            let start = Rc::new(Cell::new(None::<(f64, Point)>));
            pinch.connect_begin(glib::clone!(
                #[weak]
                obj,
                #[weak]
                drag,
                #[strong]
                start,
                move |g, _| {
                    start.set(None);
                    if let Some(center) = g.bounding_box_center() {
                        if obj.imp().over_app(center.0, center.1) {
                            g.set_state(gtk::EventSequenceState::Denied);
                            return;
                        }
                        obj.imp().leave_focus();
                        obj.imp().smooth.set(false);
                        obj.imp().take_over();
                        let view = obj.imp().view.get();
                        start.set(Some((view.zoom, view.to_plane(center))));
                        g.set_state(gtk::EventSequenceState::Claimed);
                        drag.set_state(gtk::EventSequenceState::Denied);
                    }
                }
            ));
            pinch.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |g, scale| {
                    if let (Some((zoom, plane)), Some(center)) =
                        (start.get(), g.bounding_box_center())
                    {
                        obj.imp()
                            .set_view(View::anchored(zoom * scale, plane, center));
                    }
                }
            ));
            pinch.connect_end(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().save_soon()
            ));
            obj.add_controller(pinch);
        }

        /// What a press at this point would drag: a compact block, an expanded one by its
        /// header, its resize corner, or the room. Nothing on a button or on an app.
        fn drag_target(&self, x: f64, y: f64, button: u32) -> Option<Drag> {
            if self.over_app(x, y) {
                return None;
            }
            let pan = Drag::Pan {
                origin: self.view.get().pan,
            };
            let mut widget = self.obj().pick(x, y, gtk::PickFlags::INSENSITIVE);
            // The dock is not a handle for anything.
            let dock = self.dock.borrow();
            if let (Some(dock), Some(picked)) = (dock.as_ref(), &widget)
                && (picked == dock || picked.is_ancestor(dock))
            {
                return None;
            }
            while let Some(w) = widget {
                if w.is::<gtk::Button>() {
                    return None;
                }
                let blocks = self.blocks.borrow();
                if button == gdk::BUTTON_PRIMARY {
                    if let Some((id, _)) = blocks.iter().find(|(_, b)| b.grip == w) {
                        let app = self.boxes.borrow().get(id).copied().unwrap_or_default();
                        return Some(Drag::Resize {
                            id: id.clone(),
                            origin: ((0.0, 0.0), app),
                        });
                    }
                    if let Some((id, _)) = blocks.iter().find(|(_, b)| b.root == w) {
                        // A press on a block takes the keyboard from an app too.
                        self.obj().grab_focus();
                        return Some(Drag::Block {
                            id: id.clone(),
                            origin: (0.0, 0.0),
                        });
                    }
                }
                widget = w.parent();
            }
            self.obj().grab_focus();
            (button != gdk::BUTTON_SECONDARY).then_some(pan)
        }

        /// The pointer has moved enough: note where things are now.
        fn drag_started(&self, target: &Drag) -> Drag {
            self.take_over();
            let place = |id: &str| {
                self.settle();
                self.positions.borrow().get(id).copied().unwrap_or_default()
            };
            match target {
                Drag::Block { id, .. } => {
                    if let Some(b) = self.blocks.borrow().get(id) {
                        b.root
                            .insert_before(&*self.obj(), self.pill.borrow().as_ref());
                    }
                    Drag::Block {
                        id: id.clone(),
                        origin: place(id),
                    }
                }
                Drag::Resize { id, origin } => Drag::Resize {
                    id: id.clone(),
                    origin: (place(id), origin.1),
                },
                Drag::Pan { .. } => Drag::Pan {
                    origin: self.view.get().pan,
                },
            }
        }

        fn drag_to(&self, target: &Drag, dx: f64, dy: f64) {
            let mut view = self.view.get();
            match target {
                Drag::Block { id, origin } => {
                    let at = (origin.0 + dx / view.zoom, origin.1 + dy / view.zoom);
                    self.positions.borrow_mut().insert(id.clone(), at);
                    self.obj().queue_allocate();
                    self.obj().queue_draw();
                }
                Drag::Resize {
                    id,
                    origin: (at, app),
                } => {
                    let next = AppBox {
                        width: app.width + dx / view.zoom,
                        height: app.height + dy / view.zoom,
                        ..*app
                    }
                    .sanitized();
                    // The left edge stays: the place is that of the middle.
                    let moved = (next.width - app.width) / 2.0;
                    self.positions
                        .borrow_mut()
                        .insert(id.clone(), (at.0 + moved, at.1));
                    self.boxes.borrow_mut().insert(id.clone(), next);
                    self.refresh(id);
                }
                Drag::Pan { origin } => {
                    view.pan = (origin.0 + dx, origin.1 + dy);
                    self.set_view(view);
                }
            }
        }

        fn animations(&self) -> bool {
            self.obj().settings().is_gtk_enable_animations()
        }

        /// A tick callback exists only while some arrow has voice passing through it.
        fn update_tick(&self) {
            let wanted = self.animations() && self.scene.borrow().arrows.iter().any(|a| a.active);
            let running = self.tick.borrow().is_some();
            if wanted && !running {
                let id = self.obj().add_tick_callback(|canvas, clock| {
                    let imp = canvas.imp();
                    let now = clock.frame_time();
                    if now - imp.last_frame.get() >= FRAME {
                        imp.last_frame.set(now);
                        imp.time.set(now);
                        canvas.queue_draw();
                    }
                    glib::ControlFlow::Continue
                });
                self.tick.replace(Some(id));
            } else if !wanted && let Some(id) = self.tick.take() {
                id.remove();
            }
        }

        fn draw_grid(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, height) = (obj.width() as f32, obj.height() as f32);
            let view = self.drawn.borrow().view;
            let step = (GRID * view.zoom) as f32;
            let radius = view.zoom.clamp(0.7, 1.3) as f32;
            // One cell with a dot in its middle, placed so that dots sit on grid points.
            let x = (view.pan.0 as f32).rem_euclid(step) - step / 2.0;
            let y = (view.pan.1 as f32).rem_euclid(step) - step / 2.0;
            let cell = graphene::Rect::new(x, y, step, step);
            let dot = graphene::Rect::new(
                x + step / 2.0 - radius,
                y + step / 2.0 - radius,
                2.0 * radius,
                2.0 * radius,
            );
            snapshot.push_repeat(&graphene::Rect::new(0.0, 0.0, width, height), Some(&cell));
            snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(dot, radius));
            snapshot.append_color(&brand::rgba(brand::palette().line), &dot);
            snapshot.pop();
            snapshot.pop();
        }

        /// The curve of every arrow that has room to exist, in plane coordinates.
        fn curves(&self) -> Vec<(Arrow, Curve)> {
            let scene = self.scene.borrow();
            let rects: Vec<(&str, Rect)> = scene
                .blocks
                .iter()
                .filter_map(|b| Some((b.id.as_str(), self.drawn_rect(&b.id)?)))
                .collect();
            let find = |id: &str| rects.iter().find(|r| r.0 == id).map(|r| r.1);
            scene
                .arrows
                .iter()
                .filter_map(|a| {
                    let (from, to) = (find(&a.from)?, find(&a.to)?);
                    let others: Vec<Rect> = rects
                        .iter()
                        .filter(|r| r.0 != a.from && r.0 != a.to)
                        .map(|r| r.1)
                        .collect();
                    let len =
                        (from.center().0 - to.center().0).hypot(from.center().1 - to.center().1);
                    let paired = scene
                        .arrows
                        .iter()
                        .any(|b| b.from == a.to && b.to == a.from);
                    let bow = if paired || a.from != USER {
                        (len * 0.2).clamp(44.0, 110.0)
                    } else {
                        // Nothing comes back to the user: a slight bow, mirrored on each side.
                        let outwards = if to.center().0 < from.center().0 {
                            1.0
                        } else {
                            -1.0
                        };
                        outwards * (len * 0.08).min(30.0)
                    };
                    let curve = geometry::arrow(from, to, GAP, bow, &others)?;
                    Some((a.clone(), curve))
                })
                .collect()
        }

        fn draw_arrows(&self, snapshot: &gtk::Snapshot) {
            let view = self.drawn.borrow().view;
            let seconds = (self.time.get() % 3_600_000_000) as f64 / 1e6;
            let travelled = if self.animations() {
                seconds * SPEED
            } else {
                0.0
            };
            let palette = brand::palette();

            snapshot.save();
            snapshot.translate(&graphene::Point::new(view.pan.0 as f32, view.pan.1 as f32));
            snapshot.scale(view.zoom as f32, view.zoom as f32);
            for (arrow, curve) in self.curves() {
                // In the colour of who is heard.
                let colour = palette.voice(&arrow.from);
                let (colour_line, width) = match (arrow.live, arrow.active) {
                    (false, _) => (with_alpha(colour, palette.idle - 0.12), 1.5),
                    (true, false) => (with_alpha(colour, palette.idle), 2.0),
                    (true, true) => (with_alpha(colour, palette.idle + 0.2), 2.0),
                };
                let line = path(&curve);
                let stroke = gsk::Stroke::new(width);
                stroke.set_line_cap(gsk::LineCap::Round);
                if !arrow.live {
                    stroke.set_dash(&[0.1, 9.0]);
                    stroke.set_line_width(2.5);
                }
                snapshot.append_stroke(&line, &stroke, &colour_line);

                // An open head, so that the direction reads even at rest.
                let (dx, dy) = curve.end_direction();
                let size = if arrow.active { 10.0 } else { 8.0 };
                let tip = gsk::PathBuilder::new();
                for (i, side) in [0.7, 0.0, -0.7].into_iter().enumerate() {
                    let back = if i == 1 { 0.0 } else { size };
                    let x = (curve.to.0 - dx * back - dy * size * side) as f32;
                    let y = (curve.to.1 - dy * back + dx * size * side) as f32;
                    if i == 0 {
                        tip.move_to(x, y);
                    } else {
                        tip.line_to(x, y);
                    }
                }
                let head = gsk::Stroke::new(width.max(2.0));
                head.set_line_cap(gsk::LineCap::Round);
                head.set_line_join(gsk::LineJoin::Round);
                let colour_head = if arrow.active { colour } else { colour_line };
                snapshot.append_stroke(&tip.to_path(), &head, &colour_head);

                if arrow.active {
                    voice(snapshot, &line, colour, travelled);
                }
            }
            snapshot.restore();
        }
    }

    /// How fast a voice travels along its arrow, in pixels per second.
    const SPEED: f64 = 70.0;

    /// Short waveforms moving along the line towards the listener.
    fn voice(snapshot: &gtk::Snapshot, line: &gsk::Path, colour: gdk::RGBA, travelled: f64) {
        const HEIGHTS: [f32; 5] = [7.0, 14.0, 20.0, 11.0, 6.0];
        const PITCH: f32 = 7.0;
        const PERIOD: f32 = 84.0;
        let measure = gsk::PathMeasure::new(line);
        let length = measure.length();
        let bars = gsk::Stroke::new(4.0);
        bars.set_line_cap(gsk::LineCap::Round);
        let mut start = (travelled % f64::from(PERIOD)) as f32 - PERIOD;
        while start < length {
            for (i, height) in HEIGHTS.into_iter().enumerate() {
                let along = start + i as f32 * PITCH;
                // Clear of the blocks and of the head.
                if along < 6.0 || along > length - 16.0 {
                    continue;
                }
                let Some(point) = measure.point(along) else {
                    continue;
                };
                let at = point.position(line);
                let direction = point.tangent(line, gsk::PathDirection::ToEnd);
                let half = (height - 4.0) / 2.0;
                let (nx, ny) = (-direction.y() * half, direction.x() * half);
                let bar = gsk::PathBuilder::new();
                bar.move_to(at.x() - nx, at.y() - ny);
                bar.line_to(at.x() + nx, at.y() + ny);
                snapshot.append_stroke(&bar.to_path(), &bars, &colour);
            }
            start += PERIOD;
        }
    }

    /// The kept position of a block drawn at `at` with this width.
    fn anchor(at: Point, width: f64) -> Point {
        (at.0 + (width - f64::from(block::WIDTH)) / 2.0, at.1)
    }

    fn path(curve: &Curve) -> gsk::Path {
        let builder = gsk::PathBuilder::new();
        builder.move_to(curve.from.0 as f32, curve.from.1 as f32);
        builder.quad_to(
            curve.control.0 as f32,
            curve.control.1 as f32,
            curve.to.0 as f32,
            curve.to.1 as f32,
        );
        builder.to_path()
    }

    fn with_alpha(c: gdk::RGBA, alpha: f32) -> gdk::RGBA {
        gdk::RGBA::new(c.red(), c.green(), c.blue(), c.alpha() * alpha)
    }
}
