//! What is remembered between runs, under $XDG_CONFIG_HOME/brainstorm.
use crate::canvas::Layout;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn config_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("brainstorm")
}

/// Brings the settings over from when the app was called Mediator, the first time only.
/// The old directory is left as it is.
pub fn migrate(old: &Path, new: &Path) -> io::Result<()> {
    if new.exists() || !old.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(new)?;
    for file in ["layout.json", "language", "hint-dismissed"] {
        match fs::copy(old.join(file), new.join(file)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// None when there is no file or it cannot be trusted.
pub fn load(dir: &Path) -> Option<Layout> {
    let text = fs::read_to_string(dir.join("layout.json")).ok()?;
    let layout: Layout = serde_json::from_str(&text).ok()?;
    (layout.zoom > 0.0).then_some(layout)
}

/// Writes aside and renames, so a crash never leaves half a file.
pub fn save(dir: &Path, layout: &Layout) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let temporary = dir.join("layout.json.tmp");
    fs::write(&temporary, serde_json::to_vec_pretty(layout)?)?;
    fs::rename(&temporary, dir.join("layout.json"))
}

/// Language of the window and of the announcements the AIs hear: "en" or "pt". Until one
/// is chosen, the desktop's.
pub fn language(dir: &Path) -> &'static str {
    let chosen = fs::read_to_string(dir.join("language")).unwrap_or_default();
    match chosen.trim() {
        "en" => "en",
        "pt" => "pt",
        _ if gtk::glib::language_names()
            .first()
            .is_some_and(|l| l.starts_with("pt")) =>
        {
            "pt"
        }
        _ => "en",
    }
}

pub fn save_language(dir: &Path, language: &str) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join("language"), language)
}

/// Whether the steps of the first run have been taken. The file keeps the name it had
/// when they were a hint to dismiss.
pub fn onboarded(dir: &Path) -> bool {
    dir.join("hint-dismissed").exists()
}

pub fn save_onboarded(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    fs::write(dir.join("hint-dismissed"), "")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("med-ui-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn layout_round_trip() {
        let t = Temp::new("layout");
        assert!(load(&t.0).is_none());
        let layout = Layout {
            positions: [("claude".to_string(), (10.5, -3.0))].into(),
            zoom: 1.25,
            pan: (4.0, 5.0),
            arranged: false,
            manual_view: true,
            apps: [(
                "claude".to_string(),
                crate::canvas::AppBox {
                    width: 800.0,
                    height: 500.0,
                    collapsed: true,
                },
            )]
            .into(),
        };
        save(&t.0, &layout).unwrap();
        assert_eq!(load(&t.0), Some(layout));
    }

    #[test]
    fn a_file_from_before_apps_still_loads() {
        let t = Temp::new("old");
        fs::create_dir_all(&t.0).unwrap();
        let text = r#"{"positions":{"claude":[1,2]},"zoom":1,"pan":[0,0]}"#;
        fs::write(t.0.join("layout.json"), text).unwrap();
        let layout = load(&t.0).unwrap();
        assert!(layout.arranged && !layout.manual_view && layout.apps.is_empty());
        assert_eq!(layout.positions["claude"], (1.0, 2.0));
    }

    #[test]
    fn corrupt_file_is_ignored() {
        let t = Temp::new("corrupt");
        fs::create_dir_all(&t.0).unwrap();
        for text in [
            "",
            "{",
            "[1]",
            r#"{"positions":{},"zoom":0,"pan":[0,0]}"#,
            r#"{"positions":{},"zoom":1e999,"pan":[0,0]}"#,
        ] {
            fs::write(t.0.join("layout.json"), text).unwrap();
            assert!(load(&t.0).is_none(), "{text}");
        }
    }

    #[test]
    fn language_is_remembered() {
        let t = Temp::new("language");
        for language in ["pt", "en"] {
            save_language(&t.0, language).unwrap();
            assert_eq!(super::language(&t.0), language);
        }
    }

    #[test]
    fn the_first_run_happens_once() {
        let t = Temp::new("hint");
        assert!(!onboarded(&t.0));
        save_onboarded(&t.0).unwrap();
        assert!(onboarded(&t.0));
    }

    #[test]
    fn old_settings_are_copied_once_and_kept() {
        let (old, new) = (Temp::new("migrate-old"), Temp::new("migrate-new"));
        migrate(&old.0, &new.0).unwrap();
        assert!(!new.0.exists(), "nothing to bring");
        save_language(&old.0, "pt").unwrap();
        fs::write(old.0.join("other"), "x").unwrap();
        migrate(&old.0, &new.0).unwrap();
        assert_eq!(super::language(&new.0), "pt");
        assert!(!new.0.join("other").exists() && !onboarded(&new.0));
        save_language(&new.0, "en").unwrap();
        migrate(&old.0, &new.0).unwrap();
        assert_eq!(super::language(&new.0), "en", "only the first time");
        assert_eq!(super::language(&old.0), "pt");
    }
}
