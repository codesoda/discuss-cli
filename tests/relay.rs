//! Shared sessions, tested against an in-process fake relay.
//!
//! The fake relay accepts the session registration and the publisher socket,
//! then the test plays the relay's part: it sends request frames down the
//! socket and reads the response frames and events that come back.

use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use discuss::relay::register;
use discuss::state::State as ReviewState;
use discuss::{AppState, DiscussError, EventBus, EventEmitter, serve_with_ready};
use discuss_relay_protocol::frame::{RequestFrame, ResponseFrame};
use discuss_relay_protocol::{CliMessage, RequestHead};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const SESSION_ID: &str = "x7km2p9qr4tn";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct FakeRelay {
    port: u16,
    /// What `POST /v1/sessions` answers with instead of a session.
    refuse_with: Option<(StatusCode, Value)>,
    sockets: mpsc::UnboundedSender<WebSocket>,
}

struct Relay {
    url: String,
    public_origin: String,
    sockets: mpsc::UnboundedReceiver<WebSocket>,
}

impl Relay {
    async fn start(refuse_with: Option<(StatusCode, Value)>) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind fake relay");
        let port = listener.local_addr().expect("fake relay addr").port();
        let (sockets_tx, sockets) = mpsc::unbounded_channel();
        let app = Router::new()
            .route("/v1/sessions", post(create_session))
            .route("/v1/sessions/{id}/publish", get(publish))
            .with_state(FakeRelay {
                port,
                refuse_with,
                sockets: sockets_tx,
            });
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("fake relay serves");
        });
        Self {
            url: format!("http://localhost:{port}"),
            public_origin: format!("http://{SESSION_ID}.localhost:{port}"),
            sockets,
        }
    }

    /// The next publisher socket the CLI opens.
    async fn publisher(&mut self) -> Publisher {
        let socket = timeout(WAIT, self.sockets.recv())
            .await
            .expect("the CLI connects to the relay")
            .expect("fake relay is running");
        Publisher {
            socket,
            next_id: 1,
            public_origin: self.public_origin.clone(),
        }
    }
}

async fn create_session(State(relay): State<FakeRelay>, Json(body): Json<Value>) -> Response {
    assert_eq!(body["protocolVersion"], 1);
    assert_eq!(body["cliVersion"], env!("CARGO_PKG_VERSION"));
    if let Some((status, body)) = relay.refuse_with {
        return (status, Json(body)).into_response();
    }
    let port = relay.port;
    (
        StatusCode::CREATED,
        Json(json!({
            "id": SESSION_ID,
            "publisherToken": TOKEN,
            "publicUrl": format!("http://{SESSION_ID}.localhost:{port}"),
            "wsUrl": format!("ws://localhost:{port}/v1/sessions/{SESSION_ID}/publish"),
        })),
    )
        .into_response()
}

async fn publish(
    State(relay): State<FakeRelay>,
    Path(id): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    assert_eq!(id, SESSION_ID);
    // The token travels in a header, never in the URL.
    assert_eq!(
        headers.get("authorization").and_then(|v| v.to_str().ok()),
        Some(format!("Bearer {TOKEN}").as_str())
    );
    upgrade.on_upgrade(move |socket| async move {
        let _ = relay.sockets.send(socket);
    })
}

/// The relay's end of the publisher socket.
struct Publisher {
    socket: WebSocket,
    next_id: u32,
    public_origin: String,
}

#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON response body")
    }
    fn text(&self) -> String {
        String::from_utf8(self.body.clone()).expect("UTF-8 response body")
    }
}

impl Publisher {
    async fn send_request(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &str,
    ) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        let frame = RequestFrame {
            id,
            head: RequestHead {
                method: method.to_string(),
                path: path.to_string(),
                headers: headers
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            },
            body: body.as_bytes().to_vec(),
        };
        self.socket
            .send(Message::Binary(frame.encode().into()))
            .await
            .expect("send request frame");
        id
    }

    async fn next_message(&mut self) -> Option<Message> {
        timeout(WAIT, self.socket.recv())
            .await
            .expect("a message from the CLI within the timeout")
            .and_then(Result::ok)
    }

    /// Reads until the response to `id` arrives, skipping events.
    async fn response(&mut self, id: u32) -> Reply {
        loop {
            match self.next_message().await.expect("socket stays open") {
                Message::Binary(bytes) => {
                    let frame = ResponseFrame::decode(&bytes).expect("valid response frame");
                    assert_eq!(
                        frame.id, id,
                        "responses arrive for the request that was sent"
                    );
                    return Reply {
                        status: frame.head.status,
                        headers: frame.head.headers,
                        body: frame.body,
                    };
                }
                Message::Text(_) | Message::Ping(_) | Message::Pong(_) => continue,
                Message::Close(_) => panic!("socket closed before the response"),
            }
        }
    }

    async fn get(&mut self, path: &str) -> Reply {
        let id = self.send_request("GET", path, &[], "").await;
        self.response(id).await
    }

    /// A change sent the way the review page sends it: same-origin JSON.
    async fn change(&mut self, method: &str, path: &str, body: &str) -> Reply {
        let origin = self.public_origin.clone();
        let id = self
            .send_request(
                method,
                path,
                &[("origin", &origin), ("content-type", "application/json")],
                body,
            )
            .await;
        self.response(id).await
    }

    /// Reads until an event of `kind` arrives.
    async fn event(&mut self, kind: &str) -> Value {
        loop {
            match self.next_message().await.expect("socket stays open") {
                Message::Text(text) => {
                    if let Ok(CliMessage::Event { kind: got, payload }) =
                        serde_json::from_str(&text)
                        && got == kind
                    {
                        return payload;
                    }
                }
                Message::Close(_) => panic!("socket closed before event {kind}"),
                _ => continue,
            }
        }
    }
}

#[derive(Clone)]
struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("stdout lock").extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Shared {
    relay: Relay,
    publisher: Publisher,
    addr: SocketAddr,
    stdout: Arc<Mutex<Vec<u8>>>,
    server: tokio::task::JoinHandle<discuss::Result<()>>,
    prefs_dir: tempfile::TempDir,
}

impl Shared {
    fn prefs_path(&self) -> std::path::PathBuf {
        self.prefs_dir.path().join("prefs.json")
    }

    async fn local(&self, method: reqwest::Method, path: &str, body: &str) -> reqwest::Response {
        reqwest::Client::new()
            .request(method, format!("http://{}{path}", self.addr))
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .expect("loopback request")
    }
}

/// Starts a shared Markdown session against a fresh fake relay.
async fn start_shared(markdown: &str) -> Shared {
    let mut relay = Relay::start(None).await;
    let session = register(&relay.url).await.expect("register with the relay");
    assert_eq!(session.public_url, relay.public_origin);

    let stdout = Arc::new(Mutex::new(Vec::new()));
    let prefs_dir = tempfile::tempdir().expect("prefs dir");
    let app_state = AppState::new(
        ReviewState::new_shared(),
        Arc::new(EventBus::new(64)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_markdown_source(markdown)
    .with_prefs_path(prefs_dir.path().join("prefs.json"))
    .with_no_save(true)
    .with_idle_timeout_secs(0)
    .with_relay(session);

    let (ready_tx, ready_rx) = oneshot::channel();
    let server = tokio::spawn(serve_with_ready(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        app_state,
        std::future::pending(),
        move |addr| {
            let _ = ready_tx.send(addr);
        },
    ));
    let addr = timeout(WAIT, ready_rx)
        .await
        .expect("server ready")
        .expect("ready addr");
    let publisher = relay.publisher().await;
    Shared {
        relay,
        publisher,
        addr,
        stdout,
        server,
        prefs_dir,
    }
}

const THREAD: &str = r#"{"anchorStart":1,"anchorEnd":1,"snippet":"Plan","text":"From far away"}"#;

#[tokio::test]
async fn register_fails_when_the_relay_cannot_be_reached() {
    // Bind and drop a listener so the port is very likely closed.
    let port = {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind");
        listener.local_addr().expect("addr").port()
    };
    let error = register(&format!("http://localhost:{port}"))
        .await
        .expect_err("a closed port cannot register a session");
    assert!(
        matches!(error, DiscussError::RelayError { .. }),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains("could not be reached"), "{message}");
    assert!(message.contains("--no-share"), "{message}");
}

#[tokio::test]
async fn register_reports_the_reason_the_relay_gives() {
    let relay = Relay::start(Some((
        StatusCode::TOO_MANY_REQUESTS,
        json!({"error": {"code": "rate_limited", "message": "too many shared sessions were started"}}),
    )))
    .await;
    let error = register(&relay.url).await.expect_err("the relay refuses");
    let message = error.to_string();
    assert!(
        message.contains("too many shared sessions were started"),
        "{message}"
    );
}

#[tokio::test]
async fn register_rejects_a_reply_that_points_away_from_the_relay() {
    let relay = Relay::start(Some((
        StatusCode::CREATED,
        json!({
            "id": SESSION_ID,
            "publisherToken": TOKEN,
            "publicUrl": format!("http://{SESSION_ID}.evil.example"),
            "wsUrl": "ws://evil.example/v1/sessions/x/publish",
        }),
    )))
    .await;
    let error = register(&relay.url)
        .await
        .expect_err("reply is not trusted");
    assert!(error.to_string().contains("invalid reply"), "{error}");
}

#[tokio::test]
async fn a_remote_browser_can_load_the_page_and_read_state() {
    let mut shared = start_shared("# Plan\n\nBody text.").await;

    let page = shared.publisher.get("/").await;
    assert_eq!(page.status, 200);
    let html = page.text();
    assert!(html.contains("Body text."), "page renders the document");
    assert!(
        html.contains("\"sharedSession\":true"),
        "page knows it is shared"
    );
    assert!(
        page.headers
            .iter()
            .any(|(name, value)| name == "content-type" && value.starts_with("text/html"))
    );

    let state = shared.publisher.get("/api/state").await;
    assert_eq!(state.status, 200);
    assert_eq!(state.json()["threads"], json!([]));

    let script = shared.publisher.get("/assets/mermaid-shim.js").await;
    assert_eq!(script.status, 200);
}

#[tokio::test]
async fn a_remote_thread_reaches_the_cli_and_a_local_take_reaches_the_relay() {
    let mut shared = start_shared("# Plan\n\nBody text.").await;

    let created = shared
        .publisher
        .change("POST", "/api/threads", THREAD)
        .await;
    assert_eq!(created.status, 200, "{}", created.text());
    assert_eq!(created.json()["id"], "u-1");
    // The thread is in the CLI's state and on its stdout for the agent.
    let state: Value = serde_json::from_slice(
        &shared
            .local(reqwest::Method::GET, "/api/state", "")
            .await
            .bytes()
            .await
            .expect("state body"),
    )
    .expect("state JSON");
    assert_eq!(state["threads"][0]["text"], "From far away");
    let stdout = String::from_utf8(shared.stdout.lock().expect("stdout").clone()).expect("utf-8");
    assert!(stdout.contains("\"thread.created\""), "{stdout}");
    assert_eq!(shared.publisher.event("thread.created").await["id"], "u-1");

    // An agent posts a take on loopback; the relay receives it as an event.
    let take = shared
        .local(
            reqwest::Method::POST,
            "/api/threads/u-1/takes",
            r#"{"text":"On it"}"#,
        )
        .await;
    assert_eq!(take.status(), 200);
    let event = shared.publisher.event("take.added").await;
    assert_eq!(event["threadId"], "u-1");
    assert_eq!(event["text"], "On it");

    let reply = shared
        .publisher
        .change("POST", "/api/threads/u-1/replies", r#"{"text":"Thanks"}"#)
        .await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    let resolved = shared
        .publisher
        .change(
            "POST",
            "/api/threads/u-1/resolve",
            r#"{"resolvedBy":"user"}"#,
        )
        .await;
    assert_eq!(resolved.status, 200, "{}", resolved.text());
}

#[tokio::test]
async fn changes_must_come_from_the_shared_page() {
    let mut shared = start_shared("# Plan").await;
    let loopback_origin = format!("http://{}", shared.addr);

    for headers in [
        vec![],
        vec![("origin", "https://attacker.example")],
        vec![("origin", loopback_origin.as_str())],
        vec![("origin", "null")],
    ] {
        let id = shared
            .publisher
            .send_request("POST", "/api/threads", &headers, THREAD)
            .await;
        let refused = shared.publisher.response(id).await;
        assert_eq!(refused.status, 403, "{headers:?}");
        assert_eq!(refused.json()["error"]["code"], "cross_origin_request");
    }
    assert_eq!(
        shared.publisher.get("/api/state").await.json()["threads"],
        json!([])
    );
}

async fn assert_refused(shared: &mut Shared, routes: &[(&str, &str)]) {
    for (method, path) in routes {
        let reply = if *method == "GET" {
            shared.publisher.get(path).await
        } else {
            shared.publisher.change(method, path, "{}").await
        };
        assert_eq!(reply.status, 404, "{method} {path}");
        assert_eq!(
            reply.json()["error"]["code"],
            "not_found",
            "{method} {path}"
        );
    }
}

#[tokio::test]
async fn routes_that_write_files_or_run_commands_are_not_shared() {
    let mut shared = start_shared("# Plan\n\nBody text.").await;
    assert_refused(
        &mut shared,
        &[
            ("PATCH", "/api/blocks/1"),
            ("GET", "/api/blocks/1"),
            ("POST", "/api/files"),
            ("POST", "/api/audio"),
            ("POST", "/api/rewrite"),
            ("GET", "/api/proposals"),
            ("POST", "/api/proposals"),
            ("POST", "/api/proposals/p-1/accept"),
            ("POST", "/api/proposals/p-1/discard"),
            ("PUT", "/api/proposals/hold"),
        ],
    )
    .await;
    // The same route answers on loopback, so the refusal is the bridge's.
    let local = shared
        .local(reqwest::Method::GET, "/api/proposals", "")
        .await;
    assert_eq!(local.status(), 200);
}

#[tokio::test]
async fn agent_routes_are_not_shared() {
    let mut shared = start_shared("# Plan").await;
    let created = shared
        .publisher
        .change("POST", "/api/threads", THREAD)
        .await;
    assert_eq!(created.status, 200);
    assert_refused(
        &mut shared,
        &[
            ("POST", "/api/source"),
            ("POST", "/api/threads/u-1/takes"),
            ("POST", "/api/threads/u-1/activity"),
            ("GET", "/api/agent/status"),
            ("POST", "/api/agent/status"),
            ("GET", "/api/files/f-1/blocks"),
            ("GET", "/api/events"),
            ("GET", "/api/ws"),
            ("GET", "/api/version"),
        ],
    )
    .await;
}

#[tokio::test]
async fn routes_of_other_session_kinds_are_not_shared() {
    let mut shared = start_shared("# Plan").await;
    assert_refused(
        &mut shared,
        &[
            ("GET", "/files/f-1"),
            ("GET", "/files/f-1/assets/app.js"),
            ("GET", "/assets/discuss-inspect.js"),
            ("GET", "/api/pr/draft"),
            ("POST", "/api/pr/publish"),
            ("POST", "/api/anchors/resolve"),
            ("GET", "/no-such-route"),
        ],
    )
    .await;
}

#[tokio::test]
async fn a_shared_session_never_writes_preferences_to_disk() {
    let mut shared = start_shared("# Plan").await;

    let remote = shared
        .publisher
        .change("POST", "/api/prefs", r#"{"theme":"dark"}"#)
        .await;
    assert_eq!(remote.status, 200, "{}", remote.text());
    assert_eq!(remote.json()["prefs"]["theme"], "dark");
    // The same holds for the loopback page of a shared session.
    let local = shared
        .local(
            reqwest::Method::POST,
            "/api/prefs",
            r#"{"foldSections":true}"#,
        )
        .await;
    assert_eq!(local.status(), 200);
    assert!(
        !shared.prefs_path().exists(),
        "prefs.json must not be written"
    );

    // The change still lasts for the session.
    let page = shared.publisher.get("/").await.text();
    assert!(
        page.contains("\"theme\":\"dark\""),
        "page renders with the session's theme"
    );
    assert!(page.contains("\"foldSections\":true"));
}

#[tokio::test]
async fn the_bridge_reconnects_after_the_socket_drops() {
    let mut shared = start_shared("# Plan").await;
    assert_eq!(shared.publisher.get("/api/state").await.status, 200);

    // Dropping the relay's end closes the connection.
    let Shared {
        publisher,
        mut relay,
        ..
    } = shared;
    drop(publisher);
    let mut again = relay.publisher().await;
    assert_eq!(again.get("/api/state").await.status, 200);
}

#[tokio::test]
async fn done_answers_the_request_then_says_done_then_closes() {
    let mut shared = start_shared("# Plan").await;

    let id = shared
        .publisher
        .send_request(
            "POST",
            "/api/done",
            &[("origin", shared.relay.public_origin.as_str())],
            "",
        )
        .await;

    let mut order = Vec::new();
    loop {
        match shared.publisher.next_message().await {
            Some(Message::Binary(bytes)) => {
                let frame = ResponseFrame::decode(&bytes).expect("response frame");
                assert_eq!(frame.id, id);
                assert_eq!(frame.head.status, 200);
                order.push("response");
            }
            Some(Message::Text(text)) => {
                if matches!(serde_json::from_str(&text), Ok(CliMessage::Done)) {
                    order.push("done");
                }
            }
            Some(Message::Close(_)) | None => {
                order.push("close");
                break;
            }
            Some(_) => {}
        }
    }
    assert_eq!(order, ["response", "done", "close"]);

    timeout(WAIT, shared.server)
        .await
        .expect("the server exits after Done")
        .expect("server task")
        .expect("clean exit");
    let stdout = String::from_utf8(shared.stdout.lock().expect("stdout").clone()).expect("utf-8");
    assert!(stdout.contains("\"session.done\""), "{stdout}");
}

#[tokio::test]
async fn raw_html_in_markdown_is_not_rendered_for_a_remote_browser() {
    let markdown = "# Plan\n\n<script>alert(1)</script>\n\n<img src=x onerror=\"alert(2)\">\n\n\
                    Inline <iframe src=\"https://evil.example\"></iframe> text.\n";
    let mut shared = start_shared(markdown).await;

    let html = shared.publisher.get("/").await.text();
    // The markup must not reach the page as markup anywhere, including the
    // state the page is seeded with.
    assert!(
        !html.contains("<script>alert(1)</script>"),
        "script tag survived"
    );
    assert!(!html.contains("<img src=x onerror"), "img tag survived");
    assert!(
        !html.contains("<iframe src=\"https://evil.example\""),
        "iframe survived"
    );
    assert!(
        html.contains("raw HTML omitted"),
        "comrak replaces raw HTML"
    );
}

#[tokio::test]
async fn a_remote_browser_can_download_the_file_with_its_name() {
    let markdown = "# Plan\n\n<!-- note for the author -->\nBody text.\n";
    let mut shared = start_shared(markdown).await;

    let download = shared.publisher.get("/api/files/f-1/download").await;
    assert_eq!(download.status, 200);
    assert_eq!(
        download.text(),
        markdown,
        "the download is the exact source"
    );
    let header = |wanted: &str| {
        download
            .headers
            .iter()
            .find(|(name, _)| name == wanted)
            .map(|(_, value)| value.clone())
    };
    assert_eq!(
        header("content-disposition").as_deref(),
        Some("attachment; filename=\"stdin.md\"; filename*=UTF-8''stdin.md"),
        "the bridge keeps the download name"
    );
    assert_eq!(
        header("content-type").as_deref(),
        Some("text/markdown; charset=utf-8")
    );
}

/// Runs the real binary against the fake relay and checks what it announces.
#[tokio::test]
async fn the_cli_announces_the_public_url_and_serves_through_the_relay() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

    let mut relay = Relay::start(None).await;
    let dir = tempfile::tempdir().expect("tempdir");
    let home = dir.path().join("home");
    std::fs::create_dir(&home).expect("home dir");
    let markdown = dir.path().join("review.md");
    std::fs::write(&markdown, "# Review\n\nShared body.\n").expect("markdown");

    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_discuss"))
        .arg("--share")
        .arg("--no-save")
        .arg(&markdown)
        .current_dir(dir.path())
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("DISCUSS_RELAY_URL", &relay.url)
        .env_remove("DISCUSS_SHARE")
        .env_remove("DISCUSS_LOG")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn discuss");

    let mut stdout = BufReader::new(child.stdout.take().expect("stdout")).lines();
    let started: Value = serde_json::from_str(
        &timeout(Duration::from_secs(20), stdout.next_line())
            .await
            .expect("session.started within the timeout")
            .expect("stdout readable")
            .expect("one stdout line"),
    )
    .expect("stdout is JSON");
    assert_eq!(started["kind"], "session.started");
    let payload = &started["payload"];
    assert_eq!(payload["publicUrl"], relay.public_origin);
    // Agents keep using the loopback API.
    let local = payload["url"].as_str().expect("url");
    assert!(local.starts_with("http://127.0.0.1:"), "{local}");
    assert_eq!(payload["apiBaseUrl"], payload["url"]);
    assert!(
        payload["endpoints"]["state"]
            .as_str()
            .expect("state endpoint")
            .starts_with("http://127.0.0.1:")
    );

    let mut publisher = relay.publisher().await;
    let page = publisher.get("/").await;
    assert_eq!(page.status, 200);
    assert!(page.text().contains("Shared body."));

    let done = publisher.change("POST", "/api/done", "").await;
    assert_eq!(done.status, 200, "{}", done.text());
    let status = timeout(Duration::from_secs(20), child.wait())
        .await
        .expect("discuss exits after Done")
        .expect("exit status");
    assert!(status.success(), "{status}");

    let mut stderr = String::new();
    child
        .stderr
        .take()
        .expect("stderr")
        .read_to_string(&mut stderr)
        .await
        .expect("read stderr");
    let shared_lines: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("shared review: "))
        .collect();
    assert_eq!(shared_lines.len(), 1, "{stderr}");
    let line = shared_lines[0];
    assert!(line.contains(&relay.public_origin), "{line}");
    assert!(line.contains(&relay.url), "{line}");
    assert!(line.contains("(--share)"), "{line}");
    assert!(
        stderr.contains("review UI/API: http://127.0.0.1:"),
        "{stderr}"
    );
}
