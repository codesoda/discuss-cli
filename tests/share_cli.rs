//! Which sessions the CLI agrees to share, and what it does when it cannot.

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, TcpListener};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::Value;
use tempfile::{TempDir, tempdir};

#[cfg(unix)]
#[path = "support/pr.rs"]
mod pr;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);

struct Workspace {
    dir: TempDir,
    /// A relay URL nothing listens on, so a run that tries to share fails.
    dead_relay: String,
}

impl Workspace {
    fn new() -> Self {
        let dir = tempdir().expect("tempdir");
        fs::create_dir(dir.path().join("home")).expect("home dir");
        fs::write(dir.path().join("review.md"), "# Review\n").expect("markdown");
        fs::write(
            dir.path().join("prototype.html"),
            "<!doctype html><title>Prototype</title><p>Hello</p>",
        )
        .expect("html");
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        Self {
            dir,
            dead_relay: format!("http://localhost:{port}"),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn command(&self) -> Command {
        let home = self.path().join("home");
        let mut command = Command::new(env!("CARGO_BIN_EXE_discuss"));
        command
            .current_dir(self.path())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("DISCUSS_RELAY_URL", &self.dead_relay)
            .env_remove("DISCUSS_SHARE")
            .env_remove("DISCUSS_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Waits for `session.started`, stops the process, and returns the event and
/// everything written to stderr.
fn started_then_stopped(mut child: Child) -> (Value, String) {
    let stdout = child.stdout.take().expect("stdout");
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = match rx.recv_timeout(STARTUP_TIMEOUT) {
        Ok(line) => line,
        Err(_) => {
            let _ = child.kill();
            let mut stderr = String::new();
            let _ = child
                .stderr
                .take()
                .expect("stderr")
                .read_to_string(&mut stderr);
            panic!("no session.started; stderr: {stderr}");
        }
    };
    let _ = child.kill();
    let output = child.wait_with_output().expect("collect output");
    let event: Value = serde_json::from_str(&line)
        .unwrap_or_else(|error| panic!("stdout line is not JSON ({error}): {line:?}"));
    (event, stderr_of(&output))
}

#[test]
fn share_flag_refuses_session_kinds_that_cannot_be_shared() {
    let workspace = Workspace::new();
    let cases: [(&[&str], &str); 3] = [
        (&["--share", "prototype.html"], "an HTML prototype review"),
        (
            &["--share", "https://example.com/"],
            "a live website review",
        ),
        (&["--share", "demo"], "the demo"),
    ];
    for (args, what) in cases {
        let output = workspace
            .command()
            .arg("--no-open")
            .args(args)
            .output()
            .expect("run discuss");
        let stderr = stderr_of(&output);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {stderr}");
        assert!(
            stderr.contains(&format!("--share cannot be used with {what}")),
            "{args:?}: {stderr}"
        );
        assert!(output.stdout.is_empty(), "{args:?}: nothing is announced");
    }
}

#[test]
fn a_mixed_review_with_an_html_file_is_refused_too() {
    let workspace = Workspace::new();
    let output = workspace
        .command()
        .args(["--no-open", "--share", "review.md", "prototype.html"])
        .output()
        .expect("run discuss");
    assert_eq!(output.status.code(), Some(2), "{}", stderr_of(&output));
    assert!(stderr_of(&output).contains("--share cannot be used with an HTML prototype review"));
}

#[test]
fn sharing_from_the_environment_falls_back_to_a_local_review() {
    let workspace = Workspace::new();
    let child = workspace
        .command()
        .args(["--no-open", "--no-save", "prototype.html"])
        .env("DISCUSS_SHARE", "true")
        .spawn()
        .expect("spawn discuss");
    let (event, stderr) = started_then_stopped(child);

    assert_eq!(event["kind"], "session.started");
    assert!(event["payload"].get("publicUrl").is_none(), "{event}");
    assert!(
        stderr.contains(
            "warning: sharing is on (DISCUSS_SHARE) but an HTML prototype review cannot be shared"
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("shared review:"), "{stderr}");
}

#[test]
fn sharing_from_a_project_config_falls_back_to_a_local_review() {
    let workspace = Workspace::new();
    fs::write(
        workspace.path().join("discuss.config.toml"),
        "share = true\n",
    )
    .expect("config");
    let child = workspace
        .command()
        .args(["--no-open", "--no-save", "prototype.html"])
        .spawn()
        .expect("spawn discuss");
    let (event, stderr) = started_then_stopped(child);

    assert!(event["payload"].get("publicUrl").is_none(), "{event}");
    assert!(
        stderr.contains("warning: sharing is on (share = true in ./discuss.config.toml)"),
        "{stderr}"
    );
}

#[test]
fn an_unreachable_relay_fails_the_run_before_anything_is_announced() {
    let workspace = Workspace::new();
    for (args, env_share) in [
        (vec!["--no-open", "--share", "review.md"], None),
        (vec!["--no-open", "review.md"], Some("true")),
        #[cfg(unix)]
        (vec!["--no-open", "pr", pr::PR_URL, "--share"], None),
    ] {
        let mut command = workspace.command();
        #[cfg(unix)]
        if args.contains(&"pr") {
            pr::configure_pr(&mut command, workspace.path());
        }
        command.args(&args);
        if let Some(value) = env_share {
            command.env("DISCUSS_SHARE", value);
        }
        let output = command.output().expect("run discuss");
        let stderr = stderr_of(&output);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {stderr}");
        assert!(stderr.contains("could not share this session"), "{stderr}");
        assert!(stderr.contains("could not be reached"), "{stderr}");
        assert!(output.stdout.is_empty(), "no session.started: {args:?}");
        assert!(!stderr.contains("review UI/API:"), "{stderr}");
        assert!(!stderr.contains("shared review:"), "{stderr}");
    }
}

#[test]
fn no_share_keeps_the_review_local_whatever_the_config_says() {
    let workspace = Workspace::new();
    fs::write(
        workspace.path().join("discuss.config.toml"),
        "share = true\n",
    )
    .expect("config");
    let child = workspace
        .command()
        .args(["--no-open", "--no-save", "--no-share", "review.md"])
        .env("DISCUSS_SHARE", "true")
        .spawn()
        .expect("spawn discuss");
    let (event, stderr) = started_then_stopped(child);

    assert_eq!(event["kind"], "session.started");
    assert!(event["payload"].get("publicUrl").is_none(), "{event}");
    assert!(!stderr.contains("shared review:"), "{stderr}");
    assert!(!stderr.contains("warning: sharing"), "{stderr}");
}

#[test]
fn a_relay_url_must_be_https_unless_it_is_on_this_machine() {
    let workspace = Workspace::new();
    for relay_url in [
        "http://relay.example",
        "ftp://dis.run",
        "https://dis.run/path",
        "nonsense",
    ] {
        let output = workspace
            .command()
            .args(["--no-open", "--share", "review.md"])
            .env("DISCUSS_RELAY_URL", relay_url)
            .output()
            .expect("run discuss");
        let stderr = stderr_of(&output);
        assert_eq!(output.status.code(), Some(2), "{relay_url}: {stderr}");
        assert!(
            stderr.contains("invalid relay_url"),
            "{relay_url}: {stderr}"
        );
    }
}
