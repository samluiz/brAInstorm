//! What the daemon tells its clients. Requests stay one text line each (docs/contract.md).
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Timeout of each read and write of a short request.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REPLY: u64 = 16 * 1024;
/// Longest snapshot line accepted, newline included.
const MAX_LINE: u64 = 64 * 1024;

/// "user", "claude" or "gpt".
pub type ParticipantId = String;

/// Full state of the room. After a `watch` request the daemon sends one of these per line,
/// as JSON: one at once, then on every change, at most 30 per second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// False until the audio graph accepts links.
    pub ready: bool,
    pub echo_cancel: bool,
    pub turn: Turn,
    /// The user first, then the AIs in rotation order.
    pub participants: Vec<Participant>,
    /// Links that exist right now, excluding the ones to the loudspeakers.
    pub links: Vec<VoiceLink>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Turn {
    User {
        target: Option<ParticipantId>,
    },
    All {
        leader: Option<ParticipantId>,
    },
    /// Everyone hears everyone and the floor moves by itself.
    Conversation {
        /// The AI being heard; None = open to whoever speaks first.
        floor: Option<ParticipantId>,
        /// False until the user speaks for the first time.
        started: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    pub id: ParticipantId,
    pub name: String,
    /// Peak of the RMS levels since the previous snapshot, in dBFS (-120 = silence).
    pub level: f32,
    pub speaking: bool,
    /// Whether the app's playback and capture streams are routed through us.
    /// Always true for the user.
    pub output_captured: bool,
    pub mic_captured: bool,
    /// False while held back from the loudspeakers (All mode). Always true for the user.
    pub audible: bool,
}

/// `from` is being heard by `to`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceLink {
    pub from: ParticipantId,
    pub to: ParticipantId,
}

/// $XDG_RUNTIME_DIR/<prefix>brainstorm.sock
pub fn socket_path(prefix: &str) -> Result<PathBuf> {
    Ok(socket_path_in(&runtime_dir()?, prefix))
}

pub fn runtime_dir() -> Result<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
        .context("XDG_RUNTIME_DIR is not set")
}

/// Like `socket_path`, in a directory of the caller's choice.
pub fn socket_path_in(dir: &Path, prefix: &str) -> PathBuf {
    dir.join(format!("{prefix}brainstorm.sock"))
}

/// Sends one request line ("turn gpt", "all", "conversation", "stop") and returns the reply text.
pub fn request(prefix: &str, line: &str) -> Result<String> {
    request_at(&socket_path(prefix)?, line)
}

/// Like `request`, on an explicit socket.
pub fn request_at(socket: &Path, line: &str) -> Result<String> {
    if line.contains('\n') {
        bail!("a request is a single line");
    }
    let mut connection = connect(socket)?;
    connection.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    connection
        .write_all(format!("{line}\n").as_bytes())
        .context("could not send the request")?;
    let mut reply = String::new();
    connection
        .take(MAX_REPLY)
        .read_to_string(&mut reply)
        .context("the daemon did not reply")?;
    let reply = reply.trim_end();
    if let Some(text) = reply.strip_prefix("ok ") {
        Ok(text.into())
    } else if let Some(text) = reply.strip_prefix("error ") {
        bail!("{text}")
    } else {
        bail!("invalid reply from the daemon")
    }
}

/// Connection with a write timeout; the read timeout is up to the caller.
fn connect(socket: &Path) -> Result<UnixStream> {
    let connection = UnixStream::connect(socket).with_context(|| {
        format!(
            "the daemon is not running (no answer on {}); use `brainstorm start`",
            socket.display()
        )
    })?;
    connection.set_write_timeout(Some(CLIENT_TIMEOUT))?;
    Ok(connection)
}

/// Blocking stream of snapshots; ends when the daemon goes away.
pub struct Watch {
    /// None once the stream has ended.
    reader: Option<BufReader<UnixStream>>,
}

impl Watch {
    pub fn connect(prefix: &str) -> Result<Self> {
        Self::connect_to(&socket_path(prefix)?)
    }

    /// Like `connect`, on an explicit socket.
    pub fn connect_to(socket: &Path) -> Result<Self> {
        let mut connection = connect(socket)?;
        connection
            .write_all(b"watch\n")
            .context("could not send the request")?;
        // No read timeout: an idle daemon sends nothing, and a dead one closes the socket.
        Ok(Self {
            reader: Some(BufReader::new(connection)),
        })
    }
}

impl Iterator for Watch {
    type Item = Result<Snapshot>;

    /// After an error the stream is over.
    fn next(&mut self) -> Option<Self::Item> {
        let item = read_snapshot(self.reader.as_mut()?);
        if !matches!(item, Some(Ok(_))) {
            self.reader = None;
        }
        item
    }
}

fn read_snapshot(reader: &mut impl BufRead) -> Option<Result<Snapshot>> {
    let mut line = Vec::new();
    match reader.take(MAX_LINE).read_until(b'\n', &mut line) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::ConnectionReset => return None,
        Err(e) => return Some(Err(e).context("reading from the daemon")),
    }
    if line.last() != Some(&b'\n') {
        // A line cut short means the daemon went away while writing it.
        let too_long = line.len() as u64 == MAX_LINE;
        return too_long.then(|| Err(anyhow!("snapshot line too long")));
    }
    line.pop();
    if let Some(text) = line.strip_prefix(b"error ") {
        return Some(Err(anyhow!("{}", String::from_utf8_lossy(text))));
    }
    Some(serde_json::from_slice(&line).context("invalid snapshot from the daemon"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            ready: true,
            echo_cancel: false,
            turn: Turn::User { target: None },
            participants: Vec::new(),
            links: Vec::new(),
        }
    }

    fn items(mut reader: &[u8]) -> Vec<Result<Snapshot>> {
        let mut items = Vec::new();
        while let Some(item) = read_snapshot(&mut reader) {
            let failed = item.is_err();
            items.push(item);
            if failed {
                break;
            }
        }
        items
    }

    #[test]
    fn lines_become_snapshots_until_the_end() {
        let line = serde_json::to_string(&snapshot()).unwrap();
        let text = format!("{line}\n{line}\n{{\"ready");
        let read = items(text.as_bytes());
        assert_eq!(read.len(), 2);
        assert!(read.iter().all(|r| *r.as_ref().unwrap() == snapshot()));
    }

    #[test]
    fn errors_and_oversized_lines_are_reported() {
        let error = items(b"error too many watchers\n").remove(0).unwrap_err();
        assert_eq!(error.to_string(), "too many watchers");
        assert!(items(b"nonsense\n")[0].is_err());
        let long = vec![b'a'; MAX_LINE as usize + 10];
        let error = items(&long).remove(0).unwrap_err();
        assert!(error.to_string().contains("too long"));
    }
}
