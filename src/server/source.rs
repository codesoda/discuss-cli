//! `POST /api/source` — live source updates with agent-pushed re-anchoring.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::State as AxumState;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::events::{Event, EventKind};
use crate::sse::BroadcastEvent;
use crate::state::{File, FileId, FileKind, LineRange, Thread, ThreadId};

use super::app_state::AppState;
use super::pages::render_file_html;
use super::proposals::create_proposal;
use super::resolve_file_id;
use super::response::api_error_response;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SourceUpdateRequest {
    markdown: Option<String>,
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    file_id: Option<FileId>,
    thread_anchors: Option<Vec<ThreadAnchorUpdate>>,
    /// One line for the ribbon when the push is held as a proposal.
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ThreadAnchorUpdate {
    thread_id: ThreadId,
    #[serde(default)]
    anchor_start: Option<usize>,
    #[serde(default)]
    anchor_end: Option<usize>,
    #[serde(default)]
    snippet: Option<String>,
    #[serde(default)]
    line_range: Option<LineRange>,
    #[serde(default)]
    orphaned: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SourceUpdatedPayload {
    markdown: String,
    file_id: FileId,
    rendered_html: String,
    thread_anchors: Vec<ThreadAnchorResponse>,
    orphaned_thread_ids: Vec<ThreadId>,
    source_version: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThreadAnchorResponse {
    thread_id: ThreadId,
    anchor_start: usize,
    anchor_end: usize,
    orphaned: bool,
}

pub(super) async fn post_api_source(
    AxumState(app_state): AxumState<AppState>,
    payload: std::result::Result<Json<SourceUpdateRequest>, JsonRejection>,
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

    let file_id = match resolve_file_id(&app_state, request.file_id.clone()) {
        Ok(file_id) => file_id,
        Err(error) => return *error,
    };
    let kind = app_state.file_kind(&file_id);
    if app_state.is_live() || kind == Some(FileKind::Image) {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "source updates are not supported for live sessions or images",
        );
    }
    if kind == Some(FileKind::Html) {
        if request.markdown.is_some()
            || request.html.is_none()
            || request
                .thread_anchors
                .as_ref()
                .is_some_and(|anchors| !anchors.is_empty())
        {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "validation_error",
                "HTML updates require html and no markdown or threadAnchors",
            );
        }
        return post_html_source(&app_state, file_id, request.html.expect("validated HTML"));
    }
    if request.html.is_some() || request.markdown.is_none() || request.thread_anchors.is_none() {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "markdown and threadAnchors are required for markdown/diff updates",
        );
    }
    let markdown = request.markdown.expect("validated markdown");
    let mut updates: HashMap<ThreadId, ThreadAnchorUpdate> = HashMap::new();
    for update in request.thread_anchors.expect("validated anchors") {
        if !update.orphaned {
            let (Some(start), Some(end)) = (update.anchor_start, update.anchor_end) else {
                return api_error_response(
                    StatusCode::BAD_REQUEST,
                    "validation_error",
                    format!(
                        "thread {} must provide anchorStart and anchorEnd, or set orphaned: true",
                        update.thread_id.0
                    ),
                );
            };
            if start == 0 || end < start {
                return api_error_response(
                    StatusCode::BAD_REQUEST,
                    "validation_error",
                    format!(
                        "thread {} anchors must satisfy 1 <= anchorStart <= anchorEnd",
                        update.thread_id.0
                    ),
                );
            }
            if let Some(line_range) = update.line_range
                && (line_range.start == 0 || line_range.end < line_range.start)
            {
                return api_error_response(
                    StatusCode::BAD_REQUEST,
                    "validation_error",
                    format!(
                        "thread {} lineRange must satisfy 1 <= start <= end",
                        update.thread_id.0
                    ),
                );
            }
        }
        let thread_id = update.thread_id.clone();
        if updates.insert(thread_id.clone(), update).is_some() {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "validation_error",
                format!(
                    "thread {} appears more than once in threadAnchors",
                    thread_id.0
                ),
            );
        }
    }

    // Hold switch: the push waits in the ribbon like any proposal. The
    // agent's threadAnchors describe the full rewrite, so cannot be used
    // after partial acceptance. Accept re-anchors mechanically instead.
    if app_state.hold_agent_edits() && app_state.file_kind(&file_id) == Some(FileKind::Markdown) {
        if !updates.is_empty()
            && app_state
                .file(&file_id)
                .is_some_and(|file| file.content == markdown)
        {
            return api_error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "held_anchor_update",
                "anchor-only updates cannot be held as rewrite proposals; disable Hold edits and resend to apply threadAnchors",
            );
        }
        let base_version = match super::proposals::current_version(&app_state) {
            Ok(version) => version,
            Err(response) => return *response,
        };
        return match create_proposal(
            &app_state,
            file_id,
            &markdown,
            request.summary.unwrap_or_default(),
            base_version,
            "source",
        ) {
            Ok(proposal) => (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "held": true,
                    "proposal": proposal,
                    "threadAnchorPolicy": "mechanical_on_accept",
                })),
            )
                .into_response(),
            Err(response) => *response,
        };
    }

    let (threads, source_version, updated_file) = {
        let mut state = match app_state.state.write() {
            Ok(state) => state,
            Err(_) => {
                return api_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "state lock poisoned while updating source",
                );
            }
        };

        // Strict coverage in both directions, scoped to the updated file: a
        // silently-forgotten thread would drift onto wrong content, and an
        // unknown thread id is an agent bug worth surfacing.
        let active_ids: Vec<ThreadId> = state
            .get_threads()
            .into_iter()
            .filter(|t| t.file_id == file_id)
            .map(|t| t.id)
            .collect();
        let active_set: HashSet<&ThreadId> = active_ids.iter().collect();
        if let Some(missing) = active_ids.iter().find(|id| !updates.contains_key(id)) {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "validation_error",
                format!(
                    "threadAnchors must cover every active thread on file {}: missing {} (re-anchor it or mark it orphaned)",
                    file_id.0, missing.0
                ),
            );
        }
        if let Some(unknown) = updates.keys().find(|id| !active_set.contains(id)) {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "validation_error",
                format!(
                    "threadAnchors references a thread that is not active on file {}: {}",
                    file_id.0, unknown.0
                ),
            );
        }

        for (thread_id, update) in &updates {
            let Some(thread) = state.thread_mut(thread_id) else {
                continue; // unreachable: validated active above
            };
            if update.orphaned {
                thread.orphaned = true;
            } else {
                thread.orphaned = false;
                thread.anchor_start = update.anchor_start.expect("validated anchorStart");
                thread.anchor_end = update.anchor_end.expect("validated anchorEnd");
                thread.line_range = update.line_range;
                if let Some(snippet) = &update.snippet {
                    thread.snippet = snippet.clone();
                }
            }
        }

        // Swap the file content while still holding the state write lock so
        // no reader can observe new anchors against the old source or vice
        // versa.
        let updated_file = match app_state.source.write() {
            Ok(mut source) => {
                let Some(file) = source.files.iter_mut().find(|file| file.id == file_id) else {
                    return api_error_response(
                        StatusCode::NOT_FOUND,
                        "unknown_file",
                        format!("unknown fileId: {}", file_id.0),
                    );
                };
                file.content = markdown.clone();
                file.clone()
            }
            Err(_) => {
                return api_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal_error",
                    "source lock poisoned while updating source",
                );
            }
        };

        let source_version = state.bump_file_source_version(&file_id);
        (state.get_threads(), source_version, updated_file)
    };
    app_state.record_mutation();
    app_state.note_agent_synced(&file_id, &markdown);
    source_updated_response(
        &app_state,
        &updated_file,
        markdown,
        &threads,
        source_version,
    )
}

fn post_html_source(app_state: &AppState, file_id: FileId, html: String) -> Response {
    let payload = {
        let Ok(mut state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while updating HTML",
            );
        };
        if app_state.done_started() {
            return api_error_response(
                StatusCode::CONFLICT,
                "review_complete",
                "this review session is already complete",
            );
        }
        let Ok(mut source) = app_state.source.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "source lock poisoned while updating HTML",
            );
        };
        let Some(file) = source.files.iter_mut().find(|file| file.id == file_id) else {
            return api_error_response(
                StatusCode::NOT_FOUND,
                "unknown_file",
                "HTML file not found",
            );
        };
        file.content = html;
        let rendered_html = render_file_html(file);
        let source_version = state.bump_file_source_version(&file_id);
        let threads = state.get_threads();
        let thread_anchors: Vec<_> = threads
            .iter()
            .filter(|thread| thread.file_id == file_id)
            .map(|thread| ThreadAnchorResponse {
                thread_id: thread.id.clone(),
                anchor_start: thread.anchor_start,
                anchor_end: thread.anchor_end,
                orphaned: thread.orphaned,
            })
            .collect();
        let orphaned_thread_ids: Vec<_> = threads
            .iter()
            .filter(|thread| thread.file_id == file_id && thread.orphaned)
            .map(|thread| thread.id.clone())
            .collect();
        let payload = serde_json::json!({
            "fileId": file_id,
            "kind": "html",
            "renderedHtml": rendered_html,
            "threadAnchors": thread_anchors,
            "orphanedThreadIds": orphaned_thread_ids,
            "sourceVersion": source_version,
        });
        app_state.bus.publish(BroadcastEvent {
            kind: EventKind::SourceUpdated.to_string(),
            payload: payload.clone(),
        });
        payload
    };
    app_state.record_mutation();
    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::SourceUpdated,
        at: Utc::now(),
        payload: payload.clone(),
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit source.updated event: {error}"),
        );
    }
    Json(payload).into_response()
}

/// Render the updated file, broadcast `source.updated` over SSE and stdout,
/// and return the payload — the shared tail of every source-mutating
/// endpoint (`POST /api/source`, `PATCH /api/blocks/{idx}`).
pub(super) fn source_updated_response(
    app_state: &AppState,
    updated_file: &File,
    markdown: String,
    threads: &[Thread],
    source_version: u64,
) -> Response {
    let file_id = updated_file.id.clone();
    let rendered_html = render_file_html(updated_file);
    let thread_anchors = threads
        .iter()
        .filter(|thread| thread.file_id == file_id)
        .map(|thread| ThreadAnchorResponse {
            thread_id: thread.id.clone(),
            anchor_start: thread.anchor_start,
            anchor_end: thread.anchor_end,
            orphaned: thread.orphaned,
        })
        .collect();
    let orphaned_thread_ids = threads
        .iter()
        .filter(|thread| thread.orphaned && thread.file_id == file_id)
        .map(|thread| thread.id.clone())
        .collect();
    let payload = SourceUpdatedPayload {
        markdown,
        file_id,
        rendered_html,
        thread_anchors,
        orphaned_thread_ids,
        source_version,
    };
    let payload = match serde_json::to_value(&payload) {
        Ok(payload) => payload,
        Err(error) => {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                format!("failed to serialize source.updated payload: {error}"),
            );
        }
    };

    app_state.bus.publish(BroadcastEvent {
        kind: EventKind::SourceUpdated.to_string(),
        payload: payload.clone(),
    });
    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::SourceUpdated,
        at: Utc::now(),
        payload: payload.clone(),
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit source.updated event: {error}"),
        );
    }

    Json(payload).into_response()
}
