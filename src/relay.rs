//! Shared sessions: registering with the relay and deciding which requests a
//! remote browser may make.
//!
//! A shared session dials out to the relay and keeps one WebSocket open; the
//! relay forwards browser requests down it. The bridge that answers those
//! requests lives in `server::relay`, next to the router it calls.

use std::time::Duration;

use discuss_relay_protocol::{
    CreateSessionRequest, CreateSessionResponse, ErrorResponse, PROTOCOL_VERSION, is_session_id,
};

use crate::{DiscussError, Result};

const REGISTER_TIMEOUT: Duration = Duration::from_secs(15);

/// A session the relay has agreed to publish.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RelaySession {
    pub id: String,
    /// Authorises the publisher socket. It is sent in a header, never a URL.
    pub publisher_token: String,
    /// The origin a remote browser opens, with no trailing slash.
    pub public_url: String,
    /// Where the publisher socket connects.
    pub ws_url: String,
}

fn relay_error(message: impl Into<String>) -> DiscussError {
    DiscussError::RelayError {
        message: message.into(),
    }
}

/// Asks the relay for a session. Call this before binding the local server so
/// a relay that cannot be reached fails the run before anything is announced.
pub async fn register(relay_url: &str) -> Result<RelaySession> {
    let base = url::Url::parse(relay_url)
        .map_err(|error| relay_error(format!("invalid relay URL {relay_url:?}: {error}")))?;
    let endpoint = base
        .join("/v1/sessions")
        .map_err(|error| relay_error(format!("invalid relay URL {relay_url:?}: {error}")))?;
    let unreachable = |detail: String| {
        relay_error(format!(
            "the relay at {relay_url} could not be reached ({detail}) - check your network, or \
             pass --no-share to review on this machine only"
        ))
    };

    let body = serde_json::to_vec(&CreateSessionRequest {
        protocol_version: PROTOCOL_VERSION,
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
    })
    .expect("create-session request serializes");
    let response = reqwest::Client::builder()
        .timeout(REGISTER_TIMEOUT)
        .build()
        .map_err(|error| unreachable(error.to_string()))?
        .post(endpoint)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| unreachable(error.to_string()))?;

    let status = response.status();
    let bytes = response
        .bytes()
        .await
        .map_err(|error| unreachable(error.to_string()))?;
    if !status.is_success() {
        let detail = serde_json::from_slice::<ErrorResponse>(&bytes)
            .map(|reply| reply.error.message)
            .unwrap_or_else(|_| format!("HTTP {status}"));
        return Err(relay_error(format!(
            "the relay at {relay_url} refused the session: {detail}"
        )));
    }

    let reply: CreateSessionResponse = serde_json::from_slice(&bytes)
        .map_err(|error| relay_error(format!("the relay sent an invalid reply: {error}")))?;
    session_from_reply(&base, reply)
}

/// Checks that the relay's reply points back at the relay itself: the public
/// URL is `<id>.<relay host>` and the socket is on the relay host, with the
/// same transport security as the relay URL.
fn session_from_reply(base: &url::Url, reply: CreateSessionResponse) -> Result<RelaySession> {
    let invalid = |what: &str| relay_error(format!("the relay sent an invalid reply: {what}"));
    if !is_session_id(&reply.id) {
        return Err(invalid("bad session id"));
    }
    if reply.publisher_token.is_empty() {
        return Err(invalid("missing publisher token"));
    }

    let relay_host = base
        .host_str()
        .ok_or_else(|| invalid("relay URL has no host"))?;
    let secure = base.scheme() == "https";

    let public = url::Url::parse(&reply.public_url).map_err(|_| invalid("bad public URL"))?;
    let expected_public_host = format!("{}.{relay_host}", reply.id);
    if public.scheme() != base.scheme()
        || public.host_str() != Some(expected_public_host.as_str())
        || public.port_or_known_default() != base.port_or_known_default()
        || public.path() != "/"
        || public.query().is_some()
    {
        return Err(invalid("public URL is not on the relay"));
    }

    let socket = url::Url::parse(&reply.ws_url).map_err(|_| invalid("bad socket URL"))?;
    if socket.scheme() != if secure { "wss" } else { "ws" }
        || socket.host_str() != Some(relay_host)
        || socket.port_or_known_default() != base.port_or_known_default()
    {
        return Err(invalid("socket URL is not on the relay"));
    }

    Ok(RelaySession {
        id: reply.id,
        publisher_token: reply.publisher_token,
        public_url: public.origin().ascii_serialization(),
        ws_url: reply.ws_url,
    })
}

/// Whether a remote browser may make this request. Everything not listed is
/// refused: a route added to the local server stays local until it is added
/// here on purpose.
///
/// Remote browsers can read the review and take part in its threads. They
/// cannot reach routes that write files or run commands on this machine, or
/// the routes agents use.
pub fn is_relayed(method: &str, path: &str) -> bool {
    let segments: Vec<&str> = path
        .strip_prefix('/')
        .map(|rest| rest.split('/').collect())
        .unwrap_or_default();
    match (method, segments.as_slice()) {
        // The page and the scripts it loads.
        ("GET", [""])
        | ("GET", ["assets", "mermaid.min.js" | "mermaid-shim.js"])
        // Reading the review.
        | ("GET", ["api", "state"])
        | ("GET", ["api", "files", _, "raw" | "download"])
        | ("POST" | "DELETE", ["api", "pr", "files", _, "viewed"])
        // Threads.
        | ("POST", ["api", "threads"])
        | ("POST", ["api", "threads", _, "replies" | "resolve" | "unresolve"])
        | ("DELETE", ["api", "threads", _])
        // Drafts.
        | ("POST" | "DELETE", ["api", "drafts", "new-thread" | "followup"])
        // Finishing the review, and theme and layout choices.
        | ("POST", ["api", "done" | "prefs"]) => segments.iter().skip(1).all(|part| !part.is_empty()),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, public_url: &str, ws_url: &str) -> CreateSessionResponse {
        CreateSessionResponse {
            id: id.to_string(),
            publisher_token: "token".to_string(),
            public_url: public_url.to_string(),
            ws_url: ws_url.to_string(),
        }
    }

    #[test]
    fn accepts_a_reply_that_points_at_the_relay() {
        let base = url::Url::parse("https://dis.run").unwrap();
        let session = session_from_reply(
            &base,
            reply(
                "x7km2p9qr4tn",
                "https://x7km2p9qr4tn.dis.run",
                "wss://dis.run/v1/sessions/x7km2p9qr4tn/publish",
            ),
        )
        .expect("valid reply");
        assert_eq!(session.public_url, "https://x7km2p9qr4tn.dis.run");

        let local = url::Url::parse("http://localhost:8787").unwrap();
        let session = session_from_reply(
            &local,
            reply(
                "x7km2p9qr4tn",
                "http://x7km2p9qr4tn.localhost:8787",
                "ws://localhost:8787/v1/sessions/x7km2p9qr4tn/publish",
            ),
        )
        .expect("valid local reply");
        assert_eq!(session.public_url, "http://x7km2p9qr4tn.localhost:8787");
    }

    #[test]
    fn rejects_a_reply_that_points_elsewhere() {
        let base = url::Url::parse("https://dis.run").unwrap();
        let id = "x7km2p9qr4tn";
        let good_public = "https://x7km2p9qr4tn.dis.run";
        let good_socket = "wss://dis.run/v1/sessions/x7km2p9qr4tn/publish";
        for (id, public_url, ws_url) in [
            ("BAD", good_public, good_socket),
            (id, "https://x7km2p9qr4tn.evil.example", good_socket),
            (id, "http://x7km2p9qr4tn.dis.run", good_socket),
            (id, "https://other2other2.dis.run", good_socket),
            (id, "https://x7km2p9qr4tn.dis.run/path", good_socket),
            (id, good_public, "wss://evil.example/v1/sessions/x/publish"),
            (id, good_public, "ws://dis.run/v1/sessions/x/publish"),
        ] {
            assert!(
                session_from_reply(&base, reply(id, public_url, ws_url)).is_err(),
                "{id} {public_url} {ws_url}"
            );
        }
    }

    #[test]
    fn relays_only_the_listed_routes() {
        for (method, path) in [
            ("GET", "/"),
            ("GET", "/assets/mermaid.min.js"),
            ("GET", "/assets/mermaid-shim.js"),
            ("GET", "/api/state"),
            ("GET", "/api/files/f-1/raw"),
            ("GET", "/api/files/f-1/download"),
            ("POST", "/api/pr/files/pr-file-1/viewed"),
            ("DELETE", "/api/pr/files/pr-file-1/viewed"),
            ("POST", "/api/threads"),
            ("POST", "/api/threads/u-1/replies"),
            ("POST", "/api/threads/u-1/resolve"),
            ("POST", "/api/threads/u-1/unresolve"),
            ("DELETE", "/api/threads/u-1"),
            ("POST", "/api/drafts/new-thread"),
            ("DELETE", "/api/drafts/new-thread"),
            ("POST", "/api/drafts/followup"),
            ("DELETE", "/api/drafts/followup"),
            ("POST", "/api/done"),
            ("POST", "/api/prefs"),
        ] {
            assert!(
                is_relayed(method, path),
                "{method} {path} should be relayed"
            );
        }
    }

    #[test]
    fn refuses_routes_that_write_files_or_run_commands() {
        for (method, path) in [
            ("PATCH", "/api/blocks/3"),
            ("GET", "/api/blocks/3"),
            ("POST", "/api/files"),
            ("POST", "/api/audio"),
            ("GET", "/api/audio"),
            ("POST", "/api/rewrite"),
            ("GET", "/api/proposals"),
            ("POST", "/api/proposals"),
            ("POST", "/api/proposals/p-1/accept"),
            ("POST", "/api/proposals/p-1/discard"),
            ("PUT", "/api/proposals/hold"),
        ] {
            assert!(!is_relayed(method, path), "{method} {path} must stay local");
        }
    }

    #[test]
    fn refuses_agent_routes() {
        for (method, path) in [
            ("POST", "/api/source"),
            ("POST", "/api/threads/u-1/takes"),
            ("POST", "/api/threads/u-1/activity"),
            ("GET", "/api/agent/status"),
            ("POST", "/api/agent/status"),
            ("GET", "/api/files/f-1/blocks"),
            ("POST", "/api/anchors/resolve"),
            ("GET", "/api/events"),
            ("GET", "/api/ws"),
            ("GET", "/api/version"),
        ] {
            assert!(!is_relayed(method, path), "{method} {path} must stay local");
        }
    }

    #[test]
    fn refuses_other_session_kinds_and_odd_paths() {
        for (method, path) in [
            ("GET", "/files/f-1"),
            ("GET", "/files/f-1/assets/app.js"),
            ("GET", "/assets/discuss-inspect.js"),
            ("GET", "/api/pr/draft"),
            ("POST", "/api/pr/publish"),
            ("POST", "/api/pr/import"),
            ("GET", "/api/pr/files/pr-file-1/viewed"),
            ("POST", "/api/pr/files//viewed"),
            ("DELETE", "/api/pr/files/pr-file-1/viewed/extra"),
            // Wrong method on a listed path.
            ("POST", "/"),
            ("DELETE", "/api/state"),
            ("PUT", "/api/threads"),
            ("GET", "/api/threads"),
            ("POST", "/api/files/f-1/download"),
            ("DELETE", "/api/files/f-1/download"),
            ("HEAD", "/"),
            // Shapes the router would not match as the listed route.
            ("GET", ""),
            ("GET", "api/state"),
            ("GET", "/api/state/"),
            ("GET", "//api/state"),
            ("GET", "/api/files//raw"),
            ("GET", "/api/files/a/b/raw"),
            ("GET", "/api/files//download"),
            ("GET", "/api/files/f-1/download/extra"),
            ("DELETE", "/api/threads/"),
            ("POST", "/api/threads/u-1/replies/extra"),
            ("GET", "/unknown"),
        ] {
            assert!(!is_relayed(method, path), "{method} {path} must stay local");
        }
    }
}
