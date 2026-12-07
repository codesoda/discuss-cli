//! Binary frames. Each one carries a whole HTTP request or response.
//!
//! Layout, big-endian:
//!
//! ```text
//! byte 0      kind: 1 = request, 2 = response
//! bytes 1-4   request id, chosen by the relay and echoed by the CLI
//! bytes 5-8   length N of the head
//! next N      head as JSON: RequestHead or ResponseHead
//! rest        body bytes
//! ```
//!
//! Whole messages keep the protocol small: a relay never forwards streaming
//! routes, and bodies are capped by [`crate::MAX_REQUEST_BODY_BYTES`] and
//! [`crate::MAX_RESPONSE_BODY_BYTES`].

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{RequestHead, ResponseHead};

pub const KIND_REQUEST: u8 = 1;
pub const KIND_RESPONSE: u8 = 2;

const PREFIX_LEN: usize = 9;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RequestFrame {
    pub id: u32,
    pub head: RequestHead,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResponseFrame {
    pub id: u32,
    pub head: ResponseHead,
    pub body: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FrameError {
    /// Shorter than the fixed prefix, or the head runs past the end.
    Truncated,
    /// The kind byte is not the one the caller expected.
    UnexpectedKind(u8),
    /// The head is not valid JSON for its type.
    InvalidHead(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "relay frame is truncated"),
            Self::UnexpectedKind(kind) => write!(f, "unexpected relay frame kind {kind}"),
            Self::InvalidHead(message) => write!(f, "invalid relay frame head: {message}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl RequestFrame {
    pub fn encode(&self) -> Vec<u8> {
        encode(KIND_REQUEST, self.id, &self.head, &self.body)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        let (id, head, body) = decode(KIND_REQUEST, bytes)?;
        Ok(Self { id, head, body })
    }
}

impl ResponseFrame {
    pub fn encode(&self) -> Vec<u8> {
        encode(KIND_RESPONSE, self.id, &self.head, &self.body)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FrameError> {
        let (id, head, body) = decode(KIND_RESPONSE, bytes)?;
        Ok(Self { id, head, body })
    }
}

fn encode<H: Serialize>(kind: u8, id: u32, head: &H, body: &[u8]) -> Vec<u8> {
    let head = serde_json::to_vec(head).expect("frame heads serialize to JSON");
    let head_len = u32::try_from(head.len()).expect("frame head fits in u32");
    let mut bytes = Vec::with_capacity(PREFIX_LEN + head.len() + body.len());
    bytes.push(kind);
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(&head_len.to_be_bytes());
    bytes.extend_from_slice(&head);
    bytes.extend_from_slice(body);
    bytes
}

fn decode<H: DeserializeOwned>(kind: u8, bytes: &[u8]) -> Result<(u32, H, Vec<u8>), FrameError> {
    if bytes.len() < PREFIX_LEN {
        return Err(FrameError::Truncated);
    }
    if bytes[0] != kind {
        return Err(FrameError::UnexpectedKind(bytes[0]));
    }
    let id = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    let head_len = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
    let head_end = PREFIX_LEN
        .checked_add(head_len)
        .filter(|end| *end <= bytes.len())
        .ok_or(FrameError::Truncated)?;
    let head = serde_json::from_slice(&bytes[PREFIX_LEN..head_end])
        .map_err(|error| FrameError::InvalidHead(error.to_string()))?;
    Ok((id, head, bytes[head_end..].to_vec()))
}

/// A request and a response frame with fixed contents, for peers in other
/// languages to check their codec against. Returns `(name, bytes)` pairs.
pub fn sample_frames() -> Vec<(&'static str, Vec<u8>)> {
    let request = RequestFrame {
        id: 7,
        head: RequestHead {
            method: "POST".to_string(),
            path: "/api/threads?x=1".to_string(),
            headers: vec![("content-type".to_string(), "application/json".to_string())],
        },
        body: br#"{"text":"hi"}"#.to_vec(),
    };
    let response = ResponseFrame {
        id: 7,
        head: ResponseHead {
            status: 200,
            headers: vec![("content-type".to_string(), "application/json".to_string())],
        },
        body: br#"{"ok":true}"#.to_vec(),
    };
    let empty = ResponseFrame {
        id: 4_000_000_000,
        head: ResponseHead {
            status: 204,
            headers: Vec::new(),
        },
        body: Vec::new(),
    };
    vec![
        ("request", request.encode()),
        ("response", response.encode()),
        ("emptyResponse", empty.encode()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let request = RequestFrame {
            id: 42,
            head: RequestHead {
                method: "GET".to_string(),
                path: "/".to_string(),
                headers: vec![("accept".to_string(), "text/html".to_string())],
            },
            body: Vec::new(),
        };
        assert_eq!(RequestFrame::decode(&request.encode()), Ok(request));

        let response = ResponseFrame {
            id: u32::MAX,
            head: ResponseHead {
                status: 404,
                headers: Vec::new(),
            },
            body: vec![0, 159, 146, 150],
        };
        assert_eq!(ResponseFrame::decode(&response.encode()), Ok(response));
    }

    #[test]
    fn layout_is_kind_id_head_length_head_body() {
        let bytes = ResponseFrame {
            id: 0x0102_0304,
            head: ResponseHead {
                status: 200,
                headers: Vec::new(),
            },
            body: b"xy".to_vec(),
        }
        .encode();
        let head = br#"{"status":200,"headers":[]}"#;
        assert_eq!(bytes[0], KIND_RESPONSE);
        assert_eq!(&bytes[1..5], &[1, 2, 3, 4]);
        assert_eq!(&bytes[5..9], &(head.len() as u32).to_be_bytes());
        assert_eq!(&bytes[9..9 + head.len()], head);
        assert_eq!(&bytes[9 + head.len()..], b"xy");
    }

    #[test]
    fn bad_frames_are_rejected() {
        assert_eq!(RequestFrame::decode(&[1, 0, 0]), Err(FrameError::Truncated));

        let response = sample_frames().remove(1).1;
        assert_eq!(
            RequestFrame::decode(&response),
            Err(FrameError::UnexpectedKind(KIND_RESPONSE))
        );

        // A head length that runs past the end of the frame.
        let mut overrun = response.clone();
        overrun[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
        assert_eq!(ResponseFrame::decode(&overrun), Err(FrameError::Truncated));

        let mut bad_head = vec![KIND_RESPONSE, 0, 0, 0, 1, 0, 0, 0, 2];
        bad_head.extend_from_slice(b"{]");
        assert!(matches!(
            ResponseFrame::decode(&bad_head),
            Err(FrameError::InvalidHead(_))
        ));
    }

    #[test]
    fn sample_frames_decode() {
        let samples = sample_frames();
        assert_eq!(samples.len(), 3);
        assert!(RequestFrame::decode(&samples[0].1).is_ok());
        assert!(ResponseFrame::decode(&samples[1].1).is_ok());
        assert_eq!(
            ResponseFrame::decode(&samples[2].1).expect("empty").id,
            4_000_000_000
        );
    }
}
