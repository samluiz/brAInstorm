//! The app's process: a group of its own, ended with the view or with us.

use std::cell::{Cell, RefCell};
use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus};
use std::rc::Rc;

use gtk::glib;

type Done = Box<dyn FnOnce()>;

pub struct Process {
    pid: libc::pid_t,
    exited: Cell<bool>,
    done: RefCell<Vec<Done>>,
}

impl Process {
    /// Starts `command`. `on_exit` runs on the main loop when the process ends.
    ///
    /// Must be called on the main thread: the parent-death signal follows the thread
    /// that spawned the child, and the main one lives as long as the program.
    pub fn spawn(
        mut command: Command,
        on_exit: impl FnOnce(ExitStatus) + 'static,
    ) -> io::Result<Rc<Self>> {
        command.process_group(0);
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
        // Dropping the handle neither kills nor reaps; the child watch below reaps.
        let child = command.spawn()?;
        let process = Rc::new(Self {
            pid: child.id() as libc::pid_t,
            exited: Cell::new(false),
            done: RefCell::default(),
        });
        let watched = process.clone();
        let mut on_exit = Some(on_exit);
        glib::child_watch_add_local(glib::Pid(process.pid), move |_, status| {
            // Helpers that outlived the leader of the group.
            watched.signal_group(libc::SIGTERM);
            watched.exited.set(true);
            watched.run_done();
            if let Some(on_exit) = on_exit.take() {
                on_exit(ExitStatus::from_raw(status));
            }
        });
        Ok(process)
    }

    pub fn running(&self) -> bool {
        !self.exited.get()
    }

    fn signal_group(&self, signal: libc::c_int) {
        // After the leader has been reaped this is only used once, right away, while
        // its helpers still hold the group id.
        if !self.exited.get() {
            // SAFETY: kill has no memory preconditions; the group is one we created.
            unsafe { libc::kill(-self.pid, signal) };
        }
    }

    fn run_done(&self) {
        let done: Vec<Done> = self.done.take();
        for done in done {
            done();
        }
    }

    /// SIGTERM after `grace`, SIGKILL after `limit`. `done` runs when the process has
    /// ended or at `limit`, whichever comes first.
    pub fn terminate(self: &Rc<Self>, grace: u32, limit: u32, done: impl FnOnce() + 'static) {
        self.done.borrow_mut().push(Box::new(done));
        if grace == 0 {
            self.signal_group(libc::SIGTERM);
        } else {
            let process = self.clone();
            glib::timeout_add_local_once(millis(grace), move || {
                process.signal_group(libc::SIGTERM);
            });
        }
        let process = self.clone();
        glib::timeout_add_local_once(millis(limit), move || {
            process.signal_group(libc::SIGKILL);
            process.run_done();
        });
    }
}

fn millis(value: u32) -> std::time::Duration {
    std::time::Duration::from_millis(value.into())
}
