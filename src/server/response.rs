//! Shared response helpers and generic API payload shapes.

use axum::Json;
use axum::http::StatusCode;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::Serialize;

use super::{ASSET_CACHE_CONTROL, JAVASCRIPT_CONTENT_TYPE};

#[derive(Debug, Serialize)]
pub(super) struct OkResponse {
    pub(super) ok: bool,
}

#[derive(Debug, Serialize)]
struct ApiErrorResponse {
    error: ApiError,
}

#[derive(Debug, Serialize)]
struct ApiError {
    code: &'static str,
    message: String,
}

pub(super) fn api_error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
) -> Response {
    (
        status,
        Json(ApiErrorResponse {
            error: ApiError {
                code,
                message: message.into(),
            },
        }),
    )
        .into_response()
}

pub(super) fn javascript_response(body: &'static str) -> impl IntoResponse {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, JAVASCRIPT_CONTENT_TYPE),
            (header::CACHE_CONTROL, ASSET_CACHE_CONTROL),
        ],
        body,
    )
}

/// Percent-encodes every byte outside the RFC 3986 unreserved set.
pub(super) fn percent_encode_segment(value: &str) -> String {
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

/// A `Content-Disposition: attachment` value for `filename`. The whole value
/// is ASCII: a plain fallback name plus the exact UTF-8 name as `filename*`
/// (RFC 6266). The relay bridge drops header values that are not ASCII.
pub(super) fn attachment_disposition(filename: &str) -> String {
    let fallback: String = filename
        .chars()
        .map(|character| {
            if (character.is_ascii_graphic() || character == ' ')
                && !matches!(character, '"' | '\\')
            {
                character
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent_encode_segment(filename)
    )
}

pub(super) async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}
