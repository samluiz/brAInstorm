//! Model of what the PipeWire registry shows, and computation of each link's ports.
use brainstorm_core::{Link, Profile, Source, Target};
use std::collections::BTreeMap;

/// Binary of PipeWire's own modules (echo canceller, loopback…).
const PIPEWIRE_BINARY: &str = "pipewire";

#[derive(Clone, Debug, Default)]
pub(crate) struct Node {
    pub name: String,
    pub class: String,
    pub serial: String,
    pub client: Option<u32>,
    pub binary: Option<String>,
    pub pid: Option<u32>,
    pub captures_monitor: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Port {
    pub node: u32,
    pub input: bool,
    pub monitor: bool,
    pub channel: String,
    pub index: u32,
}

#[derive(Default)]
pub(crate) struct Graph {
    pub nodes: BTreeMap<u32, Node>,
    pub ports: BTreeMap<u32, Port>,
    /// Binary of each client (for streams that do not carry it on the node itself).
    pub clients: BTreeMap<u32, String>,
}

impl Graph {
    pub fn ports_of(&self, node: u32, input: bool) -> Vec<(u32, &Port)> {
        let mut ports: Vec<_> = self
            .ports
            .iter()
            .filter(|(_, p)| p.node == node && p.input == input)
            .map(|(id, p)| (*id, p))
            .collect();
        ports.sort_by_key(|(_, p)| p.index);
        ports
    }

    /// Port used when only one channel matters: MONO or FL; otherwise, the first.
    pub fn main_port(&self, node: u32, input: bool) -> Option<u32> {
        let ports = self.ports_of(node, input);
        ports
            .iter()
            .find(|(_, p)| p.channel == "MONO" || p.channel == "FL")
            .or(ports.first())
            .map(|(id, _)| *id)
    }

    /// (output, input) pairs from an AI's stereo monitor to the speakers.
    pub fn speaker_pairs(&self, out: u32, speakers: u32) -> Vec<(u32, u32)> {
        let target = self.ports_of(speakers, true);
        if target.len() == 1 {
            // Mono speakers get FL only: summing both channels would add +6 dB.
            return self
                .main_port(out, false)
                .map(|source| (source, target[0].0))
                .into_iter()
                .collect();
        }
        self.ports_of(out, false)
            .into_iter()
            .filter(|(_, p)| p.monitor)
            .enumerate()
            .filter_map(|(i, (source, p))| {
                target
                    .iter()
                    .find(|(_, d)| d.channel == p.channel)
                    // Devices with their own channel names (AUX0, AUX1…): by order.
                    .or_else(|| target.get(i))
                    .map(|(d, _)| (source, *d))
            })
            .collect()
    }

    /// Profile an app stream belongs to, by the node's or the client's binary.
    pub fn stream_profile<'a>(&self, node: &Node, profiles: &'a [Profile]) -> Option<&'a Profile> {
        let binary = node
            .binary
            .as_ref()
            .or_else(|| self.clients.get(&node.client?))?;
        if binary == PIPEWIRE_BINARY {
            return None;
        }
        profiles.iter().find(|p| p.binaries.contains(binary))
    }
}

/// X→mic-X is never allowed; user→speakers does not exist in the contract.
pub(crate) fn link_allowed(link: &Link) -> bool {
    match (&link.from, &link.to) {
        (Source::Ai(x), Target::Mic(y)) => x != y,
        (Source::User, Target::Speakers) => false,
        _ => true,
    }
}

/// Extracts the name from a metadata value such as `{"name":"alsa_output…"}`.
pub(crate) fn name_from_json(value: &str) -> Option<String> {
    let rest = value.split_once("\"name\"")?.1;
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    Some(rest.split_once('"')?.0.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use brainstorm_core::AiId;

    fn profile(binary: &str) -> [Profile; 1] {
        [Profile {
            id: AiId("a".into()),
            name: "A".into(),
            binaries: vec![binary.into()],
        }]
    }

    #[test]
    fn rejects_loop_back_to_itself() {
        let ai = |s: &str| AiId(s.into());
        let link = |x: &str, y: &str| Link {
            from: Source::Ai(ai(x)),
            to: Target::Mic(ai(y)),
        };
        assert!(!link_allowed(&link("a", "a")));
        assert!(link_allowed(&link("a", "b")));
    }

    #[test]
    fn reads_name_from_json() {
        assert_eq!(
            name_from_json(r#"{ "name": "x.y" }"#).as_deref(),
            Some("x.y")
        );
        assert_eq!(name_from_json("{}"), None);
    }

    #[test]
    fn mono_speakers_get_fl_only() {
        let mut g = Graph::default();
        let port = |node, input, channel: &str, index| Port {
            node,
            input,
            monitor: !input,
            channel: channel.into(),
            index,
        };
        g.ports.insert(10, port(1, false, "FL", 0));
        g.ports.insert(11, port(1, false, "FR", 1));
        g.ports.insert(20, port(2, true, "MONO", 0));
        assert_eq!(g.speaker_pairs(1, 2), vec![(10, 20)]);
        g.ports.insert(20, port(2, true, "FL", 0));
        g.ports.insert(21, port(2, true, "FR", 1));
        assert_eq!(g.speaker_pairs(1, 2), vec![(10, 20), (11, 21)]);
    }

    #[test]
    fn binary_may_come_from_client() {
        let mut g = Graph::default();
        g.clients.insert(7, "app".into());
        let profiles = profile("app");
        let mut node = Node {
            client: Some(7),
            ..Node::default()
        };
        assert!(g.stream_profile(&node, &profiles).is_some());
        node.binary = Some("other".into());
        assert!(g.stream_profile(&node, &profiles).is_none());
    }

    #[test]
    fn pipewire_streams_are_never_app_streams() {
        let node = Node {
            binary: Some("pipewire".into()),
            ..Node::default()
        };
        assert!(
            Graph::default()
                .stream_profile(&node, &profile("pipewire"))
                .is_none()
        );
    }
}
