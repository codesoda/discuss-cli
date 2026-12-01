//! HTML prototype document and relative-asset serving.

use std::io::Read;
use std::path::{Component, Path as FsPath, PathBuf};

use axum::Json;
use axum::body::Body;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State as AxumState};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use serde::Deserialize;

use super::app_state::AppState;
use super::response::api_error_response;
use crate::events::{Event, EventKind};
use crate::sse::BroadcastEvent;
use crate::state::{File, FileId, FileKind, FileMeta};

pub(super) const MAX_HTML_BYTES: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AddFileRequest {
    path: PathBuf,
}

pub(super) async fn post_api_files(
    AxumState(app_state): AxumState<AppState>,
    payload: Result<Json<AddFileRequest>, JsonRejection>,
) -> Response {
    let Json(request) = match payload {
        Ok(request) => request,
        Err(error) => {
            return api_error_response(StatusCode::BAD_REQUEST, "bad_request", error.body_text());
        }
    };
    if app_state.is_live()
        || app_state.is_pr_session()
        || app_state.is_offline_demo()
        || app_state.html_roots.is_empty()
    {
        return api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            "adding HTML files is not available in this session",
        );
    }
    let roots = app_state.html_roots.clone();
    let delay = app_state.add_file_read_delay();
    // The read opens without blocking (see `open_without_blocking`), so a FIFO
    // cannot hold it. Still bound the request, so a stalled disk returns a
    // retryable 503 instead of hanging the caller.
    let read = tokio::time::timeout(
        app_state.add_file_read_timeout(),
        tokio::task::spawn_blocking(move || {
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            read_contained_html(&request.path, &roots)
        }),
    )
    .await;
    let (path, content) = match read {
        Ok(Ok(Ok(read))) => read,
        Ok(Ok(Err(response))) => return *response,
        Ok(Err(_)) => {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "HTML file read task failed",
            );
        }
        Err(_) => {
            // The server stalled, not the request: report it as retryable.
            return api_error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "file_read_timeout",
                "timed out reading HTML file; try again",
            );
        }
    };
    let canonical_path = path.clone();
    let path = path.to_string_lossy().into_owned();
    let file = {
        let Ok(_state) = app_state.state.write() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while adding file",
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
                "source lock poisoned while adding file",
            );
        };
        if app_state.loaded_paths.contains(&canonical_path)
            || source.files.iter().any(|file| file.path == path)
        {
            return api_error_response(
                StatusCode::CONFLICT,
                "duplicate_file",
                "HTML file is already loaded",
            );
        }
        let file = File {
            id: FileId(format!("f-{}", source.files.len() + 1)),
            path,
            kind: FileKind::Html,
            content,
        };
        source.files.push(file.clone());
        let payload = serde_json::json!({"file": FileMeta::from(&file)});
        app_state.bus.publish(BroadcastEvent {
            kind: EventKind::FileAdded.to_string(),
            payload,
        });
        file
    };
    app_state.record_mutation();
    let payload = serde_json::json!({"file": FileMeta::from(&file)});
    if let Err(error) = app_state.emitter.emit(&Event {
        kind: EventKind::FileAdded,
        at: Utc::now(),
        payload: payload.clone(),
    }) {
        return api_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            format!("failed to emit file.added: {error}"),
        );
    }
    (StatusCode::CREATED, Json(payload)).into_response()
}

/// Resolve, contain, and read one HTML file for `POST /api/files`. Runs on a
/// blocking thread. The checks use the opened handle, and the handle must be
/// the same file as the contained canonical path, so swapping the path for a
/// symlink between checking and opening cannot import an outside file.
fn read_contained_html(
    requested: &FsPath,
    roots: &[PathBuf],
) -> std::result::Result<(PathBuf, String), Box<Response>> {
    let reject = |message: &str| {
        Box::new(api_error_response(
            StatusCode::BAD_REQUEST,
            "validation_error",
            message.to_string(),
        ))
    };
    let contained = |path: &FsPath| {
        roots.iter().any(|root| path.starts_with(root))
            && matches!(
                path.extension()
                    .and_then(|ext| ext.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref(),
                Some("html" | "htm")
            )
    };
    let path = match requested.canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(Box::new(api_error_response(
                StatusCode::NOT_FOUND,
                "not_found",
                "HTML file not found",
            )));
        }
        Err(_) => return Err(reject("invalid HTML file path")),
    };
    if !contained(&path) {
        return Err(reject("file must be an HTML file inside a startup root"));
    }
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(reject("HTML file must be a regular file")),
        Err(_) => return Err(reject("cannot inspect HTML file")),
    }
    // The path can still be swapped for a FIFO after that check, so open
    // without blocking and judge the file by the opened handle below.
    let Ok(disk) = open_without_blocking(&path) else {
        return Err(reject("cannot read HTML file"));
    };
    let Ok(opened) = disk.metadata() else {
        return Err(reject("cannot inspect HTML file"));
    };
    if !opened.is_file() || opened.len() > MAX_HTML_BYTES as u64 {
        return Err(reject("HTML file must be regular and at most 16 MiB"));
    }
    if !same_contained_file(&path, &opened, &contained) {
        return Err(reject("HTML file changed while it was being added"));
    }
    let mut bytes = Vec::new();
    if disk
        .take(MAX_HTML_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > MAX_HTML_BYTES
    {
        return Err(reject("HTML file exceeds 16 MiB or cannot be read"));
    }
    let Ok(content) = String::from_utf8(bytes) else {
        return Err(reject("HTML file must be UTF-8"));
    };
    Ok((path, content))
}

/// Open for reading without waiting on a FIFO writer. On Unix this sets
/// `O_NONBLOCK`, which does not change reads from a regular file; elsewhere a
/// plain open has no such hazard.
fn open_without_blocking(path: &FsPath) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

/// After opening, the path must still resolve inside a root to the very file
/// that was opened.
fn same_contained_file(
    path: &FsPath,
    opened: &std::fs::Metadata,
    contained: &dyn Fn(&FsPath) -> bool,
) -> bool {
    let Ok(again) = path.canonicalize() else {
        return false;
    };
    if again != path || !contained(&again) {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(current) = std::fs::metadata(&again) else {
            return false;
        };
        current.dev() == opened.dev() && current.ino() == opened.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = opened;
        true
    }
}

pub(super) async fn get_html_file(
    AxumState(app_state): AxumState<AppState>,
    Path(file_id): Path<String>,
) -> Response {
    let file_id = FileId(file_id);
    let (file, version) = {
        let Ok(state) = app_state.state.read() else {
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "state lock poisoned while reading HTML",
            );
        };
        (
            app_state.file(&file_id),
            state.file_source_revision(&file_id),
        )
    };
    let Some(file) = file else {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_file",
            format!("HTML file not found: {}", file_id.0),
        );
    };
    if file.kind != FileKind::Html {
        return api_error_response(
            StatusCode::NOT_FOUND,
            "unknown_file",
            format!("HTML file not found: {}", file_id.0),
        );
    }

    let html = prepare_html(
        &file.content,
        &prototype_base_href(&file_id.0, None),
        version,
    );
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        html,
    )
        .into_response()
}

pub(super) async fn get_html_asset(
    AxumState(app_state): AxumState<AppState>,
    Path((file_id, asset_path)): Path<(String, String)>,
) -> Response {
    let file_id = FileId(file_id);
    let (file, version) = {
        let Ok(state) = app_state.state.read() else {
            return asset_not_found();
        };
        (
            app_state.file(&file_id),
            state.file_source_revision(&file_id),
        )
    };
    let Some(file) = file else {
        return asset_not_found();
    };
    if file.kind != FileKind::Html {
        return asset_not_found();
    }

    let requested = FsPath::new(&asset_path);
    if requested.as_os_str().is_empty()
        || requested
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return asset_not_found();
    }

    let Some(parent) = FsPath::new(&file.path).parent() else {
        return asset_not_found();
    };
    let Ok(root) = parent.canonicalize() else {
        return asset_not_found();
    };
    let candidate: PathBuf = root.join(requested);
    let Ok(candidate) = candidate.canonicalize() else {
        return asset_not_found();
    };
    if !candidate.starts_with(&root) || !candidate.is_file() {
        return asset_not_found();
    }

    let Ok(bytes) = std::fs::read(&candidate) else {
        return asset_not_found();
    };
    let mime = mime_for_path(&candidate);
    let body = if mime.starts_with("text/html") {
        let Ok(source) = String::from_utf8(bytes) else {
            return asset_not_found();
        };
        Body::from(prepare_html(
            &source,
            &prototype_base_href(&file_id.0, requested.parent()),
            version,
        ))
    } else {
        Body::from(bytes)
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap_or_else(|_| asset_not_found())
}

fn asset_not_found() -> Response {
    api_error_response(
        StatusCode::NOT_FOUND,
        "not_found",
        "prototype asset not found",
    )
}

fn mime_for_path(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| extension.to_ascii_lowercase())
        .as_deref()
    {
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "application/javascript",
        Some("json" | "map") => "application/json",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn prepare_html(source: &str, base_href: &str, version: u64) -> String {
    let mut html = strip_csp_meta(source);
    let base = format!("<base href=\"{base_href}\">");
    let lower = html.to_ascii_lowercase();
    if let Some(head_start) = lower.find("<head")
        && let Some(relative_end) = lower[head_start..].find('>')
    {
        html.insert_str(head_start + relative_end + 1, &base);
    } else {
        html.insert_str(0, &base);
    }

    crate::assets::inject_inspector_script(
        &mut html,
        "",
        &format!("data-discuss-source-version=\"{version}\""),
    );
    html
}

fn prototype_base_href(file_id: &str, directory: Option<&FsPath>) -> String {
    let mut href = format!("/files/{}/assets/", percent_encode_segment(file_id));
    if let Some(directory) = directory {
        for component in directory.components() {
            if let Component::Normal(segment) = component {
                href.push_str(&percent_encode_segment(&segment.to_string_lossy()));
                href.push('/');
            }
        }
    }
    href
}

fn percent_encode_segment(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn strip_csp_meta(source: &str) -> String {
    let lower = source.to_ascii_lowercase();
    let mut output = String::with_capacity(source.len());
    let mut cursor = 0;
    while let Some(relative_start) = lower[cursor..].find("<meta") {
        let start = cursor + relative_start;
        let Some(relative_end) = lower[start..].find('>') else {
            break;
        };
        let end = start + relative_end + 1;
        let tag = &lower[start..end];
        if tag.contains("http-equiv") && tag.contains("content-security-policy") {
            output.push_str(&source[cursor..start]);
            cursor = end;
        } else {
            output.push_str(&source[cursor..end]);
            cursor = end;
        }
    }
    output.push_str(&source[cursor..]);
    output
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn open_without_blocking_returns_at_once_for_a_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("pipe.html");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        if !made.is_ok_and(|status| status.success()) {
            return;
        }
        // A plain open() would wait here for a writer that never comes.
        let (tx, rx) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || {
            let opened = super::open_without_blocking(&path).map(|file| file.metadata().unwrap());
            let _ = tx.send(opened.map(|metadata| metadata.is_file()));
        });
        let is_file = rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("open must not block on a FIFO")
            .expect("FIFO opens");
        assert!(!is_file, "the handle check must see a non-regular file");
    }

    use super::*;

    #[test]
    fn injection_adds_base_and_inspector_before_closing_tags() {
        let html = prepare_html(
            "<html><head><title>x</title></head><body>ok</body></html>",
            "/files/f-2/assets/",
            42,
        );
        assert!(html.contains("<head><base href=\"/files/f-2/assets/\">"));
        assert!(html.contains("<script src=\"/assets/discuss-inspect.js?v=6\" data-discuss-source-version=\"42\"></script></body>"));
    }

    #[test]
    fn injection_neutralizes_csp_meta() {
        let html = prepare_html(
            "<head><meta http-equiv=\"Content-Security-Policy\" content=\"script-src 'none'\"><meta name=\"viewport\"></head>",
            "/files/f-1/assets/",
            0,
        );
        assert!(
            !html
                .to_ascii_lowercase()
                .contains("content-security-policy")
        );
        assert!(html.contains("name=\"viewport\""));
    }
}
