//! The closed list of apps the engine knows, opened through their desktop files.
use crate::i18n::{fill, tr};
use brainstorm_embed::AppCommand;
use gtk::gio::prelude::*;
use gtk::{gio, glib};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub desktop_file: &'static str,
    /// Its Chromium profile, under the user's configuration directory.
    pub profile: &'static str,
    /// Part of the name of its process, in lower case.
    pub process: &'static str,
}

pub const PROVIDERS: [Provider; 2] = [
    Provider {
        id: "claude",
        name: "Claude",
        desktop_file: "com.anthropic.Claude.desktop",
        profile: "Claude",
        process: "claude",
    },
    Provider {
        id: "gpt",
        name: "ChatGPT",
        desktop_file: "chatgpt.desktop",
        profile: "Codex",
        process: "chatgpt",
    },
];

fn provider(id: &str) -> Result<&'static Provider, String> {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| fill(tr("Unknown provider: {}"), &[id]))
}

pub fn name(id: &str) -> &str {
    provider(id).map_or(id, |p| p.name)
}

fn desktop_app(provider: &Provider) -> Result<gio::AppInfo, String> {
    gio::AppInfo::all()
        .into_iter()
        .find(|app| app.id().as_deref() == Some(provider.desktop_file))
        .ok_or_else(|| missing(provider))
}

/// Opens the app in a window of its own. The error is a message ready to show.
pub fn open(id: &str, context: &gio::AppLaunchContext) -> Result<(), String> {
    let provider = provider(id)?;
    let app = desktop_app(provider)?;
    for (name, value) in environment_changes(std::env::vars_os()) {
        match value {
            Some(value) => context.setenv(name, value),
            None => context.unsetenv(name),
        }
    }
    app.launch(&[], Some(context)).map_err(|e| {
        fill(
            tr("Could not open {}: {}"),
            &[provider.name, &e.to_string()],
        )
    })
}

/// What to run to have the app inside a block. The error is a message ready to show.
pub fn command(id: &str) -> Result<AppCommand, String> {
    let provider = provider(id)?;
    let app = desktop_app(provider)?;
    let line = app.commandline().ok_or_else(|| missing(provider))?;
    let argv = line.to_str().and_then(parse_exec).ok_or_else(|| {
        fill(
            tr("The command in {} is not valid"),
            &[provider.desktop_file],
        )
    })?;
    Ok(AppCommand {
        argv: argv.into_iter().map(OsString::from).collect(),
        env: environment_changes(std::env::vars_os()),
    })
}

/// The arguments of an `Exec` value, by the rules of the desktop entry specification:
/// no shell, double quotes, and field codes removed, as we have no files to give.
fn parse_exec(line: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_ascii_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut arg = String::new();
        let mut quoted = false;
        // An argument made only of field codes is no argument at all.
        let mut keep = false;
        while let Some(c) = chars.next_if(|c| quoted || !c.is_ascii_whitespace()) {
            match c {
                '"' => {
                    quoted = !quoted;
                    keep = true;
                }
                '\\' if quoted => {
                    let next = chars.next()?;
                    if !matches!(next, '"' | '`' | '$' | '\\') {
                        arg.push('\\');
                    }
                    arg.push(next);
                }
                '%' => {
                    if chars.next()? == '%' {
                        arg.push('%');
                    }
                }
                c => arg.push(c),
            }
        }
        if quoted {
            return None;
        }
        if keep || !arg.is_empty() {
            args.push(arg);
        }
    }
    (!args.is_empty()).then_some(args)
}

/// Whether the app already runs somewhere, on its default profile. A second start would
/// only raise that window and end.
pub fn running_elsewhere(id: &str) -> bool {
    provider(id).is_ok_and(|p| {
        holds_profile(
            &glib::user_config_dir().join(p.profile),
            Path::new("/proc"),
            p.process,
        )
    })
}

/// Chromium keeps `SingletonLock -> <host>-<pid>` in a profile in use. The process must be
/// alive and be the app: a lock left by a crash may name a pid since taken by another.
fn holds_profile(profile: &Path, proc: &Path, process: &str) -> bool {
    let Ok(lock) = fs::read_link(profile.join("SingletonLock")) else {
        return false;
    };
    let Some(pid) = lock
        .to_str()
        .and_then(|l| l.rsplit_once('-'))
        .and_then(|(_, pid)| pid.parse::<u32>().ok())
    else {
        return false;
    };
    let dir = proc.join(pid.to_string());
    let comm = fs::read_to_string(dir.join("comm")).unwrap_or_default();
    let exe = fs::read_link(dir.join("exe"))
        .ok()
        .and_then(|exe| Some(exe.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    [comm, exe]
        .iter()
        .any(|n| n.to_lowercase().contains(process))
}

fn missing(provider: &Provider) -> String {
    fill(
        tr("The {} desktop app was not found ({})"),
        &[provider.name, provider.desktop_file],
    )
}

/// What an app we launch must not inherit when we run from an AppImage: the variables that
/// point into it. Each entry is a new value, or None to remove the variable.
fn environment_changes(
    variables: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, Option<OsString>)> {
    let variables: Vec<_> = variables.into_iter().collect();
    let Some(appdir) = variables
        .iter()
        .find(|(name, value)| name == "APPDIR" && !value.is_empty())
        .map(|(_, value)| value.clone())
    else {
        return Vec::new();
    };
    let dropped = |name: &[u8]| {
        name.starts_with(b"GTK_")
            || name.starts_with(b"GDK_PIXBUF_")
            || matches!(
                name,
                b"LD_LIBRARY_PATH"
                    | b"GSETTINGS_SCHEMA_DIR"
                    | b"APPDIR"
                    | b"APPIMAGE"
                    | b"ARGV0"
                    | b"OWD"
            )
    };
    let mut changes = Vec::new();
    for (name, value) in variables {
        if dropped(name.as_bytes()) {
            changes.push((name, None));
        } else if name == "PATH" || name == "XDG_DATA_DIRS" {
            let kept: Vec<&[u8]> = value
                .as_bytes()
                .split(|&b| b == b':')
                .filter(|entry| !Path::new(OsStr::from_bytes(entry)).starts_with(&appdir))
                .collect();
            let kept = OsStr::from_bytes(&kept.join(&b':')).to_os_string();
            if kept != value {
                changes.push((name, (!kept.is_empty()).then_some(kept)));
            }
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn changes(variables: &[(&str, &str)]) -> Vec<(String, Option<String>)> {
        let text = |s: OsString| s.into_string().unwrap();
        environment_changes(variables.iter().map(|&(n, v)| (n.into(), v.into())))
            .into_iter()
            .map(|(name, value)| (text(name), value.map(text)))
            .collect()
    }

    #[test]
    fn nothing_changes_outside_an_appimage() {
        assert!(changes(&[("LD_LIBRARY_PATH", "/x"), ("GTK_THEME", "a")]).is_empty());
    }

    #[test]
    fn appimage_variables_are_not_passed_on() {
        let got = changes(&[
            ("APPDIR", "/tmp/.mount_m"),
            ("APPIMAGE", "/home/u/brAInstorm.AppImage"),
            ("GTK_PATH", "/tmp/.mount_m/usr/lib"),
            ("GDK_PIXBUF_MODULE_FILE", "x"),
            ("LD_LIBRARY_PATH", "x"),
            ("GDK_BACKEND", "wayland"),
            ("HOME", "/home/u"),
            (
                "PATH",
                "/tmp/.mount_m/usr/bin:/usr/bin:/tmp/.mount_mine/bin",
            ),
            ("XDG_DATA_DIRS", "/tmp/.mount_m/usr/share"),
        ]);
        let removed = |name: &str| (name.to_string(), None);
        assert_eq!(
            got,
            [
                removed("APPDIR"),
                removed("APPIMAGE"),
                removed("GTK_PATH"),
                removed("GDK_PIXBUF_MODULE_FILE"),
                removed("LD_LIBRARY_PATH"),
                (
                    "PATH".to_string(),
                    Some("/usr/bin:/tmp/.mount_mine/bin".to_string())
                ),
                removed("XDG_DATA_DIRS"),
            ]
        );
    }

    fn words(line: &str) -> Vec<String> {
        parse_exec(line).unwrap_or_default()
    }

    #[test]
    fn exec_lines_are_split_without_a_shell() {
        assert_eq!(words("chatgpt %U"), ["chatgpt"]);
        assert_eq!(words("/a/claude-desktop %U"), ["/a/claude-desktop"]);
        assert_eq!(
            words(r#""/opt/My App/run" --name="a b" --p=100%% %i -x $HOME;ls"#),
            [
                "/opt/My App/run",
                "--name=a b",
                "--p=100%",
                "-x",
                "$HOME;ls"
            ]
        );
        assert_eq!(words(r#"a "q\"uote \$ \\" """#), ["a", r#"q"uote $ \"#, ""]);
        assert!(parse_exec(r#"a "open"#).is_none());
        assert!(parse_exec("  %f ").is_none());
    }

    #[test]
    fn a_lock_counts_only_while_the_app_holds_it() {
        let dir = std::env::temp_dir().join(format!("med-ui-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let (profile, proc) = (dir.join("Claude"), dir.join("proc"));
        fs::create_dir_all(&profile).unwrap();
        fs::create_dir_all(proc.join("42")).unwrap();
        assert!(!holds_profile(&profile, &proc, "claude"));
        symlink("my-host-42", profile.join("SingletonLock")).unwrap();
        fs::write(proc.join("42/comm"), "bash\n").unwrap();
        assert!(!holds_profile(&profile, &proc, "claude"), "pid reused");
        symlink("/x/claude-desktop (deleted)", proc.join("42/exe")).unwrap();
        assert!(holds_profile(&profile, &proc, "claude"));
        fs::remove_dir_all(proc.join("42")).unwrap();
        assert!(!holds_profile(&profile, &proc, "claude"), "stale lock");
        fs::remove_dir_all(&dir).unwrap();
    }
}
