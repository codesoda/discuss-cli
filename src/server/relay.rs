//! The publisher side of a shared session.
//!
//! The bridge keeps one WebSocket open to the relay. Each binary message is
//! one whole request from a remote browser; the bridge runs it against the
//! same router the loopback listener serves and sends back one response
//! frame. Review events travel the other way as text messages.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use discuss_relay_protocol::frame::{RequestFrame, ResponseFrame};
use discuss_relay_protocol::{
    CliMessage, MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_BODY_BYTES, RelayMessage, ResponseHead,
};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::broadcast;
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tower::ServiceExt;

use crate::relay::{RelaySession, is_relayed};

use super::app_state::AppState;

/// How long the server waits for the bridge to tell the relay the session is
/// over before the process exits anyway.
pub(super) const BRIDGE_SHUTDOWN_GRACE: Duration = Duration::from_secs(3);

const FIRST_RECONNECT_DELAY: Duration = Duration::from_secs(1);
const MAX_RECONNECT_DELAY: Duration = Duration::from_secs(30);
/// Requests answered at once. More than this and the bridge answers 503
/// rather than queue work without limit.
const MAX_IN_FLIGHT: usize = 32;

/// Request headers passed to the router. `Origin` is checked here and then
/// dropped, so the router sees a plain local client.
const PASSED_REQUEST_HEADERS: [&str; 6] = [
    "accept",
    "accept-language",
    "cache-control",
    "content-type",
    "if-modified-since",
    "if-none-match",
];

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

enum Connection {
    /// The socket dropped; try again.
    Lost,
    /// The session is over, here or at the relay.
    Finished,
}

pub(super) async fn run_bridge(session: Arc<RelaySession>, router: Router, app_state: AppState) {
    let mut shutdown = app_state.subscribe_shutdown();
    let mut delay = FIRST_RECONNECT_DELAY;

    loop {
        if *shutdown.borrow() {
            return;
        }
        let connected = tokio::select! {
            connected = connect(&session) => connected,
            _ = shutdown.changed() => return,
        };
        match connected {
            Ok(socket) => {
                delay = FIRST_RECONNECT_DELAY;
                match serve_connection(socket, &session, &router, &app_state).await {
                    Connection::Finished => return,
                    Connection::Lost => {
                        tracing::warn!("relay connection lost; reconnecting");
                    }
                }
            }
            Err(ConnectError::Gone(status)) => {
                tracing::warn!(%status, "the relay no longer has this session");
                eprintln!(
                    "warning: the shared link {} has stopped working (the relay answered {status}); \
                     the review continues on this machine",
                    session.public_url
                );
                return;
            }
            Err(ConnectError::Retry(error)) => {
                tracing::warn!(%error, "could not reach the relay; retrying");
            }
        }

        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = shutdown.changed() => return,
        }
        delay = (delay * 2).min(MAX_RECONNECT_DELAY);
    }
}

enum ConnectError {
    Retry(String),
    Gone(StatusCode),
}

async fn connect(session: &RelaySession) -> Result<Socket, ConnectError> {
    let mut request = session
        .ws_url
        .as_str()
        .into_client_request()
        .map_err(|error| ConnectError::Retry(error.to_string()))?;
    let bearer = HeaderValue::from_str(&format!("Bearer {}", session.publisher_token))
        .map_err(|error| ConnectError::Retry(error.to_string()))?;
    request.headers_mut().insert(header::AUTHORIZATION, bearer);

    match tokio_tungstenite::connect_async(request).await {
        Ok((socket, _)) => Ok(socket),
        // The relay refuses the token or has dropped the session: retrying
        // cannot help.
        Err(tungstenite::Error::Http(response))
            if matches!(
                response.status(),
                StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND | StatusCode::GONE
            ) =>
        {
            Err(ConnectError::Gone(response.status()))
        }
        Err(error) => Err(ConnectError::Retry(error.to_string())),
    }
}

async fn serve_connection(
    mut socket: Socket,
    session: &RelaySession,
    router: &Router,
    app_state: &AppState,
) -> Connection {
    let mut shutdown = app_state.subscribe_shutdown();
    // Subscribe per connection: the relay tells viewers to re-read state when
    // the publisher reconnects, so events from before now are not needed.
    let mut events = app_state.bus.subscribe_page();
    let mut in_flight: JoinSet<ResponseFrame> = JoinSet::new();
    // Held while a remote page is open, so the idle prompt treats remote
    // viewers like local ones.
    let mut _open_page = None;

    loop {
        let outgoing = tokio::select! {
            biased;

            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    finish(&mut socket, &mut in_flight).await;
                    return Connection::Finished;
                }
                continue;
            }
            Some(finished) = in_flight.join_next(), if !in_flight.is_empty() => {
                match finished {
                    Ok(frame) => Message::Binary(frame.encode().into()),
                    Err(error) => {
                        tracing::warn!(%error, "relayed request task failed");
                        continue;
                    }
                }
            }
            event = events.recv() => {
                match event {
                    Ok(event) => event_message(event.kind, event.payload),
                    // Events were dropped, so tell the pages to re-read state.
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        event_message("stream.sync".to_string(), serde_json::json!({}))
                    }
                    Err(broadcast::error::RecvError::Closed) => return Connection::Finished,
                }
            }
            incoming = socket.next() => {
                match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        match RequestFrame::decode(&bytes) {
                            Ok(frame) if in_flight.len() >= MAX_IN_FLIGHT => {
                                Message::Binary(busy(frame.id).encode().into())
                            }
                            Ok(frame) => {
                                in_flight.spawn(answer(
                                    frame,
                                    router.clone(),
                                    session.public_url.clone(),
                                ));
                                continue;
                            }
                            Err(error) => {
                                tracing::warn!(%error, "ignoring an invalid relay frame");
                                continue;
                            }
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if let Ok(RelayMessage::Viewers { count }) = serde_json::from_str(&text) {
                            _open_page = (count > 0).then(|| app_state.activity.open_page());
                        }
                        continue;
                    }
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return Connection::Lost,
                    Some(Ok(_)) => continue,
                }
            }
        };

        if socket.send(outgoing).await.is_err() {
            return Connection::Lost;
        }
    }
}

/// Ends the session at the relay: answer what is still in flight, including
/// the Done request that started the shutdown, then say `done` and close.
async fn finish(socket: &mut Socket, in_flight: &mut JoinSet<ResponseFrame>) {
    while let Some(finished) = in_flight.join_next().await {
        if let Ok(frame) = finished
            && socket
                .send(Message::Binary(frame.encode().into()))
                .await
                .is_err()
        {
            return;
        }
    }
    let done = serde_json::to_string(&CliMessage::Done).expect("done message serializes");
    if socket.send(Message::Text(done.into())).await.is_ok() {
        let _ = socket.close(None).await;
    }
}

fn event_message(kind: String, payload: serde_json::Value) -> Message {
    let message = serde_json::to_string(&CliMessage::Event { kind, payload })
        .expect("event message serializes");
    Message::Text(message.into())
}

fn busy(id: u32) -> ResponseFrame {
    error_frame(
        id,
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
        "too many requests at once",
    )
}

fn error_frame(id: u32, status: StatusCode, code: &str, message: &str) -> ResponseFrame {
    ResponseFrame {
        id,
        head: ResponseHead {
            status: status.as_u16(),
            headers: vec![
                ("content-type".to_string(), "application/json".to_string()),
                ("cache-control".to_string(), "no-store".to_string()),
            ],
        },
        body: serde_json::json!({ "error": { "code": code, "message": message } })
            .to_string()
            .into_bytes(),
    }
}

/// Runs one remote request against the router. The relay is not trusted to
/// have filtered anything: the route list, the origin rule and the size
/// limits are all applied here.
async fn answer(frame: RequestFrame, router: Router, public_origin: String) -> ResponseFrame {
    let id = frame.id;
    let not_found = || {
        error_frame(
            id,
            StatusCode::NOT_FOUND,
            "not_found",
            "this is not available in a shared session",
        )
    };

    let Ok(method) = frame.head.method.parse::<Method>() else {
        return not_found();
    };
    let path_only = frame.head.path.split('?').next().unwrap_or_default();
    if !is_relayed(method.as_str(), path_only) {
        return not_found();
    }

    if method != Method::GET {
        let origin = frame
            .head
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("origin"))
            .map(|(_, value)| value.as_str());
        if origin != Some(public_origin.as_str()) {
            return error_frame(
                id,
                StatusCode::FORBIDDEN,
                "cross_origin_request",
                "browser mutations must originate from the Discuss UI origin",
            );
        }
    }
    if frame.body.len() > MAX_REQUEST_BODY_BYTES {
        return error_frame(
            id,
            StatusCode::PAYLOAD_TOO_LARGE,
            "body_too_large",
            "the request body is too large",
        );
    }

    let mut request = Request::builder()
        .method(method)
        .uri(frame.head.path.as_str());
    for (name, value) in &frame.head.headers {
        if !PASSED_REQUEST_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            request = request.header(name, value);
        }
    }
    let Ok(request) = request.body(Body::from(frame.body)) else {
        return not_found();
    };

    let response = match router.oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    };
    let (parts, body) = response.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_RESPONSE_BODY_BYTES).await else {
        return error_frame(
            id,
            StatusCode::BAD_GATEWAY,
            "response_too_large",
            "the response is too large to share",
        );
    };
    let headers = parts
        .headers
        .iter()
        .filter(|(name, _)| *name != header::SET_COOKIE && *name != header::CONTENT_LENGTH)
        .filter_map(|(name, value)| {
            Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
        })
        .collect();

    ResponseFrame {
        id,
        head: ResponseHead {
            status: parts.status.as_u16(),
            headers,
        },
        body: body.to_vec(),
    }
}
