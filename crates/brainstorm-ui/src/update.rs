//! Newer versions: finds them on GitHub and, for an AppImage, puts them in place.
//!
//! One button in the header does it all, and is there only when there is something to do:
//! update, how far the download is, restart. The file is replaced only by one that matches
//! its published SHA-256 sum; the running copy keeps the old file until it ends.
use crate::i18n::{bind, fill, tr};
use anyhow::{Context, Result, bail, ensure};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Duration;

const RELEASES: &str = "https://github.com/samluiz/brAInstorm/releases";
const FILE: &str = "brAInstorm-x86_64.AppImage";
const FIRST_CHECK: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

type Version = [u32; 3];

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Nothing,
    Available(Version),
    /// Percent downloaded.
    Downloading(Version, u64),
    /// In place: it runs from the next start on.
    Ready,
}

pub struct Updater {
    pub button: gtk::Button,
    state: RefCell<State>,
    /// Shows a message to the user.
    say: Box<dyn Fn(&str)>,
}

impl Updater {
    pub fn new(button: gtk::Button, say: impl Fn(&str) + 'static) -> Rc<Self> {
        let updater = Rc::new(Self {
            button,
            state: RefCell::new(State::Nothing),
            say: Box::new(say),
        });
        let weak = Rc::downgrade(&updater);
        bind(&updater.button, move |_| {
            if let Some(updater) = weak.upgrade() {
                updater.draw();
            }
        });
        // Whoever built the program updates it their own way.
        if appimage().is_some() {
            let weak = Rc::downgrade(&updater);
            glib::spawn_future_local(async move {
                glib::timeout_future(FIRST_CHECK).await;
                while let Some(updater) = weak.upgrade() {
                    updater.check(false).await;
                    drop(updater);
                    glib::timeout_future(CHECK_EVERY).await;
                }
            });
        }
        updater
    }

    fn set(&self, state: State) {
        self.state.replace(state);
        self.draw();
    }

    fn draw(&self) {
        let state = *self.state.borrow();
        let label = match state {
            State::Nothing => String::new(),
            State::Available(version) => fill(tr("Update to {}"), &[&name(version)]),
            State::Downloading(_, percent) => fill(tr("Downloading… {}%"), &[&percent.to_string()]),
            State::Ready => tr("Restart to update").to_string(),
        };
        self.button.set_label(&label);
        self.button.set_visible(state != State::Nothing);
        self.button
            .set_sensitive(!matches!(state, State::Downloading(..)));
    }

    /// Looks for a newer version. Without `asked`, says nothing unless there is one.
    pub async fn check(&self, asked: bool) {
        // From here on the button tells the rest.
        if matches!(*self.state.borrow(), State::Downloading(..) | State::Ready) {
            return;
        }
        let found = gio::spawn_blocking(|| latest(RELEASES))
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the check crashed")));
        // A download may have started meanwhile.
        if !matches!(*self.state.borrow(), State::Nothing | State::Available(_)) {
            return;
        }
        match found {
            Ok(version) if version > current() => self.set(State::Available(version)),
            Ok(_) if asked => (self.say)(tr("brAInstorm is up to date.")),
            Ok(_) => {}
            Err(e) if asked => {
                (self.say)(&fill(
                    tr("Could not check for updates: {}"),
                    &[&format!("{e:#}")],
                ));
            }
            Err(e) => eprintln!("brainstorm-ui: could not check for updates: {e:#}"),
        }
    }

    /// The button was pressed. True when it is time to restart.
    pub fn press(self: &Rc<Self>) -> bool {
        let state = *self.state.borrow();
        match state {
            State::Ready => return true,
            State::Available(version) => match appimage() {
                Some(file) => self.download(version, file.to_path_buf()),
                None => gtk::UriLauncher::new(&format!("{RELEASES}/latest")).launch(
                    self.button.root().and_downcast_ref::<gtk::Window>(),
                    gio::Cancellable::NONE,
                    |_| {},
                ),
            },
            State::Nothing | State::Downloading(..) => {}
        }
        false
    }

    fn download(self: &Rc<Self>, version: Version, file: PathBuf) {
        self.set(State::Downloading(version, 0));
        let (sender, receiver) = async_channel::unbounded();
        let work = gio::spawn_blocking(move || {
            let from = format!("{RELEASES}/download/v{}", name(version));
            install(&from, &file, |percent| {
                let _ = sender.send_blocking(percent);
            })
        });
        let updater = self.clone();
        glib::spawn_future_local(async move {
            // Ends when the work does, which drops the sender.
            while let Ok(percent) = receiver.recv().await {
                updater.set(State::Downloading(version, percent));
            }
            let done = work
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("the download crashed")));
            match done {
                Ok(()) => updater.set(State::Ready),
                Err(e) => {
                    updater.set(State::Available(version));
                    (updater.say)(&fill(tr("Could not update: {}"), &[&format!("{e:#}")]));
                }
            }
        });
    }
}

/// The AppImage this program runs from. The variable alone is not enough: another AppImage,
/// a terminal say, leaves its own to what it starts.
fn appimage() -> Option<&'static Path> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND
        .get_or_init(|| {
            let inside = fs::canonicalize(std::env::var_os("APPDIR")?).ok()?;
            if !std::env::current_exe().ok()?.starts_with(inside) {
                return None;
            }
            fs::canonicalize(std::env::var_os("APPIMAGE")?).ok()
        })
        .as_deref()
}

/// Becomes the AppImage now in place, with the same arguments. Returns only if it cannot.
pub fn restart() {
    use std::os::unix::process::CommandExt;
    if let Some(file) = appimage() {
        let e = std::process::Command::new(file)
            .args(std::env::args_os().skip(1))
            .exec();
        eprintln!("brainstorm-ui: could not start {}: {e}", file.display());
    }
}

fn current() -> Version {
    parse(env!("CARGO_PKG_VERSION")).expect("the version is three numbers")
}

fn parse(version: &str) -> Option<Version> {
    let mut numbers = version.split('.').map(|n| n.parse().ok());
    let parsed = [numbers.next()??, numbers.next()??, numbers.next()??];
    numbers.next().is_none().then_some(parsed)
}

fn name([major, minor, patch]: Version) -> String {
    format!("{major}.{minor}.{patch}")
}

fn agent(redirects: u32) -> ureq::Agent {
    ureq::Agent::config_builder()
        // The tests serve plain HTTP.
        .https_only(!cfg!(test))
        .max_redirects(redirects)
        .max_redirects_will_error(false)
        .user_agent("brAInstorm")
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(60 * 60)))
        .build()
        .into()
}

/// The newest release: where `releases/latest` leads. Unlike the API, it has no quota.
fn latest(releases: &str) -> Result<Version> {
    let response = agent(0).get(format!("{releases}/latest")).call()?;
    let location = response
        .headers()
        .get("location")
        .and_then(|l| l.to_str().ok())
        .context("GitHub named no release")?;
    location
        .rsplit_once("/tag/v")
        .and_then(|(_, version)| parse(version))
        .with_context(|| format!("not a release: {location}"))
}

/// Downloads the AppImage at `from`, checks it, and puts it in the place of `file`.
fn install(from: &str, file: &Path, progress: impl Fn(u64)) -> Result<()> {
    let agent = agent(5);
    let sums = agent
        .get(format!("{from}/SHA256SUMS"))
        .call()?
        .body_mut()
        .read_to_string()?;
    let wanted = sums
        .lines()
        .filter_map(|line| line.split_once("  "))
        .find(|(_, name)| *name == FILE)
        .map(|(sum, _)| sum)
        .context("the release has no checksum")?;

    // Beside the old one, so that a rename can replace it in one step.
    let mut part = file.file_name().context("no file name")?.to_os_string();
    part.push(".part");
    let part = file.with_file_name(part);
    let done = fetch(&agent, &format!("{from}/{FILE}"), &part, wanted, progress).and_then(|()| {
        fs::set_permissions(&part, fs::metadata(file)?.permissions())?;
        Ok(fs::rename(&part, file)?)
    });
    if done.is_err() {
        let _ = fs::remove_file(&part);
    }
    done
}

fn fetch(
    agent: &ureq::Agent,
    url: &str,
    into: &Path,
    wanted: &str,
    progress: impl Fn(u64),
) -> Result<()> {
    let mut response = agent.get(url).call()?;
    let size = response.body().content_length().unwrap_or(0);
    let mut out = File::create(into).with_context(|| format!("cannot write {}", into.display()))?;
    let mut sum = glib::Checksum::new(glib::ChecksumType::Sha256).context("no SHA-256")?;
    let mut body = response.body_mut().as_reader();
    let mut buffer = vec![0; 1 << 16];
    let (mut got, mut said) = (0, 0);
    loop {
        let n = body.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])?;
        sum.update(&buffer[..n]);
        got += n as u64;
        let percent = (got * 100).checked_div(size).unwrap_or(0).min(100);
        if percent != said {
            said = percent;
            progress(percent);
        }
    }
    ensure!(got > 0, "the download is empty");
    if sum.string().as_deref() != Some(wanted) {
        bail!("the download does not match its checksum");
    }
    // On disk before it takes the place of a file that works.
    Ok(out.sync_all()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    /// Serves these answers, by path, for as long as the test runs.
    fn serve(answers: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let request = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| !l.unwrap().is_empty()) {}
                let path = request.split(' ').nth(1).unwrap();
                let answer = answers.iter().find(|(p, _)| *p == path);
                let missing = "HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let answer = answer.map_or(missing, |(_, a)| a);
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        address
    }

    fn page(body: &str) -> String {
        let size = body.len();
        format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{body}")
    }

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    /// An installed "old" AppImage in a directory of its own.
    fn installed(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("brainstorm-{test}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my brAInstorm.AppImage");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
        file
    }

    /// What is left: the content, and how many files the directory has. Cleans up.
    fn left(file: &Path) -> (String, usize) {
        let dir = file.parent().unwrap();
        let left = (
            fs::read_to_string(file).unwrap(),
            fs::read_dir(dir).unwrap().count(),
        );
        fs::remove_dir_all(dir).unwrap();
        left
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(parse("0.10.0") > parse("0.9.9"));
        assert_eq!(parse("1.2.3").map(name).as_deref(), Some("1.2.3"));
        for wrong in ["1.2", "1.2.3.4", "1.2.3-rc1", ""] {
            assert_eq!(parse(wrong), None, "{wrong}");
        }
        current();
    }

    #[test]
    fn the_latest_release_is_where_github_leads() {
        let at = serve(vec![
            ("/good/latest", redirect("https://x/releases/tag/v1.20.3")),
            // What GitHub does when there is no release.
            ("/none/latest", redirect("https://x/releases")),
        ]);
        assert_eq!(latest(&format!("{at}/good")).unwrap(), [1, 20, 3]);
        assert!(latest(&format!("{at}/none")).is_err());
        assert!(latest(&format!("{at}/missing")).is_err());
    }

    #[test]
    fn a_checked_download_replaces_the_file() {
        let sum = glib::compute_checksum_for_string(glib::ChecksumType::Sha256, "new").unwrap();
        let at = serve(vec![
            ("/SHA256SUMS", page(&format!("00  other\n{sum}  {FILE}\n"))),
            ("/brAInstorm-x86_64.AppImage", redirect("/stored")),
            ("/stored", page("new")),
        ]);
        let file = installed("good");
        let percent = Cell::new(0);
        install(&at, &file, |p| percent.set(p)).unwrap();
        assert_eq!(percent.get(), 100);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        assert_eq!(left(&file), ("new".into(), 1));
    }

    #[test]
    fn a_bad_download_changes_nothing() {
        let sums = page(&format!("{}  {FILE}\n", "0".repeat(64)));
        let at = serve(vec![
            ("/SHA256SUMS", sums),
            ("/brAInstorm-x86_64.AppImage", page("new")),
        ]);
        let file = installed("bad");
        let e = install(&at, &file, |_| {}).unwrap_err();
        assert!(e.to_string().contains("checksum"), "{e}");
        assert!(install(&format!("{at}/missing"), &file, |_| {}).is_err());
        assert_eq!(left(&file), ("old".into(), 1));
    }
}
