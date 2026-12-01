//! Thread lifecycle endpoints: create, reply, take, resolve, unresolve, delete.

use axum::Json;
use axum::extract::Path;
use axum::extract::State as AxumState;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::events::{Event, EventKind};
use crate::sse::BroadcastEvent;
use crate::state::{
    ElementAnchor, FileId, FileKind, ImageAnchor, LineRange, Reply, Resolution, Take, Thread,
    ThreadId, ThreadKind,
};

use super::app_state::AppState;
use super::audio::audio_path_for_id;
use super::resolve_file_id;
use super::response::{OkResponse, api_error_response};

/// Accepted values for `CreateThreadRequest.kind`. `"prepopulated"` (and any
/// other unknown value) is rejected by serde as a `bad_request`.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum RequestThreadKind {
    #[default]
    User,
    Agent,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateThreadRequest {
    /// Which file the anchors refer to. Optional in single-file sessions
    /// (defaults to the only file), required when multiple files are loaded.
    #[serde(default)]
    file_id: Option<FileId>,
    #[serde(default)]
    anchor_start: Option<usize>,
    #[serde(default)]
    anchor_end: Option<usize>,
    #[serde(default)]
    image_anchor: Option<ImageAnchor>,
    #[serde(default)]
    snippet: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    breadcrumb: String,
    #[serde(default)]
    element_anchor: Option<ElementAnchor>,
    #[serde(default)]
    line_range: Option<LineRange>,
    /// `"agent"` creates an `a-N` thread whose opening prose is stored as the
    /// thread's first take instead of `thread.text`. Defaults to `"user"`.
    #[serde(default)]
    kind: RequestThreadKind,
    /// Optional optimistic-concurrency guard: when set, the thread is only
    /// created if the server's current source version matches, so anchors
    /// computed against an outdated document are rejected instead of drifting.
    #[serde(default)]
    source_version: Option<u64>,
    /// Voice note clip returned by `POST /api/audio`. Markdown and diff
    /// threads only.
    #[serde(default)]
    audio_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreateThreadResponse {
    id: ThreadId,
    file_id: FileId,
    anchor_start: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_anchor: Option<ImageAnchor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    element_anchor: Option<ElementAnchor>,
    created_at: DateTime<Utc>,
    /// Id of the opening take created alongside `kind: "agent"` threads.
    #[serde(skip_serializing_if = "Option::is_none")]
    take_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct AddReplyRequest {
    text: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct AddTakeRequest {
    text: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct ResolveThreadRequest {
    decision: Option<String>,
    #[serde(rename = "resolvedBy")]
    resolved_by: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ThreadActivityRequest {
    status: String,
}

pub(super) async fn post_api_threads(
    AxumState(app_state): AxumState<AppState>,
    payload: std::result::Result<Json<CreateThreadRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                rejection.body_text(),
            );
        }
    };
    if let Some(line_range) = request.line_range
        && (line_range.start == 0 || line_range.end < line_range.start)
    {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "lineRange must satisfy 1 <= start <= end",
        );
    }
    let file_id = match resolve_file_id(&app_state, request.file_id) {
        Ok(file_id) => file_id,
        Err(error) => return *error,
    };
    // Tests and embedding callers may construct AppState without attaching a
    // Source; retain the historical single-markdown-file default in that case.
    let file_kind = app_state.file_kind(&file_id).unwrap_or(FileKind::Markdown);

    let (text_anchor, image_anchor, element_anchor, snippet, breadcrumb, text, line_range) =
        match file_kind {
            FileKind::Image => {
                if request.element_anchor.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "elementAnchor is only valid for HTML files",
                    );
                }
                let Some(image_anchor) = request.image_anchor else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "imageAnchor is required for image files",
                    );
                };
                if image_anchor.x_pct > 10_000
                    || image_anchor.y_pct > 10_000
                    || image_anchor.x_end_pct.is_some_and(|end| end > 10_000)
                    || image_anchor.y_end_pct.is_some_and(|end| end > 10_000)
                {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "imageAnchor coordinates must be between 0 and 10000 basis points",
                    );
                }
                match (image_anchor.x_end_pct, image_anchor.y_end_pct) {
                    (None, None) => {}
                    (Some(x_end), Some(y_end))
                        if x_end > image_anchor.x_pct && y_end > image_anchor.y_pct => {}
                    _ => {
                        return api_error_response(
                            StatusCode::BAD_REQUEST,
                            "validation_error",
                            "imageAnchor region requires both end coordinates strictly greater than its start coordinates",
                        );
                    }
                }
                if request.line_range.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "lineRange is not supported for image files",
                    );
                }
                let Some(_) = request.snippet else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `snippet`",
                    );
                };
                let Some(text) = request.text else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `text`",
                    );
                };
                (
                    None,
                    Some(image_anchor),
                    None,
                    String::new(),
                    String::new(),
                    text,
                    None,
                )
            }
            FileKind::Html => {
                if request.image_anchor.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "imageAnchor is only valid for image files",
                    );
                }
                let Some(mut anchor) = request.element_anchor else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "elementAnchor is required for HTML files",
                    );
                };
                if anchor.selector.trim().is_empty()
                    || anchor.tag.trim().is_empty()
                    || anchor.outer_html.trim().is_empty()
                {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "elementAnchor selector, tag, and outerHtml must not be empty",
                    );
                }
                if app_state.is_live()
                    && !anchor
                        .route
                        .as_deref()
                        .is_some_and(|route| route.starts_with('/'))
                {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "elementAnchor route is required for live website files",
                    );
                }
                if request.line_range.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "lineRange is not supported for HTML files",
                    );
                }
                let Some(snippet) = request.snippet else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `snippet`",
                    );
                };
                let Some(text) = request.text else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `text`",
                    );
                };
                truncate_utf8(&mut anchor.selector, 2 * 1024);
                truncate_utf8(&mut anchor.tag, 128);
                truncate_utf8(&mut anchor.outer_html, 2 * 1024);
                if let Some(text_digest) = &mut anchor.text_digest {
                    truncate_utf8(text_digest, 500);
                }
                if let Some(accessible_name) = &mut anchor.accessible_name {
                    truncate_utf8(accessible_name, 500);
                }
                if let Some(route) = &mut anchor.route {
                    truncate_utf8(route, 2 * 1024);
                }
                anchor.fallbacks.truncate(16);
                for fallback in &mut anchor.fallbacks {
                    truncate_utf8(fallback, 2 * 1024);
                }
                (
                    Some((0, 0)),
                    None,
                    Some(anchor),
                    snippet,
                    request.breadcrumb,
                    text,
                    None,
                )
            }
            FileKind::Markdown | FileKind::Diff => {
                if request.image_anchor.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "imageAnchor is only valid for image files",
                    );
                }
                if request.element_anchor.is_some() {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "elementAnchor is only valid for HTML files",
                    );
                }
                let Some(anchor_start) = request.anchor_start else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `anchorStart`",
                    );
                };
                let Some(anchor_end) = request.anchor_end else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `anchorEnd`",
                    );
                };
                if anchor_start == 0 || anchor_end < anchor_start {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "validation_error",
                        "anchors must satisfy 1 <= anchorStart <= anchorEnd",
                    );
                }
                let Some(snippet) = request.snippet else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `snippet`",
                    );
                };
                let Some(text) = request.text else {
                    return api_error_response(
                        StatusCode::BAD_REQUEST,
                        "bad_request",
                        "missing field `text`",
                    );
                };
                (
                    Some((anchor_start, anchor_end)),
                    None,
                    None,
                    snippet,
                    String::new(),
                    text,
                    request.line_range,
                )
            }
        };

    let audio = match request.audio_id {
        None => None,
        Some(_) if !matches!(file_kind, FileKind::Markdown | FileKind::Diff) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "validation_error",
                "audioId is only supported for markdown and diff files",
            );
        }
        Some(audio_id) => match audio_path_for_id(&app_state, &audio_id) {
            Some(path) => Some((audio_id, path.display().to_string())),
            None => {
                return api_error_response(
                    StatusCode::BAD_REQUEST,
                    "validation_error",
                    format!("unknown audioId `{audio_id}`"),
                );
            }
        },
    };
    let (audio_id, audio_path) = audio.unzip();

    if request.kind == RequestThreadKind::Agent && text.trim().is_empty() {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "agent thread text must not be empty",
        );
    }

    let created_at = Utc::now();
    let (thread, initial_take) = {
        let mut state = match app_state.state.write() {
            Ok(state) => state,
            Err(_) => {
                return api_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "state lock poisoned while creating thread",
                );
            }
        };
        if let Some(requested_version) = request.source_version {
            let current_version = if file_kind == FileKind::Html {
                state.file_source_revision(&file_id)
            } else {
                state.source_version()
            };
            let stale = if file_kind == FileKind::Html {
                requested_version < current_version
            } else {
                requested_version != current_version
            };
            if stale {
                return api_error_response(
                    StatusCode::CONFLICT,
                    "stale_source_version",
                    format!(
                        "sourceVersion {requested_version} is stale; the document is now at version {current_version}, refresh anchors against the current source"
                    ),
                );
            }
        }
        let (anchor_start, anchor_end, breadcrumb) = if let Some(image_anchor) = image_anchor {
            let pin_number = state
                .all_threads()
                .iter()
                .filter(|thread| thread.file_id == file_id && thread.image_anchor.is_some())
                .map(|thread| thread.anchor_start)
                .max()
                .unwrap_or(0)
                + 1;
            let breadcrumb = match (image_anchor.x_end_pct, image_anchor.y_end_pct) {
                (Some(x_end), Some(y_end)) => format!(
                    "region {pin_number} from {}%,{}% to {}%,{}%",
                    format_basis_points(image_anchor.x_pct),
                    format_basis_points(image_anchor.y_pct),
                    format_basis_points(x_end),
                    format_basis_points(y_end)
                ),
                _ => format!(
                    "pin {pin_number} at {}%,{}%",
                    format_basis_points(image_anchor.x_pct),
                    format_basis_points(image_anchor.y_pct)
                ),
            };
            (pin_number, pin_number, breadcrumb)
        } else {
            let (anchor_start, anchor_end) = text_anchor.expect("validated anchors");
            (anchor_start, anchor_end, breadcrumb)
        };
        let (id, kind, thread_text, take_text) = match request.kind {
            RequestThreadKind::User => (
                app_state.next_user_thread_id(),
                ThreadKind::User,
                text,
                None,
            ),
            RequestThreadKind::Agent => (
                app_state.next_agent_thread_id(),
                ThreadKind::Agent,
                String::new(),
                Some(text),
            ),
        };
        let thread = Thread {
            id,
            file_id: file_id.clone(),
            anchor_start,
            anchor_end,
            image_anchor,
            snippet,
            breadcrumb,
            text: thread_text,
            created_at,
            kind,
            line_range,
            orphaned: false,
            element_anchor,
            audio_id,
            audio_path,
        };
        state.add_thread(thread.clone());
        // Still under the write lock so no snapshot can observe an agent
        // thread without its opening take.
        let initial_take = take_text.map(|take_text| {
            state.add_take(Take {
                id: app_state.next_take_id(),
                thread_id: thread.id.clone(),
                text: take_text,
                created_at,
            })
        });
        let payload = serde_json::to_value(&thread).expect("thread serializes");
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: EventKind::ThreadCreated.to_string(),
                payload,
            },
            state.review_revision() - u64::from(initial_take.is_some()),
        );
        if let Some(take) = &initial_take {
            app_state.bus.publish_review(
                BroadcastEvent {
                    kind: "take.added".to_string(),
                    payload: serde_json::to_value(take).expect("take serializes"),
                },
                state.review_revision(),
            );
        }
        (thread, initial_take)
    };
    app_state.record_mutation();

    let payload = match serde_json::to_value(&thread) {
        Ok(payload) => payload,
        Err(error) => {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                format!("failed to serialize created thread: {error}"),
            );
        }
    };

    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::ThreadCreated,
        at: created_at,
        payload,
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit thread.created event: {error}"),
        );
    }

    Json(CreateThreadResponse {
        id: thread.id,
        file_id,
        anchor_start: thread.anchor_start,
        image_anchor: thread.image_anchor,
        element_anchor: thread.element_anchor,
        created_at,
        take_id: initial_take.map(|take| take.id),
    })
    .into_response()
}

fn truncate_utf8(value: &mut String, max_bytes: usize) {
    if value.len() <= max_bytes {
        return;
    }
    let mut boundary = max_bytes;
    while !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
}

fn format_basis_points(value: u16) -> String {
    let whole = value / 100;
    let fraction = value % 100;
    match fraction {
        0 => whole.to_string(),
        fraction if fraction % 10 == 0 => format!("{whole}.{}", fraction / 10),
        fraction => format!("{whole}.{fraction:02}"),
    }
}

pub(super) async fn post_api_thread_replies(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
    payload: std::result::Result<Json<AddReplyRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                rejection.body_text(),
            );
        }
    };

    if request.text.trim().is_empty() {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "reply text must not be empty",
        );
    }

    let thread_id = ThreadId(thread_id);
    let reply = {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while adding reply",
            );
        };

        if !state
            .get_threads()
            .iter()
            .any(|thread| thread.id == thread_id)
        {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("thread not found: {}", thread_id.0),
            );
        }

        let reply = state.add_reply(Reply {
            id: app_state.next_reply_id(),
            thread_id: thread_id.clone(),
            text: request.text,
            created_at: Utc::now(),
        });
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: EventKind::ReplyAdded.to_string(),
                payload: serde_json::to_value(&reply).expect("reply serializes"),
            },
            state.review_revision(),
        );
        reply
    };
    app_state.record_mutation();

    let payload = match serde_json::to_value(&reply) {
        Ok(payload) => payload,
        Err(error) => {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                format!("failed to serialize reply: {error}"),
            );
        }
    };

    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::ReplyAdded,
        at: reply.created_at,
        payload,
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit reply.added event: {error}"),
        );
    }

    Json(reply).into_response()
}

pub(super) async fn post_api_thread_takes(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
    payload: std::result::Result<Json<AddTakeRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                rejection.body_text(),
            );
        }
    };

    if request.text.trim().is_empty() {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "take text must not be empty",
        );
    }

    let thread_id = ThreadId(thread_id);
    let take = {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while adding take",
            );
        };

        if !state
            .get_threads()
            .iter()
            .any(|thread| thread.id == thread_id)
        {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("thread not found: {}", thread_id.0),
            );
        }

        let take = state.add_take(Take {
            id: app_state.next_take_id(),
            thread_id: thread_id.clone(),
            text: request.text,
            created_at: Utc::now(),
        });
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: "take.added".to_string(),
                payload: serde_json::to_value(&take).expect("take serializes"),
            },
            state.review_revision(),
        );
        take
    };
    app_state.record_mutation();

    super::agent_status::clear_thread_status(&app_state, &thread_id.0);

    Json(take).into_response()
}

pub(super) async fn post_api_thread_activity(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
    payload: std::result::Result<Json<ThreadActivityRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                rejection.body_text(),
            );
        }
    };
    if !matches!(request.status.as_str(), "thinking" | "replying" | "idle") {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "status must be thinking, replying, or idle",
        );
    }
    let thread_id = ThreadId(thread_id);
    let Ok(state) = app_state.state.read() else {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "state lock poisoned while checking thread activity",
        );
    };
    if !state.has_active_thread(&thread_id) {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("thread not found: {}", thread_id.0),
        );
    }
    if state.resolution_for_thread(&thread_id).is_some() {
        return api_error_response(
            StatusCode::CONFLICT,
            "thread_resolved",
            format!("thread is resolved: {}", thread_id.0),
        );
    }
    // Activity has no durable state: each active update is a fresh 120-second lease.
    let expires_at =
        (request.status != "idle").then(|| Utc::now() + chrono::Duration::seconds(120));
    let payload = serde_json::json!({
        "threadId": thread_id,
        "status": request.status,
        "expiresAt": expires_at,
    });
    // Publish under the read guard so a concurrent resolve cannot publish first.
    // The lease is valid at this point; a later resolution can still end it.
    app_state.bus.publish(BroadcastEvent {
        kind: "thread.activity".to_string(),
        payload: payload.clone(),
    });
    drop(state);
    Json(payload).into_response()
}

pub(super) async fn post_api_thread_resolve(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
    payload: std::result::Result<Json<ResolveThreadRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(payload) => payload,
        Err(rejection) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                rejection.body_text(),
            );
        }
    };

    if request
        .resolved_by
        .as_deref()
        .is_some_and(|value| !matches!(value, "user" | "agent"))
    {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "resolvedBy must be user or agent",
        );
    }
    let thread_id = ThreadId(thread_id);
    let resolution = {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while resolving thread",
            );
        };

        if !state
            .get_threads()
            .iter()
            .any(|thread| thread.id == thread_id)
        {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("thread not found: {}", thread_id.0),
            );
        }

        let resolution = state.set_resolution(
            thread_id.clone(),
            Resolution {
                decision: request.decision,
                resolved_at: Utc::now(),
                resolved_by: request.resolved_by,
            },
        );
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: EventKind::ThreadResolved.to_string(),
                payload: serde_json::json!({"threadId": thread_id, "resolution": resolution}),
            },
            state.review_revision(),
        );
        resolution
    };
    app_state.record_mutation();

    let payload = serde_json::json!({
        "threadId": thread_id,
        "resolution": resolution,
    });

    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::ThreadResolved,
        at: resolution.resolved_at,
        payload,
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit thread.resolved event: {error}"),
        );
    }

    Json(resolution).into_response()
}

pub(super) async fn post_api_thread_unresolve(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
) -> Response {
    let thread_id = ThreadId(thread_id);
    let emitted_at = Utc::now();

    {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while unresolving thread",
            );
        };

        if !state
            .get_threads()
            .iter()
            .any(|thread| thread.id == thread_id)
        {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("thread not found: {}", thread_id.0),
            );
        }

        state.clear_resolution(&thread_id);
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: EventKind::ThreadUnresolved.to_string(),
                payload: serde_json::json!({"threadId": thread_id}),
            },
            state.review_revision(),
        );
    }
    app_state.record_mutation();

    let payload = serde_json::json!({ "threadId": thread_id });

    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::ThreadUnresolved,
        at: emitted_at,
        payload,
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit thread.unresolved event: {error}"),
        );
    }

    Json(OkResponse { ok: true }).into_response()
}

pub(super) async fn delete_api_thread(
    AxumState(app_state): AxumState<AppState>,
    Path(thread_id): Path<String>,
) -> Response {
    let thread_id = ThreadId(thread_id);
    let emitted_at = Utc::now();

    {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while deleting thread",
            );
        };

        let Some(thread) = state
            .get_threads()
            .into_iter()
            .find(|thread| thread.id == thread_id)
        else {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                format!("thread not found: {}", thread_id.0),
            );
        };

        if thread.kind == ThreadKind::Prepopulated {
            return api_error_response(
                StatusCode::FORBIDDEN,
                "prepopulated_thread",
                format!("prepopulated thread cannot be deleted: {}", thread_id.0),
            );
        }

        state.soft_delete_thread(&thread_id);
        app_state.bus.publish_review(
            BroadcastEvent {
                kind: EventKind::ThreadDeleted.to_string(),
                payload: serde_json::json!({"threadId": thread_id}),
            },
            state.review_revision(),
        );
    }
    app_state.record_mutation();

    let payload = serde_json::json!({ "threadId": thread_id });

    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::ThreadDeleted,
        at: emitted_at,
        payload,
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit thread.deleted event: {error}"),
        );
    }

    Json(OkResponse { ok: true }).into_response()
}
