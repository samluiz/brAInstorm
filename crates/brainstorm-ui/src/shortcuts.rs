//! Global shortcuts through the XDG desktop portal. Having none is not an error.
use crate::APP_ID;
use crate::i18n::{fill, mark, tr};
use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
use futures_util::StreamExt;
use futures_util::stream;

/// Id, description and preferred trigger. Never a bare key: it would be taken from every app.
pub const GLOBAL: [(&str, &str, &str); 5] = [
    ("claude", mark("Talk only to Claude"), "CTRL+ALT+1"),
    ("gpt", mark("Talk only to ChatGPT"), "CTRL+ALT+2"),
    ("all", mark("Talk to everyone, separately"), "CTRL+ALT+3"),
    ("conversation", mark("Start the conversation"), "CTRL+ALT+4"),
    ("stop", mark("Stop: nobody hears you"), "CTRL+ALT+0"),
];

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Waiting for the portal, possibly for the user to answer its dialog.
    Pending,
    /// Description, in English, and trigger of each shortcut the desktop accepted.
    Active(Vec<(String, String)>),
    Unavailable(String),
}

enum Signal {
    Activated(String),
    Changed(Status),
}

fn status(shortcuts: &[Shortcut]) -> Status {
    if shortcuts.is_empty() {
        return Status::Unavailable(tr("The desktop did not allow any global shortcut.").into());
    }
    let row = |s: &Shortcut| {
        let trigger = match s.trigger_description() {
            "" => mark("no key assigned"),
            trigger => trigger,
        };
        // The desktop keeps the description from when it first asked.
        let known = GLOBAL.iter().find(|(id, ..)| *id == s.id());
        let description = known.map_or(s.description(), |(_, d, _)| d);
        (description.to_string(), trigger.to_string())
    };
    Status::Active(shortcuts.iter().map(row).collect())
}

/// Binds the shortcuts and reports presses until the application ends.
pub async fn run(on_status: impl Fn(Status), on_press: impl Fn(&str)) {
    // Must come before any other portal call. It fails without an installed desktop file
    // (an AppImage, a build tree), and older portals do not have it: the calls decide.
    let registered = register().await;
    if let Err(e) = &registered {
        eprintln!("brainstorm-ui: could not register with the portal: {e}");
    }
    let reason = match listen(&on_status, &on_press).await {
        Ok(()) => tr("The desktop ended the shortcut session.").into(),
        Err(e) if registered.is_err() => fill(
            tr(
                "Not available ({}). The desktop may require brAInstorm to be installed with its desktop file.",
            ),
            &[&e.to_string()],
        ),
        Err(e) => fill(tr("Not available on this desktop ({})."), &[&e.to_string()]),
    };
    on_status(Status::Unavailable(reason));
}

async fn register() -> ashpd::Result<()> {
    ashpd::register_host_app(ashpd::AppID::try_from(APP_ID)?).await
}

async fn listen(on_status: &impl Fn(Status), on_press: &impl Fn(&str)) -> ashpd::Result<()> {
    let portal = GlobalShortcuts::new().await?;
    let activated = portal
        .receive_activated()
        .await?
        .map(|a| Signal::Activated(a.shortcut_id().to_string()));
    let changed = portal
        .receive_shortcuts_changed()
        .await?
        .map(|c| Signal::Changed(status(c.shortcuts())));
    let session = portal.create_session(Default::default()).await?;
    let wanted = GLOBAL.map(|(id, description, trigger)| {
        NewShortcut::new(id, tr(description)).preferred_trigger(trigger)
    });
    let bound = portal
        .bind_shortcuts(&session, &wanted, None, Default::default())
        .await?
        .response()?;
    on_status(status(bound.shortcuts()));
    let mut signals = stream::select(Box::pin(activated), Box::pin(changed));
    while let Some(signal) = signals.next().await {
        match signal {
            Signal::Activated(id) => on_press(&id),
            Signal::Changed(status) => on_status(status),
        }
    }
    Ok(())
}
