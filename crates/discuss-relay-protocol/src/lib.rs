//! Wire protocol between the discuss CLI and a discuss relay.
//!
//! A relay lets a browser on another machine reach a review session. The CLI
//! dials out to the relay and keeps one WebSocket open; the relay forwards
//! each browser request down that socket and the CLI answers on it.
//!
//! - Session setup is one HTTP call: [`CreateSessionRequest`] in,
//!   [`CreateSessionResponse`] out.
//! - Text frames on the socket carry JSON control messages: [`RelayMessage`]
//!   from the relay and [`CliMessage`] from the CLI.
//! - Binary frames carry whole HTTP requests and responses; see [`frame`].

use serde::{Deserialize, Serialize};

pub mod frame;

/// Bumped on any change a peer on the previous version cannot read.
pub const PROTOCOL_VERSION: u32 = 1;

/// Largest request body a relay forwards to the CLI.
pub const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

/// Largest response body the CLI sends back through a relay.
pub const MAX_RESPONSE_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Characters used for session ids. Lowercase because hostnames ignore case,
/// and without `0`, `1`, `i`, `l` and `o` so an id is easy to read aloud.
pub const SESSION_ID_ALPHABET: &str = "23456789abcdefghjkmnpqrstuvwxyz";

/// Length of a session id, which is also the session's hostname label.
pub const SESSION_ID_LENGTH: usize = 12;

/// Whether `id` has the shape of a session id.
pub fn is_session_id(id: &str) -> bool {
    id.len() == SESSION_ID_LENGTH && id.chars().all(|c| SESSION_ID_ALPHABET.contains(c))
}

/// Body of `POST <relay>/v1/sessions`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CreateSessionRequest {
    pub protocol_version: u32,
    pub cli_version: String,
}

/// Reply to a successful session create.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CreateSessionResponse {
    pub id: String,
    /// Secret that authorises the CLI socket. It never appears in a URL.
    pub publisher_token: String,
    /// The URL a person opens to view the session.
    pub public_url: String,
    /// The WebSocket URL the CLI connects to with the publisher token.
    pub ws_url: String,
}

/// Error body a relay returns from its `/v1/` API.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ErrorResponse {
    pub error: ErrorBody,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

/// Text frame from the relay to the CLI.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum RelayMessage {
    /// How many browser event sockets are open. Sent on every change and
    /// once when the CLI socket connects.
    Viewers { count: u32 },
}

/// Text frame from the CLI to the relay.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum CliMessage {
    /// A review event for every connected browser. The relay sends it on as
    /// `{"kind": ..., "payload": ...}`.
    Event {
        kind: String,
        #[cfg_attr(feature = "ts", ts(type = "unknown"))]
        payload: serde_json::Value,
    },
    /// The review is finished. The relay stops serving the session.
    Done,
}

/// Head of a forwarded browser request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RequestHead {
    pub method: String,
    /// Path and query, starting with `/`.
    pub path: String,
    pub headers: Vec<(String, String)>,
}

/// Head of the CLI's answer to a forwarded request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ResponseHead {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    #[test]
    fn session_ids_use_the_documented_alphabet_and_length() {
        assert_eq!(SESSION_ID_ALPHABET.len(), 31);
        for excluded in ['0', '1', 'i', 'l', 'o'] {
            assert!(!SESSION_ID_ALPHABET.contains(excluded));
        }
        assert!(is_session_id("x7km2p9qr4tn"));
        assert!(!is_session_id("x7km2p9qr4t"), "too short");
        assert!(!is_session_id("x7km2p9qr4tnn"), "too long");
        assert!(!is_session_id("X7km2p9qr4tn"), "uppercase");
        assert!(!is_session_id("x7km2p9qr4t0"), "look-alike");
    }

    #[test]
    fn session_setup_uses_camel_case_fields() {
        assert_eq!(
            serde_json::to_value(CreateSessionRequest {
                protocol_version: PROTOCOL_VERSION,
                cli_version: "0.13.0".to_string(),
            })
            .expect("request JSON"),
            json!({ "protocolVersion": 1, "cliVersion": "0.13.0" })
        );
        let response: CreateSessionResponse = serde_json::from_value(json!({
            "id": "x7km2p9qr4tn",
            "publisherToken": "secret",
            "publicUrl": "https://x7km2p9qr4tn.example.test",
            "wsUrl": "wss://example.test/v1/sessions/x7km2p9qr4tn/publish",
        }))
        .expect("response JSON");
        assert_eq!(response.id, "x7km2p9qr4tn");
        assert_eq!(response.publisher_token, "secret");
    }

    #[test]
    fn control_messages_are_tagged_by_type() {
        assert_eq!(
            serde_json::to_value(RelayMessage::Viewers { count: 2 }).expect("viewers JSON"),
            json!({ "type": "viewers", "count": 2 })
        );
        assert_eq!(
            serde_json::to_value(CliMessage::Event {
                kind: "thread.created".to_string(),
                payload: json!({ "threadId": "u-1" }),
            })
            .expect("event JSON"),
            json!({
                "type": "event",
                "kind": "thread.created",
                "payload": { "threadId": "u-1" },
            })
        );
        assert_eq!(
            serde_json::to_value(CliMessage::Done).expect("done JSON"),
            json!({ "type": "done" })
        );
        assert_eq!(
            serde_json::from_value::<CliMessage>(json!({ "type": "done" })).expect("done"),
            CliMessage::Done
        );
    }
}
