//! brAInstorm: the window that drives the `brainstorm` daemon.
mod apps;
mod canvas;
mod daemon;
mod i18n;
mod layout;
mod providers;
mod session;
mod shortcuts;
mod supervise;
mod text;
mod update;
mod window;

use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.samluiz.Brainstorm";
pub const APP_NAME: &str = "brAInstorm";

const HELP: &str = "usage: brainstorm-ui [--prefix P] [brainstorm start options]
       brainstorm-ui --open claude|gpt    open that desktop app and exit

Options other than --help and --version are passed on to `brainstorm start`
when this window has to start the daemon.";

/// What the command line asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    /// Which daemon to talk to.
    pub prefix: String,
    /// Arguments for `brainstorm start`, the prefix included.
    pub daemon: Vec<String>,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        prefix: String::new(),
        daemon: Vec::new(),
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--prefix" {
            parsed.prefix = args.next().ok_or("--prefix needs a value")?;
            parsed.daemon.push(arg);
            parsed.daemon.push(parsed.prefix.clone());
        } else {
            parsed.daemon.push(arg);
        }
    }
    Ok(parsed)
}

fn main() -> glib::ExitCode {
    let mut own = std::env::args_os().skip(1);
    if own.next().is_some_and(|first| first == supervise::FLAG) {
        // Before anything that could start a thread.
        supervise::run(own);
    }
    let raw: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect();
    let Ok(raw) = raw else {
        eprintln!("brainstorm-ui: argument is not UTF-8 text");
        return glib::ExitCode::FAILURE;
    };
    if raw.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return glib::ExitCode::SUCCESS;
    }
    if raw.iter().any(|a| a == "--version") {
        println!("brainstorm-ui {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    if let [flag, id] = raw.as_slice()
        && flag == "--open"
    {
        return match providers::open(id, &gio::AppLaunchContext::new()) {
            Ok(()) => glib::ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("brainstorm-ui: {e}");
                glib::ExitCode::FAILURE
            }
        };
    }
    let args = match parse_args(raw) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("brainstorm-ui: {e}");
            return glib::ExitCode::FAILURE;
        }
    };

    glib::set_application_name(APP_NAME);
    // A second launch only reaches the first one, which raises its window.
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::default())
        .build();
    let restart = Rc::new(Cell::new(false));
    let wanted = restart.clone();
    app.connect_activate(move |app| match app.active_window() {
        Some(window) => window.present(),
        None => window::open(app, args.clone(), wanted.clone()),
    });
    // The arguments are ours; GApplication must not try to read them.
    let code = app.run_with_args::<&str>(&[]);
    if restart.get() {
        update::restart();
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn arguments_are_passed_on_to_the_daemon() {
        let args = parse_args(strings(&["--prefix", "t-", "--no-capture-apps"])).unwrap();
        assert_eq!(args.prefix, "t-");
        assert_eq!(
            args.daemon,
            strings(&["--prefix", "t-", "--no-capture-apps"])
        );
        assert!(parse_args(strings(&["--prefix"])).is_err());
    }
}
