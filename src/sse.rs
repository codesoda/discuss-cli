use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BroadcastEvent {
    pub kind: String,
    pub payload: Value,
}

#[derive(Clone, Debug)]
pub struct EventBus {
    tx: broadcast::Sender<BroadcastEvent>,
    page_tx: broadcast::Sender<BroadcastEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        let (page_tx, _) = broadcast::channel(capacity);

        Self { tx, page_tx }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<BroadcastEvent> {
        self.tx.subscribe()
    }

    pub fn subscribe_page(&self) -> broadcast::Receiver<BroadcastEvent> {
        self.page_tx.subscribe()
    }

    pub fn publish(&self, event: BroadcastEvent) {
        let _ = self.page_tx.send(event.clone());
        let _ = self.tx.send(event);
    }

    /// Only the page stream receives the revision; agent payloads stay unchanged.
    pub fn publish_review(&self, event: BroadcastEvent, revision: u64) {
        let mut page_event = event.clone();
        if let Some(payload) = page_event.payload.as_object_mut() {
            payload.insert("reviewRevision".to_string(), revision.into());
        }
        let _ = self.page_tx.send(page_event);
        let _ = self.tx.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    fn event(kind: &str) -> BroadcastEvent {
        BroadcastEvent {
            kind: kind.to_string(),
            payload: json!({
                "threadId": "u-1"
            }),
        }
    }

    #[tokio::test]
    async fn review_publication_revises_only_page_payload() {
        let bus = EventBus::new(2);
        let mut page = bus.subscribe_page();
        let mut agent = bus.subscribe();
        let original = event("thread.created");
        bus.publish_review(original.clone(), 7);
        assert_eq!(agent.recv().await.expect("agent event"), original);
        let page_event = page.recv().await.expect("page event");
        assert_eq!(page_event.kind, original.kind);
        assert_eq!(page_event.payload["threadId"], "u-1");
        assert_eq!(page_event.payload["reviewRevision"], 7);
        bus.publish(event("source.updated"));
        assert!(
            page.recv()
                .await
                .expect("other event")
                .payload
                .get("reviewRevision")
                .is_none()
        );
    }

    #[tokio::test]
    async fn publish_and_subscribe_delivers_event() {
        let bus = EventBus::new(16);
        let mut rx = bus.subscribe();
        let event = event("thread.created");

        bus.publish(event.clone());

        assert_eq!(rx.recv().await.expect("receive event"), event);
    }

    #[tokio::test]
    async fn two_subscribers_each_receive_a_copy() {
        let bus = EventBus::new(16);
        let mut first = bus.subscribe();
        let mut second = bus.subscribe();
        let event = event("take.added");

        bus.publish(event.clone());

        assert_eq!(first.recv().await.expect("receive first event"), event);
        assert_eq!(second.recv().await.expect("receive second event"), event);
    }

    #[tokio::test]
    async fn dropping_a_subscriber_does_not_panic_publish() {
        let bus = EventBus::new(16);
        let rx = bus.subscribe();

        drop(rx);

        bus.publish(event("reply.added"));
    }
}
