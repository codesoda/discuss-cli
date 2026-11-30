use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::state::{
    ElementAnchor, FileId, FileMeta, ImageAnchor, LineRange, Reply, Resolution, Source, State,
    Take, ThreadId, ThreadKind, default_file_id,
};
use crate::verdict::Verdict;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transcript {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileMeta>,
    pub threads: Vec<TranscriptThread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_session: Option<crate::pr::PrSessionSnapshot>,
}

impl Transcript {
    pub fn with_verdict(mut self, verdict: Verdict) -> Self {
        self.verdict = Some(verdict);
        self
    }

    pub fn with_pr_session(mut self, pr_session: crate::pr::PrSessionSnapshot) -> Self {
        self.pr_session = Some(pr_session);
        self
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptThread {
    pub id: ThreadId,
    #[serde(default = "default_file_id")]
    pub file_id: FileId,
    pub anchor_start: usize,
    pub anchor_end: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_anchor: Option<ImageAnchor>,
    pub snippet: String,
    pub breadcrumb: String,
    pub text: String,
    pub kind: ThreadKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_range: Option<LineRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_anchor: Option<ElementAnchor>,
    pub replies: Vec<Reply>,
    pub takes: Vec<Take>,
    pub resolution: Option<Resolution>,
    pub created_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
}

pub fn build_transcript(state: &State) -> Transcript {
    build_transcript_inner(state, &[])
}

/// Builds a transcript whose threads are grouped by file (in CLI order) and
/// then by anchor position, with file metadata included for consumers.
pub fn build_transcript_with_source(state: &State, source: &Source) -> Transcript {
    let files = source.files.iter().map(FileMeta::from).collect::<Vec<_>>();
    build_transcript_inner(state, &files)
}

fn build_transcript_inner(state: &State, files: &[FileMeta]) -> Transcript {
    let mut threads = state
        .all_threads()
        .iter()
        .map(|thread| TranscriptThread {
            id: thread.id.clone(),
            file_id: thread.file_id.clone(),
            anchor_start: thread.anchor_start,
            anchor_end: thread.anchor_end,
            image_anchor: thread.image_anchor,
            snippet: thread.snippet.clone(),
            breadcrumb: thread.breadcrumb.clone(),
            text: thread.text.clone(),
            kind: thread.kind.clone(),
            line_range: thread.line_range,
            element_anchor: thread.element_anchor.clone(),
            replies: state.replies_for_thread(&thread.id),
            takes: state.takes_for_thread(&thread.id),
            resolution: state.resolution_for_thread(&thread.id),
            created_at: thread.created_at,
            deleted_at: state.deleted_at_for_thread(&thread.id),
        })
        .collect::<Vec<_>>();

    let file_order: std::collections::HashMap<&FileId, usize> = files
        .iter()
        .enumerate()
        .map(|(idx, file)| (&file.id, idx))
        .collect();
    threads.sort_by_key(|thread| {
        (
            file_order
                .get(&thread.file_id)
                .copied()
                .unwrap_or(usize::MAX),
            thread.anchor_start,
            thread.anchor_end,
        )
    });

    Transcript {
        files: files.to_vec(),
        threads,
        verdict: None,
        pr_session: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use chrono::TimeZone;
    use serde_json::json;

    use crate::state::{Reply, Resolution, State, Take, Thread, ThreadId, ThreadKind};

    fn timestamp(second: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 4, 23, 2, 30, second)
            .single()
            .expect("valid timestamp")
    }

    fn thread(id: &str, anchor_start: usize, anchor_end: usize) -> Thread {
        Thread {
            orphaned: false,
            id: ThreadId(id.to_string()),
            file_id: default_file_id(),
            anchor_start,
            anchor_end,
            image_anchor: None,
            snippet: format!("snippet {id}"),
            breadcrumb: "Overview > Goals".to_string(),
            text: format!("initial comment {id}"),
            created_at: timestamp(anchor_start as u32),
            kind: ThreadKind::User,
            line_range: None,
            element_anchor: None,
            audio_id: None,
            audio_path: None,
        }
    }

    #[test]
    fn threads_are_sorted_by_document_order() {
        let mut state = State::default();
        state.add_thread(thread("u-later", 5, 5));
        state.add_thread(thread("u-earlier", 1, 1));
        state.add_thread(thread("u-middle", 3, 4));

        let transcript = build_transcript(&state);

        assert_eq!(
            transcript
                .threads
                .iter()
                .map(|thread| thread.id.0.as_str())
                .collect::<Vec<_>>(),
            vec!["u-earlier", "u-middle", "u-later"]
        );
    }

    #[test]
    fn attaches_replies_takes_and_resolution_to_their_threads() {
        let mut state = State::default();
        let first_id = ThreadId("u-1".to_string());
        let second_id = ThreadId("u-2".to_string());
        state.add_thread(thread("u-1", 2, 2));
        state.add_thread(thread("u-2", 4, 4));

        let reply = Reply {
            id: "r-1".to_string(),
            thread_id: first_id.clone(),
            text: "reply on first".to_string(),
            created_at: timestamp(10),
        };
        let take = Take {
            id: "t-1".to_string(),
            thread_id: second_id.clone(),
            text: "take on second".to_string(),
            created_at: timestamp(11),
        };
        let resolution = Resolution {
            resolved_by: Some("agent".to_string()),
            decision: Some("accepted".to_string()),
            resolved_at: timestamp(12),
        };
        state.add_reply(reply.clone());
        state.add_take(take.clone());
        state.set_resolution(first_id.clone(), resolution.clone());

        let transcript = build_transcript(&state);
        let first = transcript
            .threads
            .iter()
            .find(|thread| thread.id == first_id)
            .expect("first thread in transcript");
        let second = transcript
            .threads
            .iter()
            .find(|thread| thread.id == second_id)
            .expect("second thread in transcript");

        assert_eq!(first.replies, vec![reply]);
        assert!(first.takes.is_empty());
        assert_eq!(first.resolution, Some(resolution));
        assert_eq!(
            serde_json::to_value(&first.resolution).expect("serialize attribution")["resolvedBy"],
            "agent"
        );
        assert_eq!(second.takes, vec![take]);
        assert!(second.replies.is_empty());
        assert!(second.resolution.is_none());
    }

    #[test]
    fn includes_soft_deleted_threads_with_deleted_timestamp() {
        let mut state = State::default();
        let thread_id = ThreadId("u-deleted".to_string());
        state.add_thread(thread("u-deleted", 1, 1));
        state.soft_delete_thread(&thread_id);

        let transcript = build_transcript(&state);

        assert_eq!(transcript.threads.len(), 1);
        assert_eq!(transcript.threads[0].id, thread_id);
        assert!(transcript.threads[0].deleted_at.is_some());
    }

    #[test]
    fn serializes_with_camel_case_keys_and_preserved_iso_timestamps() {
        let mut state = State::default();
        let thread_id = ThreadId("u-1".to_string());
        state.add_thread(thread("u-1", 2, 3));
        state.add_reply(Reply {
            id: "r-1".to_string(),
            thread_id: thread_id.clone(),
            text: "reply".to_string(),
            created_at: timestamp(10),
        });
        state.set_resolution(
            thread_id,
            Resolution {
                resolved_by: None,
                decision: None,
                resolved_at: timestamp(11),
            },
        );

        let value = serde_json::to_value(build_transcript(&state)).expect("serialize transcript");

        assert_eq!(
            value,
            json!({
                "threads": [{
                    "id": "u-1",
                    "fileId": "f-1",
                    "anchorStart": 2,
                    "anchorEnd": 3,
                    "snippet": "snippet u-1",
                    "breadcrumb": "Overview > Goals",
                    "text": "initial comment u-1",
                    "kind": "user",
                    "replies": [{
                        "id": "r-1",
                        "threadId": "u-1",
                        "text": "reply",
                        "createdAt": "2026-04-23T02:30:10Z"
                    }],
                    "takes": [],
                    "resolution": {
                        "decision": null,
                        "resolvedAt": "2026-04-23T02:30:11Z"
                    },
                    "createdAt": "2026-04-23T02:30:02Z",
                    "deletedAt": null
                }]
            })
        );
        assert!(value["threads"][0].get("anchor_start").is_none());
        assert!(value["threads"][0].get("created_at").is_none());
    }

    #[test]
    fn transcript_preserves_agent_thread_kind_and_initial_take() {
        let mut agent_thread = thread("a-1", 2, 2);
        agent_thread.kind = ThreadKind::Agent;
        agent_thread.text = String::new();

        let mut state = State::default();
        state.add_thread(thread("u-1", 1, 1));
        state.add_thread(agent_thread);
        state.add_take(Take {
            id: "t-1".to_string(),
            thread_id: ThreadId("a-1".to_string()),
            text: "I restructured this section".to_string(),
            created_at: timestamp(10),
        });

        let transcript = build_transcript(&state);
        let agent = transcript
            .threads
            .iter()
            .find(|thread| thread.id.0 == "a-1")
            .expect("agent thread in transcript");
        assert_eq!(agent.kind, ThreadKind::Agent);
        assert_eq!(agent.text, "");
        assert_eq!(agent.takes.len(), 1);
        assert_eq!(agent.takes[0].text, "I restructured this section");

        let value = serde_json::to_value(&transcript).expect("serialize transcript");
        assert_eq!(value["threads"][1]["kind"], "agent");
        let round_tripped: Transcript =
            serde_json::from_value(value).expect("deserialize transcript");
        assert_eq!(round_tripped, transcript);
    }

    #[test]
    fn transcript_preserves_image_anchor_and_pin_order() {
        let mut later = thread("u-pin-2", 2, 2);
        later.file_id = FileId("f-2".to_string());
        later.image_anchor = Some(ImageAnchor {
            x_pct: 8000,
            y_pct: 2500,
            x_end_pct: None,
            y_end_pct: None,
        });
        later.breadcrumb = "pin 2 at 80%,25%".to_string();

        let mut earlier = thread("u-pin-1", 1, 1);
        earlier.file_id = FileId("f-2".to_string());
        earlier.image_anchor = Some(ImageAnchor {
            x_pct: 1250,
            y_pct: 5000,
            x_end_pct: Some(7000),
            y_end_pct: Some(9000),
        });
        earlier.breadcrumb = "region 1 from 12.5%,50% to 70%,90%".to_string();

        let mut state = State::default();
        state.add_thread(later);
        state.add_thread(earlier);

        let transcript = build_transcript(&state);
        assert_eq!(transcript.threads[0].id.0, "u-pin-1");
        assert_eq!(
            transcript.threads[0].image_anchor,
            Some(ImageAnchor {
                x_pct: 1250,
                y_pct: 5000,
                x_end_pct: Some(7000),
                y_end_pct: Some(9000),
            })
        );
        let value = serde_json::to_value(&transcript).expect("serialize transcript");
        assert_eq!(
            value["threads"][0]["imageAnchor"],
            json!({ "xPct": 1250, "yPct": 5000, "xEndPct": 7000, "yEndPct": 9000 })
        );
        assert_eq!(
            value["threads"][1]["imageAnchor"],
            json!({ "xPct": 8000, "yPct": 2500 })
        );
        let restored: Transcript = serde_json::from_value(value).expect("deserialize transcript");
        assert_eq!(restored, transcript);
    }

    #[test]
    fn transcript_preserves_line_range_for_code_block_threads() {
        use crate::state::LineRange;

        let mut thread_with_range = thread("u-code", 5, 5);
        thread_with_range.line_range = Some(LineRange { start: 2, end: 4 });

        let mut state = State::default();
        state.add_thread(thread_with_range);

        let transcript = build_transcript(&state);
        assert_eq!(
            transcript.threads[0].line_range,
            Some(LineRange { start: 2, end: 4 })
        );

        let value = serde_json::to_value(&transcript).expect("serialize");
        assert_eq!(value["threads"][0]["lineRange"]["start"], 2);
        assert_eq!(value["threads"][0]["lineRange"]["end"], 4);
    }

    #[test]
    fn transcript_preserves_element_anchor() {
        let mut anchored = thread("u-html", 0, 0);
        anchored.element_anchor = Some(ElementAnchor {
            selector: "#buy".to_string(),
            fallbacks: vec!["body > button".to_string()],
            tag: "button".to_string(),
            text_digest: Some("Buy".to_string()),
            accessible_name: Some("Buy".to_string()),
            route: Some("/pricing".to_string()),
            outer_html: "<button id=\"buy\">Buy</button>".to_string(),
        });
        let mut state = State::default();
        state.add_thread(anchored);

        let value = serde_json::to_value(build_transcript(&state)).expect("serialize transcript");
        assert_eq!(value["threads"][0]["elementAnchor"]["selector"], "#buy");
        assert_eq!(value["threads"][0]["elementAnchor"]["textDigest"], "Buy");
        assert_eq!(
            value["threads"][0]["elementAnchor"]["accessibleName"],
            "Buy"
        );
        assert_eq!(value["threads"][0]["elementAnchor"]["route"], "/pricing");
    }

    #[test]
    fn old_archive_without_verdict_deserializes() {
        let value = json!({
            "threads": [{
                "id": "u-1",
                "fileId": "f-1",
                "anchorStart": 2,
                "anchorEnd": 3,
                "snippet": "snippet u-1",
                "breadcrumb": "Overview > Goals",
                "text": "initial comment u-1",
                "kind": "user",
                "replies": [],
                "takes": [],
                "resolution": null,
                "createdAt": "2026-04-23T02:30:02Z",
                "deletedAt": null
            }]
        });

        let transcript: Transcript =
            serde_json::from_value(value).expect("old transcript should deserialize");

        assert!(transcript.verdict.is_none());
    }

    #[test]
    fn transcript_without_verdict_serializes_without_key() {
        let mut state = State::default();
        state.add_thread(thread("u-1", 1, 1));

        let value = serde_json::to_value(build_transcript(&state)).expect("serialize transcript");

        assert!(value.get("verdict").is_none());
    }

    #[test]
    fn transcript_with_verdict_serializes_camel_case() {
        let transcript = build_transcript(&State::default()).with_verdict(Verdict {
            option_id: "declined".to_string(),
            label: "Decline".to_string(),
            feedback: Some("needs tests".to_string()),
            decided_at: timestamp(20),
        });

        let value = serde_json::to_value(transcript).expect("serialize transcript");

        assert_eq!(
            value["verdict"],
            json!({
                "optionId": "declined",
                "label": "Decline",
                "feedback": "needs tests",
                "decidedAt": "2026-04-23T02:30:20Z"
            })
        );
    }

    #[test]
    fn same_state_builds_the_same_transcript() {
        let mut state = State::default();
        let thread_id = ThreadId("u-1".to_string());
        state.add_thread(thread("u-1", 1, 1));
        state.add_take(Take {
            id: "t-1".to_string(),
            thread_id,
            text: "take".to_string(),
            created_at: timestamp(10),
        });

        let first = build_transcript(&state);
        let second = build_transcript(&state);

        assert_eq!(first, second);
        assert_eq!(
            serde_json::to_value(&first).expect("serialize first"),
            serde_json::to_value(&second).expect("serialize second")
        );
    }
}
