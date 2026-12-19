//! Host-only GitHub pull-request import and session-local viewed state.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::Path;
use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::events::{Event, EventKind};
use crate::pr::{
    DiffSide, MAX_IMPORT_BYTES, PR_OVERVIEW_FILE_ID, PrFileLink, PrImportBundle, PrPhase,
    PrViewedFile, file_id, imported_thread_id,
};
use crate::sse::BroadcastEvent;
use crate::state::{File, FileId, FileKind, LineRange, Source, Thread, ThreadId, ThreadKind};

use super::app_state::AppState;
use super::response::api_error_response;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportResponse {
    import_id: String,
    digest: String,
    files: Vec<PrFileLink>,
    seeded_thread_ids: Vec<ThreadId>,
    warnings: Vec<String>,
    idempotent: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ViewedClearResponse {
    ok: bool,
    file_id: FileId,
}

pub(super) async fn post_api_pr_file_viewed(
    AxumState(app_state): AxumState<AppState>,
    Path(file_id): Path<String>,
) -> Response {
    let file_id = FileId(file_id);
    let pr_review = match require_pr(&app_state) {
        Ok(state) => state,
        Err(response) => return response,
    };
    let mut review = match pr_review.write() {
        Ok(review) => review,
        Err(_) => return internal_error("PR state lock poisoned while marking a file viewed"),
    };
    if review.phase != PrPhase::Reviewing {
        return phase_conflict("files can only be marked viewed while reviewing");
    }
    if !review.files.iter().any(|file| file.file_id == file_id) {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_pr_file",
            format!("unknown PR diff fileId: {}", file_id.0),
        );
    }
    if let Some(existing) = review.viewed_files.get(&file_id).cloned() {
        return Json(existing).into_response();
    }
    let Some(pr) = &review.pr else {
        return phase_conflict("the PR import has not completed");
    };
    let viewed = PrViewedFile {
        file_id: file_id.clone(),
        viewed_at: Utc::now(),
        head_sha: pr.head_sha.clone(),
    };
    review.viewed_files.insert(file_id, viewed.clone());
    app_state.record_mutation();
    app_state.bus.publish(BroadcastEvent {
        kind: "pr.file.viewed".to_string(),
        payload: serde_json::json!({ "viewedFile": viewed }),
    });
    Json(viewed).into_response()
}

pub(super) async fn delete_api_pr_file_viewed(
    AxumState(app_state): AxumState<AppState>,
    Path(file_id): Path<String>,
) -> Response {
    let file_id = FileId(file_id);
    let pr_review = match require_pr(&app_state) {
        Ok(state) => state,
        Err(response) => return response,
    };
    let mut review = match pr_review.write() {
        Ok(review) => review,
        Err(_) => return internal_error("PR state lock poisoned while clearing viewed state"),
    };
    if review.phase != PrPhase::Reviewing {
        return phase_conflict("viewed state can only be cleared while reviewing");
    }
    if !review.files.iter().any(|file| file.file_id == file_id) {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_pr_file",
            format!("unknown PR diff fileId: {}", file_id.0),
        );
    }
    review.viewed_files.remove(&file_id);
    app_state.record_mutation();
    app_state.bus.publish(BroadcastEvent {
        kind: "pr.file.unviewed".to_string(),
        payload: serde_json::json!({ "fileId": file_id }),
    });
    Json(ViewedClearResponse { ok: true, file_id }).into_response()
}

pub(super) async fn post_api_pr_import(
    AxumState(app_state): AxumState<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let pr_review = match require_pr(&app_state) {
        Ok(state) => state,
        Err(response) => return response,
    };
    if let Err(response) = authenticate(&pr_review, &headers) {
        return response;
    }
    if !is_json_content_type(&headers) {
        return api_error_response(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Content-Type must be application/json",
        );
    }
    if body.len() > MAX_IMPORT_BYTES {
        return api_error_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "import_too_large",
            format!("PR import exceeds the {MAX_IMPORT_BYTES}-byte limit"),
        );
    }
    let bundle: PrImportBundle = match serde_json::from_slice(&body) {
        Ok(bundle) => bundle,
        Err(error) => {
            return api_error_response(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("invalid PR import JSON: {error}"),
            );
        }
    };
    let digest = format!("{:x}", Sha256::digest(&body));

    let mut review = match pr_review.write() {
        Ok(review) => review,
        Err(_) => return internal_error("PR state lock poisoned while importing"),
    };
    if let (Some(import_id), Some(existing_digest)) =
        (review.import_id.as_deref(), review.import_digest.as_deref())
    {
        if import_id == bundle.import_id && existing_digest == digest {
            return Json(ImportResponse {
                import_id: import_id.to_string(),
                digest,
                files: review.files.clone(),
                seeded_thread_ids: review.seeded_thread_ids.clone(),
                warnings: Vec::new(),
                idempotent: true,
            })
            .into_response();
        }
        return api_error_response(
            StatusCode::CONFLICT,
            "pr_already_imported",
            "this PR session already contains a different import",
        );
    }
    if let Err(error) = bundle.validate(&review.identity) {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            error.to_string(),
        );
    }

    let mut source_files = vec![File {
        id: FileId(PR_OVERVIEW_FILE_ID.to_string()),
        path: "pr-overview.md".to_string(),
        kind: FileKind::Markdown,
        content: bundle.overview_markdown.clone(),
    }];
    let mut files = Vec::new();
    let mut maps = HashMap::new();
    for imported in &bundle.files {
        let map = match crate::pr::DiffMap::parse(&imported.diff) {
            Ok(map) => map,
            Err(error) => {
                return api_error_response(
                    StatusCode::BAD_REQUEST,
                    "validation_error",
                    error.to_string(),
                );
            }
        };
        let id = FileId(file_id(
            &bundle.pr.owner,
            &bundle.pr.repo,
            bundle.pr.number,
            &imported.old_path,
            &imported.new_path,
        ));
        let display_path = if imported.status == crate::pr::DiffStatus::Deleted {
            imported.old_path.clone()
        } else {
            imported.new_path.clone()
        };
        source_files.push(File {
            id: id.clone(),
            path: display_path.clone(),
            kind: FileKind::Diff,
            content: imported.diff.clone(),
        });
        maps.insert(&imported.key, (id.clone(), map));
        files.push(PrFileLink {
            key: imported.key.clone(),
            file_id: id,
            path: display_path,
        });
    }
    files.sort_by(|left, right| left.key.cmp(&right.key));

    let mut seeded = Vec::new();
    let mut warnings = Vec::new();
    for seed in &bundle.seed_threads {
        if seed.outdated || seed.resolved {
            continue;
        }
        let Some((file_id, map)) = maps.get(&seed.file_key) else {
            warnings.push(format!(
                "skipped review comment {}: file target is unavailable",
                seed.root_comment_id
            ));
            continue;
        };
        let Some(mapped) = map
            .hunks
            .iter()
            .flat_map(|hunk| {
                hunk.rows.iter().filter_map(move |row| {
                    row.target
                        .filter(|line| line.side == seed.side && line.line == seed.line)
                        .map(|_| (hunk.index, row.row))
                })
            })
            .next()
        else {
            warnings.push(format!(
                "skipped review comment {}: {} line {} has no exact diff row",
                seed.root_comment_id,
                side_name(seed.side),
                seed.line
            ));
            continue;
        };
        seeded.push(Thread {
            id: ThreadId(imported_thread_id(seed.root_comment_id)),
            file_id: file_id.clone(),
            anchor_start: 3 + mapped.0,
            anchor_end: 3 + mapped.0,
            image_anchor: None,
            snippet: seed.body.clone(),
            breadcrumb: format!("GitHub review by @{} · {}", seed.author.login, seed.url),
            text: seed.body.clone(),
            created_at: seed.created_at,
            kind: ThreadKind::Prepopulated,
            line_range: Some(LineRange {
                start: mapped.1 as u32,
                end: mapped.1 as u32,
            }),
            orphaned: false,
            element_anchor: None,
            audio_id: None,
            audio_path: None,
        });
    }

    // Match the source-update lock order (state, then source) so import cannot
    // deadlock with another writer. All fallible validation is complete before
    // either document lock is taken.
    let mut state = match app_state.state.write() {
        Ok(state) => state,
        Err(_) => return internal_error("state lock poisoned while importing PR"),
    };
    let mut source = match app_state.source.write() {
        Ok(source) => source,
        Err(_) => return internal_error("source lock poisoned while importing PR"),
    };
    if seeded.iter().any(|candidate| {
        state
            .all_threads()
            .iter()
            .any(|existing| existing.id == candidate.id)
    }) {
        return api_error_response(
            StatusCode::CONFLICT,
            "thread_id_conflict",
            "an imported review thread ID conflicts with existing local state",
        );
    }
    *source = Source {
        files: source_files,
    };
    let seeded_thread_ids = seeded
        .iter()
        .map(|thread| thread.id.clone())
        .collect::<Vec<_>>();
    for thread in seeded {
        state.add_thread(thread);
    }
    state.bump_source_version();

    review.phase = PrPhase::Reviewing;
    review.import_id = Some(bundle.import_id.clone());
    review.import_digest = Some(digest.clone());
    review.files = files.clone();
    review.seeded_thread_ids = seeded_thread_ids.clone();
    review.pr = Some((&bundle.pr).into());
    app_state.record_mutation();

    let imported_payload = serde_json::json!({
        "importId": bundle.import_id,
        "overviewFileId": PR_OVERVIEW_FILE_ID,
        "files": files,
        "seededThreadIds": seeded_thread_ids,
        "warnings": warnings,
        "agentInstructions": [
            "Use the returned file IDs for all file-scoped thread work.",
            "Diff anchorStart/anchorEnd select a rendered hunk; lineRange selects rows within that hunk fence.",
            "Replies and resolutions on imported gh-review-thread-* threads stay in Discuss."
        ],
    });
    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::PrImported,
        at: Utc::now(),
        payload: imported_payload.clone(),
    }) {
        tracing::warn!(%error, "failed to emit pr.imported event");
    }
    app_state.bus.publish(BroadcastEvent {
        kind: "pr.imported".to_string(),
        payload: imported_payload,
    });

    Json(ImportResponse {
        import_id: bundle.import_id,
        digest,
        files,
        seeded_thread_ids,
        warnings,
        idempotent: false,
    })
    .into_response()
}

#[allow(clippy::result_large_err)]
fn require_pr(
    app_state: &AppState,
) -> Result<std::sync::Arc<std::sync::RwLock<crate::pr::PrReviewState>>, Response> {
    app_state.pr_review.clone().ok_or_else(|| {
        api_error_response(
            StatusCode::NOT_FOUND,
            "not_pr_session",
            "this endpoint is only available in PR sessions",
        )
    })
}

#[allow(clippy::result_large_err)]
fn authenticate(
    state: &std::sync::RwLock<crate::pr::PrReviewState>,
    headers: &HeaderMap,
) -> Result<(), Response> {
    let supplied = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .unwrap_or_default();
    let expected = state
        .read()
        .map_err(|_| internal_error("PR state lock poisoned while authenticating"))?
        .secret
        .clone();
    if constant_time_eq(supplied.as_bytes(), expected.as_bytes()) {
        Ok(())
    } else {
        Err(api_error_response(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "a valid PR session bearer token is required",
        ))
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let max = left.len().max(right.len());
    let mut difference = left.len() ^ right.len();
    for index in 0..max {
        difference |= usize::from(
            left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0),
        );
    }
    difference == 0
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(';').next().is_some_and(|mime| {
                let mime = mime.trim().to_ascii_lowercase();
                mime == "application/json"
                    || (mime.starts_with("application/") && mime.ends_with("+json"))
            })
        })
}

fn side_name(side: DiffSide) -> &'static str {
    match side {
        DiffSide::Left => "LEFT",
        DiffSide::Right => "RIGHT",
    }
}

fn phase_conflict(message: impl Into<String>) -> Response {
    api_error_response(StatusCode::CONFLICT, "invalid_pr_phase", message)
}

fn internal_error(message: impl Into<String>) -> Response {
    api_error_response(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
}
