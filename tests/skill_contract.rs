//! Executable contracts for the files shipped with the Discuss skill.

use std::fs;
use std::path::{Component, Path};
#[cfg(unix)]
use std::process::Command;

fn skill_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/discuss")
}

#[test]
fn manifest_packages_the_skill_and_executable_helpers() {
    let dir = skill_dir();
    let manifest = fs::read_to_string(dir.join("manifest.txt")).unwrap();
    let entries: Vec<_> = manifest
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert_eq!(
        entries,
        ["SKILL.md", "poller.sh", "thread-action.py", "wait-event.sh"]
    );
    for entry in entries {
        let path = Path::new(entry);
        assert!(
            path.components()
                .all(|part| matches!(part, Component::Normal(_)))
        );
        assert!(dir.join(path).is_file(), "missing packaged file: {entry}");
    }
}

#[cfg(unix)]
#[test]
fn waiter_reports_complete_events_from_a_reported_state_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let events = dir.path().join("events.jsonl");
    fs::write(
        &events,
        "{\"kind\":\"session.started\"}\n{\"kind\":\"prompt.suggest_done\"}\n{\"kind\":\"pr.imported\"}\n",
    )
    .unwrap();
    let url = "http://127.0.0.1:49152/api/state";
    let result = Command::new("bash")
        .arg(skill_dir().join("wait-event.sh"))
        .args([events.to_str().unwrap(), "1", url])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "LINES=3\n{\"kind\":\"pr.imported\"}\n"
    );
}

#[cfg(unix)]
#[test]
fn shipped_waiter_regressions_run_in_cargo_test() {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/wait_event_test.py")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "waiter regressions failed:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(unix)]
#[test]
fn shipped_thread_action_regressions_run_in_cargo_test() {
    let result = Command::new("python3")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .arg("tests/thread_action_test.py")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "thread action regressions failed:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[cfg(unix)]
#[test]
fn poller_fetches_exact_reported_url_and_emits_thread_and_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let curl = bin.join("curl");
    // Mock only the remote process; run the actual shipped poller and jq logic.
    fs::write(
        &curl,
        "#!/bin/sh\n[ ! -s \"$CALLS\" ] || exit 1\nprintf '%s\\n' \"$*\" >> \"$CALLS\"\nwhile [ \"$1\" != '-o' ]; do shift; done\nprintf '%s' '{\"threads\":[{\"id\":\"thread-1\"}],\"replies\":{},\"takes\":{}}' > \"$2\"\nprintf '200'\n",
    )
    .unwrap();
    let sleep = bin.join("sleep");
    fs::write(&sleep, "#!/bin/sh\nexit 0\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [&curl, &sleep] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let calls = dir.path().join("calls");
    let url = "http://127.0.0.1:49152/api/state?session=reported";
    let result = Command::new("bash")
        .arg(skill_dir().join("poller.sh"))
        .args([url, "{}"])
        .env(
            "PATH",
            format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()),
        )
        .env("CALLS", &calls)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let events: Vec<serde_json::Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events[0],
        serde_json::json!({"event": "thread.created", "thread": {"id": "thread-1"}})
    );
    assert_eq!(
        events[1],
        serde_json::json!({"event": "snapshot", "baseline": {"thread-1": 0}})
    );
    assert_eq!(events.len(), 2);
    let call = fs::read_to_string(calls).unwrap();
    assert!(call.starts_with("-s -o /tmp/discuss-state."), "{call}");
    assert!(
        call.ends_with(&format!(" -w %{{http_code}} {url}\n")),
        "{call}"
    );
    assert_eq!(call.lines().count(), 1);
}
