//! The supervisor passes on one SIGTERM, however many it receives, and ends like its child.
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

fn supervise(script: &str) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_brainstorm-ui"))
        .args(["--supervise", "/bin/sh", "-c", script])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn one_sigterm_reaches_the_child() {
    let mut supervisor = supervise(
        "trap 'echo term' TERM; echo up; i=0; while [ $i -lt 20 ]; do sleep 0.05; i=$((i+1)); done; exit 7",
    );
    let mut output = BufReader::new(supervisor.stdout.take().unwrap());
    let mut first = String::new();
    output.read_line(&mut first).unwrap();
    assert_eq!(first, "up\n");
    for _ in 0..5 {
        // SAFETY: our own child, not yet reaped.
        unsafe { libc::kill(supervisor.id() as libc::pid_t, libc::SIGTERM) };
        sleep(Duration::from_millis(60));
    }
    let mut rest = String::new();
    output.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "term\n");
    assert_eq!(supervisor.wait().unwrap().code(), Some(7));
}

#[test]
fn a_child_killed_by_a_signal_is_reported_as_such() {
    use std::os::unix::process::ExitStatusExt;
    let status = supervise("kill -9 $$").wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
}
