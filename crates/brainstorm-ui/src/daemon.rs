//! The `brainstorm start` child process: how it is started, watched and stopped.
use crate::supervise;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

const TAIL_BYTES: u64 = 4096;
const TAIL_LINES: usize = 10;

/// The binary installed next to ours, else whatever PATH offers.
pub fn program() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("brainstorm")))
        .filter(|sibling| sibling.is_file())
        .unwrap_or_else(|| "brainstorm".into())
}

pub struct Daemon {
    child: Child,
    /// The child's stderr. A file rather than a pipe: if we die, the daemon must still be
    /// able to write while it gives the apps their audio back.
    log: File,
    terminated: bool,
}

impl Daemon {
    /// Starts `program start args…`, through `supervisor --supervise` when there is one.
    ///
    /// Must be called from the main thread: the parent-death signal is tied to the thread
    /// that spawns.
    pub fn spawn(
        supervisor: Option<&Path>,
        program: &Path,
        args: &[String],
        scratch: &Path,
    ) -> io::Result<Self> {
        let log = anonymous_file(scratch)?;
        let mut command = match supervisor {
            Some(supervisor) => {
                let mut command = Command::new(supervisor);
                command.arg(supervise::FLAG).arg(program);
                command
            }
            None => Command::new(program),
        };
        command
            .arg("start")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(log.try_clone()?)
            // Ctrl+C in a terminal must reach only us: a second signal would make the
            // daemon quit without cleaning up.
            .process_group(0);
        signal_on_parent_death(&mut command);
        Ok(Self {
            child: command.spawn()?,
            log,
            terminated: false,
        })
    }

    /// The exit status, once it has exited.
    pub fn exited(&mut self) -> Option<ExitStatus> {
        self.child.try_wait().ok().flatten()
    }

    /// Asks for a clean shutdown. Only once: the daemon takes a second signal as "now".
    pub fn terminate(&mut self) {
        if self.terminated || self.exited().is_some() {
            return;
        }
        self.terminated = true;
        // SAFETY: the child has not been reaped, so the pid is still its own.
        unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// The last lines it wrote to stderr.
    pub fn last_stderr(&self) -> String {
        let length = self.log.metadata().map_or(0, |m| m.len());
        let start = length.saturating_sub(TAIL_BYTES);
        let mut bytes = vec![0; (length - start) as usize];
        let read = self.log.read_at(&mut bytes, start).unwrap_or(0);
        let text = String::from_utf8_lossy(&bytes[..read]);
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
    }
}

/// Makes the child receive SIGTERM if the thread that spawns it goes away.
pub fn signal_on_parent_death(command: &mut Command) {
    let parent = std::process::id();
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong) == -1 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() as u32 != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// A file with no name: it disappears with the last process that holds it.
fn anonymous_file(dir: &Path) -> io::Result<File> {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let path = dir.join(format!(
        ".brainstorm-ui-log-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    let file = OpenOptions::new()
        .read(true)
        .append(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    fs::remove_file(path)?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    struct Scripts(PathBuf);

    impl Drop for Scripts {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A fake daemon: a shell script, run through `sh` so no file has to be executable.
    fn fake(script: &str) -> (Daemon, Scripts) {
        // `Daemon::spawn` puts "start" first, so the script is a file of that name.
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "med-ui-fake-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("start"), script).unwrap();
        let program = path.join("sh");
        let _ = fs::remove_file(&program);
        fs::write(
            &program,
            format!("#!/bin/sh\ncd {} && exec /bin/sh \"$@\"\n", path.display()),
        )
        .unwrap();
        fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o700),
        )
        .unwrap();
        // Another test may be forking while the script is still open for writing.
        loop {
            match Daemon::spawn(None, &program, &[], &dir) {
                Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                    sleep(Duration::from_millis(10));
                }
                result => return (result.unwrap(), Scripts(path)),
            }
        }
    }

    fn wait(daemon: &mut Daemon) -> ExitStatus {
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = daemon.exited() {
                return status;
            }
            assert!(Instant::now() < end, "the fake daemon did not exit");
            sleep(Duration::from_millis(10));
        }
    }

    fn wait_for_stderr(daemon: &Daemon, text: &str) {
        let end = Instant::now() + Duration::from_secs(5);
        while !daemon.last_stderr().contains(text) {
            assert!(Instant::now() < end, "never wrote {text}");
            sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn keeps_the_last_lines_of_stderr() {
        let (mut daemon, _scripts) = fake(
            "echo ignored\ni=0; while [ $i -lt 500 ]; do echo line-$i >&2; i=$((i+1)); done\necho >&2; exit 3",
        );
        assert_eq!(wait(&mut daemon).code(), Some(3));
        let tail = daemon.last_stderr();
        assert_eq!(tail.lines().count(), TAIL_LINES);
        assert!(tail.starts_with("line-490\n"), "{tail}");
        assert!(tail.ends_with("line-499"), "{tail}");
    }

    #[test]
    fn terminate_lets_it_clean_up() {
        let (mut daemon, _scripts) =
            fake("trap 'echo cleaned >&2; exit 0' TERM\necho up >&2\nwhile :; do sleep 0.05; done");
        wait_for_stderr(&daemon, "up");
        daemon.terminate();
        daemon.terminate();
        assert!(wait(&mut daemon).success());
        assert!(daemon.last_stderr().ends_with("cleaned"));
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let missing = Path::new("/nonexistent/brainstorm");
        assert!(Daemon::spawn(None, missing, &[], &std::env::temp_dir()).is_err());
    }
}
