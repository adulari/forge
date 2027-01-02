//! The model called a tool that was not offered and the provider threw the reply away. The same
//! model is asked again with a correction; it is not an outage and never benches the model.

use super::*;

/// Rejects the first `bad` requests the way groq does, then answers.
struct InventsATool {
    bad: usize,
    requests: Mutex<Vec<Vec<Message>>>,
}

#[async_trait::async_trait]
impl Provider for InventsATool {
    async fn complete(
        &self,
        _model: &str,
        messages: &[Message],
        _tools: &[ToolSpec],
        _on_event: &mut forge_provider::EventSink<'_>,
    ) -> Result<forge_provider::ModelResponse, forge_provider::ProviderError> {
        let mut requests = self.requests.lock().unwrap();
        requests.push(messages.to_vec());
        if requests.len() <= self.bad {
            return Err(forge_provider::ProviderError::Unavailable(
                "invalid tool call `send_message`".into(),
            ));
        }
        Ok(forge_provider::ModelResponse {
            reasoning: String::new(),
            reasoning_items: Vec::new(),
            content: "TOOL_OK".into(),
            tool_calls: Vec::new(),
            usage: forge_types::Usage::default(),
            quotas: Vec::new(),
        })
    }
}

fn setup(bad: usize) -> (Arc<InventsATool>, Arc<Store>, Session) {
    let provider = Arc::new(InventsATool {
        bad,
        requests: Mutex::default(),
    });
    let router = Arc::new(PinnedRouter {
        model: "groq-like::oss".into(),
        fallbacks: vec![],
    });
    let (store, session) = fixed_session(provider.clone(), router);
    (provider, store, session)
}

fn is_correction(content: &str) -> bool {
    content.contains("`send_message` was invalid")
}

#[tokio::test(start_paused = true)]
async fn the_model_is_corrected_and_asked_again() {
    let (provider, store, mut session) = setup(2);
    let out = session.run_turn("read it").await.unwrap();
    assert_eq!(out.text, "TOOL_OK");

    let requests = provider.requests.lock().unwrap();
    let per_request: Vec<_> = requests
        .iter()
        .map(|r| r.iter().filter(|m| is_correction(&m.content)).count())
        .collect();
    // Requests past the third are the session's own side calls, such as the recap.
    assert_eq!(
        per_request[..3],
        [0, 1, 1],
        "one note per resend, never stacked"
    );
    assert_eq!(per_request.iter().sum::<usize>(), 2);
    let stored = store.load_messages(&session.id).unwrap();
    assert!(!stored.iter().any(|m| is_correction(&m.content)));
    assert!(store.current_benched().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_pinned_model_that_never_stops_fails_with_the_real_reason() {
    let (provider, store, mut session) = setup(usize::MAX);
    let error = session.run_turn("read it").await.unwrap_err().to_string();
    assert!(
        error.contains("invalid tool call `send_message`"),
        "{error}"
    );
    assert!(!error.contains("isn't available"), "{error}");
    assert_eq!(
        provider.requests.lock().unwrap().len(),
        1 + crate::rejected_tool_call::MAX_CORRECTIONS as usize
    );
    assert!(store.current_benched().unwrap().is_empty());
}
