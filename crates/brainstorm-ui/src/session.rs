//! The connection to the daemon, as the window sees it. Lives on the main thread; sockets
//! and waiting happen on worker threads.
use crate::Args;
use crate::daemon::{self, Daemon};
use crate::i18n::{fill, mark, tr};
use crate::layout;
use brainstorm_protocol::{Snapshot, Watch};
use gtk::glib;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const START_DEADLINE: Duration = Duration::from_secs(25);
/// How long a daemon whose stream ended has to exit on its own.
const EXIT_GRACE: Duration = Duration::from_secs(2);
const STOP_DEADLINE: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(50);
const RETRY_CONNECT: Duration = Duration::from_millis(100);

pub enum Event {
    Connecting,
    Snapshot(Box<Snapshot>),
    /// The title is in English.
    Failed {
        title: &'static str,
        detail: String,
    },
    RequestError(String),
}

enum Message {
    NoDaemon(u64),
    Snapshot(u64, Box<Snapshot>),
    Ended(u64, Option<String>),
    RequestError(String),
}

#[derive(Default)]
struct State {
    /// Messages from an abandoned attempt carry an older number.
    attempt: u64,
    cancel: Arc<AtomicBool>,
    /// The daemon we started, if we had to.
    child: Option<Daemon>,
    /// Children told to stop, with the moment they were told.
    retiring: Vec<(Daemon, Instant)>,
    connected: bool,
    /// When to give up, and why.
    deadline: Option<(Instant, String)>,
    closing: bool,
}

type Handler = Box<dyn Fn(Event)>;

pub struct Session {
    args: Args,
    scratch: PathBuf,
    state: RefCell<State>,
    sender: async_channel::Sender<Message>,
    handler: Handler,
}

impl Session {
    pub fn new(args: Args, handler: impl Fn(Event) + 'static) -> Rc<Self> {
        let (sender, receiver) = async_channel::unbounded();
        let session = Rc::new(Self {
            args,
            scratch: glib::user_runtime_dir(),
            state: RefCell::default(),
            sender,
            handler: Box::new(handler),
        });
        let weak = Rc::downgrade(&session);
        glib::spawn_future_local(async move {
            while let Ok(message) = receiver.recv().await {
                let Some(session) = weak.upgrade() else { break };
                session.receive(message);
            }
        });
        let weak = Rc::downgrade(&session);
        glib::timeout_add_local(TICK, move || match weak.upgrade() {
            Some(session) => {
                session.tick();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        session
    }

    /// Connects to a running daemon, or starts one. Also what "Try again" does.
    pub fn connect(&self) {
        let (attempt, cancel) = {
            let mut state = self.state.borrow_mut();
            if state.closing {
                return;
            }
            abandon(&mut state);
            state.deadline = Some((
                Instant::now() + START_DEADLINE,
                tr("The daemon did not answer in time.").into(),
            ));
            (state.attempt, state.cancel.clone())
        };
        (self.handler)(Event::Connecting);
        let (prefix, sender) = (self.args.prefix.clone(), self.sender.clone());
        thread::spawn(move || watch(&prefix, attempt, &cancel, &sender));
    }

    pub fn connected(&self) -> bool {
        self.state.borrow().connected
    }

    /// Sends one request line; only failures come back.
    pub fn request(&self, line: String) {
        let (prefix, sender) = (self.args.prefix.clone(), self.sender.clone());
        thread::spawn(move || {
            let error = match brainstorm_protocol::request(&prefix, &line) {
                Ok(reply) => reply.strip_prefix("error ").map(String::from),
                Err(e) => Some(format!("{e:#}")),
            };
            if let Some(error) = error {
                let _ = sender.send_blocking(Message::RequestError(error));
            }
        });
    }

    /// Stops the daemon if we started it and calls `done` once it is gone, or after 5 s.
    pub fn shutdown(self: &Rc<Self>, done: impl FnOnce() + 'static) {
        {
            let mut state = self.state.borrow_mut();
            state.closing = true;
            abandon(&mut state);
        }
        let session = self.clone();
        let end = Instant::now() + STOP_DEADLINE;
        let mut done = Some(done);
        glib::timeout_add_local(TICK, move || {
            let mut state = session.state.borrow_mut();
            state.retiring.retain_mut(|(d, _)| d.exited().is_none());
            if !state.retiring.is_empty() && Instant::now() < end {
                return glib::ControlFlow::Continue;
            }
            drop(state);
            if let Some(done) = done.take() {
                done();
            }
            glib::ControlFlow::Break
        });
    }

    fn receive(&self, message: Message) {
        let attempt = self.state.borrow().attempt;
        match message {
            Message::NoDaemon(n) if n == attempt => self.start_daemon(),
            Message::Snapshot(n, snapshot) if n == attempt => {
                {
                    let mut state = self.state.borrow_mut();
                    state.connected = true;
                    state.deadline = None;
                }
                (self.handler)(Event::Snapshot(snapshot));
            }
            Message::Ended(n, error) if n == attempt => self.ended(error),
            Message::RequestError(error) => (self.handler)(Event::RequestError(error)),
            _ => {}
        }
    }

    fn start_daemon(&self) {
        // This very binary, even if it has been replaced on disk since it started.
        let supervisor = Path::new("/proc/self/exe");
        let mut args = self.args.daemon.clone();
        let language = layout::language(&layout::config_dir());
        args.extend(["--language", language].map(Into::into));
        let spawned = Daemon::spawn(Some(supervisor), &daemon::program(), &args, &self.scratch);
        match spawned {
            Ok(child) => self.state.borrow_mut().child = Some(child),
            Err(e) => self.fail(
                mark("Could not start the engine"),
                fill(
                    tr("Could not run `brainstorm start`: {}"),
                    &[&e.to_string()],
                ),
            ),
        }
    }

    fn ended(&self, error: Option<String>) {
        let mut state = self.state.borrow_mut();
        if state.child.is_some() {
            // Its exit explains more than the closed socket does: wait for it.
            let why = error.unwrap_or_else(|| tr("The daemon closed the connection.").into());
            state.deadline = Some((Instant::now() + EXIT_GRACE, why));
            return;
        }
        drop(state);
        let detail = error
            .unwrap_or_else(|| tr("The daemon this window was connected to has stopped.").into());
        self.fail(mark("The connection to the engine was lost"), detail);
    }

    fn tick(&self) {
        let mut state = self.state.borrow_mut();
        state.retiring.retain_mut(|(daemon, since)| {
            if daemon.exited().is_some() {
                return false;
            }
            if since.elapsed() >= STOP_DEADLINE {
                daemon.kill();
                return false;
            }
            true
        });
        if state.closing {
            return;
        }
        let connected = state.connected;
        let title = if connected {
            mark("The engine stopped unexpectedly")
        } else {
            mark("Could not start the engine")
        };
        let exited = state.child.as_mut().and_then(Daemon::exited);
        let detail = if let Some(status) = exited {
            let tail = state
                .child
                .as_ref()
                .map(Daemon::last_stderr)
                .unwrap_or_default();
            if tail.is_empty() {
                fill(
                    tr("The daemon ended without a message ({})."),
                    &[&status.to_string()],
                )
            } else {
                tail
            }
        } else if let Some((_, why)) = state
            .deadline
            .as_ref()
            .filter(|(end, _)| Instant::now() >= *end)
        {
            let tail = state
                .child
                .as_ref()
                .map(Daemon::last_stderr)
                .unwrap_or_default();
            format!("{why}\n{tail}").trim_end().to_string()
        } else {
            return;
        };
        drop(state);
        self.fail(title, detail);
    }

    fn fail(&self, title: &'static str, detail: String) {
        abandon(&mut self.state.borrow_mut());
        eprintln!("brainstorm-ui: {title}:\n{detail}");
        (self.handler)(Event::Failed { title, detail });
    }
}

/// Forgets the current attempt, telling its child to stop.
fn abandon(state: &mut State) {
    state.cancel.store(true, Ordering::SeqCst);
    state.cancel = Arc::default();
    state.attempt += 1;
    state.connected = false;
    state.deadline = None;
    if let Some(mut child) = state.child.take() {
        child.terminate();
        state.retiring.push((child, Instant::now()));
    }
}

/// Worker: follows the daemon's snapshots, waiting for it to come up if need be.
fn watch(prefix: &str, attempt: u64, cancel: &AtomicBool, sender: &async_channel::Sender<Message>) {
    let send = |message| sender.send_blocking(message).is_ok();
    let stream = match Watch::connect(prefix) {
        Ok(stream) => stream,
        Err(_) => {
            if !send(Message::NoDaemon(attempt)) {
                return;
            }
            loop {
                thread::sleep(RETRY_CONNECT);
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(stream) = Watch::connect(prefix) {
                    break stream;
                }
            }
        }
    };
    for item in stream {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        match item {
            Ok(snapshot) => {
                if !send(Message::Snapshot(attempt, Box::new(snapshot))) {
                    return;
                }
            }
            Err(e) => {
                send(Message::Ended(attempt, Some(format!("{e:#}"))));
                return;
            }
        }
    }
    send(Message::Ended(attempt, None));
}
