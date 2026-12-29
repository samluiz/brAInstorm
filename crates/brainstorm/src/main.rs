//! Voice brainstorm: decides who hears whom between the AI apps and the user.
mod cli;
mod controller;
mod daemon;
mod echo;
mod socket;
mod watch;

use std::io::{ErrorKind, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brainstorm: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect::<Result<_, _>>()
        .map_err(|_| anyhow::anyhow!("argument is not UTF-8 text"))?;
    match cli::parse(&args)? {
        cli::Action::Help => {
            println!("{}", cli::HELP);
            Ok(())
        }
        cli::Action::Version => {
            println!("brainstorm {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        cli::Action::Start(options) => daemon::start(options),
        cli::Action::Send { prefix, request } => {
            let reply = brainstorm_protocol::request(&prefix, &request.to_line())?;
            println!("{reply}");
            Ok(())
        }
        cli::Action::Watch { prefix } => print_snapshots(&prefix),
    }
}

/// One JSON line per snapshot, until the daemon goes away or the reader does.
fn print_snapshots(prefix: &str) -> anyhow::Result<()> {
    let mut output = std::io::stdout().lock();
    for snapshot in brainstorm_protocol::Watch::connect(prefix)? {
        let line = serde_json::to_string(&snapshot?)?;
        match writeln!(output, "{line}").and_then(|()| output.flush()) {
            Err(e) if e.kind() == ErrorKind::BrokenPipe => break,
            written => written?,
        }
    }
    Ok(())
}
