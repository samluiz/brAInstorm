//! A voice as rounded bars, like the mark: the newest level in the middle, older ones
//! moving outwards. It is still while nobody speaks.
use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

const BAR: f32 = 4.0;
const GAP: f32 = 3.0;
/// Time between two steps of the movement, in µs.
const STEP: i64 = 60_000;
/// Levels remembered: enough for half of the widest waveform.
const HISTORY: usize = 24;

glib::wrapper! {
    pub struct Wave(ObjectSubclass<imp::Wave>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Wave {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("accessible-role", gtk::AccessibleRole::Meter)
            .build()
    }

    /// The current level, from 0 to 1. It holds until the next one.
    pub fn set_level(&self, fraction: f64) {
        // Speech lives between -48 and -18 dBFS (0.2 and 0.7 of the meter): that range
        // takes the whole height.
        let level = ((fraction - 0.2) / 0.5).clamp(0.0, 1.0).powf(0.9) as f32;
        let imp = self.imp();
        if imp.level.replace(level) == level && imp.tick.borrow().is_some() {
            return;
        }
        if !self.settings().is_gtk_enable_animations() {
            imp.history.borrow_mut().iter_mut().for_each(|h| *h = level);
            self.queue_draw();
        } else if imp.tick.borrow().is_none() && !imp.still() {
            imp.step();
            let id = self.add_tick_callback(|wave, clock| {
                let imp = wave.imp();
                let now = clock.frame_time();
                if now - imp.last.get() < STEP {
                    return glib::ControlFlow::Continue;
                }
                imp.last.set(now);
                imp.step();
                if imp.still() {
                    imp.tick.take();
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
            imp.tick.replace(Some(id));
        }
    }
}

mod imp {
    use super::{BAR, GAP, HISTORY};
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{glib, graphene, gsk};
    use std::cell::{Cell, RefCell};

    pub struct Wave {
        pub level: Cell<f32>,
        pub history: RefCell<[f32; HISTORY]>,
        pub tick: RefCell<Option<gtk::TickCallbackId>>,
        pub last: Cell<i64>,
    }

    impl Default for Wave {
        fn default() -> Self {
            Self {
                level: Cell::new(0.0),
                history: RefCell::new([0.0; HISTORY]),
                tick: RefCell::default(),
                last: Cell::new(0),
            }
        }
    }

    impl Wave {
        pub fn step(&self) {
            let mut history = self.history.borrow_mut();
            history.rotate_right(1);
            history[0] = self.level.get();
            drop(history);
            self.obj().queue_draw();
        }

        pub fn still(&self) -> bool {
            self.level.get() == 0.0 && self.history.borrow().iter().all(|&h| h == 0.0)
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Wave {
        const NAME: &'static str = "BrainstormWave";
        type Type = super::Wave;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("wave");
        }
    }

    impl ObjectImpl for Wave {}

    impl WidgetImpl for Wave {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            match orientation {
                gtk::Orientation::Horizontal => (48, 96, -1, -1),
                _ => (24, 24, -1, -1),
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let obj = self.obj();
            let (width, height) = (obj.width() as f32, obj.height() as f32);
            // An odd number of bars, so that one is in the middle.
            let fits = ((width + GAP) / (BAR + GAP)).floor() as usize;
            let bars = fits.saturating_sub(1 - fits % 2).min(2 * HISTORY - 1);
            if bars == 0 {
                return;
            }
            let half = bars / 2;
            let start = ((width - (bars as f32 * (BAR + GAP) - GAP)) / 2.0).round();
            let colour = obj.color();
            let history = self.history.borrow();
            for i in 0..bars {
                let out = i.abs_diff(half);
                // Lower towards the ends, and uneven, as a voice is.
                let envelope = 1.0 - 0.28 * out as f32 / (half.max(1)) as f32;
                let uneven = [1.0, 0.74, 0.92, 0.66, 0.97, 0.8, 0.7][out % 7];
                let tall = (BAR + history[out] * envelope * uneven * (height - BAR)).min(height);
                let bar = graphene::Rect::new(
                    start + i as f32 * (BAR + GAP),
                    (height - tall) / 2.0,
                    BAR,
                    tall,
                );
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(bar, BAR / 2.0));
                snapshot.append_color(&colour, &bar);
                snapshot.pop();
            }
        }
    }
}
