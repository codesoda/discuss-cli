use std::collections::HashMap;
use std::fs;
use std::future::pending;
use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use discuss::assets;
use discuss::state::{
    Draft, NewThreadDraftKey, Resolution, State, Thread, ThreadId, ThreadKind, default_file_id,
};
use discuss::{
    AppState, BroadcastEvent, DiscussError, EventBus, EventEmitter, EventKind, Transcript,
    VerdictConfig, VerdictOption, VerdictStyle, bind_loopback_listeners, serve, serve_with_ready,
};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{Barrier, oneshot};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message as WsMessage;

#[tokio::test]
async fn get_root_renders_template_and_shutdown_completes() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Review Plan\n\nBody text.");
    let mut shutdown_rx = app_state.subscribe_shutdown();
    let (shutdown_tx, shutdown_rx_signal) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx_signal.await;
    }));

    wait_for_server(addr).await;

    let response = get_root(addr).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(
        response
            .to_ascii_lowercase()
            .contains("content-type: text/html; charset=utf-8")
    );
    assert!(
        response
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    assert!(
        doc_content(response_body(&response))
            .contains("<h1 data-anchor-idx=\"1\">Review Plan</h1>")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), shutdown_rx.changed())
        .await
        .expect("shutdown signal within timeout")
        .expect("shutdown sender still active");
    assert!(*shutdown_rx.borrow());

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn shutdown_allows_started_request_to_complete() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Started Request");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut stream = TcpStream::connect(addr)
        .await
        .expect("connect before shutdown");
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .await
        .expect("write request before shutdown");
    sleep(Duration::from_millis(20)).await;

    shutdown_tx.send(()).expect("send shutdown signal");

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    assert!(response.starts_with("HTTP/1.1 200"));

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_root_seeds_current_state_for_reload() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# State Seed");
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-one", 1));
        state.add_thread(thread("u-two", 4));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_root(addr).await;
    let initial_state = initial_state_script(response_body(&response));

    assert!(initial_state.contains("\"u-one\""));
    assert!(initial_state.contains("\"u-two\""));
    assert!(
        doc_content(response_body(&response)).contains("<h1 data-anchor-idx=\"1\">State Seed</h1>")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_state_returns_empty_snapshot_json() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/api/state").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(
        response_json(&response),
        json!({
            "threads": [],
            "replies": {},
            "takes": {},
            "resolutions": {},
            "files": [],
            "fileSourceVersions": {},
            "drafts": {
                "newThread": {},
                "followup": {}
            },
            "sourceVersion": 0,
            "reviewRevision": 0,
            "voiceNotesEnabled": false
        })
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_state_returns_seeded_threads() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-state", 2));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/api/state").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let state = response_json(&response);

    assert_eq!(state["threads"][0]["id"], "u-state");
    assert_eq!(state["threads"][0]["anchorStart"], 2);
    assert_eq!(state["threads"][0]["text"], "thread u-state");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

fn idle_test_app_state(bus: Arc<EventBus>, stdout: Arc<Mutex<Vec<u8>>>) -> AppState {
    AppState::new(
        State::new_shared(),
        bus,
        Arc::new(EventEmitter::boxed(SharedWriter(stdout))),
    )
    .with_idle_timeout_secs(1)
}

async fn stop_server(
    shutdown_tx: oneshot::Sender<()>,
    server: tokio::task::JoinHandle<discuss::Result<()>>,
) {
    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn idle_timer_emits_prompt_suggest_done_once_per_quiet_stretch() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let events = wait_for_stdout_events(&stdout, 1, Duration::from_secs(3)).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], EventKind::PromptSuggestDone.to_string());
    assert!(
        events[0]["payload"]["idle_for_secs"]
            .as_u64()
            .expect("idle_for_secs should be an integer")
            >= 1
    );

    sleep(Duration::from_millis(2500)).await;
    assert_eq!(stdout_events(&stdout).len(), 1);

    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn idle_prompt_fires_again_after_new_activity() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;
    wait_for_stdout_events(&stdout, 1, Duration::from_secs(3)).await;

    // Opening and closing a review page is activity.
    drop(open_page_socket(addr).await);

    let events = wait_for_stdout_events(&stdout, 2, Duration::from_secs(3)).await;
    assert_eq!(events.len(), 2);

    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn open_page_event_stream_prevents_idle_prompt() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let page = open_page_socket(addr).await;

    sleep(Duration::from_secs(3)).await;
    assert!(stdout_string(&stdout).is_empty());

    drop(page);
    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn closed_page_event_stream_emits_one_idle_prompt() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let bus = Arc::new(EventBus::new(16));
    let app_state = idle_test_app_state(bus.clone(), stdout.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let page = open_page_socket(addr).await;
    sleep(Duration::from_millis(1500)).await;
    assert!(stdout_string(&stdout).is_empty());

    drop(page);

    let events = wait_for_stdout_events(&stdout, 1, Duration::from_secs(4)).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], EventKind::PromptSuggestDone.to_string());

    sleep(Duration::from_millis(2500)).await;
    assert_eq!(stdout_events(&stdout).len(), 1);

    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn silent_page_socket_stops_counting_as_an_open_page() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone())
        .with_page_ping_interval(Duration::from_millis(100));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    // The connection stays open, but nothing reads it, so no ping is ever
    // answered. This is what a sleeping laptop looks like to the server.
    let silent_page = open_page_socket(addr).await;

    let events = wait_for_stdout_events(&stdout, 1, Duration::from_secs(4)).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], EventKind::PromptSuggestDone.to_string());

    drop(silent_page);
    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn page_socket_that_answers_pings_keeps_counting_as_an_open_page() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone())
        .with_page_ping_interval(Duration::from_millis(100));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    // Reading the socket makes the client answer each ping, as a browser does.
    let mut page = open_page_socket(addr).await;
    let reader = tokio::spawn(async move { while page.next().await.is_some() {} });

    sleep(Duration::from_secs(3)).await;
    assert!(stdout_string(&stdout).is_empty());

    reader.abort();
    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn agent_event_stream_does_not_count_as_open_page() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = idle_test_app_state(Arc::new(EventBus::new(16)), stdout.clone());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut agent = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut agent, "\r\n\r\n").await;
    assert!(headers.starts_with("HTTP/1.1 200"));

    let events = wait_for_stdout_events(&stdout, 1, Duration::from_secs(3)).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], EventKind::PromptSuggestDone.to_string());

    drop(agent);
    stop_server(shutdown_tx, server).await;
}

#[tokio::test]
async fn page_socket_streams_events_and_closes_on_shutdown() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    let bus = app_state.bus.clone();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut page = open_page_socket(addr).await;
    assert_eq!(next_page_event(&mut page).await["kind"], "stream.sync");
    bus.publish(BroadcastEvent {
        kind: "source.updated".to_string(),
        payload: json!({ "fileId": "f-1" }),
    });
    assert_eq!(
        next_page_event(&mut page).await,
        json!({ "kind": "source.updated", "payload": { "fileId": "f-1" } })
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    let closed = timeout(Duration::from_secs(1), page.next())
        .await
        .expect("socket closes when the server shuts down");
    assert!(
        matches!(closed, None | Some(Ok(WsMessage::Close(_))) | Some(Err(_))),
        "unexpected message at shutdown: {closed:?}"
    );
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn page_socket_rejects_other_origins_but_allows_the_ui_and_originless_clients() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, std::future::pending()));
    wait_for_server(addr).await;
    let host = addr.to_string();

    let cross_origin =
        page_socket_handshake(addr, &host, &[("Origin", "https://attacker.example")]).await;
    assert!(cross_origin.starts_with("HTTP/1.1 403"), "{cross_origin}");

    let rebound = page_socket_handshake(
        addr,
        "attacker.example",
        &[("Origin", "http://attacker.example")],
    )
    .await;
    assert!(
        rebound.starts_with("HTTP/1.1 403"),
        "forged matching Host/Origin must not open the page socket: {rebound}"
    );

    let originless_browser =
        page_socket_handshake(addr, &host, &[("Sec-Fetch-Site", "cross-site")]).await;
    assert!(
        originless_browser.starts_with("HTTP/1.1 403"),
        "{originless_browser}"
    );

    let origin = format!("http://{addr}");
    let same_origin = page_socket_handshake(addr, &host, &[("Origin", &origin)]).await;
    assert!(same_origin.starts_with("HTTP/1.1 101"), "{same_origin}");

    drop(open_page_socket(addr).await);

    server.abort();
}

#[tokio::test]
async fn idle_timeout_zero_disables_prompt_suggest_done_event() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_idle_timeout_secs(0);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;
    sleep(Duration::from_millis(1200)).await;

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_events_streams_published_broadcast_event() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    let bus = app_state.bus.clone();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut stream = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut stream, "\r\n\r\n").await;
    assert!(headers.starts_with("HTTP/1.1 200"));
    assert_sse_headers(&headers);

    bus.publish(BroadcastEvent {
        kind: "thread.created".to_string(),
        payload: json!({ "threadId": "u-1" }),
    });

    let event = read_until(&mut stream, "\n\n").await;
    assert!(event.contains("event: thread.created"));
    assert!(event.contains("data: {\"threadId\":\"u-1\"}"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn page_review_stream_revisions_match_committed_snapshots_and_agent_stream_is_unchanged() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(32));
    let app_state = AppState::new(
        state.clone(),
        bus,
        Arc::new(EventEmitter::boxed(SharedWriter(Arc::new(Mutex::new(
            Vec::new(),
        ))))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let mut page = open_page_socket(addr).await;
    assert_eq!(
        next_page_event(&mut page).await,
        json!({"kind": "stream.sync", "payload": {"reviewRevision": 0}})
    );
    let mut agent = open_get_path(addr, "/api/events").await;
    assert_sse_headers(&read_sse_headers(&mut agent).await);
    assert_eq!(
        response_json(&get_path(addr, "/api/state").await)["reviewRevision"],
        0
    );

    let actions = [
        (
            "thread.created",
            "POST",
            "/api/threads",
            r#"{"anchorStart":2,"anchorEnd":2,"snippet":"line","text":"question"}"#,
        ),
        (
            "reply.added",
            "POST",
            "/api/threads/u-1/replies",
            r#"{"text":"answer"}"#,
        ),
        (
            "take.added",
            "POST",
            "/api/threads/u-1/takes",
            r#"{"text":"agent take"}"#,
        ),
        (
            "thread.resolved",
            "POST",
            "/api/threads/u-1/resolve",
            r#"{"decision":"accepted"}"#,
        ),
        (
            "thread.unresolved",
            "POST",
            "/api/threads/u-1/unresolve",
            "",
        ),
        (
            "draft.updated",
            "POST",
            "/api/drafts/new-thread",
            r#"{"anchorStart":4,"anchorEnd":4,"text":"draft"}"#,
        ),
        (
            "draft.cleared",
            "DELETE",
            "/api/drafts/new-thread",
            r#"{"anchorStart":4,"anchorEnd":4}"#,
        ),
        (
            "draft.updated",
            "POST",
            "/api/drafts/followup",
            r#"{"threadId":"u-1","text":"draft reply"}"#,
        ),
        (
            "draft.cleared",
            "DELETE",
            "/api/drafts/followup",
            r#"{"threadId":"u-1"}"#,
        ),
        ("thread.deleted", "DELETE", "/api/threads/u-1", ""),
    ];
    for (index, (kind, method, path, body)) in actions.into_iter().enumerate() {
        let response = match (method, body.is_empty()) {
            ("POST", true) => post_path_no_body(addr, path).await,
            ("POST", false) => post_json_path(addr, path, body).await,
            ("DELETE", true) => delete_path(addr, path).await,
            ("DELETE", false) => delete_json_path(addr, path, body).await,
            _ => unreachable!(),
        };
        assert!(response.starts_with("HTTP/1.1 200"), "{path}: {response}");
        let revision = (index + 1) as u64;
        let snapshot = response_json(&get_path(addr, "/api/state").await);
        assert_eq!(snapshot["reviewRevision"], revision, "{path}");
        let mut served_state = snapshot.clone();
        served_state
            .as_object_mut()
            .expect("snapshot object")
            .remove("voiceNotesEnabled");
        assert_eq!(
            serde_json::to_value(state.read().expect("state lock").snapshot())
                .expect("snapshot JSON"),
            served_state,
            "snapshot must capture its revision with committed review data"
        );

        let page_event = next_page_event(&mut page).await;
        assert_eq!(page_event["kind"], kind, "{page_event}");
        let page_payload = page_event["payload"].clone();
        assert_eq!(page_payload["reviewRevision"], revision, "{page_event}");
        let agent_event = read_sse_frame(&mut agent).await;
        assert!(
            agent_event.contains(&format!("event: {kind}")),
            "{agent_event}"
        );
        let mut expected_agent_payload = page_payload;
        expected_agent_payload
            .as_object_mut()
            .expect("object payload")
            .remove("reviewRevision");
        assert_eq!(sse_data_json(&agent_event), expected_agent_payload);
    }

    let invalid = post_json_path(addr, "/api/threads", r#"{"text":"missing anchor"}"#).await;
    assert!(invalid.starts_with("HTTP/1.1 400"));
    assert_eq!(
        response_json(&get_path(addr, "/api/state").await)["reviewRevision"],
        10
    );

    // Agent thread creation commits both the thread and its opening take.
    let created = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":3,"anchorEnd":3,"snippet":"line","text":"opening take","kind":"agent"}"#,
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 200"));
    for (revision, kind) in [(11, "thread.created"), (12, "take.added")] {
        let event = next_page_event(&mut page).await;
        assert_eq!(event["kind"], kind, "{event}");
        assert_eq!(event["payload"]["reviewRevision"], revision);
        let agent_event = read_sse_frame(&mut agent).await;
        assert!(
            agent_event.contains(&format!("event: {kind}")),
            "{agent_event}"
        );
        assert!(sse_data_json(&agent_event).get("reviewRevision").is_none());
    }
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["reviewRevision"], 12);
    assert_eq!(
        snapshot["takes"]["a-1"]
            .as_array()
            .expect("opening take")
            .len(),
        1
    );
    let page_html = get_root(addr).await;
    assert!(
        initial_state_script(response_body(&page_html)).contains("\"reviewRevision\":12"),
        "page seed must have the same revision"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits")
        .expect("server task")
        .expect("server result");
}

#[tokio::test(flavor = "current_thread")]
async fn page_stream_reports_forced_broadcast_lag_with_authoritative_revision() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(2));
    let app_state = AppState::new(
        state.clone(),
        bus.clone(),
        Arc::new(EventEmitter::boxed(SharedWriter(Arc::new(Mutex::new(
            Vec::new(),
        ))))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let mut page = open_page_socket(addr).await;
    assert_eq!(
        next_page_event(&mut page).await["payload"]["reviewRevision"],
        0
    );

    // No await between commits: the single-threaded page socket cannot drain capacity two.
    for index in 0..5 {
        let mut guard = state.write().expect("state lock");
        guard.add_thread(thread(&format!("u-lag-{index}"), index + 1));
        bus.publish_review(
            BroadcastEvent {
                kind: "thread.created".to_string(),
                payload: json!({"id": format!("u-lag-{index}")}),
            },
            guard.review_revision(),
        );
    }
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["reviewRevision"], 5);
    assert_eq!(snapshot["threads"].as_array().expect("threads").len(), 5);
    let sync = next_page_event(&mut page).await;
    assert_eq!(sync["kind"], "stream.sync", "{sync}");
    assert_eq!(
        sync["payload"]["reviewRevision"],
        snapshot["reviewRevision"]
    );
    for revision in [4, 5] {
        let retained = next_page_event(&mut page).await;
        assert_eq!(retained["kind"], "thread.created", "{retained}");
        assert_eq!(retained["payload"]["reviewRevision"], revision);
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits")
        .expect("server task")
        .expect("server result");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_resolution_and_draft_events_follow_commit_order() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    state
        .write()
        .expect("state lock")
        .add_thread(thread("u-order", 2));
    let app_state = AppState::new(
        state,
        Arc::new(EventBus::new(32)),
        Arc::new(EventEmitter::boxed(SharedWriter(Arc::new(Mutex::new(
            Vec::new(),
        ))))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let mut page = open_page_socket(addr).await;
    assert_eq!(
        next_page_event(&mut page).await["payload"]["reviewRevision"],
        1
    );

    let barrier = Arc::new(Barrier::new(5));
    let mut requests = Vec::new();
    for (path, body, method) in [
        (
            "/api/threads/u-order/resolve",
            r#"{"decision":"accepted"}"#,
            "POST",
        ),
        ("/api/threads/u-order/unresolve", "", "POST"),
        (
            "/api/drafts/followup",
            r#"{"threadId":"u-order","text":"pending"}"#,
            "POST",
        ),
        (
            "/api/drafts/followup",
            r#"{"threadId":"u-order"}"#,
            "DELETE",
        ),
    ] {
        let gate = barrier.clone();
        requests.push(tokio::spawn(async move {
            gate.wait().await;
            let response = match (method, body.is_empty()) {
                ("POST", true) => post_path_no_body(addr, path).await,
                ("POST", false) => post_json_path(addr, path, body).await,
                ("DELETE", _) => delete_json_path(addr, path, body).await,
                _ => unreachable!(),
            };
            assert!(response.starts_with("HTTP/1.1 200"), "{path}: {response}");
        }));
    }
    barrier.wait().await;
    for request in requests {
        request.await.expect("mutation task");
    }

    let mut resolved = false;
    let mut draft_text = None;
    for revision in 2..=5 {
        let event = next_page_event(&mut page).await;
        let payload = &event["payload"];
        assert_eq!(
            payload["reviewRevision"], revision,
            "publication must follow commits: {event}"
        );
        match event["kind"].as_str() {
            Some("thread.resolved") => resolved = true,
            Some("thread.unresolved") => resolved = false,
            Some("draft.updated") => {
                draft_text = Some(payload["text"].as_str().expect("draft text").to_string());
            }
            Some("draft.cleared") => draft_text = None,
            _ => panic!("unexpected event: {event}"),
        }
    }
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["reviewRevision"], 5);
    assert_eq!(
        !snapshot["resolutions"]
            .as_object()
            .expect("resolutions")
            .is_empty(),
        resolved
    );
    assert_eq!(
        snapshot["drafts"]["followup"]["u-order"]["text"].as_str(),
        draft_text.as_deref()
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits")
        .expect("server task")
        .expect("server result");
}

#[tokio::test]
async fn api_events_disconnect_does_not_break_new_connections() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    let bus = app_state.bus.clone();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut first = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut first, "\r\n\r\n").await;
    assert_sse_headers(&headers);
    drop(first);

    let mut second = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut second, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    bus.publish(BroadcastEvent {
        kind: "take.added".to_string(),
        payload: json!({ "threadId": "u-2" }),
    });

    let event = read_until(&mut second, "\n\n").await;
    assert!(event.contains("event: take.added"));
    assert!(event.contains("data: {\"threadId\":\"u-2\"}"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn api_events_stream_ends_cleanly_on_shutdown() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut stream = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut stream, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    shutdown_tx.send(()).expect("send shutdown signal");
    let mut response_tail = String::new();
    timeout(
        Duration::from_secs(1),
        stream.read_to_string(&mut response_tail),
    )
    .await
    .expect("sse stream closes within timeout")
    .expect("read sse response tail");

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_creates_thread_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":2,"anchorEnd":4,"snippet":"selected text","text":"Needs clarification"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["id"], "u-1");
    assert!(body["createdAt"].as_str().is_some());

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    assert_eq!(snapshot.threads.len(), 1);
    assert_eq!(snapshot.threads[0].id, ThreadId("u-1".to_string()));
    assert_eq!(snapshot.threads[0].anchor_start, 2);
    assert_eq!(snapshot.threads[0].anchor_end, 4);
    assert_eq!(snapshot.threads[0].snippet, "selected text");
    assert_eq!(snapshot.threads[0].text, "Needs clarification");

    assert_eq!(body["kind"], Value::Null);
    assert!(
        body.get("takeId").is_none(),
        "user threads must not carry a takeId: {body}"
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.created"));
    assert!(sse_event.contains("\"id\":\"u-1\""));
    assert!(sse_event.contains("\"anchorStart\":2"));
    assert!(sse_event.contains("\"text\":\"Needs clarification\""));

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadCreated.to_string());
    assert_eq!(emitted["payload"]["id"], "u-1");
    assert_eq!(emitted["payload"]["anchorStart"], 2);
    assert_eq!(emitted["payload"]["anchorEnd"], 4);
    assert_eq!(emitted["payload"]["snippet"], "selected text");
    assert_eq!(emitted["payload"]["text"], "Needs clarification");
    assert_eq!(emitted["payload"]["createdAt"], body["createdAt"]);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_round_trips_line_range_for_code_block_threads() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":7,"anchorEnd":7,"snippet":"fn main()","text":"why?","lineRange":{"start":3,"end":5}}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    assert_eq!(
        snapshot.threads[0].line_range,
        Some(discuss::state::LineRange { start: 3, end: 5 })
    );

    let stdout_text = stdout_string(&stdout);
    let emitted: Value = serde_json::from_str(stdout_text.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["payload"]["lineRange"]["start"], 3);
    assert_eq!(emitted["payload"]["lineRange"]["end"], 5);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_rejects_invalid_line_range() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":7,"anchorEnd":7,"snippet":"x","text":"y","lineRange":{"start":5,"end":3}}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert!(response.contains("validation_error"));

    let zero_start = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":7,"anchorEnd":7,"snippet":"x","text":"y","lineRange":{"start":0,"end":2}}"#,
    )
    .await;
    assert!(zero_start.starts_with("HTTP/1.1 400"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_returns_structured_400_for_bad_json() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/threads", r#"{"anchorStart":2"#).await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "bad_request");
    assert!(body["error"]["message"].as_str().is_some());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_with_kind_agent_creates_prefixed_thread_with_initial_take() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":2,"anchorEnd":4,"snippet":"Rollout plan","text":"I rewrote this; verify the ordering.","kind":"agent"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let body = response_json(&response);
    assert_eq!(body["id"], "a-1");
    assert_eq!(body["takeId"], "t-1");

    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["threads"][0]["id"], "a-1");
    assert_eq!(snapshot["threads"][0]["kind"], "agent");
    assert_eq!(snapshot["threads"][0]["text"], "");
    assert_eq!(
        snapshot["takes"]["a-1"][0]["text"],
        "I rewrote this; verify the ordering."
    );
    assert_eq!(snapshot["takes"]["a-1"][0]["id"], "t-1");

    // Resolving an agent annotation is the per-annotation approval gesture.
    let resolve = post_json_path(
        addr,
        "/api/threads/a-1/resolve",
        r#"{"decision":"reviewed"}"#,
    )
    .await;
    assert!(resolve.starts_with("HTTP/1.1 200"), "response: {resolve}");

    // Exactly thread.created and thread.resolved on stdout; the opening take
    // stays SSE-only like every other take.
    let events = wait_for_stdout_events(&stdout, 2, Duration::from_secs(1)).await;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0]["kind"], "thread.created");
    assert_eq!(events[0]["payload"]["id"], "a-1");
    assert_eq!(events[0]["payload"]["kind"], "agent");
    assert_eq!(events[0]["payload"]["text"], "");
    assert_eq!(events[1]["kind"], "thread.resolved");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_agent_broadcasts_thread_created_then_take_added() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"intro","text":"Leading take","kind":"agent"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // Both events may arrive in one chunk; read until the take payload shows
    // up and assert the broadcast order within the stream.
    let stream = read_until(&mut sse, "\"text\":\"Leading take\"").await;
    let created_at = stream
        .find("event: thread.created")
        .expect("thread.created on SSE stream");
    let take_at = stream
        .find("event: take.added")
        .expect("take.added on SSE stream");
    assert!(created_at < take_at, "stream: {stream}");
    assert!(stream.contains("\"id\":\"a-1\""));
    assert!(stream.contains("\"kind\":\"agent\""));
    assert!(stream.contains("\"threadId\":\"a-1\""));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_rejects_unknown_or_prepopulated_kind() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for kind in ["prepopulated", "bogus"] {
        let body = json!({
            "anchorStart": 1,
            "anchorEnd": 1,
            "snippet": "x",
            "text": "y",
            "kind": kind
        });
        let response = post_json_path(addr, "/api/threads", &body.to_string()).await;
        assert!(
            response.starts_with("HTTP/1.1 400"),
            "kind {kind}: {response}"
        );
        assert_eq!(response_json(&response)["error"]["code"], "bad_request");
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_agent_requires_non_empty_text() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"x","text":"   ","kind":"agent"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "validation_error");
    assert_eq!(
        body["error"]["message"],
        "agent thread text must not be empty"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn agent_and_user_thread_id_counters_are_independent() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let user = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"x","text":"user first"}"#,
    )
    .await;
    assert_eq!(response_json(&user)["id"], "u-1");

    let agent = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":2,"anchorEnd":2,"snippet":"y","text":"agent second","kind":"agent"}"#,
    )
    .await;
    assert_eq!(response_json(&agent)["id"], "a-1");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_thread_soft_deletes_agent_threads() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread_with_kind("a-1", 2, ThreadKind::Agent));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = delete_path(addr, "/api/threads/a-1").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_eq!(response_json(&response)["ok"], true);

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    assert!(snapshot.threads.is_empty());

    let events = wait_for_stdout_events(&stdout, 1, Duration::from_secs(1)).await;
    assert_eq!(events[0]["kind"], "thread.deleted");
    assert_eq!(events[0]["payload"]["threadId"], "a-1");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_replies_appends_reply_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-reply".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-reply", 2));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/threads/u-reply/replies",
        r#"{"text":"Follow-up question"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["id"], "r-1");
    assert_eq!(body["threadId"], "u-reply");
    assert_eq!(body["text"], "Follow-up question");
    assert!(body["createdAt"].as_str().is_some());

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    let replies = snapshot
        .replies
        .get(&thread_id)
        .expect("thread should have replies");
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].id, "r-1");
    assert_eq!(replies[0].thread_id, thread_id);
    assert_eq!(replies[0].text, "Follow-up question");

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: reply.added"));
    assert!(sse_event.contains("\"id\":\"r-1\""));
    assert!(sse_event.contains("\"threadId\":\"u-reply\""));
    assert!(sse_event.contains("\"text\":\"Follow-up question\""));

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ReplyAdded.to_string());
    assert_eq!(emitted["payload"]["id"], "r-1");
    assert_eq!(emitted["payload"]["threadId"], "u-reply");
    assert_eq!(emitted["payload"]["text"], "Follow-up question");
    assert_eq!(emitted["payload"]["createdAt"], body["createdAt"]);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_replies_returns_structured_404_for_unknown_thread() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response =
        post_json_path(addr, "/api/threads/missing/replies", r#"{"text":"Reply"}"#).await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_replies_returns_structured_400_for_empty_text() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-reply", 2));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/threads/u-reply/replies", r#"{"text":"   "}"#).await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "validation_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("text")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_takes_appends_take_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-take".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-take", 2));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/threads/u-take/takes",
        r#"{"text":"Agent recommends tightening this section"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["id"], "t-1");
    assert_eq!(body["threadId"], "u-take");
    assert_eq!(body["text"], "Agent recommends tightening this section");
    assert!(body["createdAt"].as_str().is_some());

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    let takes = snapshot
        .takes
        .get(&thread_id)
        .expect("thread should have takes");
    assert_eq!(takes.len(), 1);
    assert_eq!(takes[0].id, "t-1");
    assert_eq!(takes[0].thread_id, thread_id);
    assert_eq!(takes[0].text, "Agent recommends tightening this section");

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: take.added"));
    assert!(sse_event.contains("\"id\":\"t-1\""));
    assert!(sse_event.contains("\"threadId\":\"u-take\""));
    assert!(sse_event.contains("\"text\":\"Agent recommends tightening this section\""));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_takes_returns_structured_404_for_unknown_thread() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/threads/missing/takes", r#"{"text":"Take"}"#).await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_takes_returns_structured_400_for_empty_text() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process();
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-take", 2));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/threads/u-take/takes", r#"{"text":"   "}"#).await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "validation_error");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("text")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn thread_activity_is_ephemeral_validated_and_sse_only() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    state.write().unwrap().add_thread(thread("u-active", 2));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state.clone(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let mut sse = open_get_path(addr, "/api/events").await;
    assert_sse_headers(&read_until(&mut sse, "\r\n\r\n").await);

    for (path, body, expected) in [
        (
            "/api/threads/missing/activity",
            r#"{"status":"thinking"}"#,
            "404",
        ),
        (
            "/api/threads/u-active/activity",
            r#"{"status":"busy"}"#,
            "400",
        ),
        ("/api/threads/u-active/activity", r#"{}"#, "400"),
    ] {
        let response = post_json_path(addr, path, body).await;
        assert!(
            response.starts_with(&format!("HTTP/1.1 {expected}")),
            "{response}"
        );
    }
    for status in ["thinking", "replying", "idle"] {
        let response = post_json_path(
            addr,
            "/api/threads/u-active/activity",
            &format!(r#"{{"status":"{status}"}}"#),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"));
        let body = response_json(&response);
        assert_eq!(body["threadId"], "u-active");
        assert_eq!(body["status"], status);
        if status == "idle" {
            assert!(body["expiresAt"].is_null());
        } else {
            let expiry =
                chrono::DateTime::parse_from_rfc3339(body["expiresAt"].as_str().unwrap()).unwrap();
            let remaining = expiry
                .signed_duration_since(chrono::Utc::now())
                .num_seconds();
            assert!((118..=120).contains(&remaining), "{remaining}");
        }
        let event = read_until(&mut sse, "\n\n").await;
        assert!(event.contains("event: thread.activity"));
        assert!(event.contains(&format!("\"status\":\"{status}\"")));
    }
    assert!(stdout_string(&stdout).is_empty());
    assert!(state.read().unwrap().snapshot().resolutions.is_empty());
    state.write().unwrap().set_resolution(
        ThreadId("u-active".into()),
        Resolution {
            decision: None,
            resolved_by: None,
            resolved_at: chrono::Utc::now(),
        },
    );
    let response = post_json_path(
        addr,
        "/api/threads/u-active/activity",
        r#"{"status":"thinking"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 409"), "{response}");
    assert_eq!(response_json(&response)["error"]["code"], "thread_resolved");
    assert!(stdout_string(&stdout).is_empty());
    shutdown_tx.send(()).unwrap();
    timeout(Duration::from_secs(1), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn post_api_thread_resolve_sets_and_replaces_resolution_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-resolve".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-resolve", 2));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/threads/u-resolve/resolve",
        r#"{"decision":"accepted"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["decision"], "accepted");
    assert!(body["resolvedAt"].as_str().is_some());

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    assert_eq!(
        snapshot.resolutions[&thread_id].decision,
        Some("accepted".to_string())
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.resolved"));
    assert!(sse_event.contains("\"threadId\":\"u-resolve\""));
    assert!(sse_event.contains("\"decision\":\"accepted\""));

    let stdout_after_first = stdout_string(&stdout);
    assert_eq!(stdout_after_first.lines().count(), 1);
    let emitted: Value =
        serde_json::from_str(stdout_after_first.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadResolved.to_string());
    assert_eq!(emitted["payload"]["threadId"], "u-resolve");
    assert_eq!(emitted["payload"]["resolution"]["decision"], "accepted");
    assert_eq!(
        emitted["payload"]["resolution"]["resolvedAt"],
        body["resolvedAt"]
    );

    let invalid = post_json_path(
        addr,
        "/api/threads/u-resolve/resolve",
        r#"{"resolvedBy":"other"}"#,
    )
    .await;
    assert!(invalid.starts_with("HTTP/1.1 400"));
    assert_eq!(stdout_string(&stdout).lines().count(), 1);

    let response = post_json_path(
        addr,
        "/api/threads/u-resolve/resolve",
        r#"{"decision":"revised","resolvedBy":"agent"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["decision"], "revised");
    assert_eq!(body["resolvedBy"], "agent");

    let snapshot = state
        .read()
        .expect("state lock should not be poisoned")
        .snapshot();
    assert_eq!(
        snapshot.resolutions[&thread_id].decision,
        Some("revised".to_string())
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.resolved"));
    assert!(sse_event.contains("\"threadId\":\"u-resolve\""));
    assert!(sse_event.contains("\"decision\":\"revised\""));
    assert!(sse_event.contains("\"resolvedBy\":\"agent\""));

    let stdout_after_second = stdout_string(&stdout);
    assert_eq!(stdout_after_second.lines().count(), 2);
    let emitted: Value = serde_json::from_str(
        stdout_after_second
            .lines()
            .nth(1)
            .expect("second stdout event"),
    )
    .expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadResolved.to_string());
    assert_eq!(emitted["payload"]["threadId"], "u-resolve");
    assert_eq!(emitted["payload"]["resolution"]["decision"], "revised");
    assert_eq!(emitted["payload"]["resolution"]["resolvedBy"], "agent");
    assert_eq!(
        emitted["payload"]["resolution"]["resolvedAt"],
        body["resolvedAt"]
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_unresolve_clears_resolution_idempotently_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-unresolve".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-unresolve", 2));
        state_guard.set_resolution(
            thread_id.clone(),
            Resolution {
                resolved_by: None,
                decision: Some("accepted".to_string()),
                resolved_at: timestamp(1),
            },
        );
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(addr, "/api/threads/u-unresolve/unresolve", "").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .resolutions
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.unresolved"));
    assert!(sse_event.contains("\"threadId\":\"u-unresolve\""));

    let stdout_after_first = stdout_string(&stdout);
    assert_eq!(stdout_after_first.lines().count(), 1);
    let emitted: Value =
        serde_json::from_str(stdout_after_first.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadUnresolved.to_string());
    assert_eq!(emitted["payload"]["threadId"], "u-unresolve");

    let response = post_json_path(addr, "/api/threads/u-unresolve/unresolve", "").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .resolutions
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.unresolved"));
    assert!(sse_event.contains("\"threadId\":\"u-unresolve\""));

    let stdout_after_second = stdout_string(&stdout);
    assert_eq!(stdout_after_second.lines().count(), 2);
    let emitted: Value = serde_json::from_str(
        stdout_after_second
            .lines()
            .nth(1)
            .expect("second stdout event"),
    )
    .expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadUnresolved.to_string());
    assert_eq!(emitted["payload"]["threadId"], "u-unresolve");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_thread_soft_deletes_user_thread_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-delete", 2));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = delete_path(addr, "/api/threads/u-delete").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .threads
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: thread.deleted"));
    assert!(sse_event.contains("\"threadId\":\"u-delete\""));

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::ThreadDeleted.to_string());
    assert_eq!(emitted["payload"]["threadId"], "u-delete");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_thread_rejects_prepopulated_thread_without_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread_with_kind("p-delete", 2, ThreadKind::Prepopulated));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = delete_path(addr, "/api/threads/p-delete").await;
    assert!(response.starts_with("HTTP/1.1 403"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "prepopulated_thread");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("p-delete")
    );
    assert_eq!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .threads
            .len(),
        1
    );

    assert_no_sse_event(&mut sse).await;
    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_thread_returns_structured_404_for_unknown_thread() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = delete_path(addr, "/api/threads/missing").await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );
    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_drafts_new_thread_upserts_replaces_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/drafts/new-thread",
        r#"{"anchorStart":2,"anchorEnd":4,"text":"First draft"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["scope"], "newThread");
    assert_eq!(body["anchorStart"], 2);
    assert_eq!(body["anchorEnd"], 4);
    assert_eq!(body["text"], "First draft");
    assert!(body["updatedAt"].as_str().is_some());

    assert_eq!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .new_thread[&NewThreadDraftKey::new(default_file_id(), 2, 4)]
            .text,
        "First draft"
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.updated"));
    assert!(sse_event.contains("\"scope\":\"newThread\""));
    assert!(sse_event.contains("\"anchorStart\":2"));
    assert!(sse_event.contains("\"anchorEnd\":4"));
    assert!(sse_event.contains("\"text\":\"First draft\""));

    assert!(stdout_string(&stdout).is_empty());

    let response = post_json_path(
        addr,
        "/api/drafts/new-thread",
        r#"{"anchorStart":2,"anchorEnd":4,"text":"Revised draft"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["text"], "Revised draft");
    assert_eq!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .new_thread[&NewThreadDraftKey::new(default_file_id(), 2, 4)]
            .text,
        "Revised draft"
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.updated"));
    assert!(sse_event.contains("\"text\":\"Revised draft\""));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_drafts_new_thread_whitespace_text_clears_draft() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.upsert_new_thread_draft(
            NewThreadDraftKey::new(default_file_id(), 5, 7),
            draft("stashed draft", 1),
        );
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/drafts/new-thread",
        r#"{"anchorStart":5,"anchorEnd":7,"text":"   "}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .new_thread
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"scope\":\"newThread\""));
    assert!(sse_event.contains("\"anchorStart\":5"));
    assert!(sse_event.contains("\"anchorEnd\":7"));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_drafts_new_thread_clears_idempotently_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.upsert_new_thread_draft(
            NewThreadDraftKey::new(default_file_id(), 8, 9),
            draft("delete me", 1),
        );
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = delete_json_path(
        addr,
        "/api/drafts/new-thread",
        r#"{"anchorStart":8,"anchorEnd":9}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .new_thread
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"anchorStart\":8"));
    assert!(sse_event.contains("\"anchorEnd\":9"));

    let response = delete_json_path(
        addr,
        "/api/drafts/new-thread",
        r#"{"anchorStart":8,"anchorEnd":9}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"anchorStart\":8"));
    assert!(sse_event.contains("\"anchorEnd\":9"));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_drafts_followup_upserts_replaces_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-followup".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-followup", 2));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/drafts/followup",
        r#"{"threadId":"u-followup","text":"First follow-up"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["scope"], "followup");
    assert_eq!(body["threadId"], "u-followup");
    assert_eq!(body["text"], "First follow-up");
    assert!(body["updatedAt"].as_str().is_some());

    assert_eq!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .followup[&thread_id]
            .text,
        "First follow-up"
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.updated"));
    assert!(sse_event.contains("\"scope\":\"followup\""));
    assert!(sse_event.contains("\"threadId\":\"u-followup\""));
    assert!(sse_event.contains("\"text\":\"First follow-up\""));

    assert!(stdout_string(&stdout).is_empty());

    let response = post_json_path(
        addr,
        "/api/drafts/followup",
        r#"{"threadId":"u-followup","text":"Revised follow-up"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["text"], "Revised follow-up");
    assert_eq!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .followup[&thread_id]
            .text,
        "Revised follow-up"
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.updated"));
    assert!(sse_event.contains("\"text\":\"Revised follow-up\""));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_drafts_followup_whitespace_text_clears_draft() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-followup".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-followup", 5));
        state_guard.upsert_followup_draft(thread_id.clone(), draft("stashed follow-up", 1));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response = post_json_path(
        addr,
        "/api/drafts/followup",
        r#"{"threadId":"u-followup","text":"   "}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .followup
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"scope\":\"followup\""));
    assert!(sse_event.contains("\"threadId\":\"u-followup\""));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn delete_api_drafts_followup_clears_idempotently_and_emits_events() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let thread_id = ThreadId("u-followup".to_string());
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-followup", 8));
        state_guard.upsert_followup_draft(thread_id, draft("delete me", 1));
    }
    let bus = Arc::new(EventBus::new(16));
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let emitter = Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone())));
    let app_state = AppState::new(state.clone(), bus, emitter);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let response =
        delete_json_path(addr, "/api/drafts/followup", r#"{"threadId":"u-followup"}"#).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));
    assert!(
        state
            .read()
            .expect("state lock should not be poisoned")
            .snapshot()
            .drafts
            .followup
            .is_empty()
    );

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"scope\":\"followup\""));
    assert!(sse_event.contains("\"threadId\":\"u-followup\""));

    let response =
        delete_json_path(addr, "/api/drafts/followup", r#"{"threadId":"u-followup"}"#).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(response_json(&response), json!({ "ok": true }));

    let sse_event = read_until(&mut sse, "\n\n").await;
    assert!(sse_event.contains("event: draft.cleared"));
    assert!(sse_event.contains("\"threadId\":\"u-followup\""));

    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn api_drafts_followup_returns_structured_404_for_unknown_thread() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    );
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/drafts/followup",
        r#"{"threadId":"missing","text":"Draft"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );

    let response =
        delete_json_path(addr, "/api/drafts/followup", r#"{"threadId":"missing"}"#).await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );
    assert!(stdout_string(&stdout).is_empty());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_drafts_new_thread_returns_structured_400_for_bad_json() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/drafts/new-thread", r#"{"anchorStart":2"#).await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "bad_request");
    assert!(body["error"]["message"].as_str().is_some());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_thread_resolution_routes_return_structured_404_for_unknown_thread() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response =
        post_json_path(addr, "/api/threads/missing/resolve", r#"{"decision":null}"#).await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );

    let response = post_json_path(addr, "/api/threads/missing/unresolve", "").await;
    assert!(response.starts_with("HTTP/1.1 404"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "not_found");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("missing")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_returns_structured_400_for_missing_fields() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/threads", r#"{"anchorStart":2}"#).await;
    assert!(response.starts_with("HTTP/1.1 400"));
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["error"]["code"], "bad_request");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message string")
            .contains("anchorEnd")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_done_emits_transcript_and_triggers_shutdown() {
    let addr = free_loopback_addr();
    let history_dir = tempfile::tempdir().expect("history tempdir");
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-done", 3));
    }
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state,
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source_path("docs/review:plan.md")
    .with_history_dir(history_dir.path())
    .with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/done", "").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(
        response_json(&response),
        json!({ "ok": true, "message": "transcript emitted" })
    );

    let followup_response = try_post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"late","text":"too late"}"#,
    )
    .await;
    if let Ok(response) = followup_response {
        assert!(
            response.starts_with("HTTP/1.1 503") || response.is_empty(),
            "expected 503 or closed connection during shutdown, got {response:?}"
        );
    }

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::SessionDone.to_string());
    let transcript: Transcript =
        serde_json::from_value(emitted["payload"].clone()).expect("payload is transcript");
    assert_eq!(transcript.threads.len(), 1);
    assert_eq!(transcript.threads[0].id, ThreadId("u-done".to_string()));
    assert_eq!(transcript.threads[0].anchor_start, 3);

    let archive_path = single_json_file(&history_dir.path().join("review_plan"));
    let archived: Value = serde_json::from_str(
        &fs::read_to_string(archive_path).expect("history archive should be readable"),
    )
    .expect("history archive JSON");
    assert_eq!(archived, emitted["payload"]);
}

#[tokio::test]
async fn post_api_done_history_write_failure_still_succeeds_and_shutdown_exits() {
    let addr = free_loopback_addr();
    let tempdir = tempfile::tempdir().expect("history tempdir");
    let blocked_history_root = tempdir.path().join("not-a-directory");
    fs::write(&blocked_history_root, "blocks create_dir_all")
        .expect("blocking file should be created");
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-done", 3));
    }
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state,
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source_path("review.md")
    .with_history_dir(&blocked_history_root)
    .with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/done", "").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);
    assert_eq!(
        response_json(&response),
        json!({ "ok": true, "message": "transcript emitted" })
    );

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::SessionDone.to_string());
    assert!(blocked_history_root.is_file());
}

#[tokio::test]
async fn post_api_done_no_save_emits_transcript_without_history_archive() {
    let addr = free_loopback_addr();
    let history_dir = tempfile::tempdir().expect("history tempdir");
    let state = State::new_shared();
    {
        let mut state_guard = state.write().expect("state lock should not be poisoned");
        state_guard.add_thread(thread("u-done", 3));
    }
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state,
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source_path("review.md")
    .with_history_dir(history_dir.path())
    .with_no_save(true)
    .with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/done", "").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_json_headers(&response);

    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let stdout = stdout_string(&stdout);
    assert_eq!(stdout.lines().count(), 1);
    let emitted: Value = serde_json::from_str(stdout.trim_end()).expect("stdout event JSON");
    assert_eq!(emitted["kind"], EventKind::SessionDone.to_string());
    assert!(
        !history_dir.path().join("review").exists(),
        "no_save should suppress history archive writes"
    );
}

#[tokio::test]
async fn post_api_done_with_verdict_config_accepts_valid_body_and_emits_verdict() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_no_save(true)
    .with_idle_timeout_secs(0)
    .with_verdict_config(Some(test_verdict_config()));
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/done",
        r#"{"verdict":{"optionId":"approved","feedback":"  ship it  "}}"#,
    )
    .await;

    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert_eq!(
        response_json(&response),
        json!({ "ok": true, "message": "transcript emitted" })
    );
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let stdout = stdout_string(&stdout);
    let events = stdout
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("stdout line should be JSON"))
        .collect::<Vec<_>>();
    assert_eq!(events.len(), 1, "expected one event, got {stdout}");
    assert_eq!(events[0]["kind"], "session.done");
    assert_eq!(events[0]["payload"]["verdict"]["optionId"], "approved");
    assert_eq!(events[0]["payload"]["verdict"]["label"], "Approve");
    assert_eq!(events[0]["payload"]["verdict"]["feedback"], "ship it");
    assert!(events[0]["payload"]["verdict"]["decidedAt"].is_string());
    assert_eq!(
        events[0]["payload"]["verdict"]["decidedAt"],
        events[0]["at"]
    );
}

#[tokio::test]
async fn get_api_state_includes_configured_verdict_config() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_idle_timeout_secs(0)
        .with_verdict_config(Some(test_verdict_config()));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["verdictConfig"]["prompt"], "Final verdict?");
    assert_eq!(state["verdictConfig"]["options"][0]["id"], "approved");
    assert_eq!(state["verdictConfig"]["options"][0]["style"], "positive");
    assert_eq!(
        state["verdictConfig"]["options"][1]["feedbackRequired"],
        true
    );

    shutdown_tx.send(()).expect("send shutdown");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_done_with_verdict_config_rejects_unknown_option_without_side_effects() {
    assert_verdict_rejection_is_noop_then_valid(
        r#"{"verdict":{"optionId":"missing","feedback":"nope"}}"#,
        "validation_error",
    )
    .await;
}

#[tokio::test]
async fn post_api_done_with_verdict_config_rejects_missing_body_without_side_effects() {
    assert_verdict_rejection_is_noop_then_valid("", "bad_request").await;
}

#[tokio::test]
async fn post_api_done_with_verdict_config_rejects_missing_required_feedback_without_side_effects()
{
    assert_verdict_rejection_is_noop_then_valid(
        r#"{"verdict":{"optionId":"declined","feedback":"   "}}"#,
        "validation_error",
    )
    .await;
}

#[tokio::test]
async fn post_api_done_without_verdict_config_ignores_stray_body() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_no_save(true)
    .with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/done", "not json at all").await;

    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert_eq!(
        response_json(&response),
        json!({ "ok": true, "message": "transcript emitted" })
    );
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
    assert!(stdout_string(&stdout).contains("session.done"));
}

#[tokio::test]
async fn post_api_done_without_verdict_config_accepts_browser_empty_request() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_no_save(true)
    .with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_path_no_body(addr, "/api/done").await;

    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    assert_eq!(
        response_json(&response),
        json!({ "ok": true, "message": "transcript emitted" })
    );
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
    assert!(stdout_string(&stdout).contains("session.done"));
}

#[tokio::test]
async fn busy_port_maps_to_port_in_use() {
    let listener = StdTcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind busy listener");
    let addr = listener.local_addr().expect("busy listener addr");

    let error = serve(addr, AppState::for_process(), pending())
        .await
        .expect_err("busy port should fail");

    assert!(matches!(
        error,
        DiscussError::PortInUse { port } if port == addr.port()
    ));
}

#[tokio::test]
async fn rejects_non_loopback_bind_addr() {
    let addr = SocketAddr::from(([0, 0, 0, 0], 0));

    let error = serve(addr, AppState::for_process(), pending())
        .await
        .expect_err("public bind addr should fail");

    assert!(matches!(
        error,
        DiscussError::ServerBindError { addr: rejected, .. } if rejected == addr
    ));
}

#[tokio::test]
async fn serve_with_ready_reports_listener_address_after_bind() {
    let requested_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
    let (ready_tx, ready_rx) = oneshot::channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve_with_ready(
        requested_addr,
        AppState::for_process(),
        async move {
            let _ = shutdown_rx.await;
        },
        move |listening_addr| {
            ready_tx
                .send(listening_addr)
                .expect("ready receiver should be active");
        },
    ));

    let listening_addr = timeout(Duration::from_secs(1), ready_rx)
        .await
        .expect("ready callback should run")
        .expect("ready callback should send address");
    assert_eq!(listening_addr.ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(listening_addr.port(), 0);

    let response = get_path(listening_addr, "/api/state").await;
    assert!(response.starts_with("HTTP/1.1 200"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn partial_bind_failure_releases_previously_bound_listeners() {
    let first_addr = free_loopback_addr();
    let occupied = StdTcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .expect("bind deliberately occupied listener");
    let occupied_addr = occupied.local_addr().expect("occupied listener addr");

    let error = bind_loopback_listeners(&[first_addr, occupied_addr])
        .await
        .expect_err("second bind should fail");
    assert!(matches!(
        error,
        DiscussError::PortInUse { port } if port == occupied_addr.port()
    ));

    let rebound = StdTcpListener::bind(first_addr)
        .expect("first listener should be released after partial bind failure");
    assert_eq!(rebound.local_addr().expect("rebound addr"), first_addr);
}

#[tokio::test]
async fn get_mermaid_js_asset_returns_bundled_bytes_with_cache_headers() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/assets/mermaid.min.js").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_js_headers(&response);
    assert!(response_body(&response).starts_with(&assets::mermaid_js()[..20]));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_mermaid_shim_asset_returns_bundled_shim() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/assets/mermaid-shim.js").await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert_js_headers(&response);
    let body = response_body(&response);
    assert!(body.contains("language-mermaid"));
    assert!(body.contains("/assets/mermaid.min.js"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn unknown_asset_path_returns_404() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/assets/nope.js").await;
    assert!(response.starts_with("HTTP/1.1 404"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

fn single_json_file(dir: &Path) -> PathBuf {
    let mut entries = fs::read_dir(dir)
        .expect("history source directory should exist")
        .map(|entry| entry.expect("history entry should be readable").path())
        .filter(|path| path.extension().and_then(|extension| extension.to_str()) == Some("json"))
        .collect::<Vec<_>>();
    entries.sort();

    assert_eq!(entries.len(), 1, "expected exactly one archive in {dir:?}");
    entries.remove(0)
}

#[tokio::test]
async fn post_api_source_swaps_source_reanchors_threads_and_broadcasts() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_markdown_source("# Old Title\n\nOld body.");
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-keep", 2));
        state.add_thread(thread("u-lost", 4));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state.clone(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let body = json!({
        "markdown": "# New Title\n\nNew body.",
        "threadAnchors": [
            { "threadId": "u-keep", "anchorStart": 1, "anchorEnd": 1, "snippet": "New Title" },
            { "threadId": "u-lost", "orphaned": true }
        ]
    });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_json_headers(&response);

    let payload = response_json(&response);
    assert_eq!(payload["markdown"], "# New Title\n\nNew body.");
    let rendered_html = payload["renderedHtml"]
        .as_str()
        .expect("renderedHtml string");
    assert!(rendered_html.contains("<h1 data-anchor-idx=\"1\">New Title</h1>"));
    assert_eq!(stamped_indices(rendered_html), vec![1, 2]);
    assert_eq!(payload["sourceVersion"], 1);
    assert_eq!(payload["orphanedThreadIds"], json!(["u-lost"]));
    let anchors = payload["threadAnchors"]
        .as_array()
        .expect("threadAnchors array");
    let keep = anchors
        .iter()
        .find(|a| a["threadId"] == "u-keep")
        .expect("u-keep anchor");
    assert_eq!(keep["anchorStart"], 1);
    assert_eq!(keep["anchorEnd"], 1);
    assert_eq!(keep["orphaned"], false);
    let lost = anchors
        .iter()
        .find(|a| a["threadId"] == "u-lost")
        .expect("u-lost anchor");
    assert_eq!(lost["orphaned"], true);

    // SSE broadcast carries the same payload.
    let event = read_until(&mut sse, "\n\n").await;
    assert!(event.contains("event: source.updated"), "event: {event}");
    let event_payload = sse_data_json(&event);
    assert_eq!(event_payload["renderedHtml"], payload["renderedHtml"]);

    // Stdout event emitted for observing agents.
    let stdout_line = stdout_string(&stdout);
    assert!(
        stdout_line.contains("\"source.updated\""),
        "stdout: {stdout_line}"
    );

    // Root page renders the new source; state reflects new anchors + version.
    let response = get_root(addr).await;
    assert_eq!(
        stamped_indices(doc_content(response_body(&response))),
        vec![1, 2]
    );
    let blocks = response_json(&get_path(addr, "/api/files/f-1/blocks").await);
    assert_eq!(block_indices(&blocks), vec![1, 2]);
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 1);
    let threads = state["threads"].as_array().expect("threads array");
    let keep = threads
        .iter()
        .find(|t| t["id"] == "u-keep")
        .expect("u-keep thread");
    assert_eq!(keep["anchorStart"], 1);
    assert!(keep.get("orphaned").is_none());
    let lost = threads
        .iter()
        .find(|t| t["id"] == "u-lost")
        .expect("u-lost thread");
    assert_eq!(lost["orphaned"], true);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_source_enforces_strict_thread_coverage() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Doc");
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-one", 1));
        state.add_thread(thread("u-two", 2));
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state.clone(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    // Missing an active thread -> rejected.
    let body = json!({
        "markdown": "# Doc v2",
        "threadAnchors": [{ "threadId": "u-one", "anchorStart": 1, "anchorEnd": 1 }]
    });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    assert!(
        response_json(&response)["error"]["message"]
            .as_str()
            .expect("message")
            .contains("u-two")
    );

    // Unknown thread id -> rejected.
    let body = json!({
        "markdown": "# Doc v2",
        "threadAnchors": [
            { "threadId": "u-one", "anchorStart": 1, "anchorEnd": 1 },
            { "threadId": "u-two", "anchorStart": 2, "anchorEnd": 2 },
            { "threadId": "u-ghost", "anchorStart": 3, "anchorEnd": 3 }
        ]
    });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");

    // Invalid anchors (end < start) -> rejected.
    let body = json!({
        "markdown": "# Doc v2",
        "threadAnchors": [
            { "threadId": "u-one", "anchorStart": 3, "anchorEnd": 1 },
            { "threadId": "u-two", "anchorStart": 2, "anchorEnd": 2 }
        ]
    });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");

    // Anchors omitted without orphaned -> rejected.
    let body = json!({
        "markdown": "# Doc v2",
        "threadAnchors": [
            { "threadId": "u-one" },
            { "threadId": "u-two", "anchorStart": 2, "anchorEnd": 2 }
        ]
    });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");

    // A failed update must not touch state.
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 0);
    let response = get_root(addr).await;
    assert!(doc_content(response_body(&response)).contains("<h1 data-anchor-idx=\"1\">Doc</h1>"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_rejects_stale_source_version() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Doc");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state.clone(), async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    // Bump the source version via a live update (no threads yet, so empty coverage).
    let body = json!({ "markdown": "# Doc v2", "threadAnchors": [] });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // A thread created against the old document version is rejected.
    let body = json!({
        "anchorStart": 1,
        "anchorEnd": 1,
        "snippet": "Doc",
        "text": "comment",
        "sourceVersion": 0
    });
    let response = post_json_path(addr, "/api/threads", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 409"), "response: {response}");
    assert_eq!(
        response_json(&response)["error"]["code"],
        "stale_source_version"
    );

    // The current version (or omitting sourceVersion) still works.
    let body = json!({
        "anchorStart": 1,
        "anchorEnd": 1,
        "snippet": "Doc v2",
        "text": "comment",
        "sourceVersion": 1
    });
    let response = post_json_path(addr, "/api/threads", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_agent_respects_stale_source_version() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Doc");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let body = json!({ "markdown": "# Doc v2", "threadAnchors": [] });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    let body = json!({
        "anchorStart": 1,
        "anchorEnd": 1,
        "snippet": "Doc",
        "text": "leading take",
        "kind": "agent",
        "sourceVersion": 0
    });
    let response = post_json_path(addr, "/api/threads", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 409"), "response: {response}");
    assert_eq!(
        response_json(&response)["error"]["code"],
        "stale_source_version"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_source_requires_anchors_for_agent_threads() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Doc");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"Doc","text":"leading take","kind":"agent"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // Coverage is kind-agnostic: an active a-N thread missing from
    // threadAnchors rejects the update.
    let body = json!({ "markdown": "# Doc v2", "threadAnchors": [] });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    assert!(
        response_json(&response)["error"]["message"]
            .as_str()
            .expect("message")
            .contains("a-1")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn markdown_stamp_delivery_matches_blocks_api_for_every_supported_block_kind() {
    let addr = free_loopback_addr();
    let initial_markdown = all_commentable_blocks_markdown("Initial heading");
    let app_state = AppState::for_process().with_markdown_source(initial_markdown.as_str());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let initial_blocks = response_json(&get_path(addr, "/api/files/f-1/blocks").await);
    let expected_indices: Vec<u64> = (1..=18).collect();
    assert_eq!(block_indices(&initial_blocks), expected_indices);

    let root = get_root(addr).await;
    let root_body = response_body(&root);
    let initial_html = doc_content(root_body);
    assert_eq!(
        stamped_indices(initial_html),
        block_indices(&initial_blocks)
    );
    assert!(initial_html.contains("class=\"front-matter\""));
    assert!(initial_html.contains("class=\"table-wrap\" data-anchor-idx=\"11\""));
    assert!(initial_html.contains("class=\"language-mermaid\""));
    assert!(initial_html.contains("class=\"footnotes\""));
    let rendered_files = rendered_files_json(root_body);
    assert_eq!(
        stamped_indices(
            rendered_files[0]["html"]
                .as_str()
                .expect("rendered file HTML")
        ),
        block_indices(&initial_blocks)
    );

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    let updated_markdown = all_commentable_blocks_markdown("Updated heading");
    let update = post_json_path(
        addr,
        "/api/source",
        &json!({ "markdown": updated_markdown, "threadAnchors": [] }).to_string(),
    )
    .await;
    assert!(update.starts_with("HTTP/1.1 200"), "response: {update}");
    let update_payload = response_json(&update);
    let updated_html = update_payload["renderedHtml"]
        .as_str()
        .expect("source update renderedHtml");

    let event = read_until(&mut sse, "\n\n").await;
    assert!(event.contains("event: source.updated"), "event: {event}");
    assert_eq!(
        sse_data_json(&event)["renderedHtml"],
        update_payload["renderedHtml"]
    );

    let updated_blocks = response_json(&get_path(addr, "/api/files/f-1/blocks").await);
    assert_eq!(
        stamped_indices(updated_html),
        block_indices(&updated_blocks)
    );
    assert_eq!(block_indices(&updated_blocks), expected_indices);

    let updated_root = get_root(addr).await;
    let updated_root_body = response_body(&updated_root);
    assert_eq!(
        stamped_indices(doc_content(updated_root_body)),
        block_indices(&updated_blocks)
    );
    let updated_rendered_files = rendered_files_json(updated_root_body);
    assert_eq!(
        stamped_indices(
            updated_rendered_files[0]["html"]
                .as_str()
                .expect("updated rendered file HTML")
        ),
        block_indices(&updated_blocks)
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_blocks_returns_segmentation_with_source_version() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_markdown_source("# Rollout plan\n\nWe will stage the rollout.\n\n- by region\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/api/files/f-1/blocks").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_json_headers(&response);
    let body = response_json(&response);
    assert_eq!(body["fileId"], "f-1");
    assert_eq!(body["sourceVersion"], 0);
    assert_eq!(
        body["blocks"],
        json!([
            { "index": 1, "snippet": "Rollout plan", "breadcrumb": "Rollout plan", "lineStart": 1, "lineEnd": 1 },
            { "index": 2, "snippet": "We will stage the rollout.", "breadcrumb": "Rollout plan", "lineStart": 3, "lineEnd": 3 },
            { "index": 3, "snippet": "by region", "breadcrumb": "Rollout plan", "lineStart": 5, "lineEnd": 5 }
        ])
    );

    let root = get_root(addr).await;
    let root_body = response_body(&root);
    assert_eq!(
        stamped_indices(doc_content(root_body)),
        block_indices(&body)
    );
    let rendered_files = rendered_files_json(root_body);
    assert_eq!(
        stamped_indices(
            rendered_files[0]["html"]
                .as_str()
                .expect("rendered file HTML")
        ),
        block_indices(&body)
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_blocks_includes_whole_table_and_row_anchors() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_markdown_source("# Plan\n\nintro\n\n| a | b |\n| - | - |\n| c | d |\n\nafter\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/api/files/f-1/blocks").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let body = response_json(&response);
    assert_eq!(
        body["blocks"],
        json!([
            { "index": 1, "snippet": "Plan", "breadcrumb": "Plan", "lineStart": 1, "lineEnd": 1 },
            { "index": 2, "snippet": "intro", "breadcrumb": "Plan", "lineStart": 3, "lineEnd": 3 },
            { "index": 3, "snippet": "a b c d", "breadcrumb": "Plan", "lineStart": 5, "lineEnd": 7 },
            { "index": 4, "snippet": "a b", "breadcrumb": "Plan › Table header", "lineStart": 5, "lineEnd": 5 },
            { "index": 5, "snippet": "c d", "breadcrumb": "Plan › Table row 1", "lineStart": 7, "lineEnd": 7 },
            { "index": 6, "snippet": "after", "breadcrumb": "Plan", "lineStart": 9, "lineEnd": 9 }
        ])
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_blocks_maps_diff_files_through_synthesized_markdown() {
    use discuss::state::{File, FileId, FileKind, Source};

    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(Source {
        files: vec![File {
            id: FileId("f-1".to_string()),
            path: "foo.rs".to_string(),
            kind: FileKind::Diff,
            content: "@@ -1 +1 @@\n-old\n+new\n".to_string(),
        }],
    });
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path(addr, "/api/files/f-1/blocks").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let body = response_json(&response);
    // The synthesized diff document is a heading plus one fenced block per
    // hunk — the same blocks the browser renders and indexes.
    assert_eq!(body["blocks"][0]["index"], 1);
    assert_eq!(body["blocks"][0]["snippet"], "foo.rs");
    for block in body["blocks"].as_array().expect("blocks") {
        assert!(block.get("lineStart").is_none());
        assert!(block.get("lineEnd").is_none());
    }
    assert_eq!(body["blocks"][1]["index"], 2);
    assert!(
        body["blocks"][1]["snippet"]
            .as_str()
            .expect("snippet")
            .contains("+new")
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_blocks_rejects_image_and_html_files_and_unknown_ids() {
    use discuss::state::{File, FileId, FileKind, Source};

    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(Source {
        files: vec![
            File {
                id: FileId("f-1".to_string()),
                path: "mockup.png".to_string(),
                kind: FileKind::Image,
                content: String::new(),
            },
            File {
                id: FileId("f-2".to_string()),
                path: "proto.html".to_string(),
                kind: FileKind::Html,
                content: "<html></html>".to_string(),
            },
        ],
    });
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for file_id in ["f-1", "f-2"] {
        let response = get_path(addr, &format!("/api/files/{file_id}/blocks")).await;
        assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
        assert_eq!(
            response_json(&response)["error"]["code"],
            "validation_error"
        );
    }

    let response = get_path(addr, "/api/files/f-9/blocks").await;
    assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "unknown_file");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

fn image_source() -> discuss::state::Source {
    use discuss::state::{File, FileId, FileKind, Source};

    Source {
        files: vec![File {
            id: FileId("f-1".to_string()),
            path: "mockup.png".to_string(),
            kind: FileKind::Image,
            content: String::new(),
        }],
    }
}

#[tokio::test]
async fn get_root_renders_image_review_shell() {
    use discuss::state::FileId;

    let addr = free_loopback_addr();
    let mut file_bytes = HashMap::new();
    file_bytes.insert(
        FileId("f-1".to_string()),
        (b"image version fixture".to_vec(), "image/png"),
    );
    let app_state = AppState::for_process()
        .with_source(image_source())
        .with_file_bytes(file_bytes);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_root(addr).await;
    let body = response_body(&response);
    assert!(body.contains(r#"class="image-review""#));
    assert!(body.contains(r#"data-file-id="f-1""#));
    assert!(body.contains(r#"src="/api/files/f-1/raw?v="#));
    assert!(body.contains(r#"alt="mockup.png""#));
    assert!(body.contains(r#"class="pin-layer""#));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_raw_serves_startup_bytes_with_image_headers() {
    use discuss::state::FileId;

    let addr = free_loopback_addr();
    let fixture = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff];
    let mut file_bytes = HashMap::new();
    file_bytes.insert(FileId("f-1".to_string()), (fixture.clone(), "image/png"));
    let app_state = AppState::for_process()
        .with_source(image_source())
        .with_file_bytes(file_bytes);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_path_bytes(addr, "/api/files/f-1/raw").await;
    let separator = http_body_offset(&response);
    let headers = String::from_utf8_lossy(&response[..separator]).to_ascii_lowercase();
    assert!(headers.starts_with("http/1.1 200"));
    assert!(headers.contains("content-type: image/png"));
    assert!(headers.contains("cache-control: public, max-age=86400"));
    assert!(headers.contains("content-security-policy: sandbox"));
    assert!(headers.contains("x-content-type-options: nosniff"));
    assert_eq!(&response[separator + 4..], fixture.as_slice());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_raw_returns_structured_404_for_non_images() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for path in ["/api/files/f-1/raw", "/api/files/missing/raw"] {
        let response = get_path(addr, path).await;
        assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");
        assert_eq!(response_json(&response)["error"]["code"], "unknown_file");
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

/// Splits a raw HTTP response into lowercased headers and the body bytes.
fn split_download(response: Vec<u8>) -> (String, Vec<u8>) {
    let separator = http_body_offset(&response);
    (
        String::from_utf8_lossy(&response[..separator]).to_ascii_lowercase(),
        response[separator + 4..].to_vec(),
    )
}

#[tokio::test]
async fn get_api_file_download_serves_current_text_under_the_file_name() {
    use discuss::state::{File, FileId, FileKind, Source};

    let addr = free_loopback_addr();
    let mut source = multi_file_source();
    source.files[0].content =
        "# Alpha\n\n<!-- kept -->\n[unused]: https://example.com\n".to_string();
    source.files.push(File {
        id: FileId("f-4".to_string()),
        path: "patches/fix.PATCH".to_string(),
        kind: FileKind::Diff,
        content: "--- a/x\n+++ b/x\n".to_string(),
    });
    source.files.push(File {
        id: FileId("f-5".to_string()),
        path: "<stdin>".to_string(),
        kind: FileKind::Markdown,
        content: "piped\n".to_string(),
    });
    source.files.push(File {
        id: FileId("f-6".to_string()),
        path: "/tmp/docs/résumé \"v2\".md".to_string(),
        kind: FileKind::Markdown,
        content: "accents\n".to_string(),
    });
    let source: Source = source;
    let app_state = AppState::for_process().with_source(source);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let response = get_path_bytes(addr, "/api/files/f-1/download").await;
    let (headers, body) = split_download(response);
    assert!(headers.starts_with("http/1.1 200"), "{headers}");
    assert!(headers.contains("content-type: text/markdown; charset=utf-8"));
    assert!(headers.contains(
        "content-disposition: attachment; filename=\"alpha.md\"; filename*=utf-8''alpha.md"
    ));
    assert!(headers.contains("cache-control: no-store"));
    assert!(headers.contains("content-security-policy: sandbox"));
    assert!(headers.contains("x-content-type-options: nosniff"));
    assert_eq!(
        body, b"# Alpha\n\n<!-- kept -->\n[unused]: https://example.com\n",
        "the source is downloaded as is, not the rendered page"
    );

    // A diff pane is named after the file it changes, so it gets `.diff`.
    let (headers, body) = split_download(get_path_bytes(addr, "/api/files/f-3/download").await);
    assert!(headers.contains("content-type: text/x-diff; charset=utf-8"));
    assert!(headers.contains("filename=\"code.rs.diff\""), "{headers}");
    assert!(body.starts_with(b"diff --git a/code.rs b/code.rs"));

    let (headers, _) = split_download(get_path_bytes(addr, "/api/files/f-4/download").await);
    assert!(headers.contains("filename=\"fix.patch\""), "{headers}");

    let (headers, body) = split_download(get_path_bytes(addr, "/api/files/f-5/download").await);
    assert!(headers.contains("filename=\"stdin.md\""), "{headers}");
    assert_eq!(body, b"piped\n");

    // Every header byte stays ASCII so the relay bridge keeps the header.
    let response = get_path_bytes(addr, "/api/files/f-6/download").await;
    let separator = http_body_offset(&response);
    assert!(response[..separator].is_ascii(), "headers must be ASCII");
    let (headers, _) = split_download(response);
    assert!(
        headers.contains(
            "content-disposition: attachment; filename=\"r_sum_ _v2_.md\"; filename*=utf-8''r%c3%a9sum%c3%a9%20%22v2%22.md"
        ),
        "{headers}"
    );

    let missing = get_path(addr, "/api/files/missing/download").await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    assert_eq!(response_json(&missing)["error"]["code"], "unknown_file");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_download_follows_source_updates() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Old\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let body = json!({ "markdown": "# New\n\nUpdated by the agent.\n", "threadAnchors": [] });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");

    let (_, body) = split_download(get_path_bytes(addr, "/api/files/f-1/download").await);
    assert_eq!(body, b"# New\n\nUpdated by the agent.\n");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_download_serves_image_bytes() {
    use discuss::state::FileId;

    let addr = free_loopback_addr();
    let fixture = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0xff];
    let mut file_bytes = HashMap::new();
    file_bytes.insert(FileId("f-1".to_string()), (fixture.clone(), "image/png"));
    let app_state = AppState::for_process()
        .with_source(image_source())
        .with_file_bytes(file_bytes);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let response = get_path_bytes(addr, "/api/files/f-1/download").await;
    let (headers, body) = split_download(response);
    assert!(headers.starts_with("http/1.1 200"), "{headers}");
    assert!(headers.contains("content-type: image/png"));
    assert!(headers.contains("filename=\"mockup.png\""), "{headers}");
    assert_eq!(body, fixture.as_slice());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_file_download_serves_html_but_not_live_sites() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let html_path = temp_dir.path().join("proto.html");
    fs::write(&html_path, "<p>disk</p>").expect("write fixture");

    let addr = free_loopback_addr();
    let app_state =
        AppState::for_process().with_source(html_source(&html_path, "<p>shown</p>", false));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    assert!(!get_root(addr).await.contains("\"liveSession\""));
    let (headers, body) = split_download(get_path_bytes(addr, "/api/files/f-1/download").await);
    assert!(headers.contains("content-type: text/html; charset=utf-8"));
    assert!(headers.contains("filename=\"proto.html\""), "{headers}");
    assert!(headers.contains("content-security-policy: sandbox"));
    assert_eq!(body, b"<p>shown</p>");
    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_source(html_source(&html_path, "", false))
        .with_live_frame_url("http://127.0.0.1:49153/start");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    // The page hides Download file from this flag, not from the pane markup.
    assert!(get_root(addr).await.contains("\"liveSession\":true"));
    let live = get_path(addr, "/api/files/f-1/download").await;
    assert!(live.starts_with("HTTP/1.1 404"), "{live}");
    assert_eq!(response_json(&live)["error"]["code"], "not_downloadable");
    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_assigns_image_pins_and_emits_coordinates() {
    let addr = free_loopback_addr();
    let state = State::new_shared();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state.clone(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source(image_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let anchors = [
        json!({ "xPct": 4217, "yPct": 1700 }),
        json!({ "xPct": 1200, "yPct": 2400, "xEndPct": 8300, "yEndPct": 9200 }),
        json!({ "xPct": 0, "yPct": 0, "xEndPct": 10000, "yEndPct": 10000 }),
    ];
    for (index, anchor) in anchors.iter().enumerate() {
        let expected_pin = index + 1;
        let response = post_json_path(
            addr,
            "/api/threads",
            &json!({
                "imageAnchor": anchor,
                "snippet": "ignored for images",
                "text": format!("pin {expected_pin}")
            })
            .to_string(),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
        let payload = response_json(&response);
        assert_eq!(payload["anchorStart"], expected_pin);
        assert_eq!(payload["imageAnchor"], *anchor);
    }

    let snapshot = state.read().expect("state lock").snapshot();
    assert_eq!(snapshot.threads[0].anchor_start, 1);
    assert_eq!(snapshot.threads[0].anchor_end, 1);
    assert_eq!(snapshot.threads[0].snippet, "");
    assert_eq!(snapshot.threads[0].breadcrumb, "pin 1 at 42.17%,17%");
    assert_eq!(snapshot.threads[1].anchor_start, 2);
    assert_eq!(
        snapshot.threads[1].breadcrumb,
        "region 2 from 12%,24% to 83%,92%"
    );
    assert_eq!(snapshot.threads[2].anchor_start, 3);
    assert_eq!(
        snapshot.threads[2].breadcrumb,
        "region 3 from 0%,0% to 100%,100%"
    );
    let snapshot_json = response_json(&get_path(addr, "/api/state").await);
    for (thread, anchor) in snapshot_json["threads"]
        .as_array()
        .unwrap()
        .iter()
        .zip(&anchors)
    {
        assert_eq!(thread["imageAnchor"], *anchor);
    }

    let events = stdout_string(&stdout);
    let first: Value = serde_json::from_str(events.lines().next().unwrap()).expect("event json");
    assert_eq!(
        first["payload"]["imageAnchor"],
        json!({ "xPct": 4217, "yPct": 1700 })
    );
    assert_eq!(first["payload"]["breadcrumb"], "pin 1 at 42.17%,17%");
    let emitted: Vec<Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).expect("event json"))
        .collect();
    for (event, anchor) in emitted.iter().zip(&anchors) {
        assert_eq!(event["payload"]["imageAnchor"], *anchor);
    }
    assert_eq!(
        emitted[1]["payload"]["breadcrumb"],
        "region 2 from 12%,24% to 83%,92%"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn image_pin_numbers_do_not_reuse_soft_deleted_pins() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(image_source());
    let shared_state = app_state.state.clone();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for expected_pin in [1, 2] {
        let response = post_json_path(
            addr,
            "/api/threads",
            &json!({
                "imageAnchor": { "xPct": expected_pin * 1000, "yPct": 2000 },
                "snippet": "",
                "text": format!("pin {expected_pin}")
            })
            .to_string(),
        )
        .await;
        assert_eq!(response_json(&response)["anchorStart"], expected_pin);
    }
    shared_state
        .write()
        .expect("state lock")
        .soft_delete_thread(&ThreadId("u-1".to_string()));

    let response = post_json_path(
        addr,
        "/api/threads",
        r#"{"imageAnchor":{"xPct":3000,"yPct":2000},"snippet":"","text":"pin 3"}"#,
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_eq!(response_json(&response)["anchorStart"], 3);
    assert_eq!(
        shared_state
            .read()
            .expect("state lock")
            .get_threads()
            .iter()
            .map(|thread| thread.anchor_start)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn image_thread_and_source_routes_enforce_image_anchor_invariants() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(image_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for body in [
        json!({ "snippet": "", "text": "missing pin" }),
        json!({ "imageAnchor": { "xPct": 10001, "yPct": 0 }, "snippet": "", "text": "outside" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 10001 }, "snippet": "", "text": "outside" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 0, "xEndPct": 10001, "yEndPct": 1 }, "snippet": "", "text": "outside" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 0, "xEndPct": 1, "yEndPct": 10001 }, "snippet": "", "text": "outside" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 0, "xEndPct": 1 }, "snippet": "", "text": "one end" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 0, "yEndPct": 1 }, "snippet": "", "text": "one end" }),
        json!({ "imageAnchor": { "xPct": 5000, "yPct": 0, "xEndPct": 1000, "yEndPct": 1 }, "snippet": "", "text": "reversed" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 5000, "xEndPct": 1, "yEndPct": 1000 }, "snippet": "", "text": "reversed" }),
        json!({ "imageAnchor": { "xPct": 5000, "yPct": 0, "xEndPct": 5000, "yEndPct": 1 }, "snippet": "", "text": "zero width" }),
        json!({ "imageAnchor": { "xPct": 0, "yPct": 5000, "xEndPct": 1, "yEndPct": 5000 }, "snippet": "", "text": "zero height" }),
    ] {
        let response = post_json_path(addr, "/api/threads", &body.to_string()).await;
        assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
        assert_eq!(
            response_json(&response)["error"]["code"],
            "validation_error"
        );
    }

    for anchor in [
        json!({ "xPct": -1, "yPct": 0 }),
        json!({ "xPct": 0, "yPct": "wrong" }),
        json!({ "xPct": 0, "yPct": 0, "xEndPct": -1, "yEndPct": 1 }),
        json!({ "xPct": 0, "yPct": 0, "xEndPct": 1, "yEndPct": "wrong" }),
    ] {
        let response = post_json_path(
            addr,
            "/api/threads",
            &json!({ "imageAnchor": anchor, "snippet": "", "text": "malformed" }).to_string(),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
        assert_eq!(response_json(&response)["error"]["code"], "bad_request");
    }

    let source = post_json_path(
        addr,
        "/api/source",
        r##"{"markdown":"# replacement","threadAnchors":[]}"##,
    )
    .await;
    assert!(source.starts_with("HTTP/1.1 400"), "response: {source}");
    assert_eq!(response_json(&source)["error"]["code"], "validation_error");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn text_threads_reject_image_anchors() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Text");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for anchor in [
        json!({ "xPct": 1, "yPct": 2 }),
        json!({ "xPct": 1, "yPct": 2, "xEndPct": 3, "yEndPct": 4 }),
    ] {
        let response = post_json_path(
            addr,
            "/api/threads",
            &json!({ "anchorStart": 1, "anchorEnd": 1, "imageAnchor": anchor, "snippet": "Text", "text": "no" }).to_string(),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
        assert_eq!(
            response_json(&response)["error"]["code"],
            "validation_error"
        );
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

/// Five anchors: heading(1), paragraph(2), two list items(3, 4), paragraph(5).
const BLOCK_DOC: &str =
    "# Title\n\nFirst paragraph.\n\n- item one\n- item two\n\nLast paragraph.\n";

#[tokio::test]
async fn get_api_block_returns_block_source_line_range_and_version() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source(BLOCK_DOC);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let response = get_path(addr, "/api/blocks/2").await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_json_headers(&response);
    let payload = response_json(&response);
    assert_eq!(payload["markdown"], "First paragraph.");
    assert_eq!(payload["fileId"], default_file_id().0);
    assert_eq!(payload["sourceVersion"], 0);
    assert_eq!(payload["lineStart"], 3);
    assert_eq!(payload["lineEnd"], 3);
    assert_eq!(payload["kind"], "paragraph");

    let payload = response_json(&get_path(addr, "/api/blocks/4").await);
    assert_eq!(payload["markdown"], "- item two");
    assert_eq!(payload["kind"], "listItem");
    assert_eq!(payload["lineStart"], 6);

    for missing in ["/api/blocks/0", "/api/blocks/99"] {
        let response = get_path(addr, missing).await;
        assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");
        assert_eq!(response_json(&response)["error"]["code"], "not_found");
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn get_api_block_maps_frontmatter_to_anchor_one() {
    let addr = free_loopback_addr();
    let app_state =
        AppState::for_process().with_markdown_source("---\ntitle: Demo\n---\n# Heading\n\npara\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let payload = response_json(&get_path(addr, "/api/blocks/1").await);
    assert_eq!(payload["markdown"], "title: Demo");
    assert_eq!(payload["kind"], "frontmatter");
    assert_eq!(payload["lineStart"], 2);
    assert_eq!(payload["lineEnd"], 2);
    let payload = response_json(&get_path(addr, "/api/blocks/2").await);
    assert_eq!(payload["markdown"], "# Heading");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_splices_block_shifts_anchors_and_broadcasts() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_markdown_source(BLOCK_DOC);
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        state.add_thread(thread("u-early", 1)); // anchors (1, 2)
        state.add_thread(thread("u-tail", 4)); // anchors (4, 5)
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state.clone(), async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    // Split "item one" (anchor 3) into two items: every later anchor shifts
    // by one, threads before the edit stay put.
    let body = json!({ "markdown": "- item 1a\n- item 1b", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/3", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_json_headers(&response);

    let payload = response_json(&response);
    assert_eq!(
        payload["markdown"],
        "# Title\n\nFirst paragraph.\n\n- item 1a\n- item 1b\n- item two\n\nLast paragraph.\n"
    );
    assert_eq!(payload["fileId"], default_file_id().0);
    assert!(
        payload["renderedHtml"]
            .as_str()
            .expect("renderedHtml string")
            .contains("item 1a</li>")
    );
    assert_eq!(payload["sourceVersion"], 1);
    assert_eq!(payload["orphanedThreadIds"], json!([]));
    let anchors = payload["threadAnchors"]
        .as_array()
        .expect("threadAnchors array");
    let early = anchors
        .iter()
        .find(|a| a["threadId"] == "u-early")
        .expect("u-early anchor");
    assert_eq!(
        (early["anchorStart"].clone(), early["anchorEnd"].clone()),
        (json!(1), json!(2))
    );
    let tail = anchors
        .iter()
        .find(|a| a["threadId"] == "u-tail")
        .expect("u-tail anchor");
    assert_eq!(
        (tail["anchorStart"].clone(), tail["anchorEnd"].clone()),
        (json!(5), json!(6))
    );

    // SSE and stdout both carry source.updated.
    let event = read_until(&mut sse, "\n\n").await;
    assert!(event.contains("event: source.updated"), "event: {event}");
    assert!(event.contains("item 1a</li>"));
    let stdout_line = stdout_string(&stdout);
    assert!(
        stdout_line.contains("\"source.updated\""),
        "stdout: {stdout_line}"
    );

    // Root page renders the spliced source; state carries shifted anchors
    // without inventing code-row selections for ordinary blocks.
    let response = get_root(addr).await;
    assert!(doc_content(response_body(&response)).contains("item 1a</li>"));
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 1);
    let threads = state["threads"].as_array().expect("threads array");
    let tail = threads
        .iter()
        .find(|t| t["id"] == "u-tail")
        .expect("u-tail thread");
    assert_eq!(tail["anchorStart"], 5);
    assert_eq!(tail["anchorEnd"], 6);
    assert!(tail["lineRange"].is_null());

    // The shifted block is fetchable at its new index and version.
    let payload = response_json(&get_path(addr, "/api/blocks/6").await);
    assert_eq!(payload["markdown"], "Last paragraph.");
    assert_eq!(payload["sourceVersion"], 1);
    assert_eq!(payload["lineStart"], 9);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_orphans_ambiguous_carry_after_markdown_restructuring() {
    for (source, replacement) in [
        ("First.\n\nSecond.\n", "```rust\nfirst"),
        (
            "Refs [^a] [^b].\n\n[^a]: Alpha\n\n[^b]: Beta\n",
            "Refs [^b] [^a].",
        ),
    ] {
        let addr = free_loopback_addr();
        let app_state = AppState::for_process().with_markdown_source(source);
        let mut anchored = thread("u-untouched", 2);
        anchored.anchor_end = 2;
        app_state.state.write().unwrap().add_thread(anchored);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server = tokio::spawn(serve(addr, app_state, async move {
            let _ = shutdown_rx.await;
        }));
        wait_for_server(addr).await;
        let body = json!({ "markdown": replacement, "sourceVersion": 0 });
        let response = patch_json_path(addr, "/api/blocks/1", &body.to_string()).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        let state = response_json(&get_path(addr, "/api/state").await);
        assert_eq!(state["threads"][0]["orphaned"], true, "{source}");
        shutdown_tx.send(()).unwrap();
        server.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn patch_api_block_preserves_code_row_selection_when_anchor_moves() {
    let addr = free_loopback_addr();
    let app_state =
        AppState::for_process().with_markdown_source("Intro.\n\n```rust\none\ntwo\nthree\n```\n");
    let mut code_thread = thread("u-code", 2);
    code_thread.anchor_end = 2;
    code_thread.line_range = Some(discuss::state::LineRange { start: 2, end: 3 });
    app_state.state.write().unwrap().add_thread(code_thread);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let body = json!({ "markdown": "First.\n\nSecond.", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/1", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let state = response_json(&get_path(addr, "/api/state").await);
    let thread = &state["threads"][0];
    assert_eq!(thread["anchorStart"], 3);
    assert_eq!(thread["anchorEnd"], 3);
    assert_eq!(thread["lineRange"], json!({ "start": 2, "end": 3 }));
    shutdown_tx.send(()).unwrap();
    server.await.unwrap().unwrap();
}

#[tokio::test]
async fn patch_api_block_deleting_a_block_orphans_its_thread() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source(BLOCK_DOC);
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        let mut on_block = thread("u-on-block", 3);
        on_block.anchor_end = 3; // exactly the edited block
        state.add_thread(on_block);
        state.add_thread(thread("u-tail", 4)); // anchors (4, 5)
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let body = json!({ "markdown": "", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/3", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    let payload = response_json(&response);
    assert_eq!(payload["orphanedThreadIds"], json!(["u-on-block"]));
    assert!(
        !payload["markdown"]
            .as_str()
            .expect("markdown string")
            .contains("item one")
    );
    let anchors = payload["threadAnchors"]
        .as_array()
        .expect("threadAnchors array");
    let tail = anchors
        .iter()
        .find(|a| a["threadId"] == "u-tail")
        .expect("u-tail anchor");
    assert_eq!(tail["anchorStart"], 3);
    assert_eq!(tail["anchorEnd"], 4);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_on_a_table_keeps_row_threads_and_shifts_later_ones() {
    // Anchors: heading(1), table(2), header row(3), body row(4), para(5).
    let doc = "# T\n\n| a | b |\n| - | - |\n| c | d |\n\nafter\n";
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source(doc);
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        let mut on_row = thread("u-row", 4);
        on_row.anchor_end = 4;
        state.add_thread(on_row);
        let mut after = thread("u-after", 5);
        after.anchor_end = 5;
        state.add_thread(after);
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    // The whole table is one editable block.
    let table = response_json(&get_path(addr, "/api/blocks/2").await);
    assert_eq!(table["kind"], "table");
    assert_eq!(table["markdown"], "| a | b |\n| - | - |\n| c | d |");
    let row = response_json(&get_path(addr, "/api/blocks/4").await);
    assert_eq!(row["kind"], "tableRow");
    assert_eq!(row["markdown"], "| c | d |");

    // Add a row: the existing row thread keeps its index, the paragraph
    // thread moves past the new row.
    let body = json!({
        "markdown": "| a | b |\n| - | - |\n| c | d |\n| e | f |",
        "sourceVersion": 0
    });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let payload = response_json(&response);
    assert_eq!(payload["orphanedThreadIds"], json!([]));
    let anchors = payload["threadAnchors"]
        .as_array()
        .expect("threadAnchors array");
    let by_id = |id: &str| {
        let a = anchors
            .iter()
            .find(|a| a["threadId"] == id)
            .unwrap_or_else(|| panic!("{id} anchor"));
        (a["anchorStart"].clone(), a["anchorEnd"].clone())
    };
    assert_eq!(by_id("u-row"), (json!(4), json!(4)));
    assert_eq!(by_id("u-after"), (json!(6), json!(6)));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_rejects_stale_version_unknown_index_and_bad_json() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source(BLOCK_DOC);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let body = json!({ "markdown": "x", "sourceVersion": 5 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 409"), "response: {response}");
    assert_eq!(
        response_json(&response)["error"]["code"],
        "stale_source_version"
    );

    let body = json!({ "markdown": "x", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/99", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "not_found");

    // Missing sourceVersion is a client bug, not an implicit force-write.
    let response = patch_json_path(addr, "/api/blocks/2", r#"{"markdown":"x"}"#).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "bad_request");

    // Nothing applied: still version 0, original content served.
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 0);
    let response = get_root(addr).await;
    assert!(doc_content(response_body(&response)).contains("First paragraph."));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn block_endpoints_skip_raw_html_blocks_like_the_renderer_does() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_markdown_source("before\n\n<div class=\"banner\">?</div>\n\nafter\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    // Raw HTML is not commentable, so it is not an anchor: "after" is 2.
    let payload = response_json(&get_path(addr, "/api/blocks/1").await);
    assert_eq!(payload["markdown"], "before");
    let payload = response_json(&get_path(addr, "/api/blocks/2").await);
    assert_eq!(payload["markdown"], "after");
    assert_eq!(payload["lineStart"], 5);
    let response = get_path(addr, "/api/blocks/3").await;
    assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");

    // Editing around it leaves the HTML untouched.
    let body = json!({ "markdown": "AFTER", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_eq!(
        response_json(&response)["markdown"],
        "before\n\n<div class=\"banner\">?</div>\n\nAFTER\n"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_scopes_edit_and_thread_carry_to_one_file() {
    use discuss::state::FileId;

    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    {
        let mut state = app_state
            .state
            .write()
            .expect("state lock should not be poisoned");
        let mut on_alpha = thread("u-alpha", 1); // anchors (1, 2) on f-1
        on_alpha.file_id = FileId("f-1".to_string());
        state.add_thread(on_alpha);
        let mut on_beta = thread("u-beta", 2); // on f-2
        on_beta.file_id = FileId("f-2".to_string());
        on_beta.anchor_end = 2; // exactly the beta paragraph
        state.add_thread(on_beta);
    }
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    // Split beta's paragraph (anchor 2 on f-2) into two paragraphs.
    let body = json!({
        "markdown": "Beta one.\n\nBeta two.",
        "sourceVersion": 0,
        "fileId": "f-2"
    });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // The payload is scoped to f-2: beta's thread stretched with the split,
    // alpha's thread is not in it.
    let payload = response_json(&response);
    assert_eq!(payload["fileId"], "f-2");
    assert_eq!(payload["markdown"], "# Beta\n\nBeta one.\n\nBeta two.\n");
    let anchors = payload["threadAnchors"]
        .as_array()
        .expect("threadAnchors array");
    assert_eq!(anchors.len(), 1);
    assert_eq!(anchors[0]["threadId"], "u-beta");
    assert_eq!(anchors[0]["anchorStart"], 2);
    assert_eq!(anchors[0]["anchorEnd"], 3);

    // Alpha's file content and thread anchors are untouched.
    let alpha = response_json(&get_path(addr, "/api/blocks/2?fileId=f-1").await);
    assert_eq!(alpha["markdown"], "Alpha body.");
    let state = response_json(&get_path(addr, "/api/state").await);
    let threads = state["threads"].as_array().expect("threads array");
    let alpha_thread = threads
        .iter()
        .find(|t| t["id"] == "u-alpha")
        .expect("u-alpha thread");
    assert_eq!(alpha_thread["anchorStart"], 1);
    assert_eq!(alpha_thread["anchorEnd"], 2);
    assert_ne!(alpha_thread["orphaned"], true);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn block_endpoints_reject_missing_unknown_and_diff_file_ids() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    // fileId is required when several files are loaded.
    let response = get_path(addr, "/api/blocks/2").await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "missing_file_id");
    let body = json!({ "markdown": "x", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "missing_file_id");

    // Unknown ids are 404s.
    let response = get_path(addr, "/api/blocks/2?fileId=f-9").await;
    assert!(response.starts_with("HTTP/1.1 404"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "unknown_file");

    // Diff panes are read-only: their anchors don't map to editable source.
    let response = get_path(addr, "/api/blocks/1?fileId=f-3").await;
    assert!(response.starts_with("HTTP/1.1 422"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "uneditable_file");
    let body = json!({ "markdown": "x", "sourceVersion": 0, "fileId": "f-3" });
    let response = patch_json_path(addr, "/api/blocks/1", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 422"), "response: {response}");
    assert_eq!(response_json(&response)["error"]["code"], "uneditable_file");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

/// A single markdown file backed by a real path on disk, as the CLI builds
/// for `discuss doc.md` (canonicalized absolute path).
fn file_backed_source(path: &Path, content: &str) -> discuss::state::Source {
    use discuss::state::{File, FileKind, Source};

    Source {
        files: vec![File {
            id: default_file_id(),
            path: path.to_string_lossy().into_owned(),
            kind: FileKind::Markdown,
            content: content.to_string(),
        }],
    }
}

#[tokio::test]
async fn shutdown_flushes_block_edits_before_the_debounce_expires() {
    for done in [false, true] {
        let addr = free_loopback_addr();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.md");
        fs::write(&path, BLOCK_DOC).unwrap();
        let app = AppState::for_process()
            .with_history_dir(dir.path().join("history"))
            .with_source(file_backed_source(&path, BLOCK_DOC));
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server = tokio::spawn(serve(addr, app, async move {
            let _ = shutdown_rx.await;
        }));
        wait_for_server(addr).await;
        let body = json!({ "markdown": "Saved before exit.", "sourceVersion": 0 });
        let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        if done {
            let response = post_json_path(addr, "/api/done", "{}").await;
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        } else {
            shutdown_tx.send(()).unwrap();
        }
        timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("Saved before exit.")
        );
    }
}

#[tokio::test]
async fn patch_api_block_persists_to_disk_atomically() {
    let addr = free_loopback_addr();
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, BLOCK_DOC).expect("write fixture");
    let app_state = AppState::for_process().with_source(file_backed_source(&doc_path, BLOCK_DOC));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&doc_path, fs::Permissions::from_mode(0o640))
            .expect("restrict source permissions");
    }

    // Two rapid edits: the debounce coalesces them and the file ends at the
    // second edit's content.
    let body = json!({ "markdown": "Edited once.", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let body = json!({ "markdown": "Edited twice.", "sourceVersion": 1 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let on_disk = fs::read_to_string(&doc_path).expect("read doc");
        if on_disk.contains("Edited twice.") {
            assert!(!on_disk.contains("Edited once."));
            assert!(on_disk.contains("# Title"));
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "file was not updated in time: {on_disk}"
        );
        sleep(Duration::from_millis(50)).await;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&doc_path).unwrap().permissions().mode() & 0o777,
            0o640,
            "atomic saves must preserve the source mode, including group-read permission"
        );
    }
    let leftovers: Vec<_> = fs::read_dir(temp_dir.path())
        .expect("read tempdir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("discuss-tmp"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {leftovers:?}"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn patch_api_block_never_clobbers_an_external_file_change() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, BLOCK_DOC).expect("write fixture");
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source(file_backed_source(&doc_path, BLOCK_DOC));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let mut sse = open_get_path(addr, "/api/events").await;
    let headers = read_until(&mut sse, "\r\n\r\n").await;
    assert_sse_headers(&headers);

    // The file changes in another app while the review is open.
    fs::write(&doc_path, "# Rewritten elsewhere\n").expect("external write");

    let body = json!({ "markdown": "In-memory edit.", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // Wait past the debounce: the external content must survive and the
    // failure must be visible to agents on stdout and to the browser on SSE.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        if stdout_string(&stdout).contains("\"source.save_failed\"") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "source.save_failed was not emitted; stdout: {}",
            stdout_string(&stdout)
        );
        sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        fs::read_to_string(&doc_path).expect("read doc"),
        "# Rewritten elsewhere\n"
    );
    assert!(stdout_string(&stdout).contains("external_change"));
    // Both events may land in one chunk, so read through to the reason.
    let events = read_until(&mut sse, "external_change").await;
    assert!(events.contains("event: source.updated"), "events: {events}");
    assert!(
        events.contains("event: source.save_failed"),
        "events: {events}"
    );

    // The in-memory edit still applied.
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 1);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn user_edit_after_an_agent_source_push_still_persists() {
    let addr = free_loopback_addr();
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, BLOCK_DOC).expect("write fixture");
    let app_state = AppState::for_process().with_source(file_backed_source(&doc_path, BLOCK_DOC));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    // The agent rewrites the file itself, then pushes the new source.
    let pushed = "# Title\n\nAgent paragraph.\n";
    fs::write(&doc_path, pushed).expect("agent write");
    let body = json!({ "markdown": pushed, "threadAnchors": [] });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // A user edit on top must reach disk rather than trip the guard.
    let body = json!({ "markdown": "User paragraph.", "sourceVersion": 1 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let on_disk = fs::read_to_string(&doc_path).expect("read doc");
        if on_disk == "# Title\n\nUser paragraph.\n" {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "file was not updated in time: {on_disk}"
        );
        sleep(Duration::from_millis(50)).await;
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn no_save_runs_edit_in_memory_only() {
    let addr = free_loopback_addr();
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, BLOCK_DOC).expect("write fixture");
    let app_state = AppState::for_process()
        .with_source(file_backed_source(&doc_path, BLOCK_DOC))
        .with_no_save(true);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let block = response_json(&get_path(addr, "/api/blocks/2").await);
    assert_eq!(block["persisted"], false);

    let body = json!({ "markdown": "Memory only.", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    sleep(Duration::from_millis(800)).await;
    assert_eq!(
        fs::read_to_string(&doc_path).expect("read doc"),
        BLOCK_DOC,
        "no-save run must not touch the file"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn block_responses_report_whether_edits_persist() {
    // File-backed markdown files persist edits.
    let addr = free_loopback_addr();
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, "# Doc\n").expect("write fixture");
    let app_state = AppState::for_process().with_source(file_backed_source(&doc_path, "# Doc\n"));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let block = response_json(&get_path(addr, "/api/blocks/1").await);
    assert_eq!(block["persisted"], true);
    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    // Stdin docs have no file to write back to.
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Doc\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let block = response_json(&get_path(addr, "/api/blocks/1").await);
    assert_eq!(block["persisted"], false);
    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

fn multi_file_source() -> discuss::state::Source {
    use discuss::state::{File, FileId, FileKind, Source};

    Source {
        files: vec![
            File {
                id: FileId("f-1".to_string()),
                path: "alpha.md".to_string(),
                kind: FileKind::Markdown,
                content: "# Alpha\n\nAlpha body.\n".to_string(),
            },
            File {
                id: FileId("f-2".to_string()),
                path: "beta.md".to_string(),
                kind: FileKind::Markdown,
                content: "# Beta\n\nBeta body.\n".to_string(),
            },
            File {
                id: FileId("f-3".to_string()),
                path: "code.rs".to_string(),
                kind: FileKind::Diff,
                content: "diff --git a/code.rs b/code.rs\nindex 111..222 100644\n--- a/code.rs\n+++ b/code.rs\n@@ -1 +1 @@\n-fn old() {}\n+fn new_name() {}\n".to_string(),
            },
        ],
    }
}

#[tokio::test]
async fn get_root_seeds_rendered_files_and_file_metadata_for_multi_file_sessions() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let response = get_root(addr).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    let body = response_body(&response);

    // First file is injected into #doc-content; every file is seeded into
    // the rendered-files map for client-side switching.
    assert!(doc_content(body).contains("<h1 data-anchor-idx=\"1\">Alpha</h1>"));
    assert!(body.contains("window.__DISCUSS_RENDERED_FILES__ = "));
    assert!(body.contains(r#"{"id":"f-1","html":"#));
    assert!(body.contains(r#"{"id":"f-2","html":"#));
    assert!(body.contains(r#"{"id":"f-3","html":"#));
    // Diff files render as per-hunk diff-<lang> fenced blocks.
    assert!(body.contains("language-diff-rust"));
    // Initial state carries file metadata (no content) for the sidebar.
    assert!(body.contains(r#"\"files\":"#) || body.contains(r#""files":"#));
    assert!(body.contains(r#""path":"beta.md"#));
    assert!(body.contains(r#""kind":"diff"#));
    assert!(body.contains(r#"id="root""#));
    assert!(body.contains("<script type=\"module\""));
    assert!(!body.contains("https://unpkg.com/prismjs@"));
    assert_eq!(body, response_body(&get_path(addr, "/?ui=next").await));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_validates_file_id_against_loaded_files() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let missing = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"s","text":"t"}"#,
    )
    .await;
    assert!(missing.starts_with("HTTP/1.1 400"), "response: {missing}");
    assert_eq!(response_json(&missing)["error"]["code"], "missing_file_id");

    let unknown = post_json_path(
        addr,
        "/api/threads",
        r#"{"fileId":"f-9","anchorStart":1,"anchorEnd":1,"snippet":"s","text":"t"}"#,
    )
    .await;
    assert!(unknown.starts_with("HTTP/1.1 404"), "response: {unknown}");
    assert_eq!(response_json(&unknown)["error"]["code"], "unknown_file");

    let created = post_json_path(
        addr,
        "/api/threads",
        r#"{"fileId":"f-2","anchorStart":2,"anchorEnd":2,"snippet":"Beta body.","text":"note"}"#,
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 200"), "response: {created}");
    let created = response_json(&created);
    assert_eq!(created["fileId"], "f-2");

    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["threads"][0]["fileId"], "f-2");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_threads_defaults_file_id_in_single_file_sessions() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_markdown_source("# Solo\n\nBody.\n");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let created = post_json_path(
        addr,
        "/api/threads",
        r#"{"anchorStart":1,"anchorEnd":1,"snippet":"Solo","text":"no fileId needed"}"#,
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 200"), "response: {created}");
    assert_eq!(response_json(&created)["fileId"], "f-1");

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn post_api_source_scopes_coverage_and_payload_to_the_updated_file() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    let created = post_json_path(
        addr,
        "/api/threads",
        r#"{"fileId":"f-2","anchorStart":2,"anchorEnd":2,"snippet":"Beta body.","text":"beta note"}"#,
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 200"), "response: {created}");
    let thread_id = response_json(&created)["id"].as_str().unwrap().to_string();

    // Updating f-1 must not require (or accept) f-2's threads.
    let foreign = post_json_path(
        addr,
        "/api/source",
        &json!({
            "fileId": "f-1",
            "markdown": "# Alpha v2\n",
            "threadAnchors": [{ "threadId": thread_id, "anchorStart": 1, "anchorEnd": 1 }]
        })
        .to_string(),
    )
    .await;
    assert!(foreign.starts_with("HTTP/1.1 400"), "response: {foreign}");

    let updated = post_json_path(
        addr,
        "/api/source",
        r##"{"fileId":"f-1","markdown":"# Alpha v2\n","threadAnchors":[]}"##,
    )
    .await;
    assert!(updated.starts_with("HTTP/1.1 200"), "response: {updated}");
    let payload = response_json(&updated);
    assert_eq!(payload["fileId"], "f-1");
    assert!(
        payload["renderedHtml"]
            .as_str()
            .unwrap()
            .contains("<h1 data-anchor-idx=\"1\">Alpha v2</h1>")
    );
    assert_eq!(payload["threadAnchors"], json!([]));

    // Updating f-2 requires covering its active thread.
    let uncovered = post_json_path(
        addr,
        "/api/source",
        r##"{"fileId":"f-2","markdown":"# Beta v2\n","threadAnchors":[]}"##,
    )
    .await;
    assert!(
        uncovered.starts_with("HTTP/1.1 400"),
        "response: {uncovered}"
    );
    assert!(uncovered.contains("must cover every active thread on file f-2"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn drafts_with_same_anchors_on_different_files_coexist() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(multi_file_source());
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));

    wait_for_server(addr).await;

    for (file_id, text) in [("f-1", "alpha draft"), ("f-2", "beta draft")] {
        let response = post_json_path(
            addr,
            "/api/drafts/new-thread",
            &json!({ "fileId": file_id, "anchorStart": 1, "anchorEnd": 2, "text": text })
                .to_string(),
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
        assert_eq!(response_json(&response)["fileId"], *file_id);
    }

    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(
        state["drafts"]["newThread"]["f-1|1-2"]["text"],
        "alpha draft"
    );
    assert_eq!(
        state["drafts"]["newThread"]["f-2|1-2"]["text"],
        "beta draft"
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

fn html_source(html_path: &Path, content: &str, include_markdown: bool) -> discuss::state::Source {
    use discuss::state::{File, FileId, FileKind, Source};

    let mut files = vec![File {
        id: FileId("f-1".to_string()),
        path: html_path.to_string_lossy().into_owned(),
        kind: FileKind::Html,
        content: content.to_string(),
    }];
    if include_markdown {
        files.push(File {
            id: FileId("f-2".to_string()),
            path: "notes.md".to_string(),
            kind: FileKind::Markdown,
            content: "# Notes".to_string(),
        });
    }
    Source { files }
}

#[tokio::test]
async fn html_prototype_routes_inject_inspector_and_serve_safe_relative_assets() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let html_path = temp_dir.path().join("prototype.html");
    let css_path = temp_dir.path().join("styles.css");
    fs::write(&html_path, "fixture lives in AppState").expect("write html fixture");
    fs::write(&css_path, "button { color: red; }").expect("write css fixture");
    fs::create_dir(temp_dir.path().join("pages")).expect("create nested pages directory");
    fs::write(
        temp_dir.path().join("pages/page2.html"),
        "<html><body><link href=\"nested.css\"><a href=\"../prototype.html\">Back</a></body></html>",
    )
    .expect("write sibling HTML fixture");
    fs::write(
        temp_dir.path().join("pages/nested.css"),
        "body { margin: 0; }",
    )
    .expect("write nested CSS fixture");
    fs::write(temp_dir.path().join("secret.txt"), "inside root").expect("write text fixture");
    let html = r#"<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="script-src 'none'"><link href="styles.css" rel="stylesheet"></head><body><button>Buy</button></body></html>"#;

    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(html_source(&html_path, html, false));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let root = get_root(addr).await;
    assert!(root.starts_with("HTTP/1.1 200"));
    assert!(
        root.contains(r#"class=\"prototype-frame\""#)
            || root.contains(r#"class="prototype-frame""#)
    );
    assert!(root.contains(r#"src=\"/files/f-1\""#) || root.contains(r#"src="/files/f-1""#));
    assert!(
        root.contains(r#"sandbox=\"allow-scripts allow-same-origin\""#)
            || root.contains(r#"sandbox="allow-scripts allow-same-origin""#)
    );

    let document = get_path(addr, "/files/f-1").await;
    assert!(document.starts_with("HTTP/1.1 200"));
    assert!(
        document
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    let document_body = response_body(&document);
    assert!(document_body.contains(r#"<base href="/files/f-1/assets/">"#));
    assert!(
        document_body.contains(r#"<script src="/assets/discuss-inspect.js?v=6" data-discuss-source-version="0"></script></body>"#)
    );
    assert!(
        !document_body
            .to_ascii_lowercase()
            .contains("content-security-policy")
    );

    let css = get_path(addr, "/files/f-1/assets/styles.css").await;
    assert!(css.starts_with("HTTP/1.1 200"));
    assert!(
        css.to_ascii_lowercase()
            .contains("content-type: text/css; charset=utf-8")
    );
    assert_eq!(response_body(&css), "button { color: red; }");

    let sibling = get_path(addr, "/files/f-1/assets/pages/page2.html").await;
    assert!(sibling.starts_with("HTTP/1.1 200"));
    assert!(response_body(&sibling).contains(r#"<base href="/files/f-1/assets/pages/">"#));
    assert!(response_body(&sibling).contains("/assets/discuss-inspect.js"));
    assert!(response_body(&sibling).contains("data-discuss-source-version=\"0\""));
    let nested_css = get_path(addr, "/files/f-1/assets/pages/nested.css").await;
    assert!(nested_css.starts_with("HTTP/1.1 200"));

    let inspector = get_path(addr, "/assets/discuss-inspect.js?v=5").await;
    assert!(inspector.starts_with("HTTP/1.1 200"));
    assert!(
        inspector
            .to_ascii_lowercase()
            .contains("cache-control: no-store")
    );
    assert!(response_body(&inspector).contains("discuss:element-selected"));

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn live_html_threads_require_routes_and_detachment_is_route_scoped() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let html_path = temp_dir.path().join("live.html");
    fs::write(&html_path, "fixture").expect("write fixture");
    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_source(html_source(&html_path, "", false))
        .with_live_frame_url("http://127.0.0.1:49153/start");
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let without_route = post_json_path(
        addr,
        "/api/threads",
        r##"{"anchorStart":0,"anchorEnd":0,"snippet":"Buy","text":"Missing route","elementAnchor":{"selector":"#buy","tag":"button","outerHtml":"<button>Buy</button>"}}"##,
    )
    .await;
    assert!(without_route.starts_with("HTTP/1.1 400"), "{without_route}");

    for (selector, route) in [("#one", "/one"), ("#two", "/two?tab=2#details")] {
        let created = post_json_path(
            addr,
            "/api/threads",
            &json!({
                "anchorStart": 0,
                "anchorEnd": 0,
                "snippet": selector,
                "text": "Route scoped",
                "elementAnchor": {
                    "selector": selector,
                    "tag": "button",
                    "accessibleName": selector,
                    "route": route,
                    "outerHtml": format!("<button id=\"{}\">Route</button>", &selector[1..]),
                }
            })
            .to_string(),
        )
        .await;
        assert!(created.starts_with("HTTP/1.1 200"), "{created}");
    }

    let detached = post_json_path(
        addr,
        "/api/anchors/resolve",
        r#"{"route":"/two?tab=2#details","detachedThreadIds":["u-2"]}"#,
    )
    .await;
    assert!(detached.starts_with("HTTP/1.1 200"), "{detached}");
    assert_eq!(response_json(&detached)["route"], "/two?tab=2#details");
    let first_route_resolution = post_json_path(
        addr,
        "/api/anchors/resolve",
        r#"{"route":"/one","detachedThreadIds":[]}"#,
    )
    .await;
    assert!(
        first_route_resolution.starts_with("HTTP/1.1 200"),
        "{first_route_resolution}"
    );
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert!(snapshot["threads"][0].get("orphaned").is_none());
    assert_eq!(snapshot["threads"][1]["orphaned"], true);

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn html_asset_route_rejects_parent_and_symlink_escape() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let root = temp_dir.path().join("prototype");
    fs::create_dir(&root).expect("create prototype root");
    let html_path = root.join("prototype.html");
    fs::write(&html_path, "fixture").expect("write html fixture");
    let outside = temp_dir.path().join("outside.css");
    fs::write(&outside, "secret").expect("write outside fixture");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("escape.css")).expect("create escape symlink");

    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_source(html_source(
        &html_path,
        "<html><body>Prototype</body></html>",
        false,
    ));
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    for path in [
        "/files/f-1/assets/%2e%2e%2foutside.css",
        "/files/f-1/assets//etc/passwd",
        #[cfg(unix)]
        "/files/f-1/assets/escape.css",
    ] {
        let response = get_path(addr, path).await;
        assert!(
            response.starts_with("HTTP/1.1 404"),
            "path {path}: {response}"
        );
    }

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn html_thread_creation_validates_serializes_and_reports_detachment() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let html_path = temp_dir.path().join("prototype.html");
    fs::write(&html_path, "fixture").expect("write html fixture");
    let state = State::new_shared();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        state,
        Arc::new(EventBus::new(32)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source(html_source(&html_path, "<button>Buy</button>", true));
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;

    let missing = post_json_path(
        addr,
        "/api/threads",
        r#"{"fileId":"f-1","anchorStart":0,"anchorEnd":0,"snippet":"Buy","text":"Too small"}"#,
    )
    .await;
    assert!(missing.starts_with("HTTP/1.1 400"), "response: {missing}");

    let wrong_kind = post_json_path(
        addr,
        "/api/threads",
        r##"{"fileId":"f-2","anchorStart":1,"anchorEnd":1,"snippet":"Notes","text":"No","elementAnchor":{"selector":"#buy","tag":"button","outerHtml":"<button>Buy</button>"}}"##,
    )
    .await;
    assert!(
        wrong_kind.starts_with("HTTP/1.1 400"),
        "response: {wrong_kind}"
    );

    let long_html = format!("<button>{}</button>", "x".repeat(2200));
    let created = post_json_path(
        addr,
        "/api/threads",
        &json!({
            "fileId": "f-1",
            "anchorStart": 99,
            "anchorEnd": 100,
            "snippet": "Buy",
            "breadcrumb": "body > button “Buy”",
            "text": "Too small",
            "elementAnchor": {
                "selector": "#buy",
                "fallbacks": ["body > button:nth-child(1)"],
                "tag": "button",
                "textDigest": "Buy",
                "outerHtml": long_html,
            }
        })
        .to_string(),
    )
    .await;
    assert!(created.starts_with("HTTP/1.1 200"), "response: {created}");
    let created_json = response_json(&created);
    assert_eq!(created_json["elementAnchor"]["selector"], "#buy");

    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["threads"][0]["anchorStart"], 0);
    assert_eq!(snapshot["threads"][0]["anchorEnd"], 0);
    assert_eq!(snapshot["threads"][0]["breadcrumb"], "body > button “Buy”");
    assert_eq!(
        snapshot["threads"][0]["elementAnchor"]["outerHtml"]
            .as_str()
            .unwrap()
            .len(),
        2048
    );

    let emitted =
        String::from_utf8(stdout.lock().expect("stdout lock").clone()).expect("utf8 events");
    let event: Value =
        serde_json::from_str(emitted.lines().last().expect("thread event")).expect("event JSON");
    assert_eq!(event["kind"], "thread.created");
    assert_eq!(event["payload"]["elementAnchor"]["selector"], "#buy");

    let detached = post_json_path(
        addr,
        "/api/anchors/resolve",
        r#"{"fileId":"f-1","detachedThreadIds":["u-1"]}"#,
    )
    .await;
    assert!(detached.starts_with("HTTP/1.1 200"), "response: {detached}");
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["threads"][0]["orphaned"], true);

    let resolved = post_json_path(
        addr,
        "/api/anchors/resolve",
        r#"{"fileId":"f-1","detachedThreadIds":[]}"#,
    )
    .await;
    assert!(resolved.starts_with("HTTP/1.1 200"), "response: {resolved}");
    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert!(snapshot["threads"][0].get("orphaned").is_none());

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn pr_backend_import_draft_publish_retry_and_success_protocol() {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let secret = "a".repeat(64);
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(32)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_pr_session(
        discuss::pr::GithubPrUrl::parse("https://github.com/acme/project/pull/51").unwrap(),
        secret.clone(),
    )
    .with_no_save(true)
    .with_idle_timeout_secs(0)
    .with_source(discuss::state::Source {
        files: vec![discuss::state::File {
            id: discuss::state::FileId("pr-overview".to_string()),
            path: "pr-overview.md".to_string(),
            kind: discuss::state::FileKind::Markdown,
            content: "loading".to_string(),
        }],
    });
    let server = tokio::spawn(serve(addr, app_state.clone(), pending()));
    wait_for_server(addr).await;

    let bundle = json!({
        "schemaVersion": 1,
        "importId": format!("acme/project#51@{}", "b".repeat(40)),
        "pr": {
            "owner": "acme", "repo": "project", "number": 51,
            "url": "https://github.com/acme/project/pull/51",
            "title": "Improve it", "body": "Description", "state": "OPEN", "isDraft": false,
            "author": {"login": "octocat", "url": "https://github.com/octocat"},
            "base": {"ref": "main", "sha": "a".repeat(40)},
            "head": {"ref": "feature", "sha": "b".repeat(40)}
        },
        "overviewMarkdown": "# PR #51\n\nExisting discussion.",
        "diff": {"contextLines": 10, "contextSource": "git-unified-10"},
        "files": [{
            "key": "src/lib.rs", "oldPath": "src/lib.rs", "newPath": "src/lib.rs",
            "status": "modified", "binary": false,
            "diff": "diff --git a/src/lib.rs b/src/lib.rs\n@@ -1 +1 @@\n-old\n+new\n"
        }],
        "discussions": [{
            "id": "review-thread:456", "kind": "reviewThread",
            "author": {"login": "reviewer", "url": "https://github.com/reviewer"},
            "createdAt": "2026-09-01T00:00:00Z",
            "url": "https://github.com/acme/project/pull/51#discussion_r456",
            "body": "Please fix", "reviewId": 123, "rootCommentId": 456,
            "resolved": false, "outdated": false, "comments": []
        }],
        "seedThreads": [{
            "discussionId": "review-thread:456", "fileKey": "src/lib.rs",
            "rootCommentId": 456, "githubThreadNodeId": "PRRT_node", "path": "src/lib.rs",
            "line": 1, "side": "RIGHT", "startLine": null, "startSide": null,
            "commitId": "b".repeat(40), "body": "Please fix",
            "url": "https://github.com/acme/project/pull/51#discussion_r456",
            "author": {"login": "reviewer", "url": "https://github.com/reviewer"},
            "createdAt": "2026-09-01T00:00:00Z", "resolved": false, "outdated": false
        }]
    })
    .to_string();

    let unauthorized = post_json_with_bearer(addr, "/api/pr/import", &bundle, None).await;
    assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");
    let imported = post_json_with_bearer(addr, "/api/pr/import", &bundle, Some(&secret)).await;
    assert!(imported.starts_with("HTTP/1.1 200"), "{imported}");
    let imported_json = response_json(&imported);
    assert_eq!(imported_json["idempotent"], false);
    assert_eq!(
        imported_json["seededThreadIds"],
        json!(["gh-review-thread-456"])
    );
    let diff_file_id = imported_json["files"][0]["fileId"]
        .as_str()
        .expect("diff file id")
        .to_string();
    let imported_event = stdout_string(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["kind"] == "pr.imported")
        .expect("agent receives concrete imported file IDs");
    assert_eq!(imported_event["payload"]["overviewFileId"], "pr-overview");
    assert_eq!(
        imported_event["payload"]["files"][0]["fileId"],
        diff_file_id
    );
    assert_eq!(
        imported_event["payload"]["seededThreadIds"],
        json!(["gh-review-thread-456"])
    );
    let repeated = post_json_with_bearer(addr, "/api/pr/import", &bundle, Some(&secret)).await;
    assert_eq!(response_json(&repeated)["idempotent"], true);
    let mut changed_bundle: Value = serde_json::from_str(&bundle).unwrap();
    changed_bundle["overviewMarkdown"] = json!("# changed");
    let conflicting = post_json_with_bearer(
        addr,
        "/api/pr/import",
        &changed_bundle.to_string(),
        Some(&secret),
    )
    .await;
    assert!(conflicting.starts_with("HTTP/1.1 409"), "{conflicting}");

    let generic_done = post_path_no_body(addr, "/api/done").await;
    assert!(generic_done.starts_with("HTTP/1.1 409"), "{generic_done}");
    assert_eq!(
        response_json(&generic_done)["error"]["code"],
        "pr_publication_required"
    );

    let snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(snapshot["sourceVersion"], 1);
    assert_eq!(snapshot["files"].as_array().unwrap().len(), 2);
    assert_eq!(snapshot["threads"][0]["anchorStart"], 3);
    assert_eq!(
        snapshot["threads"][0]["lineRange"],
        json!({"start": 3, "end": 3})
    );
    assert!(snapshot["prSession"].get("secret").is_none());
    assert!(
        snapshot["prSession"]["viewedFiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let overview_viewed = post_path_no_body(addr, "/api/pr/files/pr-overview/viewed").await;
    assert!(
        overview_viewed.starts_with("HTTP/1.1 404"),
        "{overview_viewed}"
    );
    let viewed = post_path_no_body(addr, &format!("/api/pr/files/{diff_file_id}/viewed")).await;
    assert!(viewed.starts_with("HTTP/1.1 200"), "{viewed}");
    let viewed = response_json(&viewed);
    assert_eq!(viewed["fileId"], diff_file_id);
    assert_eq!(viewed["headSha"], "b".repeat(40));
    DateTime::parse_from_rfc3339(viewed["viewedAt"].as_str().unwrap())
        .expect("viewedAt should be RFC3339");
    let viewed_snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(viewed_snapshot["prSession"]["viewedFiles"][0], viewed);

    let cleared = delete_path(addr, &format!("/api/pr/files/{diff_file_id}/viewed")).await;
    assert!(cleared.starts_with("HTTP/1.1 200"), "{cleared}");
    let cleared_snapshot = response_json(&get_path(addr, "/api/state").await);
    assert!(
        cleared_snapshot["prSession"]["viewedFiles"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let local_thread = post_json_path(
        addr,
        "/api/threads",
        &json!({
            "fileId": diff_file_id, "anchorStart": 3, "anchorEnd": 3,
            "lineRange": {"start": 1, "end": 1}, "snippet": "hunk", "text": "Local comment"
        })
        .to_string(),
    )
    .await;
    assert!(local_thread.starts_with("HTTP/1.1 200"), "{local_thread}");
    let imported_reply = post_json_path(
        addr,
        "/api/threads/gh-review-thread-456/replies",
        r#"{"text":"Local reply"}"#,
    )
    .await;
    assert!(
        imported_reply.starts_with("HTTP/1.1 200"),
        "{imported_reply}"
    );

    let prepare = post_json_path(addr, "/api/pr/prepare", "{}").await;
    assert!(prepare.starts_with("HTTP/1.1 202"), "{prepare}");
    let prepare_json = response_json(&prepare);
    assert!(
        prepare_json["draft"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["include"] == false)
    );
    let events = stdout_string(&stdout)
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "pr.summary.requested")
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| event["kind"] == "pr.publish.requested")
            .count(),
        0
    );
    let summary_request_id = prepare_json["requestId"].as_str().unwrap();
    let summary = post_json_with_bearer(
        addr,
        "/api/pr/summary",
        &json!({"requestId": summary_request_id, "summary": "Review summary"}).to_string(),
        Some(&secret),
    )
    .await;
    assert!(summary.starts_with("HTTP/1.1 200"), "{summary}");
    let draft = response_json(&summary);
    let updates = draft["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            json!({
                "itemId": item["id"], "include": true,
                "text": format!("publish {}", item["id"].as_str().unwrap())
            })
        })
        .collect::<Vec<_>>();
    let stale = post_json_path(
        addr,
        "/api/pr/draft",
        &json!({
            "draftId": draft["draftId"],
            "revision": draft["revision"].as_u64().unwrap() - 1,
            "action": "requestChanges", "summary": "Edited summary", "items": updates
        })
        .to_string(),
    )
    .await;
    assert!(stale.starts_with("HTTP/1.1 409"), "{stale}");

    let mut immutable_target_update = updates.clone();
    immutable_target_update[0]["destination"] = json!({"kind": "none"});
    let immutable = post_json_path(
        addr,
        "/api/pr/draft",
        &json!({
            "draftId": draft["draftId"], "revision": draft["revision"],
            "action": "requestChanges", "summary": "Edited summary",
            "items": immutable_target_update
        })
        .to_string(),
    )
    .await;
    assert!(immutable.starts_with("HTTP/1.1 422"), "{immutable}");

    let updated = post_json_path(
        addr,
        "/api/pr/draft",
        &json!({
            "draftId": draft["draftId"], "revision": draft["revision"],
            "action": "requestChanges", "summary": "Edited summary", "items": updates
        })
        .to_string(),
    )
    .await;
    assert!(updated.starts_with("HTTP/1.1 200"), "{updated}");
    let updated = response_json(&updated);
    let confirmed = post_json_path(
        addr,
        "/api/pr/confirm",
        &json!({"draftId": updated["draftId"], "revision": updated["revision"]}).to_string(),
    )
    .await;
    assert!(confirmed.starts_with("HTTP/1.1 200"), "{confirmed}");
    let confirmed = response_json(&confirmed);
    assert!(
        confirmed["previewGfm"]
            .as_str()
            .unwrap()
            .contains("Edited summary")
    );
    assert!(
        confirmed["previewHtml"]
            .as_str()
            .unwrap()
            .contains("Edited summary")
    );
    assert_eq!(
        stdout_string(&stdout)
            .lines()
            .filter(|line| line.contains("pr.publish.requested"))
            .count(),
        0
    );

    let publish_body = json!({
        "draftId": confirmed["draftId"], "revision": confirmed["revision"],
        "digest": confirmed["digest"]
    })
    .to_string();
    let publish = post_json_path(addr, "/api/pr/publish", &publish_body).await;
    assert!(publish.starts_with("HTTP/1.1 200"), "{publish}");
    let first_publish_id = response_json(&publish)["requestId"]
        .as_str()
        .unwrap()
        .to_string();
    let repeated_publish = post_json_path(addr, "/api/pr/publish", &publish_body).await;
    assert_eq!(
        response_json(&repeated_publish)["requestId"],
        first_publish_id
    );
    let locked_thread = post_json_path(
        addr,
        "/api/threads",
        &json!({
            "fileId": diff_file_id, "anchorStart": 3, "anchorEnd": 3,
            "lineRange": {"start": 3, "end": 3}, "snippet": "new", "text": "too late"
        })
        .to_string(),
    )
    .await;
    assert!(locked_thread.starts_with("HTTP/1.1 409"), "{locked_thread}");
    assert_eq!(
        response_json(&locked_thread)["error"]["code"],
        "pr_publication_locked"
    );
    let publish_events = stdout_string(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["kind"] == "pr.publish.requested")
        .collect::<Vec<_>>();
    assert_eq!(publish_events.len(), 1);
    assert_eq!(
        publish_events[0]["payload"]["review"]["githubRequest"]["event"],
        "REQUEST_CHANGES"
    );
    assert_eq!(
        publish_events[0]["payload"]["review"]["githubRequest"]["body"],
        "Edited summary"
    );
    assert!(
        publish_events[0]["payload"]["review"]["githubRequest"]["comments"][0]
            .get("operationId")
            .is_none()
    );
    assert!(
        publish_events[0]["payload"]["replies"][0]["githubRequest"]
            .get("operationId")
            .is_none()
    );
    assert_eq!(
        publish_events[0]["payload"]["replies"][0]["rootCommentId"],
        456
    );
    let reply_operation = publish_events[0]["payload"]["replies"][0]["operationId"]
        .as_str()
        .unwrap();

    let failure = post_json_with_bearer(
        addr,
        "/api/pr/publication-result",
        &json!({
            "requestId": first_publish_id, "status": "failed",
            "replies": [{
                "operationId": reply_operation, "rootCommentId": 456, "id": 888,
                "url": "https://github.com/acme/project/pull/51#discussion_r888"
            }],
            "completedOperations": [reply_operation], "unknownOperations": [],
            "error": {"code": "github_error", "message": "safe failure"}
        })
        .to_string(),
        Some(&secret),
    )
    .await;
    assert!(failure.starts_with("HTTP/1.1 200"), "{failure}");
    let failed_snapshot = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(failed_snapshot["prSession"]["phase"], "failed");
    assert_eq!(
        failed_snapshot["prSession"]["draft"]["summary"],
        "Edited summary"
    );
    let completed_reply_item = failed_snapshot["prSession"]["draft"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["destination"]["kind"] == "existingReviewThread")
        .expect("reply draft item");
    assert_eq!(completed_reply_item["completed"], true);

    let retry = post_json_path(addr, "/api/pr/publish", &publish_body).await;
    assert!(retry.starts_with("HTTP/1.1 200"), "{retry}");
    let retry_id = response_json(&retry)["requestId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(retry_id, first_publish_id);
    let latest_publish = stdout_string(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|event| event["kind"] == "pr.publish.requested")
        .unwrap();
    assert!(
        latest_publish["payload"]["replies"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let incomplete_success = post_json_with_bearer(
        addr,
        "/api/pr/publication-result",
        &json!({
            "requestId": retry_id, "status": "succeeded",
            "replies": [], "completedOperations": [], "unknownOperations": []
        })
        .to_string(),
        Some(&secret),
    )
    .await;
    assert!(
        incomplete_success.starts_with("HTTP/1.1 400"),
        "{incomplete_success}"
    );

    let success = post_json_with_bearer(
        addr,
        "/api/pr/publication-result",
        &json!({
            "requestId": retry_id, "status": "succeeded",
            "review": {"id": 999, "url": "https://github.com/acme/project/pull/51#pullrequestreview-999"},
            "replies": [], "completedOperations": ["review"], "unknownOperations": []
        })
        .to_string(),
        Some(&secret),
    )
    .await;
    assert!(success.starts_with("HTTP/1.1 200"), "{success}");
    let events = stdout_string(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect::<Vec<_>>();
    assert_eq!(events.last().unwrap()["kind"], "session.done");
    assert_eq!(
        events.last().unwrap()["payload"]["prSession"]["phase"],
        "published"
    );
    timeout(Duration::from_secs(3), server)
        .await
        .expect("PR success should trigger delayed shutdown")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

#[tokio::test]
async fn pr_routes_are_unavailable_outside_pr_sessions() {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, AppState::for_process(), async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    let response = post_json_path(addr, "/api/pr/prepare", "{}").await;
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert_eq!(response_json(&response)["error"]["code"], "not_pr_session");
    shutdown_tx.send(()).unwrap();
    timeout(Duration::from_secs(1), server)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn ui_prefs_round_trip_to_disk_and_seed_the_page() {
    let prefs_dir = tempfile::tempdir().expect("temp dir");
    let prefs_path = prefs_dir.path().join("prefs.json");

    let addr = free_loopback_addr();
    let app_state = AppState::for_process()
        .with_markdown_source("# Review Plan\n\nBody text.")
        .with_prefs_path(&prefs_path);
    let (shutdown_tx, shutdown_rx_signal) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx_signal.await;
    }));
    wait_for_server(addr).await;

    let saved = post_json_path(addr, "/api/prefs", r#"{"cmdEnterToSend":false}"#).await;
    assert!(saved.starts_with("HTTP/1.1 200"), "{saved}");
    let body: Value = serde_json::from_str(response_body(&saved)).expect("prefs response json");
    assert_eq!(body["prefs"]["cmdEnterToSend"], json!(false));

    // A second setting must not clobber the first.
    let merged = post_json_path(addr, "/api/prefs", r#"{"theme":"dark"}"#).await;
    let merged_body: Value = serde_json::from_str(response_body(&merged)).expect("merged json");
    assert_eq!(merged_body["prefs"]["cmdEnterToSend"], json!(false));
    assert_eq!(merged_body["prefs"]["theme"], json!("dark"));

    let stored = discuss::prefs::load(&prefs_path);
    assert_eq!(stored.cmd_enter_to_send, Some(false));
    assert_eq!(stored.theme, Some(discuss::prefs::Theme::Dark));

    // The page must carry the saved values, since the browser's own storage is
    // scoped to this session's port and starts empty on the next run.
    let page = get_root(addr).await;
    assert!(
        page.contains(r#""cmdEnterToSend":false"#),
        "prefs missing from page"
    );
    assert!(page.contains("window.__DISCUSS_PREFS__ = {"));

    let bad_theme = post_json_path(addr, "/api/prefs", r#"{"theme":"neon"}"#).await;
    assert!(bad_theme.starts_with("HTTP/1.1 400"), "{bad_theme}");
    let unknown_key = post_json_path(addr, "/api/prefs", r#"{"nope":1}"#).await;
    assert!(unknown_key.starts_with("HTTP/1.1 400"), "{unknown_key}");
    let empty = post_json_path(addr, "/api/prefs", "{}").await;
    assert!(empty.starts_with("HTTP/1.1 400"), "{empty}");
    // The rejected writes must not have touched the stored preferences.
    assert_eq!(
        discuss::prefs::load(&prefs_path).theme,
        Some(discuss::prefs::Theme::Dark)
    );

    shutdown_tx.send(()).expect("send shutdown signal");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    // A demo must answer the page coherently without reaching into the user's
    // home directory, even with a saved prefs file in place.
    let demo_addr = free_loopback_addr();
    let demo_state = AppState::for_process()
        .with_markdown_source("# Demo\n\nBody text.")
        .with_prefs_path(&prefs_path)
        .with_offline_demo();
    let (demo_shutdown_tx, demo_shutdown_rx) = oneshot::channel();
    let demo_server = tokio::spawn(serve(demo_addr, demo_state, async move {
        let _ = demo_shutdown_rx.await;
    }));
    wait_for_server(demo_addr).await;

    let demo_response = post_json_path(demo_addr, "/api/prefs", r#"{"theme":"light"}"#).await;
    assert!(demo_response.starts_with("HTTP/1.1 200"), "{demo_response}");
    assert_eq!(
        discuss::prefs::load(&prefs_path).theme,
        Some(discuss::prefs::Theme::Dark)
    );
    // And the demo page renders with defaults, not the developer's own prefs.
    assert!(
        !get_root(demo_addr)
            .await
            .contains(r#"<script id="discuss-prefs">"#)
    );

    demo_shutdown_tx
        .send(())
        .expect("send demo shutdown signal");
    timeout(Duration::from_secs(1), demo_server)
        .await
        .expect("demo server exits within timeout")
        .expect("demo server task should not panic")
        .expect("demo server shutdown should succeed");
}

fn free_loopback_addr() -> SocketAddr {
    let listener = StdTcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("allocate free port");
    listener.local_addr().expect("free listener addr")
}

async fn wait_for_server(addr: SocketAddr) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);

    loop {
        match TcpStream::connect(addr).await {
            Ok(_) => return,
            Err(error) if tokio::time::Instant::now() < deadline => {
                let _ = error;
                sleep(Duration::from_millis(10)).await;
            }
            Err(error) => panic!("server did not start at {addr}: {error}"),
        }
    }
}

async fn get_root(addr: SocketAddr) -> String {
    get_path(addr, "/").await
}

async fn get_path(addr: SocketAddr, path: &str) -> String {
    String::from_utf8(get_path_bytes(addr, path).await).expect("response should be utf-8")
}

async fn get_path_bytes(addr: SocketAddr, path: &str) -> Vec<u8> {
    let mut stream = open_get_path(addr, path).await;
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read response");
    response
}

fn http_body_offset(response: &[u8]) -> usize {
    response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("http response should contain a body separator")
}

fn test_verdict_config() -> VerdictConfig {
    VerdictConfig {
        prompt: Some("Final verdict?".to_string()),
        options: vec![
            VerdictOption {
                id: "approved".to_string(),
                label: "Approve".to_string(),
                style: VerdictStyle::Positive,
                feedback_required: false,
            },
            VerdictOption {
                id: "declined".to_string(),
                label: "Decline".to_string(),
                style: VerdictStyle::Negative,
                feedback_required: true,
            },
        ],
    }
}

async fn assert_verdict_rejection_is_noop_then_valid(invalid_body: &str, expected_code: &str) {
    let addr = free_loopback_addr();
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_no_save(true)
    .with_idle_timeout_secs(0)
    .with_verdict_config(Some(test_verdict_config()));
    let server = tokio::spawn(serve(addr, app_state, pending()));

    wait_for_server(addr).await;

    let response = post_json_path(addr, "/api/done", invalid_body).await;

    assert!(
        response.starts_with("HTTP/1.1 400 Bad Request"),
        "expected 400 response, got {response}"
    );
    assert_eq!(response_json(&response)["error"]["code"], expected_code);
    assert!(
        stdout_string(&stdout).is_empty(),
        "rejected verdict must not emit session.done"
    );

    let state_response = get_path(addr, "/api/state").await;
    assert!(
        state_response.starts_with("HTTP/1.1 200 OK"),
        "server should still be alive after rejection: {state_response}"
    );

    let response = post_json_path(
        addr,
        "/api/done",
        r#"{"verdict":{"optionId":"declined","feedback":"needs work"}}"#,
    )
    .await;

    assert!(response.starts_with("HTTP/1.1 200 OK"), "{response}");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");

    let stdout = stdout_string(&stdout);
    assert!(
        stdout.contains("session.done"),
        "valid retry should emit session.done: {stdout}"
    );
    assert!(
        stdout.contains("needs work"),
        "valid retry should carry verdict feedback: {stdout}"
    );
}

#[tokio::test]
async fn browser_mutations_reject_cross_origin_requests_but_allow_originless_clients() {
    let addr = free_loopback_addr();
    let app_state = AppState::for_process().with_idle_timeout_secs(0);
    let server = tokio::spawn(serve(addr, app_state, std::future::pending()));
    wait_for_server(addr).await;

    let rejected = post_with_headers(
        addr,
        "/api/done",
        &[
            ("Origin", "http://127.0.0.1:49999"),
            ("Sec-Fetch-Site", "same-site"),
        ],
    )
    .await;
    assert!(rejected.starts_with("HTTP/1.1 403"), "{rejected}");
    assert_eq!(
        response_json(&rejected)["error"]["code"],
        "cross_origin_request"
    );
    assert!(
        get_path(addr, "/api/state")
            .await
            .starts_with("HTTP/1.1 200"),
        "cross-origin Done must not stop the session"
    );

    let mut rebound = TcpStream::connect(addr)
        .await
        .expect("connect rebound request");
    rebound
        .write_all(
            b"POST /api/done HTTP/1.1\r\nHost: attacker.example\r\nOrigin: http://attacker.example\r\nSec-Fetch-Site: same-origin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )
        .await
        .expect("write rebound request");
    let mut rebound_response = String::new();
    rebound
        .read_to_string(&mut rebound_response)
        .await
        .expect("read rebound response");
    assert!(
        rebound_response.starts_with("HTTP/1.1 403"),
        "forged matching Host/Origin must not bypass loopback origin checks: {rebound_response}"
    );

    let origin = format!("http://{addr}");
    let same_origin = post_with_headers(
        addr,
        "/api/threads/missing/unresolve",
        &[("Origin", &origin), ("Sec-Fetch-Site", "same-origin")],
    )
    .await;
    assert!(
        same_origin.starts_with("HTTP/1.1 404"),
        "a same-origin mutation must reach its handler: {same_origin}"
    );

    let done = post_path_no_body(addr, "/api/done").await;
    assert!(done.starts_with("HTTP/1.1 200"), "{done}");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits within timeout")
        .expect("server task should not panic")
        .expect("server shutdown should succeed");
}

async fn post_json_path(addr: SocketAddr, path: &str, body: &str) -> String {
    try_post_json_path(addr, path, body)
        .await
        .expect("POST request should succeed")
}

async fn post_json_with_bearer(
    addr: SocketAddr,
    path: &str,
    body: &str,
    bearer: Option<&str>,
) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let authorization = bearer
        .map(|secret| format!("Authorization: Bearer {secret}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{authorization}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}

async fn post_with_headers(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let extra_headers = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{extra_headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}

async fn post_path_no_body(addr: SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read response");
    String::from_utf8(response).expect("response should be utf-8")
}

async fn try_post_json_path(addr: SocketAddr, path: &str, body: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(addr).await?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;

    let mut response = String::new();
    stream.read_to_string(&mut response).await?;

    Ok(response)
}

async fn patch_json_path(addr: SocketAddr, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!(
        "PATCH {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}

async fn delete_path(addr: SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!("DELETE {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}

async fn delete_json_path(addr: SocketAddr, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!(
        "DELETE {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");

    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}

type PageSocket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

async fn open_page_socket(addr: SocketAddr) -> PageSocket {
    let (socket, response) = tokio_tungstenite::connect_async(format!("ws://{addr}/api/ws"))
        .await
        .expect("page socket should connect");
    assert_eq!(response.status(), 101);
    socket
}

/// The next `{kind, payload}` event on a page socket.
async fn next_page_event(socket: &mut PageSocket) -> Value {
    let message = timeout(Duration::from_secs(1), socket.next())
        .await
        .expect("page socket message within timeout")
        .expect("page socket should stay open")
        .expect("page socket message should be readable");
    serde_json::from_str(message.to_text().expect("page event should be text"))
        .expect("page event should be JSON")
}

/// Sends a raw WebSocket handshake and returns the response head, so tests
/// can control `Host` and `Origin` exactly.
async fn page_socket_handshake(addr: SocketAddr, host: &str, headers: &[(&str, &str)]) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let extra_headers = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let request = format!(
        "GET /api/ws HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{extra_headers}\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write handshake");
    // Read byte by byte: binary frames can follow a 101 head immediately.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = timeout(Duration::from_secs(1), stream.read_u8())
            .await
            .expect("handshake response within timeout")
            .expect("handshake response should be readable");
        head.push(byte);
    }
    String::from_utf8(head).expect("handshake head should be utf-8")
}

async fn open_get_path(addr: SocketAddr, path: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");

    stream
}

#[derive(Clone, Debug)]
struct SharedWriter(Arc<Mutex<Vec<u8>>>);

impl Write for SharedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0
            .lock()
            .expect("stdout capture lock should not be poisoned")
            .extend_from_slice(buf);

        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn stdout_string(stdout: &Arc<Mutex<Vec<u8>>>) -> String {
    let bytes = stdout
        .lock()
        .expect("stdout capture lock should not be poisoned")
        .clone();

    String::from_utf8(bytes).expect("stdout capture should be utf-8")
}

fn stdout_events(stdout: &Arc<Mutex<Vec<u8>>>) -> Vec<Value> {
    stdout_string(stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("stdout event should be JSON"))
        .collect()
}

async fn wait_for_stdout_events(
    stdout: &Arc<Mutex<Vec<u8>>>,
    expected_count: usize,
    max_wait: Duration,
) -> Vec<Value> {
    let deadline = tokio::time::Instant::now() + max_wait;

    loop {
        let events = stdout_events(stdout);

        if events.len() >= expected_count {
            return events;
        }

        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {expected_count} stdout events; saw {}: {}",
            events.len(),
            stdout_string(stdout)
        );
        sleep(Duration::from_millis(25)).await;
    }
}

fn assert_js_headers(response: &str) {
    let headers = response.to_ascii_lowercase();
    assert!(headers.contains("content-type: application/javascript"));
    assert!(headers.contains("cache-control: public, max-age=86400"));
}

fn assert_json_headers(response: &str) {
    let headers = response.to_ascii_lowercase();
    assert!(headers.contains("content-type: application/json"));
}

fn assert_sse_headers(response: &str) {
    let headers = response.to_ascii_lowercase();
    assert!(headers.contains("content-type: text/event-stream"));
    assert!(headers.contains("cache-control: no-cache"));
}

async fn read_until(stream: &mut TcpStream, needle: &str) -> String {
    let mut response = Vec::new();
    let needle = needle.as_bytes();

    loop {
        let mut chunk = [0; 1024];
        let read = timeout(Duration::from_secs(1), stream.read(&mut chunk))
            .await
            .expect("read before timeout")
            .expect("read response");
        if read == 0 {
            break;
        }

        response.extend_from_slice(&chunk[..read]);
        if response
            .windows(needle.len())
            .any(|window| window == needle)
        {
            break;
        }
    }

    String::from_utf8(response).expect("response should be utf-8")
}

// Read precisely through the separator so the first SSE frame cannot be consumed with headers,
// and adjacent frames remain available for ordered assertions.
async fn read_sse_until(stream: &mut TcpStream, separator: &[u8]) -> String {
    timeout(Duration::from_secs(2), async {
        let mut bytes = Vec::new();
        loop {
            let mut byte = [0];
            stream
                .read_exact(&mut byte)
                .await
                .expect("SSE stream remains open");
            bytes.push(byte[0]);
            if bytes.ends_with(separator) {
                return String::from_utf8(bytes).expect("SSE UTF-8");
            }
        }
    })
    .await
    .expect("SSE frame before timeout")
}

async fn read_sse_headers(stream: &mut TcpStream) -> String {
    read_sse_until(stream, b"\r\n\r\n").await
}

async fn read_sse_frame(stream: &mut TcpStream) -> String {
    read_sse_until(stream, b"\n\n").await
}

async fn assert_no_sse_event(stream: &mut TcpStream) {
    let mut chunk = [0; 128];
    let read = timeout(Duration::from_millis(100), stream.read(&mut chunk)).await;

    assert!(read.is_err(), "unexpected SSE bytes: {read:?}");
}

fn timestamp(second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 4, 23, 2, 30, second)
        .single()
        .expect("valid timestamp")
}

fn thread(id: &str, anchor_start: usize) -> Thread {
    thread_with_kind(id, anchor_start, ThreadKind::User)
}

fn draft(text: &str, second: u32) -> Draft {
    Draft {
        text: text.to_string(),
        updated_at: timestamp(second),
    }
}

fn thread_with_kind(id: &str, anchor_start: usize, kind: ThreadKind) -> Thread {
    Thread {
        id: ThreadId(id.to_string()),
        file_id: default_file_id(),
        anchor_start,
        anchor_end: anchor_start + 1,
        image_anchor: None,
        snippet: format!("snippet {id}"),
        breadcrumb: "Overview".to_string(),
        text: format!("thread {id}"),
        created_at: timestamp(0),
        kind,
        line_range: None,
        orphaned: false,
        element_anchor: None,
        audio_id: None,
        audio_path: None,
    }
}

fn all_commentable_blocks_markdown(heading: &str) -> String {
    r#"---
title: Demo
---
# __HEADING__
## Level two
### Level three
#### Level four
##### Level five
###### Not commentable

Paragraph.

> Quote
>
> - nested item
> - nested code:
>
>   ```text
>   nested
>   ```

- top item
  - nested item
- [x] task item

| a | b |
| - | - |
| c | d |

```rust
fn main() {}
```

```mermaid
graph TD
A---B
```

Reference.[^note]

Later.

[^note]: Footnote detail.
"#
    .replacen("__HEADING__", heading, 1)
}

fn response_body(response: &str) -> &str {
    response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .expect("http response should contain a body separator")
}

fn response_json(response: &str) -> Value {
    serde_json::from_str(response_body(response)).expect("response body should be JSON")
}

fn stamped_indices(html: &str) -> Vec<u64> {
    html.split("data-anchor-idx=\"")
        .skip(1)
        .map(|suffix| {
            suffix
                .split_once('"')
                .expect("anchor stamp should have a closing quote")
                .0
                .parse()
                .expect("anchor stamp should be numeric")
        })
        .collect()
}

fn block_indices(response: &Value) -> Vec<u64> {
    response["blocks"]
        .as_array()
        .expect("blocks array")
        .iter()
        .map(|block| block["index"].as_u64().expect("numeric block index"))
        .collect()
}

fn sse_data_json(event: &str) -> Value {
    let data = event
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .expect("SSE event data");
    serde_json::from_str(data).expect("SSE data should be JSON")
}

fn rendered_files_json(body: &str) -> Value {
    let open = "window.__DISCUSS_RENDERED_FILES__ = ";
    let start = body.find(open).expect("rendered-files script") + open.len();
    let end = body[start..]
        .find(";\n</script>")
        .map(|offset| start + offset)
        .expect("rendered-files assignment terminator");
    serde_json::from_str(&body[start..end]).expect("rendered-files assignment should be JSON")
}

fn doc_content(body: &str) -> &str {
    let open = "<section id=\"doc-content\">";
    let close = "</section>";
    let start = body.find(open).expect("doc-content start") + open.len();
    let end = body[start..].find(close).expect("doc-content end") + start;

    &body[start..end]
}

fn initial_state_script(body: &str) -> &str {
    let open = "<script id=\"discuss-initial-state\">";
    let close = "</script>";
    let start = body.find(open).expect("initial-state script start") + open.len();
    let end = body[start..].find(close).expect("initial-state script end") + start;

    &body[start..end]
}

// ---------- Held-back rewrites ----------

async fn proposal_server(
    app_state: AppState,
) -> (
    SocketAddr,
    oneshot::Sender<()>,
    tokio::task::JoinHandle<discuss::Result<()>>,
) {
    let addr = free_loopback_addr();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let server = tokio::spawn(serve(addr, app_state, async move {
        let _ = shutdown_rx.await;
    }));
    wait_for_server(addr).await;
    (addr, shutdown_tx, server)
}

#[tokio::test]
async fn proposal_waits_until_accepted_then_applies_only_chosen_hunks() {
    let temp_dir = tempfile::tempdir().expect("tempdir");
    let doc_path = temp_dir.path().join("doc.md");
    fs::write(&doc_path, BLOCK_DOC).expect("write fixture");
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_source(file_backed_source(&doc_path, BLOCK_DOC));
    {
        let mut state = app_state.state.write().expect("state lock");
        let mut first = thread("u-first", 2);
        first.line_range = Some(discuss::state::LineRange { start: 1, end: 1 });
        state.add_thread(first);
        state.add_thread(thread("u-last", 5)); // Last paragraph
    }
    let (addr, shutdown_tx, server) = proposal_server(app_state).await;

    // Rewrite the title (hunk 1) and drop the last paragraph (hunk 2).
    let rewrite = "# New title\n\nFirst paragraph.\n\n- item one\n- item two\n";
    let body = json!({ "markdown": rewrite, "summary": "Tighter", "baseVersion": 0 });
    let response = post_json_path(addr, "/api/proposals", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 201"), "response: {response}");
    let proposal = response_json(&response);
    let id = proposal["proposalId"].as_str().expect("id").to_string();
    let hunks = proposal["hunks"].as_array().expect("hunks");
    assert_eq!(hunks.len(), 2);
    assert_eq!(hunks[0]["oldAnchorStart"], 1);
    assert!(hunks[0]["newHtml"].as_str().unwrap().contains("New title"));

    // Nothing changed yet: state, source and file are untouched.
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 0);
    assert_eq!(fs::read_to_string(&doc_path).unwrap(), BLOCK_DOC);
    let listing = response_json(&get_path(addr, "/api/proposals").await);
    assert_eq!(listing["proposals"][0]["proposalId"], id);
    assert_eq!(listing["proposals"][0]["stale"], false);

    // A nonempty body without Content-Type must not silently accept all hunks.
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let untyped_body = r#"{"hunkIds":[1]}"#;
    stream.write_all(format!(
        "POST /api/proposals/{id}/accept HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{untyped_body}",
        untyped_body.len()
    ).as_bytes()).await.expect("write untyped request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    assert!(response.starts_with("HTTP/1.1 415"), "response: {response}");
    let malformed = post_json_path(addr, &format!("/api/proposals/{id}/accept"), "{").await;
    assert!(
        malformed.starts_with("HTTP/1.1 400"),
        "response: {malformed}"
    );
    assert_eq!(
        response_json(&get_path(addr, "/api/state").await)["sourceVersion"],
        0
    );
    assert_eq!(fs::read_to_string(&doc_path).unwrap(), BLOCK_DOC);

    // Unknown hunk ids are rejected.
    let response = post_json_path(
        addr,
        &format!("/api/proposals/{id}/accept"),
        &json!({ "hunkIds": [9] }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");

    // An empty selection is rejected without consuming the proposal or mutating state.
    let response = post_json_path(
        addr,
        &format!("/api/proposals/{id}/accept"),
        &json!({ "hunkIds": [] }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 400"), "response: {response}");
    let unchanged = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(unchanged["sourceVersion"], 0);
    assert_eq!(fs::read_to_string(&doc_path).unwrap(), BLOCK_DOC);
    assert!(!stdout_string(&stdout).contains("proposal.accepted"));

    // Accept only the title change.
    let response = post_json_path(
        addr,
        &format!("/api/proposals/{id}/accept"),
        &json!({ "hunkIds": [1] }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let accepted = response_json(&response);
    assert_eq!(accepted["acceptedHunkIds"], json!([1]));
    assert_eq!(accepted["rejectedHunks"][0]["id"], 2);

    let expected = "# New title\n\nFirst paragraph.\n\n- item one\n- item two\n\nLast paragraph.\n";
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 1);
    let threads = state["threads"].as_array().expect("threads");
    let first = threads.iter().find(|t| t["id"] == "u-first").unwrap();
    assert_eq!(first["lineRange"], json!({"start": 1, "end": 1}));
    let last = threads.iter().find(|t| t["id"] == "u-last").unwrap();
    assert!(last.get("lineRange").is_none_or(Value::is_null));
    assert_eq!(last["anchorStart"], 5);
    assert_ne!(last["orphaned"], true);
    let listing = response_json(&get_path(addr, "/api/proposals").await);
    assert_eq!(listing["proposals"], json!([]));

    let out = stdout_string(&stdout);
    assert!(out.contains("\"proposal.accepted\""), "stdout: {out}");
    assert!(!out.contains("\"proposal.created\""), "stdout: {out}");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while fs::read_to_string(&doc_path).unwrap() != expected {
        assert!(tokio::time::Instant::now() < deadline, "file not written");
        sleep(Duration::from_millis(50)).await;
    }

    shutdown_tx.send(()).expect("shutdown");
    timeout(Duration::from_secs(1), server)
        .await
        .expect("server exits")
        .expect("no panic")
        .expect("clean shutdown");
}

#[tokio::test]
async fn proposal_accept_all_orphans_threads_on_deleted_blocks() {
    let app_state = AppState::for_process().with_markdown_source(BLOCK_DOC);
    {
        let mut state = app_state.state.write().expect("state lock");
        state.add_thread(thread("u-last", 5));
    }
    let (addr, shutdown_tx, server) = proposal_server(app_state).await;
    let rewrite = "# Title\n\nFirst paragraph.\n\n- item one\n- item two\n";
    let body = json!({ "markdown": rewrite, "baseVersion": 0 });
    let proposal = response_json(&post_json_path(addr, "/api/proposals", &body.to_string()).await);
    let id = proposal["proposalId"].as_str().unwrap();
    let response = post_path_no_body(addr, &format!("/api/proposals/{id}/accept")).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let state = response_json(&get_path(addr, "/api/state").await);
    let last = state["threads"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "u-last")
        .unwrap()
        .clone();
    assert_eq!(last["orphaned"], true);

    shutdown_tx.send(()).expect("shutdown");
    let _ = timeout(Duration::from_secs(1), server).await;
}

#[tokio::test]
async fn proposals_reject_stale_base_no_changes_and_stale_accept() {
    let app_state = AppState::for_process().with_markdown_source(BLOCK_DOC);
    let (addr, shutdown_tx, server) = proposal_server(app_state).await;

    let body = json!({ "markdown": BLOCK_DOC, "baseVersion": 0 });
    let response = post_json_path(addr, "/api/proposals", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 422"), "response: {response}");

    let body = json!({ "markdown": "# Other\n", "baseVersion": 3 });
    let response = post_json_path(addr, "/api/proposals", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 409"), "response: {response}");

    let body = json!({ "markdown": "# Other\n", "baseVersion": 0 });
    let proposal = response_json(&post_json_path(addr, "/api/proposals", &body.to_string()).await);
    let id = proposal["proposalId"].as_str().unwrap().to_string();

    // The reviewer edits a block while the proposal waits: it goes stale.
    let edit = json!({ "markdown": "Edited.", "sourceVersion": 0 });
    let response = patch_json_path(addr, "/api/blocks/2", &edit.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let listing = response_json(&get_path(addr, "/api/proposals").await);
    assert_eq!(listing["proposals"][0]["stale"], true);
    let response = post_path_no_body(addr, &format!("/api/proposals/{id}/accept")).await;
    assert!(response.starts_with("HTTP/1.1 409"), "response: {response}");

    // Discard with redo tells the agent.
    let response = post_json_path(
        addr,
        &format!("/api/proposals/{id}/discard"),
        &json!({ "redo": true }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    assert_eq!(response_json(&response)["redoRequested"], true);
    let listing = response_json(&get_path(addr, "/api/proposals").await);
    assert_eq!(listing["proposals"], json!([]));

    shutdown_tx.send(()).expect("shutdown");
    let _ = timeout(Duration::from_secs(1), server).await;
}

#[tokio::test]
async fn hold_switch_turns_agent_source_pushes_into_proposals() {
    let stdout = Arc::new(Mutex::new(Vec::new()));
    let app_state = AppState::new(
        State::new_shared(),
        Arc::new(EventBus::new(16)),
        Arc::new(EventEmitter::boxed(SharedWriter(stdout.clone()))),
    )
    .with_markdown_source(BLOCK_DOC)
    .with_hold_agent_edits(true);
    app_state
        .state
        .write()
        .unwrap()
        .add_thread(thread("u-anchor", 2));
    let (addr, shutdown_tx, server) = proposal_server(app_state).await;

    let body = json!({ "markdown": "# Pushed\n", "threadAnchors": [{"threadId": "u-anchor", "orphaned": true}], "summary": "Shorter" });
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 202"), "response: {response}");
    let held = response_json(&response);
    assert_eq!(held["held"], true);
    assert_eq!(held["proposal"]["origin"], "source");
    assert_eq!(held["proposal"]["summary"], "Shorter");
    assert_eq!(held["threadAnchorPolicy"], "mechanical_on_accept");
    let anchor_only = json!({
        "markdown": BLOCK_DOC,
        "threadAnchors": [{"threadId": "u-anchor", "orphaned": true}],
    });
    let response = post_json_path(addr, "/api/source", &anchor_only.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 422"), "response: {response}");
    assert!(response.contains("held_anchor_update"));
    assert!(response.contains("disable Hold edits"));
    let listing = response_json(&get_path(addr, "/api/proposals").await);
    assert_eq!(
        listing["proposals"][0]["proposalId"],
        held["proposal"]["proposalId"]
    );
    let state = response_json(&get_path(addr, "/api/state").await);
    assert_eq!(state["sourceVersion"], 0);
    assert_ne!(state["threads"][0]["orphaned"], true);

    // Switch it off: pushes apply straight away again.
    let response = put_json_path(
        addr,
        "/api/proposals/hold",
        &json!({ "hold": false }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");
    let response = post_json_path(addr, "/api/source", &body.to_string()).await;
    assert!(response.starts_with("HTTP/1.1 200"), "response: {response}");

    // The Rewrite button reaches the agent on stdout.
    let response = post_json_path(
        addr,
        "/api/rewrite",
        &json!({ "instruction": "half as long" }).to_string(),
    )
    .await;
    assert!(response.starts_with("HTTP/1.1 202"), "response: {response}");
    let out = stdout_string(&stdout);
    assert!(out.contains("\"rewrite.requested\""), "stdout: {out}");
    assert!(out.contains("half as long"), "stdout: {out}");

    shutdown_tx.send(()).expect("shutdown");
    let _ = timeout(Duration::from_secs(1), server).await;
}

async fn put_json_path(addr: SocketAddr, path: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect to server");
    let request = format!(
        "PUT {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write request");
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .await
        .expect("read response");
    response
}
