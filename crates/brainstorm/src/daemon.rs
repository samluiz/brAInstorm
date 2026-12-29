//! Foreground daemon: brings together the audio, the socket requests and the signals.
use crate::cli::{Options, Request, profiles};
use crate::controller::{AudioBackend, Controller};
use crate::echo::{self, EchoCanceller};
use crate::socket::{DaemonLock, Reply, Server};
use crate::watch::{Publisher, Subscriber};
use anyhow::{Context, Result, bail};
use brainstorm_audio::{AudioEvent, AudioHandle, Config};
use brainstorm_core::{AiId, Language, RoutingPlan};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

const READY_DEADLINE: Duration = Duration::from_secs(10);
const REPLY_DEADLINE: Duration = Duration::from_secs(3);
const CHECK_INTERVAL: Duration = Duration::from_millis(500);

enum Message {
    Audio(AudioEvent),
    AudioClosed,
    Request(Request, SyncSender<Reply>),
    Watch(Subscriber),
    Signal,
}

impl AudioBackend for AudioHandle {
    fn set_plan(&mut self, plan: RoutingPlan) -> Result<()> {
        AudioHandle::set_plan(self, plan)
    }

    fn brief(&mut self, ai: AiId) -> Result<()> {
        AudioHandle::brief(self, ai)
    }

    fn set_language(&mut self, language: Language) -> Result<()> {
        AudioHandle::set_language(self, language)
    }
}

pub fn start(options: Options) -> Result<()> {
    let dir = brainstorm_protocol::runtime_dir()?;
    let lock = DaemonLock::acquire(&dir, &options.prefix)?;
    let (sender, queue) = mpsc::channel();
    let signaled = watch_signals(sender.clone())?;

    // Unless echo cancellation was explicitly turned off, a failure here is fatal.
    let mut canceller = if options.echo_cancel {
        let canceller = EchoCanceller::start(
            &dir,
            &options.prefix,
            options.mic.as_deref(),
            options.speakers.as_deref(),
            || signaled.load(Ordering::SeqCst),
        )
        .context("echo cancellation did not come up (--no-echo-cancel runs without it)")?;
        Some(canceller)
    } else {
        eprintln!("warning: echo cancellation is off; with loudspeakers there will be echo");
        None
    };
    let (mic, speakers) = match &canceller {
        Some(_) => (
            Some(echo::clean_node(&options.prefix)),
            Some(echo::reference_node(&options.prefix)),
        ),
        None => (options.mic, options.speakers),
    };

    let profiles = profiles();
    let (handle, events) = brainstorm_audio::start(Config {
        prefix: options.prefix,
        profiles: profiles.clone(),
        mic,
        speakers,
        capture_streams: options.capture_apps,
        threshold: options.threshold,
        language: options.language,
    })
    .context("could not start the audio")?;

    let mut controller = Controller::new(
        handle,
        std::io::stdout(),
        &profiles,
        options.threshold,
        options.hangover,
    );
    controller.echo_cancel_active = canceller.is_some();
    let result = lock.listen().and_then(|mut server| {
        serve(&mut server, sender.clone());
        forward(events, sender);
        run(&mut controller, &queue, READY_DEADLINE, || {
            canceller.as_mut().map_or(Ok(()), EchoCanceller::check)
        })
    });
    // The audio is shut down even when the loop fails, so no nodes are left behind. The
    // canceller only goes away afterwards (on drop), once the streams have been released.
    let shut_down = controller
        .audio
        .shutdown()
        .context("failed to shut down the audio");
    drop(canceller);
    result.and(shut_down)
}

/// The first SIGINT/SIGTERM shuts down cleanly; a second one forces the exit.
fn watch_signals(sender: Sender<Message>) -> Result<Arc<AtomicBool>> {
    let repeated = Arc::new(AtomicBool::new(false));
    for signal in [SIGINT, SIGTERM] {
        signal_hook::flag::register_conditional_shutdown(signal, 1, repeated.clone())?;
        signal_hook::flag::register(signal, repeated.clone())?;
    }
    let mut signals = Signals::new([SIGINT, SIGTERM])?;
    thread::spawn(move || {
        for _ in signals.forever() {
            if sender.send(Message::Signal).is_err() {
                break;
            }
        }
    });
    Ok(repeated)
}

fn forward(events: Receiver<AudioEvent>, sender: Sender<Message>) {
    thread::spawn(move || {
        for event in events {
            if sender.send(Message::Audio(event)).is_err() {
                return;
            }
        }
        let _ = sender.send(Message::AudioClosed);
    });
}

fn serve(server: &mut Server, sender: Sender<Message>) {
    let watchers = sender.clone();
    let handle = move |request| {
        let shutting_down = || "the daemon is shutting down".to_string();
        let (reply_sender, reply) = mpsc::sync_channel(1);
        sender
            .send(Message::Request(request, reply_sender))
            .map_err(|_| shutting_down())?;
        reply
            .recv_timeout(REPLY_DEADLINE)
            .map_err(|_| shutting_down())?
    };
    // When the loop is gone the watcher is dropped, which closes its connection.
    server.serve(handle, move |watcher| {
        let _ = watchers.send(Message::Watch(watcher));
    });
}

/// Main loop: ends with Ok on a signal and with an error on an audio failure.
/// `check` is called periodically and may also end it with an error.
fn run<A: AudioBackend, W: Write>(
    controller: &mut Controller<A, W>,
    queue: &Receiver<Message>,
    ready_deadline: Duration,
    mut check: impl FnMut() -> Result<()>,
) -> Result<()> {
    let started = Instant::now();
    let mut checked = started;
    let mut publisher = Publisher::default();
    loop {
        let mut wait = if controller.ready() {
            CHECK_INTERVAL
        } else {
            CHECK_INTERVAL.min(ready_deadline.saturating_sub(started.elapsed()))
        };
        // A change held back by the rate limit is sent when its time comes.
        if let Some(due) = publisher.due(started.elapsed()) {
            wait = wait.min(due);
        }
        let message = match queue.recv_timeout(wait) {
            Ok(m) => Some(m),
            Err(RecvTimeoutError::Timeout) => None,
            Err(e) => return Err(e).context("the message queue closed"),
        };
        // A continuous flow of levels must not postpone the deadline or the check.
        if !controller.ready() && started.elapsed() >= ready_deadline {
            bail!("the audio did not become ready in time");
        }
        if checked.elapsed() >= CHECK_INTERVAL {
            check()?;
            checked = Instant::now();
        }
        if message.is_some() {
            publisher.changed();
        }
        match message {
            None => {}
            Some(Message::Audio(event)) => controller.event(event, started.elapsed())?,
            Some(Message::AudioClosed) => bail!("the audio ended without warning"),
            Some(Message::Request(request, reply_sender)) => {
                let _ = reply_sender.send(controller.request(request)?);
            }
            Some(Message::Watch(watcher)) => {
                publisher.add(watcher, controller, started.elapsed());
            }
            Some(Message::Signal) => return Ok(()),
        }
        publisher.publish(controller, started.elapsed());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controller::tests::fake_controller;
    use crate::socket::tests::Temp;
    use brainstorm_core::{AiId, TurnCommand};
    use brainstorm_protocol::{Turn, Watch, request_at, socket_path_in};

    #[test]
    fn requests_over_the_socket_and_clean_shutdown() {
        let t = Temp::new();
        let socket = socket_path_in(&t.0, "test-");
        let mut server = DaemonLock::acquire(&t.0, "test-")
            .unwrap()
            .listen()
            .unwrap();
        let (sender, queue) = mpsc::channel();
        serve(&mut server, sender.clone());
        let mut controller = fake_controller();
        let plans = controller.audio.0.clone();
        let daemon = thread::spawn(move || {
            let r = run(&mut controller, &queue, READY_DEADLINE, || Ok(()));
            drop(server);
            r
        });
        sender.send(Message::Audio(AudioEvent::Ready)).unwrap();

        let send = |r: Request| request_at(&socket, &r.to_line());
        let turn = Request::Command(TurnCommand::GiveTurn(AiId("gpt".into())));
        assert_eq!(send(turn).unwrap(), "you are talking to gpt");
        let status = send(Request::Status).unwrap();
        assert!(status.contains("user→mic-gpt"), "{status}");
        assert!(status.contains("captured streams: none"), "{status}");
        send(Request::Command(TurnCommand::Stop)).unwrap();
        assert_eq!(plans.lock().unwrap().len(), 3);

        let mut watch = Watch::connect_to(&socket).unwrap();
        let first = watch.next().unwrap().unwrap();
        assert_eq!(first.turn, Turn::User { target: None });
        send(Request::Command(TurnCommand::All)).unwrap();
        let next = watch.next().unwrap().unwrap();
        assert_eq!(next.turn, Turn::All { leader: None });
        assert_eq!(next.links.len(), 2);

        // Shutting down with a watcher connected ends its stream.
        sender.send(Message::Signal).unwrap();
        daemon.join().unwrap().unwrap();
        assert!(!socket.exists());
        assert!(watch.next().is_none());
    }

    #[test]
    fn audio_failures_end_with_an_error() {
        for message in [
            Message::Audio(AudioEvent::Error("dropped".into())),
            Message::AudioClosed,
        ] {
            let (sender, queue) = mpsc::channel();
            sender.send(message).unwrap();
            let r = run(&mut fake_controller(), &queue, READY_DEADLINE, || Ok(()));
            assert!(r.is_err());
        }
    }

    #[test]
    fn canceller_death_ends_with_an_error() {
        let (sender, queue) = mpsc::channel();
        sender.send(Message::Audio(AudioEvent::Ready)).unwrap();
        let error = run(&mut fake_controller(), &queue, READY_DEADLINE, || {
            bail!("canceller died")
        })
        .unwrap_err();
        assert!(error.to_string().contains("canceller"));
    }

    #[test]
    fn audio_that_never_becomes_ready_is_an_error() {
        let (_sender, queue) = mpsc::channel();
        let deadline = Duration::from_millis(20);
        let error = run(&mut fake_controller(), &queue, deadline, || Ok(())).unwrap_err();
        assert!(error.to_string().contains("ready"));
    }
}
