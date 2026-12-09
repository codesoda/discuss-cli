//! Page rendering plus the read-only state, event stream, and asset routes.

use axum::Json;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State as AxumState};
use axum::http::header;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::sync::OnceLock;
use tokio::sync::broadcast;

use crate::assets;
use crate::sse::BroadcastEvent;
use crate::state::{File, FileId, FileKind};
use crate::update::{self, VersionStatus};
use crate::{render, template};

use super::app_state::AppState;
use super::response::{api_error_response, attachment_disposition, javascript_response};
use super::{
    ASSET_CACHE_CONTROL, SSE_HEARTBEAT_INTERVAL, cross_origin_error, request_origin_allowed,
};

pub(super) async fn get_root(AxumState(app_state): AxumState<AppState>, uri: Uri) -> Response {
    let preview_requested = uri
        .query()
        .is_some_and(|query| query.split('&').any(|field| field == "ui=next"));
    match render_root_page(&app_state, preview_requested) {
        Ok(page) => (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            page,
        )
            .into_response(),
        Err(message) => (StatusCode::INTERNAL_SERVER_ERROR, message).into_response(),
    }
}

fn render_root_page(
    app_state: &AppState,
    preview_requested: bool,
) -> std::result::Result<String, String> {
    let snapshot = app_state.snapshot_with_files()?;
    let mut seed = serde_json::to_value(&snapshot)
        .map_err(|error| format!("failed to serialize initial state: {error}"))?;
    seed["voiceNotesEnabled"] = serde_json::json!(app_state.voice_notes_enabled());
    if app_state.is_shared() {
        seed["sharedSession"] = serde_json::json!(true);
    }
    if app_state.is_live() {
        seed["liveSession"] = serde_json::json!(true);
    }
    let initial_state_json = serde_json::to_string(&seed)
        .map_err(|error| format!("failed to serialize initial state: {error}"))?;
    let source = app_state.current_source()?;

    // Every file is pre-rendered and seeded into the page so switching files
    // in the sidebar is a client-side swap with no extra round trip.
    let rendered_files: Vec<RenderedFile> = source
        .files
        .iter()
        .map(|file| RenderedFile {
            id: file.id.clone(),
            html: render_file_html_with_version(
                file,
                app_state.raw_file_version(&file.id),
                app_state.live_frame_url(),
            ),
        })
        .collect();
    let rendered_files_json = serde_json::to_string(&rendered_files)
        .map_err(|error| format!("failed to serialize rendered files: {error}"))?;

    let first_file_html = rendered_files
        .first()
        .map(|file| file.html.clone())
        .unwrap_or_default();

    // Demo sessions render with default preferences so recordings do not pick
    // up whatever the developer has saved.
    let prefs_json = if app_state.is_offline_demo() {
        None
    } else {
        Some(
            serde_json::to_string(&app_state.current_prefs())
                .map_err(|error| format!("failed to serialize preferences: {error}"))?,
        )
    };

    // Temporary rollout path. Keep PR sessions, demos, and the default URL
    // on the established shell until the remaining migration is verified.
    let preview = preview_requested
        && !app_state.is_offline_demo()
        && snapshot.pr_session.is_none()
        && !source.files.is_empty();
    let render_shell = if preview {
        template::render_preview_page
    } else {
        template::render_page
    };
    let page = render_shell(
        &first_file_html,
        &initial_state_json,
        &rendered_files_json,
        prefs_json.as_deref(),
    );
    Ok(if app_state.is_offline_demo() {
        template::without_external_prism_assets(page)
    } else {
        page
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RenderedFile {
    id: FileId,
    html: String,
}

/// Renders one source file to HTML: markdown files through the markdown
/// renderer directly, diff files through a synthesized markdown document,
/// and images through the stable raw-file route with a pin overlay.
pub(super) fn render_file_html(file: &File) -> String {
    render_file_html_with_version(file, None, None)
}

fn render_file_html_with_version(
    file: &File,
    raw_version: Option<&str>,
    live_frame_url: Option<&str>,
) -> String {
    match file.kind {
        FileKind::Markdown => render::render(&file.content),
        FileKind::Diff => render::render(&crate::diff::diff_content_to_markdown(
            &file.path,
            &file.content,
        )),
        FileKind::Image => {
            let file_id = escape_html_attribute(&file.id.0);
            let alt = escape_html_attribute(&file.path);
            let version = raw_version
                .map(|version| format!("?v={version}"))
                .unwrap_or_default();
            format!(
                "<div class=\"image-review\" data-file-id=\"{file_id}\"><img src=\"/api/files/{file_id}/raw{version}\" alt=\"{alt}\"><div class=\"pin-layer\"></div></div>"
            )
        }
        FileKind::Html => {
            let file_id = escape_html_attribute(&file.id.0);
            let title = escape_html_attribute(&file.path);
            if let Some(frame_url) = live_frame_url {
                let frame_url = escape_html_attribute(frame_url);
                format!(
                    "<div class=\"html-review live-review\" data-file-id=\"{file_id}\"><div class=\"live-route\"><span>Live route</span><code class=\"live-route-value\">{frame_url}</code></div><iframe class=\"prototype-frame\" data-live-review src=\"{frame_url}\" title=\"Live website: {title}\" sandbox=\"allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox allow-downloads\"></iframe></div>"
                )
            } else {
                format!(
                    "<div class=\"html-review\" data-file-id=\"{file_id}\"><iframe class=\"prototype-frame\" src=\"/files/{file_id}\" title=\"HTML prototype: {title}\" sandbox=\"allow-scripts allow-same-origin\"></iframe></div>"
                )
            }
        }
    }
}

fn escape_html_attribute(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for character in input.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

pub(super) async fn get_api_file_raw(
    AxumState(app_state): AxumState<AppState>,
    Path(file_id): Path<String>,
) -> Response {
    let file_id = FileId(file_id);
    let Some((bytes, mime)) = app_state.raw_file(&file_id) else {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_file",
            format!("image file not found: {}", file_id.0),
        );
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, *mime)
        .header(header::CACHE_CONTROL, ASSET_CACHE_CONTROL)
        .header("content-security-policy", "sandbox")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(bytes.clone()))
        .expect("valid raw-file response")
}

/// Serves a file's current content as a download under its own name: the
/// text shown for review, including block edits and agent source updates, or
/// an image's original bytes.
pub(super) async fn get_api_file_download(
    AxumState(app_state): AxumState<AppState>,
    Path(file_id): Path<String>,
) -> Response {
    let file_id = FileId(file_id);
    if app_state.is_live() {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "not_downloadable",
            "a live website session has no file content to download",
        );
    }
    let Some(file) = app_state.file(&file_id) else {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_file",
            format!("file not found: {}", file_id.0),
        );
    };
    let (body, content_type) = match file.kind {
        FileKind::Image => match app_state.raw_file(&file_id) {
            Some((bytes, mime)) => (bytes.clone(), *mime),
            None => {
                return api_error_response(
                    StatusCode::NOT_FOUND,
                    "unknown_file",
                    format!("image bytes not found: {}", file_id.0),
                );
            }
        },
        FileKind::Markdown => (file.content.into_bytes(), "text/markdown; charset=utf-8"),
        FileKind::Diff => (file.content.into_bytes(), "text/x-diff; charset=utf-8"),
        FileKind::Html => (file.content.into_bytes(), "text/html; charset=utf-8"),
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            attachment_disposition(&download_filename(&file.path, file.kind)),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .header("content-security-policy", "sandbox")
        .header("x-content-type-options", "nosniff")
        .body(Body::from(body))
        .expect("valid download response")
}

/// The name a downloaded file is saved under: the path's last segment. Piped
/// input becomes `stdin.md`, and a diff pane, which is named after the file it
/// changes, gets `.diff` added so the copy is not mistaken for that file.
fn download_filename(path: &str, kind: FileKind) -> String {
    let base = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let base = match base {
        "" => "file",
        "<stdin>" => "stdin.md",
        base => base,
    };
    let lower = base.to_ascii_lowercase();
    if kind == FileKind::Diff && !lower.ends_with(".diff") && !lower.ends_with(".patch") {
        format!("{base}.diff")
    } else {
        base.to_string()
    }
}

pub(super) async fn get_api_state(AxumState(app_state): AxumState<AppState>) -> Response {
    match app_state.snapshot_with_files() {
        Ok(snapshot) => {
            let mut snapshot = serde_json::to_value(snapshot).expect("serializable snapshot");
            snapshot["voiceNotesEnabled"] = serde_json::json!(app_state.voice_notes_enabled());
            Json(snapshot).into_response()
        }
        Err(message) => {
            api_error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
        }
    }
}

/// Successful release lookups are cached for the life of the process so
/// page reloads do not re-hit GitHub; failed lookups stay uncached and
/// retry on the next request.
static VERSION_STATUS_CACHE: OnceLock<VersionStatus> = OnceLock::new();

pub(super) async fn get_api_version(AxumState(app_state): AxumState<AppState>) -> Response {
    if app_state.is_offline_demo() {
        return Json(VersionStatus::current_only()).into_response();
    }
    if let Some(status) = VERSION_STATUS_CACHE.get() {
        return Json(status.clone()).into_response();
    }

    let status = tokio::task::spawn_blocking(update::version_status)
        .await
        .unwrap_or_else(|_| VersionStatus::current_only());
    if status.latest.is_some() && (!status.update_available || !status.releases.is_empty()) {
        let _ = VERSION_STATUS_CACHE.set(status.clone());
    }

    Json(status).into_response()
}

/// The revision the page compares against to decide whether to re-read
/// `/api/state`. A poisoned lock still holds a valid revision, so read it
/// rather than panic inside the stream.
fn stream_sync_message(app_state: &AppState) -> Message {
    let revision = app_state
        .state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .review_revision();
    event_message(
        "stream.sync",
        &serde_json::json!({ "reviewRevision": revision }),
    )
}

fn event_message(kind: &str, payload: &serde_json::Value) -> Message {
    Message::Text(
        serde_json::json!({ "kind": kind, "payload": payload })
            .to_string()
            .into(),
    )
}

/// Agent-facing SSE stream. The review page uses `GET /api/ws`.
pub(super) async fn get_api_events(AxumState(app_state): AxumState<AppState>) -> impl IntoResponse {
    let mut events = app_state.bus.subscribe();
    let mut shutdown = app_state.subscribe_shutdown();
    let stream = async_stream::stream! {
        loop {
            tokio::select! {
                biased;

                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                event = events.recv() => {
                    match event {
                        Ok(event) => {
                            let Ok(payload) = serde_json::to_string(&event.payload) else {
                                continue;
                            };
                            yield Ok::<_, std::convert::Infallible>(
                                SseEvent::default().event(event.kind).data(payload),
                            );
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    };

    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("keep-alive"),
    )
}

/// Review page event socket. Each event is one text message
/// `{"kind": ..., "payload": ...}`. The socket counts as one open review
/// page for as long as it lives, which holds off the idle prompt.
pub(super) async fn get_api_ws(
    AxumState(app_state): AxumState<AppState>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    // A WebSocket upgrade is a GET and browsers do not apply same-origin read
    // rules to sockets, so without this check any web page could read review
    // events from the loopback port.
    if !request_origin_allowed(&headers) {
        return cross_origin_error("the event socket must be opened from the Discuss UI origin");
    }

    // Subscribe before the handshake completes so no event published after
    // the client sees the socket open is missed. The shutdown receiver is
    // taken here for the same reason: a shutdown between this request and
    // the socket task starting must still close the socket.
    let events = app_state.bus.subscribe_page();
    let shutdown = app_state.subscribe_shutdown();
    upgrade.on_upgrade(move |socket| serve_page_socket(socket, app_state, events, shutdown))
}

/// How long one message may take to reach a page before the page is treated
/// as gone. A dead peer with a full buffer must not hold the task, and with
/// it the open-page count, for ever.
const PAGE_SOCKET_SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

async fn send_to_page(socket: &mut WebSocket, message: Message) -> bool {
    matches!(
        tokio::time::timeout(PAGE_SOCKET_SEND_TIMEOUT, socket.send(message)).await,
        Ok(Ok(()))
    )
}

async fn serve_page_socket(
    mut socket: WebSocket,
    app_state: AppState,
    mut events: broadcast::Receiver<BroadcastEvent>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let _open_page = app_state.activity.open_page();

    if !send_to_page(&mut socket, stream_sync_message(&app_state)).await {
        return;
    }

    // A tab that vanishes without a close (laptop sleep, network drop) sends
    // nothing, and with no event to send the server would never notice. So
    // the server pings, and a page that has been silent for two intervals is
    // gone. Browsers answer pings on their own.
    let ping_interval = app_state.page_ping_interval();
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + ping_interval, ping_interval);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_heard = tokio::time::Instant::now();

    // A shutdown that fired before this task started is already "seen" by
    // the receiver, so `changed()` would never report it.
    while !*shutdown.borrow() {
        let message = tokio::select! {
            biased;

            changed = shutdown.changed() => {
                if changed.is_err() {
                    break;
                }
                continue;
            }
            event = events.recv() => {
                match event {
                    Ok(event) => event_message(&event.kind, &event.payload),
                    // Events were dropped, so tell the page to re-read state.
                    Err(broadcast::error::RecvError::Lagged(_)) => stream_sync_message(&app_state),
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = socket.recv() => {
                match incoming {
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                    Some(Ok(_)) => {
                        last_heard = tokio::time::Instant::now();
                        continue;
                    }
                }
            }
            _ = ping.tick() => {
                if last_heard.elapsed() > ping_interval * 2 {
                    return;
                }
                Message::Ping(Vec::new().into())
            }
        };
        if !send_to_page(&mut socket, message).await {
            return;
        }
    }

    let _ = send_to_page(&mut socket, Message::Close(None)).await;
}

pub(super) async fn get_mermaid_js() -> impl IntoResponse {
    javascript_response(assets::mermaid_js())
}

pub(super) async fn get_mermaid_shim_js() -> impl IntoResponse {
    javascript_response(assets::mermaid_shim_js())
}

pub(super) async fn get_discuss_inspect_js() -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/javascript"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        assets::discuss_inspect_js(),
    )
}
