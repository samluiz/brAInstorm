//! Command-line arguments and protocol lines.
use anyhow::{Context, Result, bail};
use brainstorm_core::{AiId, Language, Profile, TurnCommand};
use std::time::Duration;

pub const HELP: &str = "usage:
  brainstorm start [--mic NAME] [--speakers NAME] [--no-capture-apps] [--prefix P]
                 [--no-echo-cancel] [--threshold DBFS] [--hangover MS] [--language en|pt]
  brainstorm turn claude|gpt [--prefix P]
  brainstorm all|stop|status [--prefix P]
  brainstorm conversation [--prefix P]
  brainstorm language en|pt [--prefix P]
  brainstorm watch [--prefix P]
  brainstorm --version

conversation: everyone hears everyone and the floor moves by itself. It starts alone once
both apps are in voice mode and goes on until you step in: just talk. The language is
that of the announcements the AIs hear.

Echo cancellation (for using loudspeakers) is on by default.";

pub const DEFAULT_THRESHOLD: f32 = -45.0;
pub const DEFAULT_HANGOVER: Duration = Duration::from_millis(900);

/// Closed list of supported providers, in rotation order.
pub fn profiles() -> Vec<Profile> {
    let profile = |id: &str, name: &str, binaries: &[&str]| Profile {
        id: AiId(id.into()),
        name: name.into(),
        binaries: binaries.iter().map(|b| b.to_string()).collect(),
    };
    vec![
        profile("claude", "Claude", &["claude-desktop"]),
        // /usr/bin/chatgpt is a script that runs /usr/lib/chatgpt/ChatGPT.
        profile("gpt", "ChatGPT", &["ChatGPT", "chatgpt"]),
    ]
}

/// A client's request to the daemon; it is one line of text on the socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Command(TurnCommand),
    Language(Language),
    Status,
}

impl Request {
    pub fn to_line(&self) -> String {
        match self {
            Request::Status => "status".into(),
            Request::Language(Language::English) => "language en".into(),
            Request::Language(Language::Portuguese) => "language pt".into(),
            Request::Command(TurnCommand::GiveTurn(ai)) => format!("turn {}", ai.0),
            Request::Command(TurnCommand::All) => "all".into(),
            Request::Command(TurnCommand::Conversation) => "conversation".into(),
            Request::Command(TurnCommand::Stop) => "stop".into(),
        }
    }

    pub fn from_line(line: &str) -> Result<Self> {
        let words: Vec<&str> = line.split_whitespace().collect();
        let command = match words.as_slice() {
            ["status"] => return Ok(Request::Status),
            ["language", code] => return Ok(Request::Language(parse_language(code)?)),
            ["turn", ai] => TurnCommand::GiveTurn(known_ai(ai)?),
            ["all"] => TurnCommand::All,
            ["conversation"] => TurnCommand::Conversation,
            ["stop"] => TurnCommand::Stop,
            _ => bail!("unknown request"),
        };
        Ok(Request::Command(command))
    }
}

fn known_ai(name: &str) -> Result<AiId> {
    profiles()
        .into_iter()
        .map(|p| p.id)
        .find(|id| id.0 == name)
        .context("unknown AI (use claude or gpt)")
}

fn parse_language(code: &str) -> Result<Language> {
    match code {
        "en" => Ok(Language::English),
        "pt" => Ok(Language::Portuguese),
        _ => bail!("unknown language (use en or pt)"),
    }
}

#[derive(Debug, PartialEq)]
pub struct Options {
    pub prefix: String,
    pub mic: Option<String>,
    pub speakers: Option<String>,
    pub capture_apps: bool,
    pub echo_cancel: bool,
    pub threshold: f32,
    pub hangover: Duration,
    pub language: Language,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Help,
    Version,
    Start(Options),
    Watch { prefix: String },
    Send { prefix: String, request: Request },
}

pub fn parse(args: &[String]) -> Result<Action> {
    let mut options = Options {
        prefix: String::new(),
        mic: None,
        speakers: None,
        capture_apps: true,
        echo_cancel: true,
        threshold: DEFAULT_THRESHOLD,
        hangover: DEFAULT_HANGOVER,
        language: Language::default(),
    };
    let mut words: Vec<&str> = Vec::new();
    let mut start_only: Option<&str> = None;
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .filter(|v| !v.starts_with("--"))
                .with_context(|| format!("{arg} needs a value"))
        };
        if matches!(
            arg,
            "--mic"
                | "--speakers"
                | "--no-capture-apps"
                | "--no-echo-cancel"
                | "--threshold"
                | "--hangover"
                | "--language"
        ) {
            start_only = Some(arg);
        }
        match arg {
            "-h" | "--help" => return Ok(Action::Help),
            "-V" | "--version" => return Ok(Action::Version),
            "--prefix" => options.prefix = parse_prefix(value()?)?,
            "--mic" => options.mic = Some(value()?.into()),
            "--speakers" => options.speakers = Some(value()?.into()),
            "--no-capture-apps" => options.capture_apps = false,
            "--no-echo-cancel" => options.echo_cancel = false,
            "--threshold" => {
                options.threshold = value()?
                    .parse()
                    .ok()
                    .filter(|l: &f32| l.is_finite() && (-120.0..=0.0).contains(l))
                    .context("--threshold must be between -120 and 0 dBFS")?;
            }
            "--hangover" => {
                let ms = value()?
                    .parse()
                    .context("--hangover must be a number of milliseconds")?;
                options.hangover = Duration::from_millis(ms);
            }
            "--language" => options.language = parse_language(value()?)?,
            a if a.starts_with('-') => bail!("unknown option: {a}"),
            a => words.push(a),
        }
    }
    if words == ["start"] {
        return Ok(Action::Start(options));
    }
    if let Some(option) = start_only {
        bail!("{option} only applies to start");
    }
    if words.is_empty() {
        bail!("missing command\n{HELP}");
    }
    if words == ["watch"] {
        return Ok(Action::Watch {
            prefix: options.prefix,
        });
    }
    let request = Request::from_line(&words.join(" "))?;
    Ok(Action::Send {
        prefix: options.prefix,
        request,
    })
}

/// The prefix becomes part of node and file names: no path separators.
fn parse_prefix(text: &str) -> Result<String> {
    let valid = text.len() <= 32
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        bail!("invalid prefix: use up to 32 letters, digits, '-' or '_'");
    }
    Ok(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Action> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse(&args)
    }

    #[test]
    fn start_with_defaults_and_options() {
        let Action::Start(o) = read("start").unwrap() else {
            panic!()
        };
        assert!(
            o.capture_apps
                && o.echo_cancel
                && o.prefix.is_empty()
                && o.mic.is_none()
                && o.speakers.is_none()
        );
        assert_eq!(
            (o.threshold, o.hangover),
            (DEFAULT_THRESHOLD, DEFAULT_HANGOVER)
        );

        let line = "start --mic m --speakers s --no-capture-apps --no-echo-cancel --prefix test- \
                    --threshold -30 --hangover 500 --language pt";
        let Action::Start(o) = read(line).unwrap() else {
            panic!()
        };
        assert_eq!(
            o,
            Options {
                prefix: "test-".into(),
                mic: Some("m".into()),
                speakers: Some("s".into()),
                capture_apps: false,
                echo_cancel: false,
                threshold: -30.0,
                hangover: Duration::from_millis(500),
                language: Language::Portuguese,
            }
        );
    }

    #[test]
    fn client_commands() {
        let cases = [
            ("turn claude", "turn claude"),
            ("turn gpt", "turn gpt"),
            ("all", "all"),
            ("conversation", "conversation"),
            ("stop", "stop"),
            ("status", "status"),
            ("language pt", "language pt"),
        ];
        for (input, line) in cases {
            let Action::Send { request, .. } = read(input).unwrap() else {
                panic!()
            };
            assert_eq!(request.to_line(), line);
            assert_eq!(Request::from_line(line).unwrap(), request);
        }
        assert!(matches!(
            read("--prefix test- status").unwrap(),
            Action::Send { prefix, .. } if prefix == "test-"
        ));
    }

    #[test]
    fn version_and_watch() {
        assert_eq!(read("--version").unwrap(), Action::Version);
        let prefix = "test-".into();
        assert_eq!(
            read("watch --prefix test-").unwrap(),
            Action::Watch { prefix }
        );
    }

    #[test]
    fn invalid_arguments() {
        for line in [
            "",
            "fly",
            "turn",
            "turn gemini",
            "conversation 3",
            "watch now",
            "watch --limit 2",
            "conversation --limit 0",
            "conversation --limit x",
            "all --limit 2",
            "status --no-capture-apps",
            "status --no-echo-cancel",
            "start --mic",
            "start --mic --no-capture-apps",
            "start --threshold nan",
            "start --prefix ../x",
            "start --bogus",
            "language fr",
        ] {
            assert!(read(line).is_err(), "should fail: {line:?}");
        }
    }

    #[test]
    fn profiles_are_a_closed_list() {
        let p = profiles();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].binaries, ["claude-desktop"]);
        assert!(p[1].binaries.contains(&"ChatGPT".to_string()));
    }
}
