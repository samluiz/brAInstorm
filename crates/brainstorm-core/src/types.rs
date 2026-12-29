use std::collections::BTreeSet;

/// Short identifier of an AI, used in node names ("claude", "gpt").
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AiId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    User,
    Ai(AiId),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    /// Virtual microphone of an AI.
    Mic(AiId),
    /// The user's speakers.
    Speakers,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Link {
    pub from: Source,
    pub to: Target,
}

/// Complete set of desired links. Whatever is not here must be removed.
pub type RoutingPlan = BTreeSet<Link>;

/// A supported provider and how to recognize its streams in PipeWire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: AiId,
    pub name: String,
    /// Accepted values of application.process.binary.
    pub binaries: Vec<String>,
}

/// Language of what the engine says into the AIs' microphones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Portuguese,
}
