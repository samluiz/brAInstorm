//! What a block holds besides its participant: the provider's app, or a word about it.
use crate::i18n::mark;
use gtk::glib;

/// Something the user asked about an app, for whoever runs the apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Open the app inside its block.
    Open,
    /// The same, after it did not work.
    Retry,
    /// Run it in a window of its own, moving it there if it is inside.
    OwnWindow,
    /// Forget the message.
    Dismiss,
    Restart,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub text: String,
    /// Offered as buttons, in this order.
    pub actions: Vec<Request>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    /// We are running the app.
    pub live: bool,
    /// Where it draws.
    pub view: Option<gtk::Widget>,
    /// Its window is on screen.
    pub shown: bool,
    pub notice: Option<Notice>,
}

impl Request {
    /// In English: to be translated where it is shown.
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => mark("Open app"),
            Self::Retry => mark("Try again"),
            Self::OwnWindow => mark("Use it in its own window"),
            Self::Dismiss => mark("Dismiss"),
            Self::Restart => mark("Restart it"),
            Self::Close => mark("Quit it"),
        }
    }
    pub fn name(self) -> glib::GString {
        match self {
            Self::Open => "open",
            Self::Retry => "retry",
            Self::OwnWindow => "own-window",
            Self::Dismiss => "dismiss",
            Self::Restart => "restart",
            Self::Close => "close",
        }
        .into()
    }
}
