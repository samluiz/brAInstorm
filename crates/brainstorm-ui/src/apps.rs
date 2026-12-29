//! The apps running inside blocks: starting them, following them and ending them.
//! It knows nothing about the canvas widget: each change comes out as a `Panel`.
use crate::canvas::{Notice, Panel, Request};
use crate::i18n::{fill, tr};
use brainstorm_embed::{AppCommand, AppEvent, AppView};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::process::ExitStatus;
use std::rc::Rc;
use std::time::Duration;

/// A window that goes away may be a splash screen making room for the real one.
const HIDDEN_DELAY: Duration = Duration::from_millis(1500);

/// What we need of an embedded app; `AppView`, or a fake in tests.
pub trait Embedded {
    fn widget(&self) -> Option<gtk::Widget>;
    fn start(&self, command: &AppCommand) -> anyhow::Result<()>;
    fn connect_event(&self, f: Box<dyn Fn(AppEvent)>);
    fn close(&self, done: Box<dyn FnOnce()>);
}

impl Embedded for AppView {
    fn widget(&self) -> Option<gtk::Widget> {
        Some(AppView::widget(self).as_ref().clone())
    }
    fn start(&self, command: &AppCommand) -> anyhow::Result<()> {
        AppView::start(self, command)
    }
    fn connect_event(&self, f: Box<dyn Fn(AppEvent)>) {
        AppView::connect_event(self, f);
    }
    fn close(&self, done: Box<dyn FnOnce()>) {
        AppView::close(self, done);
    }
}

type Command = Box<dyn Fn(&str) -> Result<AppCommand, String>>;
type Later = Box<dyn Fn(Duration, Box<dyn FnOnce()>)>;
type Changed = Box<dyn Fn(&str, Panel)>;

/// Everything outside this module that it needs.
pub struct Host {
    pub create: Box<dyn Fn() -> anyhow::Result<Rc<dyn Embedded>>>,
    pub command: Command,
    /// The app already runs outside brAInstorm.
    pub elsewhere: Box<dyn Fn(&str) -> bool>,
    pub later: Later,
    pub name: Box<dyn Fn(&str) -> String>,
    pub changed: Changed,
}

#[derive(Default)]
struct Slot {
    app: Option<Rc<dyn Embedded>>,
    /// Tells apart the events of successive runs.
    run: u64,
    shown: bool,
    ever_shown: bool,
    closing: bool,
    notice: Option<Notice>,
}

pub struct Apps {
    host: Host,
    slots: RefCell<BTreeMap<String, Slot>>,
    runs: Cell<u64>,
}

fn notice(text: String, actions: &[Request]) -> Option<Notice> {
    Some(Notice {
        text,
        actions: actions.to_vec(),
    })
}

impl Apps {
    pub fn new(host: Host) -> Rc<Self> {
        Rc::new(Self {
            host,
            slots: RefCell::default(),
            runs: Cell::new(0),
        })
    }

    pub fn is_live(&self, id: &str) -> bool {
        self.slots.borrow().get(id).is_some_and(|s| s.app.is_some())
    }

    /// The names of the apps running inside.
    pub fn running(&self) -> Vec<String> {
        self.live().map(|id| (self.host.name)(&id)).collect()
    }

    fn live(&self) -> impl Iterator<Item = String> {
        let ids: Vec<String> = self
            .slots
            .borrow()
            .iter()
            .filter(|(_, s)| s.app.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        ids.into_iter()
    }

    fn publish(&self, id: &str) {
        let panel = self.slots.borrow().get(id).map(|slot| Panel {
            live: slot.app.is_some(),
            view: slot.app.as_ref().and_then(|a| a.widget()),
            shown: slot.shown,
            notice: slot.notice.clone(),
        });
        // No borrow is held: the receiver may call back.
        (self.host.changed)(id, panel.unwrap_or_default());
    }

    fn set_notice(&self, id: &str, notice: Option<Notice>) {
        self.slots
            .borrow_mut()
            .entry(id.to_string())
            .or_default()
            .notice = notice;
        self.publish(id);
    }

    fn elsewhere(&self, id: &str, again: bool) {
        let name = (self.host.name)(id);
        let text = if again {
            tr("{} is still open in its own window. Close it there to use it here.")
        } else {
            tr("{} is already open in its own window. Close it there to use it here.")
        };
        self.set_notice(
            id,
            notice(
                fill(text, &[&name]),
                &[Request::Retry, Request::OwnWindow, Request::Dismiss],
            ),
        );
    }

    fn failed(&self, id: &str, text: String) {
        self.set_notice(
            id,
            notice(
                text,
                &[Request::Retry, Request::OwnWindow, Request::Dismiss],
            ),
        );
    }

    /// Starts the app in its block, or says why that cannot be.
    pub fn open(self: &Rc<Self>, id: &str) {
        if self.is_live(id) {
            return;
        }
        if (self.host.elsewhere)(id) {
            let again = self.slots.borrow().get(id).is_some_and(|s| {
                s.notice
                    .as_ref()
                    .is_some_and(|n| n.actions.contains(&Request::Retry))
            });
            self.elsewhere(id, again);
            return;
        }
        let name = (self.host.name)(id);
        let command = match (self.host.command)(id) {
            Ok(command) => command,
            Err(message) => return self.failed(id, message),
        };
        let app = match (self.host.create)() {
            Ok(app) => app,
            Err(e) => {
                return self.failed(
                    id,
                    fill(
                        tr("{} cannot be shown inside brAInstorm: {}"),
                        &[&name, &format!("{e:#}")],
                    ),
                );
            }
        };
        let run = self.runs.get() + 1;
        self.runs.set(run);
        self.slots.borrow_mut().insert(
            id.to_string(),
            Slot {
                app: Some(app.clone()),
                run,
                ..Slot::default()
            },
        );
        let weak = Rc::downgrade(self);
        let owner = id.to_string();
        app.connect_event(Box::new(move |event| {
            if let Some(apps) = weak.upgrade() {
                apps.event(&owner, run, event);
            }
        }));
        // Its widget is in place before the app starts, so it starts at the right size.
        self.publish(id);
        if let Err(e) = app.start(&command) {
            self.forget(id);
            self.failed(
                id,
                fill(tr("Could not start {}: {}"), &[&name, &format!("{e:#}")]),
            );
        }
    }

    fn forget(&self, id: &str) {
        let gone = {
            let mut slots = self.slots.borrow_mut();
            let gone = slots.remove(id);
            gone.and_then(|s| s.app)
        };
        self.publish(id);
        // Dropped only now that its widget is out of the window.
        drop(gone);
    }

    fn event(self: &Rc<Self>, id: &str, run: u64, event: AppEvent) {
        let mut slots = self.slots.borrow_mut();
        let Some(slot) = slots
            .get_mut(id)
            .filter(|s| s.run == run && s.app.is_some())
        else {
            return;
        };
        match event {
            AppEvent::Shown => {
                slot.shown = true;
                slot.ever_shown = true;
                slot.notice = None;
                drop(slots);
                self.publish(id);
            }
            AppEvent::Hidden => {
                slot.shown = false;
                drop(slots);
                let weak = Rc::downgrade(self);
                let id = id.to_string();
                (self.host.later)(
                    HIDDEN_DELAY,
                    Box::new(move || {
                        if let Some(apps) = weak.upgrade() {
                            apps.still_hidden(&id, run);
                        }
                    }),
                );
            }
            AppEvent::Exited(status) => {
                let (ever_shown, closing) = (slot.ever_shown, slot.closing);
                drop(slots);
                self.forget(id);
                if !closing {
                    self.exited(id, ever_shown, status);
                }
            }
        }
    }

    fn still_hidden(&self, id: &str, run: u64) {
        let name = (self.host.name)(id);
        {
            let mut slots = self.slots.borrow_mut();
            let Some(slot) = slots
                .get_mut(id)
                .filter(|s| s.run == run && !s.shown && !s.closing)
            else {
                return;
            };
            slot.notice = notice(
                fill(tr("{} closed its window but is still running."), &[&name]),
                &[Request::Restart, Request::Close],
            );
        }
        self.publish(id);
    }

    fn exited(&self, id: &str, ever_shown: bool, status: ExitStatus) {
        let name = (self.host.name)(id);
        if !ever_shown {
            if (self.host.elsewhere)(id) {
                self.elsewhere(id, false);
            } else {
                self.failed(
                    id,
                    fill(tr("{} ended before showing a window ({}). If it is open somewhere else, close it there and try again."), &[&name, &status.to_string()]),
                );
            }
        } else if !status.success() {
            self.failed(
                id,
                fill(
                    tr("{} stopped unexpectedly ({})."),
                    &[&name, &status.to_string()],
                ),
            );
        }
        // Otherwise the user quit it: the block offers to open it again.
    }

    pub fn dismiss(&self, id: &str) {
        self.set_notice(id, None);
    }

    /// Ends the app of one block; `done` runs when it is gone.
    pub fn close(self: &Rc<Self>, id: &str, done: impl FnOnce() + 'static) {
        let app = {
            let mut slots = self.slots.borrow_mut();
            slots.get_mut(id).and_then(|slot| {
                slot.closing = true;
                slot.app.clone().map(|a| (a, slot.run))
            })
        };
        let Some((app, run)) = app else {
            done();
            return;
        };
        let apps = self.clone();
        let id = id.to_string();
        app.close(Box::new(move || {
            // Its exit may have been reported already.
            let same = apps.slots.borrow().get(&id).is_some_and(|s| s.run == run);
            if same {
                apps.forget(&id);
            }
            done();
        }));
    }

    /// Ends every app; `done` runs when all are gone.
    pub fn close_all(self: &Rc<Self>, done: impl FnOnce() + 'static) {
        let ids: Vec<String> = self.live().collect();
        if ids.is_empty() {
            done();
            return;
        }
        let left = Rc::new(Cell::new(ids.len()));
        let done = Rc::new(RefCell::new(Some(done)));
        for id in ids {
            let (left, done) = (left.clone(), done.clone());
            self.close(&id, move || {
                left.set(left.get() - 1);
                if left.get() == 0
                    && let Some(done) = done.take()
                {
                    done();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use std::os::unix::process::ExitStatusExt;

    type Events = Rc<RefCell<Option<Box<dyn Fn(AppEvent)>>>>;

    #[derive(Default)]
    struct Fake {
        events: Events,
        closed: Rc<Cell<bool>>,
    }

    impl Embedded for Fake {
        fn widget(&self) -> Option<gtk::Widget> {
            None
        }
        fn start(&self, _: &AppCommand) -> anyhow::Result<()> {
            Ok(())
        }
        fn connect_event(&self, f: Box<dyn Fn(AppEvent)>) {
            self.events.replace(Some(f));
        }
        fn close(&self, done: Box<dyn FnOnce()>) {
            self.closed.set(true);
            done();
        }
    }

    #[derive(Default)]
    struct World {
        elsewhere: Cell<bool>,
        broken: Cell<bool>,
        created: RefCell<Vec<(Events, Rc<Cell<bool>>)>>,
        delayed: RefCell<Vec<Box<dyn FnOnce()>>>,
        panel: RefCell<Panel>,
    }

    impl World {
        fn send(&self, run: usize, event: AppEvent) {
            let events = self.created.borrow()[run].0.clone();
            (events.borrow().as_ref().expect("connected"))(event);
        }
        fn actions(&self) -> Vec<Request> {
            let panel = self.panel.borrow();
            panel
                .notice
                .as_ref()
                .map(|n| n.actions.clone())
                .unwrap_or_default()
        }
        fn text(&self) -> String {
            let panel = self.panel.borrow();
            panel
                .notice
                .as_ref()
                .map(|n| n.text.clone())
                .unwrap_or_default()
        }
    }

    fn apps() -> (Rc<Apps>, Rc<World>) {
        let world = Rc::new(World::default());
        let (a, b, c, d) = (world.clone(), world.clone(), world.clone(), world.clone());
        let apps = Apps::new(Host {
            create: Box::new(move || {
                if a.broken.get() {
                    return Err(anyhow!("no GPU"));
                }
                let fake = Fake::default();
                let handles = (fake.events.clone(), fake.closed.clone());
                a.created.borrow_mut().push(handles);
                Ok(Rc::new(fake))
            }),
            command: Box::new(|_| {
                Ok(AppCommand {
                    argv: vec!["x".into()],
                    env: Vec::new(),
                })
            }),
            elsewhere: Box::new(move |_| b.elsewhere.get()),
            later: Box::new(move |_, f| c.delayed.borrow_mut().push(f)),
            name: Box::new(|_| "Claude".into()),
            changed: Box::new(move |_, panel| {
                d.panel.replace(panel);
            }),
        });
        (apps, world)
    }

    fn exit(code: i32) -> AppEvent {
        AppEvent::Exited(ExitStatus::from_raw(code << 8))
    }

    #[test]
    fn an_app_open_elsewhere_is_not_started() {
        let (apps, world) = apps();
        world.elsewhere.set(true);
        apps.open("claude");
        assert!(world.created.borrow().is_empty() && !apps.is_live("claude"));
        assert!(world.text().contains("already open in its own window"));
        assert_eq!(world.actions()[..2], [Request::Retry, Request::OwnWindow]);
        apps.open("claude");
        assert!(world.text().contains("still open"));
        world.elsewhere.set(false);
        apps.open("claude");
        assert!(apps.is_live("claude") && world.panel.borrow().notice.is_none());
    }

    #[test]
    fn failure_to_embed_offers_the_own_window() {
        let (apps, world) = apps();
        world.broken.set(true);
        apps.open("claude");
        assert!(world.text().ends_with("no GPU"));
        assert!(world.actions().contains(&Request::OwnWindow));
        assert!(!world.panel.borrow().live);
    }

    #[test]
    fn exits_are_told_apart() {
        let (apps, world) = apps();
        // Ended without a window, another instance having appeared meanwhile.
        apps.open("claude");
        world.elsewhere.set(true);
        world.send(0, exit(0));
        assert!(world.text().contains("already open"));
        world.elsewhere.set(false);
        // Without a window and nobody else: say so.
        apps.open("claude");
        world.send(1, exit(1));
        assert!(world.text().contains("before showing a window"));
        // A crash after use.
        apps.open("claude");
        world.send(2, AppEvent::Shown);
        assert!(world.panel.borrow().shown);
        world.send(2, exit(3));
        assert!(world.text().contains("stopped unexpectedly"));
        // Quit by the user: nothing to say.
        apps.open("claude");
        world.send(3, AppEvent::Shown);
        world.send(3, exit(0));
        assert_eq!(*world.panel.borrow(), Panel::default());
        // A late event of an earlier run changes nothing.
        apps.open("claude");
        world.send(3, exit(1));
        assert!(apps.is_live("claude"));
    }

    #[test]
    fn a_hidden_window_is_mentioned_only_if_it_stays_hidden() {
        let (apps, world) = apps();
        apps.open("claude");
        world.send(0, AppEvent::Shown);
        world.send(0, AppEvent::Hidden);
        world.send(0, AppEvent::Shown);
        world.delayed.take().into_iter().for_each(|f| f());
        assert!(world.panel.borrow().notice.is_none());
        world.send(0, AppEvent::Hidden);
        world.delayed.take().into_iter().for_each(|f| f());
        assert_eq!(world.actions(), [Request::Restart, Request::Close]);
    }

    #[test]
    fn closing_waits_for_every_app() {
        let (apps, world) = apps();
        apps.open("claude");
        apps.open("gpt");
        assert_eq!(apps.running().len(), 2);
        let done = Rc::new(Cell::new(false));
        let flag = done.clone();
        apps.close_all(move || flag.set(true));
        assert!(done.get() && apps.running().is_empty());
        assert!(
            world
                .created
                .borrow()
                .iter()
                .all(|(_, closed)| closed.get())
        );
        assert_eq!(*world.panel.borrow(), Panel::default());
    }
}
