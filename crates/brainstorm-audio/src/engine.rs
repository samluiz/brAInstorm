//! PipeWire thread: creates the nodes, reconciles the links and captures the streams.
//!
//! Callbacks only queue messages; all state is changed in a single place,
//! which avoids reentrant borrows.
use crate::graph::{Graph, Node, Port, link_allowed, name_from_json};
use crate::meter::LevelMeter;
use crate::mixer::Mixer;
use crate::relay::{Mixers, Relay};
use crate::{AudioEvent, Config, Direction, cues};
use anyhow::{Context, anyhow};
use brainstorm_core::{AiId, Language, Link, RoutingPlan, Source, Target};
use pipewire as pw;
use pw::metadata::{Metadata, MetadataListener};
use pw::properties::{PropertiesBox, properties};
use pw::proxy::{ProxyListener, ProxyT};
use pw::registry::GlobalObject;
use pw::types::ObjectType;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Wait for the ports of the nodes and devices (the echo canceller may be slow).
const READY_TIMEOUT: Duration = Duration::from_secs(10);

pub(crate) enum Command {
    Plan(RoutingPlan),
    Brief(AiId),
    Language(Language),
    Shutdown,
}

enum Msg {
    Command(Command),
    Global(GlobalObject<PropertiesBox>),
    Removed(u32),
    NodeInfo {
        id: u32,
        binary: Option<String>,
        pid: Option<u32>,
        captures_monitor: bool,
    },
    Client(u32, String),
    Meta {
        subject: u32,
        key: Option<String>,
        value: Option<String>,
    },
    NodeCreated {
        name: String,
        id: u32,
    },
    NodeFailed(String),
    LinkFailed(u64),
    LinkRemoved(u64),
    Synced(i32),
    ConnectionLost(String),
}

type Queue = Rc<RefCell<VecDeque<Msg>>>;

fn enqueue(queue: &Queue, msg: Msg) {
    queue.borrow_mut().push_back(msg);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Starting,
    Running,
    Releasing(i32),
    Removing(i32),
    Done,
}

/// One of our virtual nodes.
struct OwnNode {
    ai: AiId,
    is_output: bool,
    name: String,
    id: Option<u32>,
    // The listener comes before the proxy so it is dropped first.
    _listener: ProxyListener,
    proxy: pw::node::Node,
}

struct OwnLink {
    number: u64,
    _listener: ProxyListener,
    proxy: pw::link::Link,
}

/// Proxies bound to other parties' objects, kept to receive information from them.
enum Observed {
    Node {
        _listener: pw::node::NodeListener,
        _proxy: pw::node::Node,
    },
    Client {
        _listener: pw::client::ClientListener,
        _proxy: pw::client::Client,
    },
}

struct Engine {
    cfg: Config,
    core: pw::core::CoreRc,
    registry: pw::registry::RegistryRc,
    queue: Queue,
    events: Sender<AudioEvent>,
    startup: Option<Sender<Result<(), String>>>,
    phase: Phase,
    deadline: Instant,
    ready: bool,
    initial_sync: i32,

    graph: Graph,
    observed: BTreeMap<u32, Observed>,
    metadata: Option<(MetadataListener, Metadata)>,
    default_mic: Option<String>,
    default_speakers: Option<String>,
    /// Last valid real device (ignores a default that is one of our nodes).
    mic: Option<String>,
    speakers: Option<String>,

    nodes: Vec<OwnNode>,
    plan: RoutingPlan,
    links: BTreeMap<(u32, u32), OwnLink>,
    /// Pairs that failed; only retried when the ports or the plan change.
    failed: BTreeSet<(u32, u32)>,
    next_link: u64,
    meters: Vec<LevelMeter>,
    mic_meter: Option<(u32, LevelMeter)>,
    captured: BTreeMap<u32, (AiId, Direction)>,
    mixers: Mixers,
    relays: Vec<Relay>,
}

pub(crate) fn run(
    cfg: Config,
    commands: pw::channel::Receiver<Command>,
    events: Sender<AudioEvent>,
    startup: Sender<Result<(), String>>,
) {
    if let Err(error) = run_loop(cfg, commands, events.clone(), startup.clone()) {
        let text = format!("{error:#}");
        // If `start` has already returned, sending the result fails and the event applies.
        if startup.send(Err(text.clone())).is_err() {
            let _ = events.send(AudioEvent::Error(text));
        }
    }
}

fn run_loop(
    cfg: Config,
    commands: pw::channel::Receiver<Command>,
    events: Sender<AudioEvent>,
    startup: Sender<Result<(), String>>,
) -> anyhow::Result<()> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None).context("creating the PipeWire loop")?;
    let context = pw::context::ContextRc::new(&main_loop, None).context("creating the context")?;
    let core = context.connect_rc(None).context("connecting to PipeWire")?;
    let registry = core.get_registry_rc().context("getting the registry")?;
    let queue: Queue = Rc::default();

    let _core_listener = core
        .add_listener_local()
        .done({
            let queue = queue.clone();
            move |id, seq| {
                if id == pw::core::PW_ID_CORE {
                    enqueue(&queue, Msg::Synced(seq.seq()));
                }
            }
        })
        .error({
            let queue = queue.clone();
            move |id, _seq, res, text| {
                // Errors of individual objects arrive through the proxies; only the drop matters here.
                const EPIPE: i32 = 32;
                if id == pw::core::PW_ID_CORE && res == -EPIPE {
                    enqueue(&queue, Msg::ConnectionLost(text.to_string()));
                }
            }
        })
        .register();

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let queue = queue.clone();
            move |global| enqueue(&queue, Msg::Global(global.to_owned()))
        })
        .global_remove({
            let queue = queue.clone();
            move |id| enqueue(&queue, Msg::Removed(id))
        })
        .register();

    let initial_sync = core.sync(0).context("syncing")?.seq();
    let engine = Rc::new(RefCell::new(Engine {
        cfg,
        core: core.clone(),
        registry: registry.clone(),
        queue: queue.clone(),
        events,
        startup: Some(startup),
        phase: Phase::Starting,
        deadline: Instant::now() + Duration::from_secs(5),
        ready: false,
        initial_sync,
        graph: Graph::default(),
        observed: BTreeMap::new(),
        metadata: None,
        default_mic: None,
        default_speakers: None,
        mic: None,
        speakers: None,
        nodes: Vec::new(),
        plan: RoutingPlan::new(),
        links: BTreeMap::new(),
        failed: BTreeSet::new(),
        next_link: 0,
        meters: Vec::new(),
        mic_meter: None,
        captured: BTreeMap::new(),
        mixers: Mixers::default(),
        relays: Vec::new(),
    }));

    // Processes the whole queue and only then reconciles.
    let process = {
        let engine = engine.clone();
        let queue = queue.clone();
        let main_loop = main_loop.clone();
        Rc::new(move || {
            let mut engine = engine.borrow_mut();
            let mut handled = false;
            loop {
                let next = queue.borrow_mut().pop_front();
                let Some(msg) = next else { break };
                handled = true;
                engine.handle(msg);
            }
            if handled && engine.phase == Phase::Running {
                engine.reconcile();
            }
            if engine.phase == Phase::Done {
                main_loop.quit();
            }
        })
    };

    let _commands = commands.attach(main_loop.loop_(), {
        let queue = queue.clone();
        let process = process.clone();
        move |command| {
            enqueue(&queue, Msg::Command(command));
            process();
        }
    });

    let ticker = main_loop.loop_().add_timer({
        let engine = engine.clone();
        let ticks = Cell::new(0u32);
        move |_| {
            process();
            ticks.set(ticks.get().wrapping_add(1));
            engine.borrow_mut().tick(ticks.get());
        }
    });
    let period = Duration::from_millis(10);
    ticker
        .update_timer(Some(period), Some(period))
        .into_result()
        .context("arming the timer")?;

    main_loop.run();
    // Drop every proxy before disconnecting the core.
    engine.borrow_mut().release_all();
    Ok(())
}

/// Every voice in the room.
fn sources(cfg: &Config) -> impl Iterator<Item = Source> {
    let ais = cfg.profiles.iter().map(|p| Source::Ai(p.id.clone()));
    std::iter::once(Source::User).chain(ais)
}

impl Engine {
    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Command(Command::Plan(plan)) => {
                for (ai, mixer) in self.mixers.borrow_mut().iter_mut() {
                    mixer.set_open(|source| {
                        let link = Link {
                            from: source.clone(),
                            to: Target::Mic(ai.clone()),
                        };
                        link_allowed(&link) && plan.contains(&link)
                    });
                    mixer.set_audible(plan.contains(&Link {
                        from: Source::Ai(ai.clone()),
                        to: Target::Speakers,
                    }));
                }
                self.plan = plan;
                self.failed.clear();
            }
            Msg::Command(Command::Brief(ai)) => {
                let clip = cues::briefing(self.cfg.language, &ai);
                if let Some((_, mixer)) = self.mixers.borrow_mut().iter_mut().find(|m| m.0 == ai) {
                    mixer.brief(&clip);
                }
            }
            Msg::Command(Command::Language(language)) => {
                self.cfg.language = language;
                for (_, mixer) in self.mixers.borrow_mut().iter_mut() {
                    for source in sources(&self.cfg) {
                        mixer.set_cue(&source, cues::speaker(language, &source));
                    }
                }
            }
            Msg::Command(Command::Shutdown) => self.shutdown(),
            Msg::Global(global) => self.global(global),
            Msg::Removed(id) => self.removed(id),
            Msg::NodeInfo {
                id,
                binary,
                pid,
                captures_monitor,
            } => {
                if let Some(node) = self.graph.nodes.get_mut(&id) {
                    node.binary = binary.or(node.binary.take());
                    node.pid = pid.or(node.pid);
                    node.captures_monitor |= captures_monitor;
                }
            }
            Msg::Client(id, binary) => {
                self.graph.clients.insert(id, binary);
            }
            Msg::Meta {
                subject,
                key,
                value,
            } => {
                if subject != 0 {
                    return;
                }
                let name = value.as_deref().and_then(name_from_json);
                match key.as_deref() {
                    Some("default.audio.source") => self.default_mic = name,
                    Some("default.audio.sink") => self.default_speakers = name,
                    _ => {}
                }
            }
            Msg::NodeCreated { name, id } => {
                if let Some(node) = self.nodes.iter_mut().find(|n| n.name == name) {
                    node.id = Some(id);
                }
            }
            Msg::NodeFailed(text) => self.fail(text),
            Msg::LinkFailed(number) => {
                if let Some(pair) = self.take_link(number) {
                    self.failed.insert(pair);
                }
            }
            Msg::LinkRemoved(number) => {
                self.take_link(number);
            }
            Msg::Synced(seq) => self.synced(seq),
            Msg::ConnectionLost(text) => {
                self.fail(format!("connection to PipeWire lost: {text}"));
                self.phase = Phase::Done;
            }
        }
    }

    fn take_link(&mut self, number: u64) -> Option<(u32, u32)> {
        let pair = *self.links.iter().find(|(_, l)| l.number == number)?.0;
        self.links.remove(&pair);
        Some(pair)
    }

    fn synced(&mut self, seq: i32) {
        match self.phase {
            Phase::Starting if seq == self.initial_sync => match self.create_nodes() {
                Ok(()) => {
                    self.create_mixers();
                    self.phase = Phase::Running;
                    self.deadline = Instant::now() + READY_TIMEOUT;
                    if let Some(startup) = self.startup.take() {
                        let _ = startup.send(Ok(()));
                    }
                }
                Err(error) => self.fail(format!("{error:#}")),
            },
            Phase::Releasing(expected) if seq == expected => self.remove_all(),
            Phase::Removing(expected) if seq == expected => self.phase = Phase::Done,
            _ => {}
        }
    }

    fn own_names(&self) -> Vec<(AiId, bool, String)> {
        let prefix = &self.cfg.prefix;
        self.cfg
            .profiles
            .iter()
            .flat_map(|p| {
                [
                    (p.id.clone(), true, format!("{prefix}ai-{}-out", p.id.0)),
                    (p.id.clone(), false, format!("{prefix}mic-{}", p.id.0)),
                ]
            })
            .collect()
    }

    /// They exist before the first plan can arrive.
    fn create_mixers(&mut self) {
        let mixers = self.cfg.profiles.iter().map(|p| {
            let heard = sources(&self.cfg)
                .filter(|s| *s != Source::Ai(p.id.clone()))
                .map(|s| {
                    let cue = cues::speaker(self.cfg.language, &s);
                    (s, cue)
                })
                .collect();
            (p.id.clone(), Mixer::new(self.cfg.threshold, heard))
        });
        *self.mixers.borrow_mut() = mixers.collect();
    }

    fn create_relays(&mut self) -> anyhow::Result<()> {
        for source in sources(&self.cfg) {
            let name = self.listener_name(&source);
            let relay = Relay::listen(&self.core, &name, source, self.mixers.clone())?;
            self.relays.push(relay);
        }
        for profile in &self.cfg.profiles {
            let ai = profile.id.clone();
            let name = self.speaker_name(&ai);
            let relay = Relay::speak(&self.core, &name, ai, self.mixers.clone())?;
            self.relays.push(relay);
        }
        Ok(())
    }

    /// Relay stream that listens to a voice.
    fn listener_name(&self, source: &Source) -> String {
        let id = match source {
            Source::User => "user",
            Source::Ai(ai) => &ai.0,
        };
        format!("{}relay-from-{id}", self.cfg.prefix)
    }

    /// Relay stream that speaks into an AI's microphone.
    fn speaker_name(&self, ai: &AiId) -> String {
        format!("{}relay-to-{}", self.cfg.prefix, ai.0)
    }

    fn create_nodes(&mut self) -> anyhow::Result<()> {
        let names = self.own_names();
        if let Some((_, _, name)) = names
            .iter()
            .find(|(_, _, name)| self.graph.nodes.values().any(|n| &n.name == name))
        {
            return Err(anyhow!(
                "a node \"{name}\" already exists in PipeWire (is another brainstorm instance or the milestone1 script running?)"
            ));
        }
        for (ai, is_output, name) in names {
            let (class, position, label) = if is_output {
                ("Audio/Sink", "[ FL FR ]", "output")
            } else {
                ("Audio/Source/Virtual", "[ MONO ]", "microphone")
            };
            let description = format!("{}{} of {}", self.cfg.prefix, label, ai.0);
            let proxy = self
                .core
                .create_object::<pw::node::Node>(
                    "adapter",
                    &properties! {
                        "factory.name" => "support.null-audio-sink",
                        "node.name" => name.as_str(),
                        "node.description" => description,
                        "media.class" => class,
                        "audio.position" => position,
                        "priority.session" => "0",
                        "node.virtual" => "true",
                    },
                )
                .with_context(|| format!("creating node {name}"))?;
            let listener = proxy
                .upcast_ref()
                .add_listener_local()
                .bound({
                    let queue = self.queue.clone();
                    let name = name.clone();
                    move |id| {
                        let name = name.clone();
                        enqueue(&queue, Msg::NodeCreated { name, id });
                    }
                })
                .error({
                    let queue = self.queue.clone();
                    let name = name.clone();
                    move |_, _, text| {
                        enqueue(&queue, Msg::NodeFailed(format!("node {name}: {text}")));
                    }
                })
                .register();
            self.nodes.push(OwnNode {
                ai,
                is_output,
                name,
                id: None,
                _listener: listener,
                proxy,
            });
        }
        Ok(())
    }

    fn global(&mut self, global: GlobalObject<PropertiesBox>) {
        let Some(props) = global.props.as_ref() else {
            return;
        };
        let text = |key: &str| props.get(key).map(str::to_string);
        let number = |key: &str| props.get(key).and_then(|v| v.parse::<u32>().ok());
        match global.type_ {
            ObjectType::Node => {
                let class = text("media.class").unwrap_or_default();
                let is_stream = class.starts_with("Stream/");
                self.graph.nodes.insert(
                    global.id,
                    Node {
                        name: text("node.name").unwrap_or_default(),
                        serial: text("object.serial").unwrap_or_default(),
                        client: number("client.id"),
                        binary: text("application.process.binary"),
                        pid: number("application.process.id"),
                        captures_monitor: false,
                        class,
                    },
                );
                if is_stream && self.cfg.capture_streams {
                    self.observe_node(&global);
                }
            }
            ObjectType::Port => {
                let (Some(node), Some(direction)) =
                    (number("node.id"), props.get("port.direction"))
                else {
                    return;
                };
                self.graph.ports.insert(
                    global.id,
                    Port {
                        node,
                        input: direction == "in",
                        monitor: props.get("port.monitor") == Some("true"),
                        channel: text("audio.channel").unwrap_or_default(),
                        index: number("port.id").unwrap_or(0),
                    },
                );
                self.failed.clear();
            }
            ObjectType::Client if self.cfg.capture_streams => self.observe_client(&global),
            ObjectType::Metadata if props.get("metadata.name") == Some("default") => {
                let Ok(metadata) = self.registry.bind::<Metadata, _>(&global) else {
                    return;
                };
                let queue = self.queue.clone();
                let listener = metadata
                    .add_listener_local()
                    .property(move |subject, key, _, value| {
                        enqueue(
                            &queue,
                            Msg::Meta {
                                subject,
                                key: key.map(str::to_string),
                                value: value.map(str::to_string),
                            },
                        );
                        0
                    })
                    .register();
                self.metadata = Some((listener, metadata));
            }
            _ => {}
        }
    }

    fn observe_node(&mut self, global: &GlobalObject<PropertiesBox>) {
        let Ok(proxy) = self.registry.bind::<pw::node::Node, _>(global) else {
            return;
        };
        let queue = self.queue.clone();
        let id = global.id;
        let listener = proxy
            .add_listener_local()
            .info(move |info| {
                let Some(props) = info.props() else { return };
                enqueue(
                    &queue,
                    Msg::NodeInfo {
                        id,
                        binary: props.get("application.process.binary").map(str::to_string),
                        pid: props
                            .get("application.process.id")
                            .and_then(|v| v.parse().ok()),
                        captures_monitor: props.get("stream.capture.sink") == Some("true"),
                    },
                );
            })
            .register();
        self.observed.insert(
            id,
            Observed::Node {
                _listener: listener,
                _proxy: proxy,
            },
        );
    }

    fn observe_client(&mut self, global: &GlobalObject<PropertiesBox>) {
        let Ok(proxy) = self.registry.bind::<pw::client::Client, _>(global) else {
            return;
        };
        let queue = self.queue.clone();
        let id = global.id;
        let listener = proxy
            .add_listener_local()
            .info(move |info| {
                if let Some(binary) = info
                    .props()
                    .and_then(|p| p.get("application.process.binary"))
                {
                    enqueue(&queue, Msg::Client(id, binary.to_string()));
                }
            })
            .register();
        self.observed.insert(
            id,
            Observed::Client {
                _listener: listener,
                _proxy: proxy,
            },
        );
    }

    fn removed(&mut self, id: u32) {
        self.observed.remove(&id);
        self.graph.clients.remove(&id);
        if self.graph.ports.remove(&id).is_some() {
            // The server has already destroyed this port's links: just drop the proxies.
            self.links.retain(|(s, e), _| *s != id && *e != id);
            self.failed.clear();
        }
        if self.graph.nodes.remove(&id).is_some() {
            if let Some((ai, direction)) = self.captured.remove(&id) {
                let _ = self.events.send(AudioEvent::StreamGone {
                    ai,
                    direction,
                    node_id: id,
                });
            }
            if self.phase == Phase::Running
                && let Some(node) = self.nodes.iter().find(|n| n.id == Some(id))
            {
                let text = format!("node {} was removed externally", node.name);
                self.fail(text);
            }
        }
    }

    /// Fatal error: notifies whoever is waiting and starts tearing down.
    fn fail(&mut self, text: String) {
        if !matches!(self.phase, Phase::Starting | Phase::Running) {
            return;
        }
        match self.startup.take() {
            Some(startup) => {
                let _ = startup.send(Err(text));
            }
            None => {
                let _ = self.events.send(AudioEvent::Error(text));
            }
        }
        self.shutdown();
    }

    /// First step: returns the captured streams to the default.
    fn shutdown(&mut self) {
        if !matches!(self.phase, Phase::Starting | Phase::Running) {
            return;
        }
        if let Some((_, metadata)) = &self.metadata {
            for &id in self.captured.keys() {
                metadata.set_property(id, "target.object", None, None);
            }
        }
        self.captured.clear();
        self.deadline = Instant::now() + Duration::from_secs(2);
        match self.core.sync(0) {
            Ok(seq) => self.phase = Phase::Releasing(seq.seq()),
            Err(_) => self.phase = Phase::Done,
        }
    }

    /// Second step: removes meters, links and nodes.
    fn remove_all(&mut self) {
        self.meters.clear();
        self.mic_meter = None;
        self.relays.clear();
        for link in std::mem::take(&mut self.links).into_values() {
            drop(link._listener);
            let _ = self.core.destroy_object(link.proxy);
        }
        for node in std::mem::take(&mut self.nodes) {
            drop(node._listener);
            let _ = self.core.destroy_object(node.proxy);
        }
        self.deadline = Instant::now() + Duration::from_secs(1);
        match self.core.sync(0) {
            Ok(seq) => self.phase = Phase::Removing(seq.seq()),
            Err(_) => self.phase = Phase::Done,
        }
    }

    fn release_all(&mut self) {
        self.meters.clear();
        self.mic_meter = None;
        self.relays.clear();
        self.links.clear();
        self.nodes.clear();
        self.observed.clear();
        self.metadata = None;
    }

    /// Called every 10 ms: deadlines and silence for stopped meters.
    fn tick(&mut self, tick: u32) {
        let expired = Instant::now() > self.deadline;
        match self.phase {
            Phase::Running if !self.ready && expired => {
                let text = format!(
                    "the ports did not show up in time (microphone: {:?}, speakers: {:?})",
                    self.mic, self.speakers
                );
                self.fail(text);
            }
            Phase::Starting if expired => self.fail("PipeWire did not respond".into()),
            Phase::Releasing(_) if expired => self.remove_all(),
            Phase::Removing(_) if expired => self.phase = Phase::Done,
            Phase::Running if tick.is_multiple_of(2) => {
                let mic = self.mic_meter.iter().map(|(_, m)| m);
                for meter in self.meters.iter().chain(mic) {
                    meter.fill_silence(&self.events);
                }
            }
            _ => {}
        }
    }

    fn node_by_name(&self, name: &str) -> Option<u32> {
        self.graph
            .nodes
            .iter()
            .find(|(_, n)| n.name == name)
            .map(|(id, _)| *id)
    }

    fn own_node(&self, ai: &AiId, is_output: bool) -> Option<u32> {
        self.nodes
            .iter()
            .find(|n| &n.ai == ai && n.is_output == is_output)?
            .id
    }

    fn update_devices(&mut self) {
        let own = self.own_names();
        let valid = |name: &String| !own.iter().any(|(_, _, n)| n == name);
        // One of our nodes as the "real" device would create feedback: keep the previous one.
        // A pinned name is never swapped for the default, even if it does not exist yet.
        if let Some(name) = self.cfg.mic.clone().or_else(|| self.default_mic.clone())
            && valid(&name)
        {
            self.mic = Some(name);
        }
        if let Some(name) = self
            .cfg
            .speakers
            .clone()
            .or_else(|| self.default_speakers.clone())
            && valid(&name)
        {
            self.speakers = Some(name);
        }
    }

    fn reconcile(&mut self) {
        self.update_devices();
        let mic = self.mic.as_deref().and_then(|n| self.node_by_name(n));
        let speakers = self.speakers.as_deref().and_then(|n| self.node_by_name(n));
        if !self.ready {
            let complete = self.nodes.iter().all(|n| {
                let minimum = if n.is_output { 2 } else { 1 };
                n.id.is_some_and(|id| {
                    self.graph.ports_of(id, true).len() >= minimum
                        && self.graph.ports_of(id, false).len() >= minimum
                })
            });
            let real = mic.is_some_and(|id| !self.graph.ports_of(id, false).is_empty())
                && speakers.is_some_and(|id| !self.graph.ports_of(id, true).is_empty());
            if complete && real {
                self.ready = true;
                if let Err(error) = self.create_meters().and_then(|()| self.create_relays()) {
                    self.fail(format!("{error:#}"));
                    return;
                }
                let _ = self.events.send(AudioEvent::Ready);
            }
        }
        if self.ready {
            self.update_mic_meter(mic);
        }
        self.apply_links(mic, speakers);
        if self.ready {
            self.capture();
        }
    }

    fn create_meters(&mut self) -> anyhow::Result<()> {
        for node in self.nodes.iter().filter(|n| n.is_output) {
            self.meters.push(LevelMeter::new(
                &self.core,
                &format!("{}meter-ai-{}", self.cfg.prefix, node.ai.0),
                &node.name,
                true,
                Source::Ai(node.ai.clone()),
                self.events.clone(),
            )?);
        }
        Ok(())
    }

    /// Recreates the microphone meter when the device changes.
    fn update_mic_meter(&mut self, mic: Option<u32>) {
        let mic = mic.filter(|&id| !self.graph.ports_of(id, false).is_empty());
        if self.mic_meter.as_ref().map(|(id, _)| *id) == mic {
            return;
        }
        self.mic_meter = None;
        let (Some(id), Some(name)) = (mic, self.mic.clone()) else {
            return;
        };
        match LevelMeter::new(
            &self.core,
            &format!("{}meter-mic", self.cfg.prefix),
            &name,
            false,
            Source::User,
            self.events.clone(),
        ) {
            Ok(meter) => self.mic_meter = Some((id, meter)),
            Err(error) => self.fail(format!("{error:#}")),
        }
    }

    fn desired_pairs(&self, mic: Option<u32>, speakers: Option<u32>) -> BTreeSet<(u32, u32)> {
        let mut pairs = BTreeSet::new();
        let mut join = |output: Option<u32>, input: Option<u32>| {
            if let (Some(output), Some(input)) = (
                output.and_then(|n| self.graph.main_port(n, false)),
                input.and_then(|n| self.graph.main_port(n, true)),
            ) {
                pairs.insert((output, input));
            }
        };
        // The mixers decide which voice goes on, so the AIs stay linked: the first words
        // of a reply are not lost. The real microphone is only open while someone hears it.
        for profile in &self.cfg.profiles {
            let ai = &profile.id;
            let listener = self.listener_name(&Source::Ai(ai.clone()));
            join(self.own_node(ai, true), self.node_by_name(&listener));
            join(
                self.node_by_name(&self.speaker_name(ai)),
                self.own_node(ai, false),
            );
        }
        if self
            .plan
            .iter()
            .any(|l| l.from == Source::User && link_allowed(l))
        {
            join(mic, self.node_by_name(&self.listener_name(&Source::User)));
        }
        for link in self.plan.iter().filter(|l| link_allowed(l)) {
            if let (Source::Ai(ai), Target::Speakers) = (&link.from, &link.to)
                && let (Some(source), Some(speakers)) = (self.own_node(ai, true), speakers)
            {
                pairs.extend(self.graph.speaker_pairs(source, speakers));
            }
        }
        pairs
    }

    fn apply_links(&mut self, mic: Option<u32>, speakers: Option<u32>) {
        let desired = self.desired_pairs(mic, speakers);
        let stale: Vec<_> = self
            .links
            .keys()
            .filter(|pair| !desired.contains(pair))
            .copied()
            .collect();
        for pair in stale {
            if let Some(link) = self.links.remove(&pair) {
                drop(link._listener);
                let _ = self.core.destroy_object(link.proxy);
            }
        }
        for pair in desired {
            if self.links.contains_key(&pair) || self.failed.contains(&pair) {
                continue;
            }
            match self.create_link(pair) {
                Ok(link) => {
                    self.links.insert(pair, link);
                }
                Err(_) => {
                    self.failed.insert(pair);
                }
            }
        }
    }

    fn create_link(&mut self, (output, input): (u32, u32)) -> anyhow::Result<OwnLink> {
        let node = |port: u32| {
            self.graph
                .ports
                .get(&port)
                .map(|p| p.node.to_string())
                .context("port is gone")
        };
        let proxy = self.core.create_object::<pw::link::Link>(
            "link-factory",
            &properties! {
                "link.output.node" => node(output)?,
                "link.output.port" => output.to_string(),
                "link.input.node" => node(input)?,
                "link.input.port" => input.to_string(),
            },
        )?;
        self.next_link += 1;
        let number = self.next_link;
        let listener = proxy
            .upcast_ref()
            .add_listener_local()
            .error({
                let queue = self.queue.clone();
                move |_, _, _| enqueue(&queue, Msg::LinkFailed(number))
            })
            .removed({
                let queue = self.queue.clone();
                move || enqueue(&queue, Msg::LinkRemoved(number))
            })
            .register();
        Ok(OwnLink {
            number,
            _listener: listener,
            proxy,
        })
    }

    /// Points the recognized apps' streams at our nodes.
    fn capture(&mut self) {
        if !self.cfg.capture_streams {
            return;
        }
        let Some((_, metadata)) = &self.metadata else {
            return;
        };
        let own_pid = std::process::id();
        // Our meters, relays and the echo canceller's streams are never apps.
        let internal = [
            format!("{}meter-", self.cfg.prefix),
            format!("{}relay-", self.cfg.prefix),
            format!("{}echo-", self.cfg.prefix),
        ];
        for (&id, node) in &self.graph.nodes {
            let direction = match node.class.as_str() {
                "Stream/Output/Audio" => Direction::Output,
                "Stream/Input/Audio" => Direction::Microphone,
                _ => continue,
            };
            if self.captured.contains_key(&id)
                || node.captures_monitor
                || node.pid == Some(own_pid)
                || internal.iter().any(|p| node.name.starts_with(p))
            {
                continue;
            }
            let Some(profile) = self.graph.stream_profile(node, &self.cfg.profiles) else {
                continue;
            };
            let target = self
                .own_node(&profile.id, direction == Direction::Output)
                .and_then(|n| self.graph.nodes.get(&n));
            let Some(target) = target.filter(|a| !a.serial.is_empty()) else {
                continue;
            };
            metadata.set_property(id, "target.object", Some("Spa:Id"), Some(&target.serial));
            self.captured.insert(id, (profile.id.clone(), direction));
            let _ = self.events.send(AudioEvent::StreamCaptured {
                ai: profile.id.clone(),
                direction,
                node_id: id,
            });
        }
    }
}
