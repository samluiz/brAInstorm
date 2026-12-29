//! PipeWire layer: virtual nodes, links, metering and capture of the apps' streams.
mod cues;
mod engine;
mod graph;
mod meter;
mod mixer;
mod relay;
mod stretch;

use anyhow::{Context, anyhow, bail};
use brainstorm_core::{AiId, Language, Profile, RoutingPlan, Source};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    /// Node prefix. "" in production; "test-" in tests.
    pub prefix: String,
    pub profiles: Vec<Profile>,
    /// node.name of the real microphone and speakers; None = current default device.
    /// A pinned name that does not exist yet is waited for up to 10 s after start,
    /// and the AIs' voices are never diverted from it to the default device.
    pub mic: Option<String>,
    pub speakers: Option<String>,
    /// If false, never touches the apps' streams.
    pub capture_streams: bool,
    /// Level that counts as speech, in dBFS.
    pub threshold: f32,
    /// Language of the announcements the AIs hear.
    pub language: Language,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Output,
    Microphone,
}

#[derive(Clone, Debug)]
pub enum AudioEvent {
    /// All nodes exist and accept links.
    Ready,
    /// RMS of a ~10 ms block, in dBFS (-120 = silence).
    Level { source: Source, dbfs: f32 },
    StreamCaptured {
        ai: AiId,
        direction: Direction,
        node_id: u32,
    },
    StreamGone {
        ai: AiId,
        direction: Direction,
        node_id: u32,
    },
    /// Fatal error: the thread has ended.
    Error(String),
}

pub struct AudioHandle {
    commands: pipewire::channel::Sender<engine::Command>,
    thread: Option<JoinHandle<()>>,
}

impl AudioHandle {
    /// Replaces the set of links; the PipeWire thread applies only the difference.
    pub fn set_plan(&self, plan: RoutingPlan) -> anyhow::Result<()> {
        self.send(engine::Command::Plan(plan))
    }

    /// Tells `ai`, through its microphone, what kind of conversation it is in.
    pub fn brief(&self, ai: AiId) -> anyhow::Result<()> {
        self.send(engine::Command::Brief(ai))
    }

    /// Language of the announcements from now on.
    pub fn set_language(&self, language: Language) -> anyhow::Result<()> {
        self.send(engine::Command::Language(language))
    }

    fn send(&self, command: engine::Command) -> anyhow::Result<()> {
        if self.thread.as_ref().is_none_or(JoinHandle::is_finished) {
            bail!("the PipeWire thread has already ended");
        }
        self.commands
            .send(command)
            .map_err(|_| anyhow!("could not send a command to the PipeWire thread"))
    }

    /// Releases the streams, removes links and nodes and waits for the thread to end.
    pub fn shutdown(mut self) -> anyhow::Result<()> {
        self.stop()
    }

    fn stop(&mut self) -> anyhow::Result<()> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        // If the thread has already ended on its own, the message is simply dropped.
        let _ = self.commands.send(engine::Command::Shutdown);
        thread
            .join()
            .map_err(|_| anyhow!("the PipeWire thread panicked"))
    }
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

pub fn start(cfg: Config) -> anyhow::Result<(AudioHandle, Receiver<AudioEvent>)> {
    let (commands, commands_rx) = pipewire::channel::channel();
    let (events, events_rx) = mpsc::channel();
    let (startup, startup_rx) = mpsc::channel();
    let thread = thread::Builder::new()
        .name("audio-pipewire".into())
        .spawn(move || engine::run(cfg, commands_rx, events, startup))
        .context("creating the PipeWire thread")?;
    let mut handle = AudioHandle {
        commands,
        thread: Some(thread),
    };
    match startup_rx.recv_timeout(Duration::from_secs(6)) {
        Ok(Ok(())) => Ok((handle, events_rx)),
        Ok(Err(error)) => {
            let _ = handle.stop();
            Err(anyhow!(error))
        }
        Err(RecvTimeoutError::Timeout) => {
            // Do not wait for the thread: it may be stuck on the server.
            let _ = handle.commands.send(engine::Command::Shutdown);
            handle.thread = None;
            bail!("PipeWire did not respond within 6 s")
        }
        Err(RecvTimeoutError::Disconnected) => {
            let _ = handle.stop();
            bail!("the PipeWire thread ended during startup")
        }
    }
}
