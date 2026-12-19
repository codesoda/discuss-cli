//! Shared sessions, tested against an in-process fake relay.
//!
//! The fake relay accepts the session registration and the publisher socket,
//! then the test plays the relay's part: it sends request frames down the
//! socket and reads the response frames and events that come back.

use std::collections::HashMap;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use discuss::relay::register;
use discuss::state::State as ReviewState;
use discuss::{AppState, DiscussError, EventBus, EventEmitter, serve_with_ready};
use discuss_relay_protocol::frame::{RequestFrame, ResponseFrame};
use discuss_relay_protocol::{CliMessage, MAX_RESPONSE_BODY_BYTES, RequestHead};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpListener;
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::time::timeout;

#[cfg(unix)]
#[path = "support/pr.rs"]
mod pr;

const SESSION_ID: &str = "x7km2p9qr4tn";
const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const WAIT: Duration = Duration::from_secs(5);

#[derive(Clone)]
struct FakeRelay {
    port: u16,
    /// What `POST /v1/sessions` answers with instead of a session.
    refuse_with: Option<(StatusCode, Value)>,
    sockets: mpsc::UnboundedSender<WebSocket>,
    viewer: Option<Viewer>,
}

struct Relay {
    url: String,
    public_origin: String,
    sockets: mpsc::UnboundedReceiver<WebSocket>,
}

#[derive(Clone)]
struct Viewer {
    requests: mpsc::UnboundedSender<ViewerRequest>,
    events: broadcast::Sender<ViewerEvent>,
}

struct ViewerRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    reply: oneshot::Sender<Reply>,
}

#[derive(Clone)]
enum ViewerEvent {
    Message(String),
    Reconnect,
    Done,
}

impl Relay {
    async fn start(refuse_with: Option<(StatusCode, Value)>) -> Self {
        Self::start_with_viewer(refuse_with, None).await
    }

    async fn start_with_viewer(
        refuse_with: Option<(StatusCode, Value)>,
        viewer: Option<Viewer>,
    ) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind fake relay");
        let port = listener.local_addr().expect("fake relay addr").port();
        let (sockets_tx, sockets) = mpsc::unbounded_channel();
        let app = Router::new()
            .route("/v1/sessions", post(create_session))
            .route("/v1/sessions/{id}/publish", get(publish))
            .route("/api/ws", get(viewer_socket))
            .route("/__fixture/reconnect", post(reconnect_viewers))
            .fallback(viewer_request)
            .with_state(FakeRelay {
                port,
                refuse_with,
                sockets: sockets_tx,
                viewer: viewer.clone(),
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

// These three routes exist only in this loopback test relay. The CLI still
// applies its real shared-route allowlist and response-size guard.
async fn viewer_request(
    State(relay): State<FakeRelay>,
    method: axum::http::Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(viewer) = relay.viewer else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    let request = ViewerRequest {
        method: method.to_string(),
        path: uri.to_string(),
        headers: headers
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect(),
        body: body.to_vec(),
        reply: reply_tx,
    };
    if viewer.requests.send(request).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let Ok(Ok(reply)) = timeout(Duration::from_secs(15), reply_rx).await else {
        return StatusCode::GATEWAY_TIMEOUT.into_response();
    };
    let mut response = Response::builder().status(reply.status);
    for (name, value) in reply.headers {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(name), HeaderValue::try_from(value)) {
            response = response.header(name, value);
        }
    }
    response
        .body(Body::from(reply.body))
        .expect("viewer response")
}

async fn reconnect_viewers(State(relay): State<FakeRelay>) -> StatusCode {
    let Some(viewer) = relay.viewer else {
        return StatusCode::NOT_FOUND;
    };
    let _ = viewer.events.send(ViewerEvent::Reconnect);
    StatusCode::NO_CONTENT
}

async fn viewer_socket(State(relay): State<FakeRelay>, upgrade: WebSocketUpgrade) -> Response {
    let Some(viewer) = relay.viewer else {
        return StatusCode::NOT_FOUND.into_response();
    };
    upgrade.on_upgrade(move |mut socket| async move {
        let mut events = viewer.events.subscribe();
        // Allow a viewer to reconcile committed state after a connection gap.
        let sync = json!({"kind": "stream.sync", "payload": {}}).to_string();
        if socket.send(Message::Text(sync.into())).await.is_err() {
            return;
        }
        loop {
            match events.recv().await {
                Ok(ViewerEvent::Message(text)) => {
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                Ok(ViewerEvent::Reconnect) => {
                    // A transient close must not end a shared review.
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: 1012,
                            reason: "restart".into(),
                        })))
                        .await;
                    break;
                }
                Ok(ViewerEvent::Done) => {
                    // Only CliMessage::Done is terminal. Local /api/ws closes
                    // without 4410, so it cannot stand in for this relay contract.
                    let _ = socket
                        .send(Message::Close(Some(CloseFrame {
                            code: 4410,
                            reason: "session ended".into(),
                        })))
                        .await;
                    break;
                }
                Err(_) => break,
            }
        }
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

// The test viewer multiplexes real browser requests through the same Publisher
// frame codec used by the ordinary relay tests, not a second JS implementation.
async fn serve_viewers(
    mut publisher: Publisher,
    mut requests: mpsc::UnboundedReceiver<ViewerRequest>,
    events: broadcast::Sender<ViewerEvent>,
) {
    let mut pending = HashMap::new();
    loop {
        tokio::select! {
            Some(request) = requests.recv() => {
                let id = publisher.next_id;
                publisher.next_id += 1;
                let frame = RequestFrame {
                    id,
                    head: RequestHead { method: request.method, path: request.path, headers: request.headers },
                    body: request.body,
                };
                pending.insert(id, request.reply);
                if publisher.socket.send(Message::Binary(frame.encode().into())).await.is_err() { break; }
            }
            incoming = publisher.socket.recv() => {
                match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        let frame = ResponseFrame::decode(&bytes).expect("valid response frame");
                        if let Some(reply) = pending.remove(&frame.id) {
                            let _ = reply.send(Reply { status: frame.head.status, headers: frame.head.headers, body: frame.body });
                        }
                    }
                    Some(Ok(Message::Text(text))) => match serde_json::from_str::<CliMessage>(&text) {
                        Ok(CliMessage::Event { kind, payload }) => {
                            let _ = events.send(ViewerEvent::Message(json!({"kind": kind, "payload": payload}).to_string()));
                        }
                        Ok(CliMessage::Done) => {
                            let _ = events.send(ViewerEvent::Done);
                            break;
                        }
                        _ => {}
                    },
                    Some(Ok(Message::Ping(_)) | Ok(Message::Pong(_))) => {},
                    _ => break,
                }
            }
        }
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

    let renderer = shared.publisher.get("/assets/mermaid.min.js").await;
    assert_eq!(renderer.status, 200);
    assert!(
        renderer.text() == discuss::assets::mermaid_js(),
        "the full embedded renderer must cross the relay unchanged"
    );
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

#[cfg(unix)]
fn pr_command(dir: &std::path::Path, relay: &Relay) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_discuss"));
    pr::configure_pr(command.as_std_mut(), dir);
    command
        .args(["--no-open", "--no-save"])
        .env_remove("DISCUSS_SHARE")
        .env("DISCUSS_RELAY_URL", &relay.url)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

#[cfg(unix)]
async fn start_pr(command: &mut Command) -> (tokio::process::Child, Value) {
    let mut child = command.spawn().expect("spawn discuss pr");
    let mut lines = BufReader::new(child.stdout.as_mut().unwrap()).lines();
    let mut started = None;
    loop {
        let Some(line) = timeout(Duration::from_secs(20), lines.next_line())
            .await
            .expect("PR import timeout")
            .unwrap()
        else {
            let output = child.wait_with_output().await.unwrap();
            panic!(
                "PR exited before import: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        let event: Value = serde_json::from_str(&line).unwrap();
        match event["kind"].as_str() {
            Some("session.started") => started = Some(event["payload"].clone()),
            Some("pr.imported") => break,
            _ => panic!("unexpected event before import: {line}"),
        }
    }
    let started = started.expect("session.started before import");
    assert_eq!(started["mode"], "pr");
    assert_eq!(started["prUrl"], pr::PR_URL);
    let local = started["apiBaseUrl"].as_str().unwrap();
    assert!(local.starts_with("http://127.0.0.1:"));
    assert_eq!(started["endpoints"]["state"], format!("{local}/api/state"));
    (child, started)
}

#[cfg(unix)]
async fn assert_pr_exit(child: tokio::process::Child, announcement: Option<&str>) {
    let output = timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .expect("PR exits after Done")
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{stderr}");
    let shared: Vec<_> = stderr
        .lines()
        .filter(|line| line.starts_with("shared review: "))
        .collect();
    if let Some(source) = announcement {
        assert_eq!(shared.len(), 1, "{stderr}");
        assert!(shared[0].contains(source), "{stderr}");
    } else {
        assert!(shared.is_empty(), "{stderr}");
    }
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout
            .lines()
            .filter(|line| serde_json::from_str::<Value>(line).unwrap()["kind"] == "session.done")
            .count(),
        1,
        "{stdout}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pr_shares_by_flag_config_or_environment_and_no_share_overrides_both() {
    for (config, env, leading, trailing, source) in [
        (false, false, None, None, None),
        (false, false, None, Some("--share"), Some("--share")),
        (
            true,
            false,
            None,
            None,
            Some("share = true in ./discuss.config.toml"),
        ),
        (false, true, None, None, Some("DISCUSS_SHARE")),
        (true, true, None, Some("--no-share"), None),
        (true, true, Some("--no-share"), None, None),
        (false, false, Some("--share"), Some("--no-share"), None),
        (
            false,
            false,
            Some("--no-share"),
            Some("--share"),
            Some("--share"),
        ),
    ] {
        let mut relay = Relay::start(None).await;
        let dir = tempfile::tempdir().unwrap();
        let mut command = pr_command(dir.path(), &relay);
        if config {
            std::fs::write(dir.path().join("discuss.config.toml"), "share = true\n").unwrap();
        }
        if env {
            command.env("DISCUSS_SHARE", "true");
        }
        let (child, started) = start_pr(
            command
                .args(leading)
                .args(["pr", pr::PR_URL])
                .args(trailing),
        )
        .await;
        if source.is_some() {
            assert_eq!(started["publicUrl"], relay.public_origin);
            let mut publisher = relay.publisher().await;
            let state = publisher.get("/api/state").await.json();
            assert_eq!(state["threads"][0]["id"], pr::THREAD_ID);
            assert_eq!(publisher.change("POST", "/api/done", "").await.status, 200);
        } else {
            assert!(started.get("publicUrl").is_none());
            let done = started["endpoints"]["done"].as_str().unwrap();
            assert_eq!(
                reqwest::Client::new()
                    .post(done)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                200
            );
        }
        assert_pr_exit(child, source).await;
        assert!(relay.sockets.try_recv().is_err());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pr_relay_refusal_fails_before_readiness() {
    let relay = Relay::start(Some((
        StatusCode::TOO_MANY_REQUESTS,
        json!({"error": {"code": "rate_limited", "message": "test relay refused PR"}}),
    )))
    .await;
    let dir = tempfile::tempdir().unwrap();
    let output = timeout(
        Duration::from_secs(20),
        pr_command(dir.path(), &relay)
            .args(["--share", "pr", pr::PR_URL])
            .output(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("test relay refused PR"), "{stderr}");
}

#[cfg(unix)]
#[tokio::test]
async fn shared_pr_allows_viewed_changes_but_not_import_or_host_operations() {
    let mut relay = Relay::start(None).await;
    let dir = tempfile::tempdir().unwrap();
    let (child, started) =
        start_pr(pr_command(dir.path(), &relay).args(["--share", "pr", pr::PR_URL])).await;
    let mut publisher = relay.publisher().await;
    let state = publisher.get("/api/state").await;
    let page = publisher.get("/").await;
    for reply in [&state, &page] {
        assert_eq!(reply.status, 200);
        let text = reply.text();
        assert!(text.contains(pr::THREAD_ID));
        assert!(!text.contains(TOKEN));
        assert!(!text.contains("prSessionSecret"));
        if let Some(secret) = started["prSessionSecret"].as_str() {
            assert!(!text.contains(secret));
        }
    }
    let snapshot = state.json();
    let file_id = snapshot["threads"][0]["fileId"].as_str().unwrap();
    let viewed = format!("/api/pr/files/{file_id}/viewed");
    let take = format!("/api/threads/{}/takes", pr::THREAD_ID);
    for path in [
        "/api/pr/import",
        "/api/pr/publish",
        "/api/source",
        "/api/files",
        &take,
    ] {
        let reply = publisher.change("POST", path, "{}").await;
        assert_eq!(reply.status, 404, "{path}");
        assert_eq!(reply.json()["error"]["code"], "not_found");
    }
    assert_eq!(publisher.get(&viewed).await.status, 404);
    for method in ["POST", "DELETE"] {
        let id = publisher.send_request(method, &viewed, &[], "").await;
        assert_eq!(publisher.response(id).await.status, 403);
        let reply = publisher.change(method, &viewed, "{}").await;
        assert_eq!(reply.status, 200, "{}", reply.text());
        assert_eq!(reply.json()["fileId"], file_id);
        let state = publisher.get("/api/state").await.json();
        let marks = &state["prSession"]["viewedFiles"];
        if method == "POST" {
            assert_eq!(marks[0]["headSha"], snapshot["prSession"]["pr"]["headSha"]);
            assert_eq!(marks[0]["fileId"], file_id);
        } else {
            assert_eq!(*marks, json!([]));
        }
    }
    assert_eq!(publisher.change("POST", "/api/done", "").await.status, 200);
    assert_pr_exit(child, Some("--share")).await;
}

#[cfg(unix)]
#[tokio::test]
async fn shared_browser_pr_host_and_remote_collaborate_until_done() {
    if std::env::var_os("DISCUSS_SHARED_BROWSER").is_none() {
        eprintln!("shared PR browser fixture skipped (set DISCUSS_SHARED_BROWSER=1)");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (requests, requests_rx) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(64);
    let mut relay = Relay::start_with_viewer(
        None,
        Some(Viewer {
            requests,
            events: events.clone(),
        }),
    )
    .await;
    let (child, started) =
        start_pr(pr_command(dir.path(), &relay).args(["pr", pr::PR_URL, "--share"])).await;
    assert_eq!(started["publicUrl"], relay.public_origin);
    let bridge = tokio::spawn(serve_viewers(relay.publisher().await, requests_rx, events));
    let output = timeout(
        Duration::from_secs(90),
        Command::new("node")
            .kill_on_drop(true)
            .args(["--test", "tests/browser/shared-pr.mjs"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env("SHARED_VIEWER_URL", &relay.public_origin)
            .env("SHARED_LOCAL_URL", started["apiBaseUrl"].as_str().unwrap())
            .env("SHARED_THREAD_ID", pr::THREAD_ID)
            .output(),
    )
    .await
    .expect("PR browser timeout")
    .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    timeout(WAIT, bridge)
        .await
        .expect("shared PR link closes")
        .unwrap();
    assert_pr_exit(child, Some("--share")).await;
}

/// Opt in with `DISCUSS_SHARED_BROWSER=1 cargo test --test relay shared_browser -- --nocapture`.
/// Only the Rust test starts the fake relay; Node uses Playwright as a client.
#[tokio::test]
async fn shared_browser_uses_the_installed_binary_and_real_bridge() {
    if std::env::var_os("DISCUSS_SHARED_BROWSER").is_none() {
        eprintln!("shared browser fixture skipped (set DISCUSS_SHARED_BROWSER=1)");
        return;
    }
    let dir = tempfile::tempdir().expect("fixture dir");
    let home = dir.path().join("home");
    std::fs::create_dir(&home).expect("isolated home");
    let binary = dir.path().join("discuss");
    std::fs::copy(env!("CARGO_BIN_EXE_discuss"), &binary).expect("copy built binary as installed");
    let (requests_tx, requests_rx) = mpsc::unbounded_channel();
    let (events, _) = broadcast::channel(64);
    let mut relay = Relay::start_with_viewer(
        None,
        Some(Viewer {
            requests: requests_tx,
            events: events.clone(),
        }),
    )
    .await;
    // Hundreds of realistic Markdown blocks in two files exercise the actual
    // whole seeded HTML response, not merely the smaller /api/state payload.
    let large = (0..320).map(|i| format!("\n## Check {i}\n\nReview a deployment with several independent checks and keep this paragraph searchable. {}\n", "status ".repeat(90))).collect::<String>();
    let first = dir.path().join("notes.md");
    let second = dir.path().join("checklist.md");
    std::fs::write(
        &first,
        format!("# First file\n\nRollout checks and notes.\n{large}"),
    )
    .expect("first file");
    std::fs::write(
        &second,
        "# Release checklist\n\nCheck the installed binary.\n",
    )
    .expect("second file");
    let mut child = Command::new(&binary)
        .args(["--share", "--no-open", "--no-save"])
        .arg(&first)
        .arg(&second)
        .current_dir(dir.path())
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("XDG_CONFIG_HOME", &home)
        .env("DISCUSS_RELAY_URL", &relay.url)
        .env("PATH", "")
        .env_remove("DISCUSS_SHARE")
        .env_remove("DISCUSS_LOG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn copied CLI");
    let mut stdout = BufReader::new(child.stdout.take().expect("CLI stdout")).lines();
    let started: Value = serde_json::from_str(
        &timeout(Duration::from_secs(20), stdout.next_line())
            .await
            .expect("CLI readiness")
            .expect("read CLI stdout")
            .expect("session.started"),
    )
    .expect("session event JSON");
    assert_eq!(started["kind"], "session.started");
    assert_eq!(started["payload"]["publicUrl"], relay.public_origin);
    let local = started["payload"]["url"]
        .as_str()
        .expect("loopback agent URL");
    assert!(local.starts_with("http://127.0.0.1:"), "{local}");
    let publisher = relay.publisher().await;
    let bridge = tokio::spawn(serve_viewers(publisher, requests_rx, events));
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/browser/review-ui-shared.mjs");
    let output = timeout(
        Duration::from_secs(120),
        Command::new("node")
            .kill_on_drop(true)
            .arg("--test")
            .arg(script)
            .env("SHARED_VIEWER_URL", &relay.public_origin)
            .env("SHARED_LOCAL_URL", local)
            .env("SHARED_RELAY_URL", &relay.url)
            .env("SHARED_RESPONSE_LIMIT", MAX_RESPONSE_BODY_BYTES.to_string())
            .output(),
    )
    .await
    .expect("Playwright test timeout")
    .expect("run Node browser fixture");
    if !output.status.success() {
        panic!(
            "browser fixture failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    eprintln!("{}", String::from_utf8_lossy(&output.stdout));
    timeout(Duration::from_secs(10), bridge)
        .await
        .expect("publisher bridge ends after Done")
        .expect("bridge task");
    assert!(
        timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("CLI exits after Done")
            .expect("CLI status")
            .success()
    );
}
