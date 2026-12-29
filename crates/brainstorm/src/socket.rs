//! Unix socket between the clients and the daemon: one line per request, a short reply.
use crate::cli::Request;
use crate::watch::{self, Subscriber};
use anyhow::{Context, Result, anyhow, bail};
use brainstorm_protocol::socket_path_in;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const MAX_REQUEST: usize = 128;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_CLIENTS: usize = 8;
/// Watchers are long-lived, so they are counted apart from the short requests.
const MAX_WATCHERS: usize = 4;

pub type Reply = Result<String, String>;

/// Exclusive right to be the daemon of a prefix, obtained before creating nodes.
pub struct DaemonLock {
    socket: PathBuf,
    _file: File,
}

impl DaemonLock {
    pub fn acquire(dir: &Path, prefix: &str) -> Result<Self> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(format!("{prefix}brainstorm.lock")))
            .context("could not open the lock file")?;
        let socket = socket_path_in(dir, prefix);
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => bail!(already_running(&socket)),
            Err(TryLockError::Error(e)) => return Err(e).context("locking failed"),
        }
        remove_stale_socket(&socket)?;
        Ok(Self {
            socket,
            _file: file,
        })
    }

    /// Creates the socket already with mode 0600: it is born in a 0700 directory and
    /// only then moved into place, without touching the process umask.
    pub fn listen(self) -> Result<Server> {
        let dir = self.socket.parent().context("path without a directory")?;
        let private_dir = dir.join(format!(".brainstorm-{}", std::process::id()));
        DirBuilder::new()
            .mode(0o700)
            .create(&private_dir)
            .with_context(|| format!("could not create {}", private_dir.display()))?;
        let temporary = private_dir.join("s");
        let create = || -> std::io::Result<UnixListener> {
            let listener = UnixListener::bind(&temporary)?;
            fs::set_permissions(&temporary, Permissions::from_mode(0o600))?;
            fs::rename(&temporary, &self.socket)?;
            Ok(listener)
        };
        let listener = create();
        let _ = fs::remove_file(&temporary);
        let _ = fs::remove_dir(&private_dir);
        let listener =
            listener.with_context(|| format!("could not create {}", self.socket.display()))?;
        Ok(Server {
            listener: Some(listener),
            lock: self,
        })
    }
}

fn already_running(socket: &Path) -> String {
    format!("a daemon is already running on {}", socket.display())
}

fn remove_stale_socket(socket: &Path) -> Result<()> {
    let meta = match fs::symlink_metadata(socket) {
        Ok(m) => m,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).context("could not inspect the socket"),
    };
    if !meta.file_type().is_socket() {
        bail!("{} exists and is not a socket", socket.display());
    }
    match UnixStream::connect(socket) {
        Ok(_) => bail!(already_running(socket)),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            fs::remove_file(socket).context("could not remove the stale socket")
        }
        Err(e) => Err(e).context("could not test the existing socket"),
    }
}

/// Open socket; the file is removed when the server is dropped.
pub struct Server {
    listener: Option<UnixListener>,
    lock: DaemonLock,
}

impl Server {
    /// Accepts clients on their own threads; `handle` delivers a request to the loop and
    /// `subscribe` hands it a new watcher.
    pub fn serve<F, S>(&mut self, handle: F, subscribe: S)
    where
        F: Fn(Request) -> Reply + Send + Sync + 'static,
        S: Fn(Subscriber) + Send + Sync + 'static,
    {
        let Some(listener) = self.listener.take() else {
            return;
        };
        let handlers = Arc::new((handle, subscribe));
        let active = Arc::new(AtomicUsize::new(0));
        let watchers = Arc::new(AtomicUsize::new(0));
        thread::spawn(move || {
            for connection in listener.incoming() {
                let Ok(mut connection) = connection else {
                    // Out of descriptors, for example: wait instead of spinning.
                    thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let Some(slot) = Slot::take(&active, MAX_CLIENTS) else {
                    send_reply(&mut connection, Err("daemon busy".into()));
                    continue;
                };
                let (handlers, watchers) = (handlers.clone(), watchers.clone());
                thread::spawn(move || {
                    let (handle, subscribe) = &*handlers;
                    let line = read_line(&mut connection);
                    if line.as_ref().is_ok_and(|l| l.trim() == "watch") {
                        let Some(_watcher) = Slot::take(&watchers, MAX_WATCHERS) else {
                            send_reply(&mut connection, Err("too many watchers".into()));
                            return;
                        };
                        drop(slot);
                        watch::stream(connection, subscribe);
                        return;
                    }
                    let reply = line
                        .and_then(|l| Request::from_line(&l))
                        .map_err(|e| e.to_string())
                        .and_then(handle);
                    send_reply(&mut connection, reply);
                    drop(slot);
                });
            }
        });
    }
}

/// One of a limited number of places, given back on drop.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(used: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        if used.fetch_add(1, Ordering::SeqCst) >= limit {
            used.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(used.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock.socket);
    }
}

/// Reads a request with a size limit and an overall (not per-read) deadline.
fn read_line(connection: &mut UnixStream) -> Result<String> {
    let end = Instant::now() + REQUEST_TIMEOUT;
    let mut data = Vec::new();
    let mut block = [0; MAX_REQUEST + 1];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!("timed out waiting for the request");
        }
        connection.set_read_timeout(Some(left))?;
        let count = connection
            .read(&mut block)
            .map_err(|_| anyhow!("timed out waiting for the request"))?;
        data.extend_from_slice(&block[..count]);
        let newline = data.iter().position(|&b| b == b'\n');
        if newline.unwrap_or(data.len()) > MAX_REQUEST {
            bail!("request too long");
        }
        if let Some(n) = newline {
            data.truncate(n);
            return String::from_utf8(data).context("request is not UTF-8");
        }
        if count == 0 {
            bail!("incomplete request");
        }
    }
}

fn send_reply(connection: &mut UnixStream, reply: Reply) {
    let text = match reply {
        Ok(t) => format!("ok {t}\n"),
        Err(t) => format!("error {t}\n"),
    };
    // The client may be gone; there is nothing to do about it.
    let _ = connection
        .set_write_timeout(Some(REQUEST_TIMEOUT))
        .and_then(|()| connection.write_all(text.as_bytes()));
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use brainstorm_protocol::{Watch, request_at};

    const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

    fn send_request(socket: &Path, request: &Request) -> Result<String> {
        request_at(socket, &request.to_line())
    }

    /// Short temporary directory (socket paths have a length limit).
    pub struct Temp(pub PathBuf);

    impl Temp {
        pub fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "med-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::SeqCst)
            ));
            DirBuilder::new().mode(0o700).create(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn echo_server(dir: &Path) -> Server {
        let mut s = DaemonLock::acquire(dir, "test-").unwrap().listen().unwrap();
        s.serve(|r| Ok(r.to_line()), |_| {});
        s
    }

    fn send_bytes(socket: &Path, bytes: &[u8]) -> String {
        let mut c = UnixStream::connect(socket).unwrap();
        c.set_read_timeout(Some(CLIENT_TIMEOUT)).unwrap();
        c.write_all(bytes).unwrap();
        let mut r = String::new();
        c.read_to_string(&mut r).unwrap();
        r
    }

    #[test]
    fn socket_is_born_0600_and_removed_on_shutdown() {
        let t = Temp::new();
        let s = echo_server(&t.0);
        let socket = socket_path_in(&t.0, "test-");
        let mode = fs::metadata(&socket).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(send_request(&socket, &Request::Status).unwrap(), "status");
        drop(s);
        assert!(!socket.exists());
        let leftovers: Vec<_> = fs::read_dir(&t.0)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(leftovers, ["test-brainstorm.lock"]);
    }

    #[test]
    fn stale_socket_is_replaced() {
        let t = Temp::new();
        let socket = socket_path_in(&t.0, "test-");
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        let _s = echo_server(&t.0);
        assert_eq!(send_request(&socket, &Request::Status).unwrap(), "status");
    }

    #[test]
    fn live_daemon_gives_a_clear_error() {
        let t = Temp::new();
        let _s = echo_server(&t.0);
        let error = DaemonLock::acquire(&t.0, "test-")
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("daemon is already running"), "{error}");
        // Another prefix is another daemon.
        assert!(DaemonLock::acquire(&t.0, "other-").is_ok());
    }

    #[test]
    fn live_socket_without_lock_is_also_respected() {
        let t = Temp::new();
        let _listener = UnixListener::bind(socket_path_in(&t.0, "")).unwrap();
        assert!(DaemonLock::acquire(&t.0, "").is_err());
        assert!(socket_path_in(&t.0, "").exists());
    }

    #[test]
    fn regular_file_in_place_of_socket_is_not_deleted() {
        let t = Temp::new();
        fs::write(socket_path_in(&t.0, ""), "x").unwrap();
        assert!(DaemonLock::acquire(&t.0, "").is_err());
        assert_eq!(fs::read_to_string(socket_path_in(&t.0, "")).unwrap(), "x");
    }

    #[test]
    fn bad_client_does_not_block_the_daemon() {
        let t = Temp::new();
        let _s = echo_server(&t.0);
        let socket = socket_path_in(&t.0, "test-");
        // Stays connected without sending anything while the others are served.
        let mut silent = UnixStream::connect(&socket).unwrap();
        assert_eq!(send_request(&socket, &Request::Status).unwrap(), "status");
        let long = [b'a'; MAX_REQUEST + 1];
        assert!(send_bytes(&socket, &long).contains("too long"));
        assert!(send_bytes(&socket, b"fly\n").starts_with("error unknown request"));
        assert!(send_bytes(&socket, b"\xff\n").starts_with("error"));
        silent.set_read_timeout(Some(CLIENT_TIMEOUT)).unwrap();
        let mut r = String::new();
        silent.read_to_string(&mut r).unwrap();
        assert!(r.contains("timed out"), "{r}");
    }

    const FIRST: &str = r#"{"ready":true,"echo_cancel":false,"turn":{"mode":"user","target":null},"participants":[],"links":[]}"#;

    #[test]
    fn watchers_have_their_own_limit() {
        let t = Temp::new();
        let mut server = DaemonLock::acquire(&t.0, "").unwrap().listen().unwrap();
        let subscribers = Arc::new(std::sync::Mutex::new(Vec::new()));
        server.serve(
            |r| Ok(r.to_line()),
            move |s| {
                s.send(format!("{FIRST}\n"));
                subscribers.lock().unwrap().push(s);
            },
        );
        let socket = socket_path_in(&t.0, "");
        // The first line only arrives once the watcher is registered.
        let open = || {
            let mut watch = Watch::connect_to(&socket).unwrap();
            let first = watch.next().unwrap().map_err(|e| e.to_string());
            (watch, first.map(|s| s.ready))
        };
        let mut watchers: Vec<_> = (0..MAX_WATCHERS).map(|_| open()).collect();
        assert!(watchers.iter().all(|w| w.1 == Ok(true)));
        assert_eq!(open().1, Err("too many watchers".into()));
        for _ in 0..MAX_CLIENTS * 2 {
            assert_eq!(send_request(&socket, &Request::Status).unwrap(), "status");
        }
        // A watcher that leaves frees its place, even though nothing is being written.
        watchers.pop();
        let end = Instant::now() + CLIENT_TIMEOUT;
        while open().1 != Ok(true) {
            assert!(Instant::now() < end, "the place was not given back");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn without_a_daemon_the_client_gets_an_error() {
        let t = Temp::new();
        let error = send_request(&socket_path_in(&t.0, ""), &Request::Status).unwrap_err();
        assert!(error.to_string().contains("not running"));
    }
}
