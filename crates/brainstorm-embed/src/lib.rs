//! A GTK widget that is a small Wayland compositor: the app started in it draws its
//! windows there and gets the pointer and keyboard. Built on Casilda and wlroots.
//!
//! The statically linked libraries come from `scripts/build-embed-deps.sh`.

mod ffi;
mod process;

use anyhow::{Context, Result, bail};
use gtk::glib;
use gtk::glib::object::IsA;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use process::Process;

/// What to run inside the view.
#[derive(Clone, Debug)]
pub struct AppCommand {
    /// Program and arguments, not a shell line.
    pub argv: Vec<OsString>,
    /// Changes to our own environment; None removes a variable. The view itself sets
    /// WAYLAND_DISPLAY and removes DISPLAY and WAYLAND_SOCKET.
    pub env: Vec<(OsString, Option<OsString>)>,
}

#[derive(Clone, Debug)]
pub enum AppEvent {
    /// The first window of the app is on screen.
    Shown,
    /// Its last window went away while the process still runs (closed to the background).
    Hidden,
    /// The process we started ended. Without a previous `Shown`, the app most likely
    /// handed over to an instance that was already running elsewhere.
    Exited(ExitStatus),
}

/// Toolkits fall back to X11, which is not offered here, unless told otherwise.
const DEFAULT_ENV: [(&str, &str); 3] = [
    ("XDG_SESSION_TYPE", "wayland"),
    ("GDK_BACKEND", "wayland"),
    ("ELECTRON_OZONE_PLATFORM_HINT", "wayland"),
];
/// Milliseconds an app has to close itself before SIGTERM, and before SIGKILL.
const CLOSE_GRACE: u32 = 2000;
const CLOSE_LIMIT: u32 = 5000;
/// A window replaced by another (a splash screen, say) or a quit is not "hidden".
const HIDDEN_DELAY: Duration = Duration::from_millis(500);
const DIRECTORY_PREFIX: &str = "brainstorm-embed-";

type Listener = Rc<dyn Fn(AppEvent)>;

#[derive(Default)]
struct State {
    listeners: RefCell<Vec<Listener>>,
    process: RefCell<Option<Rc<Process>>>,
    windows: Cell<u32>,
    shown: Cell<bool>,
}

impl State {
    /// Delivers on the next turn of the main loop: the caller may be deep inside the
    /// compositor, and a listener may drop the view.
    fn emit(self: &Rc<Self>, event: AppEvent) {
        let state = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(state) = state.upgrade() else { return };
            let listeners = state.listeners.borrow().clone();
            for listener in listeners {
                listener(event.clone());
            }
        });
    }

    fn running(&self) -> bool {
        self.process.borrow().as_ref().is_some_and(|p| p.running())
    }

    fn windows_changed(self: &Rc<Self>, count: u32) {
        self.windows.set(count);
        if !self.running() {
            return;
        }
        if count > 0 {
            if !self.shown.replace(true) {
                self.emit(AppEvent::Shown);
            }
            return;
        }
        let state: Weak<Self> = Rc::downgrade(self);
        glib::timeout_add_local_once(HIDDEN_DELAY, move || {
            if let Some(state) = state.upgrade()
                && state.windows.get() == 0
                && state.running()
                && state.shown.replace(false)
            {
                state.emit(AppEvent::Hidden);
            }
        });
    }
}

/// One embedded app. Dropping it terminates the app.
pub struct AppView {
    compositor: ffi::Compositor,
    /// Holds the socket, and nothing else.
    directory: PathBuf,
    state: Rc<State>,
}

impl AppView {
    /// Fails where embedding cannot work, with a reason fit to show the user.
    pub fn new() -> Result<Self> {
        if !gtk::is_initialized_main_thread() {
            bail!("the embedded app view needs a graphical session");
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .context("XDG_RUNTIME_DIR is not set, so there is nowhere to put the app's socket")?;
        remove_stale_directories(&runtime);
        let directory = create_directory(&runtime)?;
        let socket = directory.join("wayland");
        // The limit of sockaddr_un, less the terminator and the lock file's suffix.
        let compositor = (socket.as_os_str().as_bytes().len() < 100)
            .then(|| ffi::Compositor::new(&socket))
            .flatten();
        let Some(mut compositor) = compositor else {
            let _ = fs::remove_dir_all(&directory);
            bail!("could not create a Wayland socket at {}", socket.display());
        };
        let state = Rc::new(State::default());
        let weak = Rc::downgrade(&state);
        compositor.connect_windows(move |count| {
            if let Some(state) = weak.upgrade() {
                state.windows_changed(count);
            }
        });
        compositor.widget().set_hexpand(true);
        compositor.widget().set_vexpand(true);
        Ok(Self {
            compositor,
            directory,
            state,
        })
    }

    /// The app fills this widget; resizing it resizes the app.
    pub fn widget(&self) -> &impl IsA<gtk::Widget> {
        self.compositor.widget()
    }

    /// Starts the app. One app per view; calling it again after `Exited` restarts it.
    pub fn start(&self, command: &AppCommand) -> Result<()> {
        if self.state.running() {
            bail!("the app is already running in this view");
        }
        let (program, arguments) = command.argv.split_first().context("no program to run")?;
        let mut child = Command::new(program);
        child.args(arguments).stdin(Stdio::null());
        // What the app prints is its own business.
        if std::env::var_os("BRAINSTORM_EMBED_LOG").is_none() {
            child.stdout(Stdio::null()).stderr(Stdio::null());
        }
        for (name, value) in DEFAULT_ENV {
            child.env(name, value);
        }
        for (name, value) in &command.env {
            match value {
                Some(value) => child.env(name, value),
                None => child.env_remove(name),
            };
        }
        child
            .env("WAYLAND_DISPLAY", self.directory.join("wayland"))
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY");

        let state = Rc::downgrade(&self.state);
        self.state.shown.set(false);
        let process = Process::spawn(child, move |status| {
            if let Some(state) = state.upgrade() {
                state.emit(AppEvent::Exited(status));
            }
        })
        .with_context(|| format!("could not start {}", Path::new(program).display()))?;
        self.state.process.replace(Some(process));
        Ok(())
    }

    /// Called on the main thread.
    pub fn connect_event(&self, f: impl Fn(AppEvent) + 'static) {
        self.state.listeners.borrow_mut().push(Rc::new(f));
    }

    /// Asks the app to close as if its window's close button had been pressed, then sends
    /// SIGTERM after a grace period. `done` runs once the process is gone, or after 5 s.
    pub fn close(&self, done: impl FnOnce() + 'static) {
        let process = self.state.process.borrow().clone();
        match process.filter(|p| p.running()) {
            Some(process) => {
                // With no window there is nothing to ask.
                let grace = if self.state.windows.get() > 0 {
                    CLOSE_GRACE
                } else {
                    0
                };
                self.compositor.close_windows();
                process.terminate(grace, CLOSE_LIMIT, done);
            }
            None => {
                glib::idle_add_local_once(done);
            }
        }
    }
}

impl Drop for AppView {
    fn drop(&mut self) {
        if let Some(process) = self.state.process.take()
            && process.running()
        {
            process.terminate(0, CLOSE_LIMIT, || {});
        }
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// A new directory of mode 0700, named after our process.
fn create_directory(runtime: &Path) -> Result<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let name = format!(
            "{DIRECTORY_PREFIX}{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let directory = runtime.join(name);
        match fs::DirBuilder::new().mode(0o700).create(&directory) {
            Ok(()) => return Ok(directory),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("could not create {}", directory.display()));
            }
        }
    }
}

/// Removes what processes that no longer exist left behind.
fn remove_stale_directories(runtime: &Path) {
    let Ok(entries) = fs::read_dir(runtime) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|name| name.strip_prefix(DIRECTORY_PREFIX))
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(pid, _)| pid.parse::<u32>().ok());
        if let Some(pid) = pid
            && !Path::new(&format!("/proc/{pid}")).exists()
        {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
