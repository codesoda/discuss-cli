//! Page rendering plus the read-only state, heartbeat, SSE, and asset routes.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, RawQuery, State as AxumState};
use axum::http::StatusCode;
use axum::http::header;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use std::sync::OnceLock;
use tokio::sync::broadcast;

use crate::assets;
use crate::state::{File, FileId, FileKind};
use crate::update::{self, VersionStatus};
use crate::{prefs, render, template};

use super::app_state::AppState;
use super::response::{OkResponse, api_error_response, javascript_response};
use super::{ASSET_CACHE_CONTROL, SSE_HEARTBEAT_INTERVAL};

pub(super) async fn get_root(AxumState(app_state): AxumState<AppState>) -> Response {
    match render_root_page(&app_state) {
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

fn render_root_page(app_state: &AppState) -> std::result::Result<String, String> {
    let snapshot = app_state.snapshot_with_files()?;
    let mut seed = serde_json::to_value(&snapshot)
        .map_err(|error| format!("failed to serialize initial state: {error}"))?;
    seed["voiceNotesEnabled"] = serde_json::json!(app_state.voice_notes_enabled());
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
            serde_json::to_string(&prefs::load(&app_state.prefs_path))
                .map_err(|error| format!("failed to serialize preferences: {error}"))?,
        )
    };

    let page = template::render_page(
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

pub(super) async fn post_api_heartbeat(AxumState(app_state): AxumState<AppState>) -> Response {
    match app_state.record_heartbeat() {
        Ok(_) => Json(OkResponse { ok: true }).into_response(),
        Err(message) => {
            api_error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
        }
    }
}

/// Tells the page to re-read `/api/state`. A poisoned lock still holds a
/// valid revision, so read it rather than panic inside the stream.
fn stream_sync_event(app_state: &AppState) -> SseEvent {
    let revision = app_state
        .state
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .review_revision();
    SseEvent::default()
        .event("stream.sync")
        .data(serde_json::json!({ "reviewRevision": revision }).to_string())
}

pub(super) async fn get_api_events(
    AxumState(app_state): AxumState<AppState>,
    RawQuery(query): RawQuery,
) -> impl IntoResponse {
    let is_page = query
        .as_deref()
        .is_some_and(|query| query.split('&').any(|pair| pair == "client=page"));
    let mut events = if is_page {
        app_state.bus.subscribe_page()
    } else {
        app_state.bus.subscribe()
    };
    let mut shutdown = app_state.subscribe_shutdown();
    // Only the review page counts as open. Agents can read this stream too.
    let open_page = is_page.then(|| app_state.activity.open_page());
    let stream = async_stream::stream! {
        let _open_page = open_page;
        if is_page {
            yield Ok::<_, std::convert::Infallible>(stream_sync_event(&app_state));
        }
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
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            // The page re-reads state; agent streams keep skipping.
                            if is_page {
                                yield Ok::<_, std::convert::Infallible>(stream_sync_event(&app_state));
                            }
                        },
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
