use std::fs;
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use discuss::state::{File, FileId, FileKind, Source, State};
use discuss::{AppState, BroadcastEvent, EventBus, EventEmitter, serve_listener};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::time::{Duration, sleep};

#[derive(Clone)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Session {
    url: String,
    client: reqwest::Client,
    bus: Arc<EventBus>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stop: Option<oneshot::Sender<()>>,
    server: tokio::task::JoinHandle<discuss::Result<()>>,
}
impl Session {
    async fn start(path: &Path, hold: bool) -> Self {
        let stdout = Arc::new(Mutex::new(Vec::new()));
        let bus = Arc::new(EventBus::new(128));
        let app = AppState::new(
            State::new_shared(),
            bus.clone(),
            Arc::new(EventEmitter::boxed(Sink(stdout.clone()))),
        )
        .with_source(Source {
            files: vec![File {
                id: FileId("f-1".into()),
                path: path.display().to_string(),
                kind: FileKind::Html,
                content: "<html><body>Old</body></html>".into(),
            }],
        })
        .with_hold_agent_edits(hold)
        .with_no_save(true);
        Self::launch(app, bus, stdout).await
    }
    /// Launch an app built by `observed`, watching the same bus and stdout the
    /// app writes to, so "no SSE / no stdout" checks can actually fail.
    async fn launch_observed((app, stdout): (AppState, Arc<Mutex<Vec<u8>>>)) -> Self {
        let bus = app.bus.clone();
        Self::launch(app, bus, stdout).await
    }
    async fn launch(app: AppState, bus: Arc<EventBus>, stdout: Arc<Mutex<Vec<u8>>>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, done) = oneshot::channel();
        // Retain the bound port so a parallel fixture cannot answer these requests.
        let server = tokio::spawn(serve_listener(listener, app, async move {
            let _ = done.await;
        }));
        let client = reqwest::Client::new();
        for _ in 0..100 {
            if client
                .get(format!("http://{addr}/api/state"))
                .send()
                .await
                .is_ok()
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
        Self {
            url: format!("http://{addr}"),
            client,
            bus,
            stdout,
            stop: Some(stop),
            server,
        }
    }
    async fn post(&self, route: &str, body: Value) -> reqwest::Response {
        self.client
            .post(format!("{}{route}", self.url))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap()
    }
    async fn state(&self) -> Value {
        self.client
            .get(format!("{}/api/state", self.url))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap()
    }
    fn events(&self) -> Vec<Value> {
        String::from_utf8(self.stdout.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        self.server.await.unwrap().unwrap();
    }
}
/// Build an app whose SSE bus and stdout are captured by the test, with
/// history archives disabled.
fn observed(build: impl FnOnce(AppState) -> AppState) -> (AppState, Arc<Mutex<Vec<u8>>>) {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(128)),
        Arc::new(EventEmitter::boxed(Sink(stdout.clone()))),
    )
    .with_no_save(true);
    (build(app), stdout)
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.html");
    fs::write(&path, "<html><body>Old</body></html>").unwrap();
    (dir, path)
}
fn thread(file: &str, version: u64) -> Value {
    json!({"fileId":file,"sourceVersion":version,"snippet":"A","text":"note","elementAnchor":{"selector":"#a","tag":"button","outerHtml":"<button id='a'>A</button>"}})
}

async fn assert_rejected_without_effects(
    s: &Session,
    route: &str,
    body: Value,
    status: u16,
    code: &str,
) {
    let before = s.state().await;
    let events = s.events();
    let mut rx = s.bus.subscribe();
    let response = s.post(route, body).await;
    assert_eq!(response.status().as_u16(), status, "{route}");
    let error: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(error["error"]["code"], code, "{route}: {error}");
    let after = s.state().await;
    assert_eq!(after["files"], before["files"], "{route} changed files");
    assert_eq!(
        after["fileSourceVersions"], before["fileSourceVersions"],
        "{route} changed file versions"
    );
    assert!(rx.try_recv().is_err(), "{route} emitted SSE");
    assert_eq!(s.events(), events, "{route} emitted stdout");
}

#[tokio::test]
async fn criterion_1_html_push_serves_updated_content_and_file_version_without_review_revision() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let before = s.state().await;
    let on_disk = fs::read(&path).unwrap();
    fs::write(
        path.parent().unwrap().join("style.css"),
        "body { color: red; }",
    )
    .unwrap();
    let response = s
        .post(
            "/api/source",
            json!({"html":"<html><body>New</body></html>"}),
        )
        .await;
    assert_eq!(response.status(), 200);
    let after = s.state().await;
    assert_eq!(after["fileSourceVersions"]["f-1"], 1);
    assert_eq!(after["reviewRevision"], before["reviewRevision"]);
    let page = s
        .client
        .get(format!("{}/files/f-1", s.url))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(page.contains("New"));
    assert!(page.contains("<base href=\"/files/f-1/assets/\">"));
    assert!(page.contains("data-discuss-source-version=\"1\""));
    assert_eq!(fs::read(&path).unwrap(), on_disk);
    let asset = s
        .client
        .get(format!("{}/files/f-1/assets/style.css", s.url))
        .send()
        .await
        .unwrap();
    assert_eq!(asset.status(), 200);
    assert_eq!(asset.text().await.unwrap(), "body { color: red; }");
    s.stop().await;
}

#[tokio::test]
async fn criterion_2_html_push_emits_one_matching_sse_and_stdout_event() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let mut rx = s.bus.subscribe();
    let response = s.post("/api/source", json!({"html":"<p>New</p>"})).await;
    let payload: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    let event: BroadcastEvent = rx.try_recv().unwrap();
    assert_eq!(event.kind, "source.updated");
    assert_eq!(event.payload, payload);
    assert_eq!(payload["kind"], "html");
    assert_eq!(payload["fileId"], "f-1");
    assert_eq!(
        payload["sourceVersion"],
        s.state().await["fileSourceVersions"]["f-1"]
    );
    assert!(payload.get("markdown").is_none());
    assert!(payload.get("renderedHtml").is_some());
    assert!(rx.try_recv().is_err());
    let stdout = s.events();
    let updates: Vec<_> = stdout
        .iter()
        .filter(|event| event["kind"] == "source.updated")
        .collect();
    assert_eq!(updates.len(), 1);
    let emitted = &updates[0]["payload"];
    assert_eq!(emitted["kind"], "html");
    assert_eq!(emitted["fileId"], payload["fileId"]);
    assert_eq!(emitted["sourceVersion"], payload["sourceVersion"]);
    assert!(emitted.get("markdown").is_none());
    assert!(emitted.get("renderedHtml").is_some());
    s.stop().await;
}

#[tokio::test]
async fn criterion_3_source_validation_matrix_and_markdown_empty_anchors() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    for (body, code) in [
        (json!({"markdown":"# wrong"}), "validation_error"),
        (json!({}), "validation_error"),
        (json!({"html":"ok","markdown":"bad"}), "validation_error"),
        (
            json!({"html":"ok","threadAnchors":[{"threadId":"u-1"}]}),
            "validation_error",
        ),
        (json!({"html":"ok","other":true}), "bad_request"),
    ] {
        assert_rejected_without_effects(&s, "/api/source", body, 400, code).await;
    }
    assert_eq!(
        s.post("/api/source", json!({"html":"ok","threadAnchors":[]}))
            .await
            .status(),
        200
    );
    s.stop().await;
    let s = Session::launch_observed(observed(|app| app.with_markdown_source("# Old"))).await;
    for body in [json!({"markdown":"# New"}), json!({"threadAnchors":[]})] {
        assert_rejected_without_effects(&s, "/api/source", body, 400, "bad_request").await;
    }
    assert_eq!(
        s.post(
            "/api/source",
            json!({"markdown":"# New","threadAnchors":[]})
        )
        .await
        .status(),
        200
    );
    s.stop().await;
}

#[tokio::test]
async fn criterion_3_image_and_live_html_source_updates_are_rejected() {
    let (_dir, path) = fixture();
    let image = observed(|app| {
        app.with_source(Source {
            files: vec![File {
                id: FileId("f-1".into()),
                path: path.display().to_string(),
                kind: FileKind::Image,
                content: String::new(),
            }],
        })
    });
    let live = observed(|app| {
        app.with_source(html_source_for_test(&path))
            .with_live_frame_url("http://example.com")
    });
    for (app, body) in [
        (image, json!({"markdown":"x","threadAnchors":[]})),
        (live, json!({"html":"x"})),
    ] {
        let s = Session::launch_observed(app).await;
        assert_rejected_without_effects(&s, "/api/source", body, 400, "validation_error").await;
        s.stop().await;
    }
}

#[tokio::test]
async fn criterion_4_hold_edits_does_not_hold_html_push() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, true).await;
    assert_eq!(
        s.post(
            "/api/source",
            json!({"html":"<p>new</p>","summary":"ignored"})
        )
        .await
        .status(),
        200
    );
    s.stop().await;
}

#[tokio::test]
async fn criterion_5_anchor_resolve_rejects_stale_and_current_detaches_and_reattaches() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    assert_eq!(s.post("/api/threads", thread("f-1", 0)).await.status(), 200);
    assert_eq!(
        s.post("/api/source", json!({"html":"new"})).await.status(),
        200
    );
    let mut rx = s.bus.subscribe();
    let stale = s
        .post(
            "/api/anchors/resolve",
            json!({"fileId":"f-1","sourceVersion":0,"detachedThreadIds":["u-1"]}),
        )
        .await;
    assert_eq!(stale.status(), 409);
    assert_eq!(
        serde_json::from_str::<Value>(&stale.text().await.unwrap()).unwrap()["error"]["code"],
        "stale_source_version"
    );
    assert!(rx.try_recv().is_err());
    assert!(s.state().await["threads"][0].get("orphaned").is_none());
    assert_eq!(
        s.post(
            "/api/anchors/resolve",
            json!({"fileId":"f-1","sourceVersion":1,"detachedThreadIds":["u-1"]})
        )
        .await
        .status(),
        200
    );
    assert_eq!(s.state().await["threads"][0]["orphaned"], true);
    assert_eq!(
        s.post(
            "/api/anchors/resolve",
            json!({"fileId":"f-1","sourceVersion":1,"detachedThreadIds":[]})
        )
        .await
        .status(),
        200
    );
    assert!(s.state().await["threads"][0].get("orphaned").is_none());
    s.stop().await;
}

#[tokio::test]
async fn html_push_preserves_orphaned_thread_until_anchor_resolution() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    assert_eq!(s.post("/api/threads", thread("f-1", 0)).await.status(), 200);
    assert_eq!(
        s.post(
            "/api/anchors/resolve",
            json!({"fileId":"f-1","sourceVersion":0,"detachedThreadIds":["u-1"]}),
        )
        .await
        .status(),
        200
    );
    assert_eq!(s.state().await["threads"][0]["orphaned"], true);
    let before = s.state().await;
    let response = s
        .post("/api/source", json!({"html":"<p>updated</p>"}))
        .await;
    assert_eq!(response.status(), 200);
    let payload: Value = serde_json::from_str(&response.text().await.unwrap()).unwrap();
    assert_eq!(payload["orphanedThreadIds"], json!(["u-1"]));
    let after = s.state().await;
    assert_eq!(after["threads"][0]["orphaned"], true);
    assert_eq!(after["reviewRevision"], before["reviewRevision"]);
    s.stop().await;
}

#[tokio::test]
async fn criterion_6_html_thread_checks_per_file_version() {
    let (_dir, path) = fixture();
    let s = Session::launch_observed(observed(|app| {
        app.with_source(Source {
            files: vec![
                File {
                    id: FileId("f-1".into()),
                    path: path.display().to_string(),
                    kind: FileKind::Html,
                    content: "old".into(),
                },
                File {
                    id: FileId("f-2".into()),
                    path: "notes.md".into(),
                    kind: FileKind::Markdown,
                    content: "# Notes".into(),
                },
            ],
        })
    }))
    .await;
    assert_eq!(
        s.post("/api/source", json!({"fileId":"f-1","html":"new"}))
            .await
            .status(),
        200
    );
    assert_eq!(s.post("/api/threads", thread("f-1", 0)).await.status(), 409);
    assert_eq!(
        s.post(
            "/api/source",
            json!({"fileId":"f-2","markdown":"# Changed","threadAnchors":[]})
        )
        .await
        .status(),
        200
    );
    assert_eq!(s.post("/api/threads", thread("f-1", 1)).await.status(), 200);
    s.stop().await;
}

#[tokio::test]
async fn criterion_7_file_add_containment_and_validation_matrix() {
    let (dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let sibling = dir.path().join("sibling.htm");
    fs::write(&sibling, "<p>sibling</p>").unwrap();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    let child = sub.join("child.html");
    fs::write(&child, "<p>child</p>").unwrap();
    for path in [&sibling, &child] {
        assert_eq!(
            s.post("/api/files", json!({"path":path})).await.status(),
            201
        );
    }
    #[cfg(unix)]
    let alias = dir.path().join("alias.html");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&path, &alias).unwrap();
    #[cfg(unix)]
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":alias}),
        409,
        "duplicate_file",
    )
    .await;
    for (name, bytes) in [("bad.html", vec![0xff]), ("bad.txt", b"text".to_vec())] {
        let file = dir.path().join(name);
        fs::write(&file, bytes).unwrap();
        assert_rejected_without_effects(
            &s,
            "/api/files",
            json!({"path":file}),
            400,
            "validation_error",
        )
        .await;
    }
    let outer = tempfile::tempdir().unwrap();
    let outside = outer.path().join("outside.html");
    fs::write(&outside, "outside").unwrap();
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":outside}),
        400,
        "validation_error",
    )
    .await;
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":sub.join("../..").join(outer.path().file_name().unwrap()).join("outside.html")}),
        400,
        "validation_error",
    )
    .await;
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":dir.path().join("missing.html")}),
        404,
        "not_found",
    )
    .await;
    #[cfg(unix)]
    {
        let escape = dir.path().join("escape.html");
        std::os::unix::fs::symlink(&outside, &escape).unwrap();
        assert_rejected_without_effects(
            &s,
            "/api/files",
            json!({"path":escape}),
            400,
            "validation_error",
        )
        .await;
        // A FIFO must be refused before open(), which would otherwise block.
        let fifo = dir.path().join("pipe.html");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if made.is_ok_and(|status| status.success()) {
            tokio::time::timeout(
                Duration::from_secs(5),
                assert_rejected_without_effects(
                    &s,
                    "/api/files",
                    json!({"path":fifo}),
                    400,
                    "validation_error",
                ),
            )
            .await
            .expect("FIFO add must not block");
        }
    }
    assert_eq!(s.state().await["files"].as_array().unwrap().len(), 3);
    assert_eq!(
        s.events()
            .iter()
            .filter(|event| event["kind"] == "file.added")
            .count(),
        2
    );
    s.stop().await;
}

#[tokio::test]
async fn criterion_8_added_file_thread_reaches_done_transcript_and_history() {
    let (dir, path) = fixture();
    let history = tempfile::tempdir().unwrap();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let bus = Arc::new(EventBus::new(32));
    let app = AppState::new(
        State::new_shared(),
        bus.clone(),
        Arc::new(EventEmitter::boxed(Sink(stdout.clone()))),
    )
    .with_source(Source {
        files: vec![File {
            id: FileId("f-1".into()),
            path: path.display().to_string(),
            kind: FileKind::Html,
            content: "old".into(),
        }],
    })
    .with_history_dir(history.path());
    let s = Session::launch(app, bus, stdout).await;
    let other = dir.path().join("other.html");
    fs::write(&other, "other").unwrap();
    assert_eq!(
        s.post("/api/files", json!({"path":other})).await.status(),
        201
    );
    assert_eq!(s.post("/api/threads", thread("f-2", 0)).await.status(), 200);
    assert_eq!(s.post("/api/done", json!({})).await.status(), 200);
    let events = s.events();
    assert_eq!(events[0]["kind"], "file.added");
    assert_eq!(events[1]["kind"], "thread.created");
    let transcript = &events.last().unwrap()["payload"];
    assert_eq!(transcript["files"][1]["id"], "f-2");
    assert_eq!(transcript["threads"][0]["fileId"], "f-2");
    let saved = fs::read_dir(history.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let saved = fs::read_dir(saved).unwrap().next().unwrap().unwrap().path();
    let saved: Value = serde_json::from_slice(&fs::read(saved).unwrap()).unwrap();
    assert_eq!(saved["files"][1]["id"], "f-2");
    assert_eq!(saved["threads"][0]["fileId"], "f-2");
    s.stop().await;
}

#[tokio::test]
async fn criterion_9_concurrent_duplicate_adds_have_one_winner() {
    let (dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let other = dir.path().join("other.html");
    fs::write(&other, "other").unwrap();
    let (a, b) = tokio::join!(
        s.post("/api/files", json!({"path":other})),
        s.post("/api/files", json!({"path":other}))
    );
    let mut codes = [a.status().as_u16(), b.status().as_u16()];
    codes.sort();
    assert_eq!(codes, [201, 409]);
    s.stop().await;
}

/// `file.added` can reach stdout after `session.done` when the add wins the
/// race, so look up the Done event by kind instead of taking the last line.
fn done_event(s: &Session) -> Value {
    s.events()
        .into_iter()
        .find(|event| event["kind"] == "session.done")
        .expect("session.done event")
}

#[tokio::test]
async fn criterion_9_add_racing_done_is_in_transcript_or_rejected() {
    let (dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let other = dir.path().join("racing.html");
    fs::write(&other, "racing").unwrap();
    let (add, done) = tokio::join!(
        s.post("/api/files", json!({"path":other})),
        s.post("/api/done", json!({}))
    );
    assert_eq!(done.status(), 200);
    match add.status().as_u16() {
        201 => assert!(
            done_event(&s)["payload"]["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|file| file["id"] == "f-2")
        ),
        409 => assert_eq!(
            done_event(&s)["payload"]["files"].as_array().unwrap().len(),
            1
        ),
        other => panic!("unexpected add status {other}"),
    }
    s.stop().await;
}

#[tokio::test]
async fn criterion_7_rejects_live_pr_offline_demo_and_no_root() {
    let (_dir, path) = fixture();
    for app in [
        observed(|app| {
            app.with_source(html_source_for_test(&path))
                .with_live_frame_url("http://example.com")
        }),
        observed(|app| {
            app.with_source(html_source_for_test(&path))
                .with_offline_demo()
        }),
        observed(|app| app.with_markdown_source("# No HTML")),
    ] {
        let s = Session::launch_observed(app).await;
        assert_rejected_without_effects(
            &s,
            "/api/files",
            json!({"path":path}),
            400,
            "validation_error",
        )
        .await;
        s.stop().await;
    }
    let s = Session::launch_observed(observed(|app| {
        app.with_source(html_source_for_test(&path))
            .with_pr_session(
                discuss::pr::GithubPrUrl::parse("https://github.com/codesoda/discuss-cli/pull/61")
                    .unwrap(),
                "secret".into(),
            )
    }))
    .await;
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":path}),
        400,
        "validation_error",
    )
    .await;
    s.stop().await;
}
fn html_source_for_test(path: &Path) -> Source {
    Source {
        files: vec![File {
            id: FileId("f-1".into()),
            path: path.display().to_string(),
            kind: FileKind::Html,
            content: "old".into(),
        }],
    }
}

#[tokio::test]
async fn source_body_limit_accepts_16_mib_and_rejects_larger_body() {
    let (_dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let base = "{\"html\":\"\"}".len();
    for (size, status) in [(16 * 1024 * 1024, 200), (16 * 1024 * 1024 + 1, 400)] {
        let before = s.state().await;
        let events = s.events();
        let mut rx = s.bus.subscribe();
        let body = format!("{{\"html\":\"{}\"}}", "a".repeat(size - base));
        let response = s
            .client
            .post(format!("{}/api/source", s.url))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
        if status == 400 {
            let after = s.state().await;
            assert_eq!(after["files"], before["files"]);
            assert_eq!(after["fileSourceVersions"], before["fileSourceVersions"]);
            assert_eq!(s.events(), events);
            assert!(rx.try_recv().is_err());
            let page = s
                .client
                .get(format!("{}/files/f-1", s.url))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(page.contains(&"a".repeat(1024)));
        }
    }
    s.stop().await;
}

#[tokio::test]
async fn file_limit_accepts_16_mib_and_rejects_16_mib_plus_one() {
    let (dir, path) = fixture();
    let s = Session::start(&path, false).await;
    for (size, status) in [(16 * 1024 * 1024, 201), (16 * 1024 * 1024 + 1, 400)] {
        let file = dir.path().join(format!("{size}.html"));
        fs::write(&file, vec![b'a'; size]).unwrap();
        if status == 400 {
            assert_rejected_without_effects(
                &s,
                "/api/files",
                json!({"path":file}),
                400,
                "validation_error",
            )
            .await;
        } else {
            assert_eq!(
                s.post("/api/files", json!({"path":file})).await.status(),
                201
            );
        }
    }
    s.stop().await;
}

#[tokio::test]
async fn add_update_create_thread_publish_sse_in_commit_order() {
    let (dir, path) = fixture();
    let s = Session::start(&path, false).await;
    let mut rx = s.bus.subscribe();
    let other = dir.path().join("other.html");
    fs::write(&other, "other").unwrap();
    let added = s.post("/api/files", json!({"path":other})).await;
    assert_eq!(added.status(), 201, "{}", added.text().await.unwrap());
    assert_eq!(
        s.post("/api/source", json!({"fileId":"f-2","html":"changed"}))
            .await
            .status(),
        200
    );
    assert_eq!(s.post("/api/threads", thread("f-2", 1)).await.status(), 200);
    let kinds: Vec<_> = (0..3).map(|_| rx.try_recv().unwrap().kind).collect();
    assert_eq!(kinds, ["file.added", "source.updated", "thread.created"]);
    s.stop().await;
}

#[tokio::test]
async fn file_add_read_stall_returns_retryable_503_without_effects() {
    let (dir, path) = fixture();
    // The read stalls well past the timeout, standing in for a stalled disk
    // or a path swapped for a FIFO.
    let s = Session::launch_observed(observed(|app| {
        app.with_source(html_source_for_test(&path))
            .with_add_file_read_timeout(Duration::from_millis(50))
            .with_add_file_read_delay(Duration::from_secs(2))
    }))
    .await;
    let slow = dir.path().join("slow.html");
    fs::write(&slow, "<p>slow</p>").unwrap();
    assert_rejected_without_effects(
        &s,
        "/api/files",
        json!({"path":slow}),
        503,
        "file_read_timeout",
    )
    .await;
    s.stop().await;
}
