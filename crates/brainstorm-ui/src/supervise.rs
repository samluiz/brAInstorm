//! `brainstorm-ui --supervise PROGRAM ARGS…`: stands between the window and the daemon.
//!
//! The window is multithreaded, and when such a process is killed the kernel can send the
//! parent-death signal to its child several times. The daemon takes a second SIGTERM as
//! "quit now, without cleaning up", so this single-threaded process receives them and
//! passes on exactly one.
use crate::daemon::signal_on_parent_death;
use signal_hook::consts::{SIGCHLD, SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use std::ffi::OsString;
use std::process::Command;

pub const FLAG: &str = "--supervise";

/// Runs the program until it ends, then ends the way it did.
pub fn run(mut args: impl Iterator<Item = OsString>) -> ! {
    let Some(program) = args.next() else {
        fail("--supervise needs a program");
    };
    // Listening before the child exists, so that no signal is lost.
    let mut signals = match Signals::new([SIGCHLD, SIGHUP, SIGINT, SIGTERM]) {
        Ok(signals) => signals,
        Err(e) => fail(&format!("could not watch signals: {e}")),
    };
    let mut command = Command::new(&program);
    command.args(args);
    signal_on_parent_death(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => fail(&format!("Could not run `{}`: {e}", program.display())),
    };
    let mut told = false;
    for signal in signals.forever() {
        match child.try_wait() {
            Ok(Some(status)) => end_like(status),
            Ok(None) => {}
            Err(e) => fail(&format!("lost the daemon: {e}")),
        }
        if signal != SIGCHLD && !told {
            told = true;
            // SAFETY: the child has not been reaped, so the pid is still its own.
            unsafe { libc::kill(child.id() as libc::pid_t, SIGTERM) };
        }
    }
    fail("stopped receiving signals");
}

fn fail(message: &str) -> ! {
    eprintln!("brainstorm-ui: {message}");
    std::process::exit(127);
}

fn end_like(status: std::process::ExitStatus) -> ! {
    use std::os::unix::process::ExitStatusExt;
    if let Some(signal) = status.signal() {
        // SAFETY: restoring the default action and signalling ourselves.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        std::process::exit(128 + signal);
    }
    std::process::exit(status.code().unwrap_or(1));
}
