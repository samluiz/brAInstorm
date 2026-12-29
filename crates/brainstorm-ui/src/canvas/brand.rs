//! The colours and the wordmark of docs/brand.md, laid over libadwaita's named colours.
use gtk::{gdk, gdk_pixbuf, gio, glib};

pub struct Palette {
    ground: &'static str,
    raised: &'static str,
    pub line: &'static str,
    /// Volt for thin strokes, which pale volt cannot carry on the light ground.
    volt_stroke: &'static str,
    /// Opacity of an arrow at rest.
    pub idle: f32,
    text: &'static str,
    muted: &'static str,
    coral: &'static str,
    mint: &'static str,
    volt: &'static str,
}

const DARK: Palette = Palette {
    ground: "#16141F",
    raised: "#211E2E",
    line: "#37334A",
    volt_stroke: "#FFD02E",
    idle: 0.40,
    text: "#F7F4EC",
    muted: "#A9A4BC",
    coral: "#FF7D5C",
    mint: "#3ED3AE",
    volt: "#FFD02E",
};

const LIGHT: Palette = Palette {
    ground: "#F7F4EC",
    raised: "#FFFFFF",
    line: "#DDD7C8",
    volt_stroke: "#A87900",
    idle: 0.62,
    text: "#16141F",
    muted: "#69647A",
    coral: "#E2502C",
    mint: "#0E8468",
    volt: "#F2B600",
};

/// Text on volt, in both styles.
const INK: &str = "#16141F";

pub fn palette() -> &'static Palette {
    if adw::StyleManager::default().is_dark() {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn rgba(colour: &str) -> gdk::RGBA {
    gdk::RGBA::parse(colour).expect("a colour of the palette")
}

impl Palette {
    /// The colour that means this participant.
    pub fn voice(&self, id: &str) -> gdk::RGBA {
        rgba(match id {
            "user" => self.volt_stroke,
            "claude" => self.coral,
            "gpt" => self.mint,
            _ => self.muted,
        })
    }

    /// The named colours. libadwaita 1.5 reads `@define-color`; from 1.6 its widgets read
    /// CSS variables, which GTK 4.14 cannot parse, so those are written only for them.
    fn css(&self, variables: bool) -> String {
        let Self {
            ground,
            raised,
            line,
            text,
            muted,
            coral,
            mint,
            volt,
            ..
        } = self;
        let named = [
            ("window_bg_color", *ground),
            ("window_fg_color", *text),
            ("view_bg_color", *raised),
            ("view_fg_color", *text),
            ("headerbar_bg_color", *ground),
            ("headerbar_fg_color", *text),
            ("headerbar_backdrop_color", *ground),
            ("card_bg_color", *raised),
            ("card_fg_color", *text),
            ("dialog_bg_color", *raised),
            ("dialog_fg_color", *text),
            ("popover_bg_color", *raised),
            ("popover_fg_color", *text),
            // The one primary action.
            ("accent_bg_color", *volt),
            ("accent_fg_color", INK),
            // Accent as text and focus ring: volt cannot be read on the light ground.
            ("accent_color", *text),
        ];
        let mut css: String = named
            .iter()
            .map(|(name, value)| format!("@define-color {name} {value};\n"))
            .collect();
        for (name, value) in [
            ("brand_line", line),
            ("brand_muted", muted),
            ("voice_user", volt),
            ("voice_claude", coral),
            ("voice_gpt", mint),
        ] {
            css += &format!("@define-color {name} {value};\n");
        }
        if variables {
            css += ":root {\n";
            for (name, value) in named {
                css += &format!("  --{}: {value};\n", name.replace('_', "-"));
            }
            css += "}\n";
        }
        css
    }
}

/// Puts the brand on the display, once, and keeps it following light and dark.
pub fn install(display: &gdk::Display) {
    thread_local!(static INSTALLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if INSTALLED.replace(true) {
        return;
    }
    let provider = gtk::CssProvider::new();
    let load = |provider: &gtk::CssProvider| {
        let variables = (adw::major_version(), adw::minor_version()) >= (1, 6);
        let css = palette().css(variables) + include_str!("../canvas.css");
        provider.load_from_string(&css);
    };
    load(&provider);
    gtk::style_context_add_provider_for_display(
        display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    adw::StyleManager::default().connect_dark_notify(move |_| load(&provider));
}

/// The wordmark for the current style, drawn at this height in device pixels.
// The canvas example has no header.
#[allow(dead_code)]
pub fn wordmark(height: i32) -> Result<gdk::Texture, glib::Error> {
    let svg: &[u8] = if adw::StyleManager::default().is_dark() {
        include_bytes!("../../../../brand/wordmark-dark.svg")
    } else {
        include_bytes!("../../../../brand/wordmark-light.svg")
    };
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_static(svg));
    let pixbuf = gdk_pixbuf::Pixbuf::from_stream_at_scale(
        &stream,
        -1,
        height,
        true,
        gio::Cancellable::NONE,
    )?;
    Ok(gdk::Texture::for_pixbuf(&pixbuf))
}
