//! A provider whose account limit is smaller than a default request (Groq's free tier: 8,000
//! tokens per minute, 413 for anything over it).

use super::*;
use crate::context_pipeline::{message_tokens, tool_spec_tokens};

const MODEL: &str = "pin::small-quota";
const ORIGINAL: &str = "def area(w, h):\n    return w + h\n";
const FIXED: &str = "def area(w, h):\n    return w * h\n";

struct Seen {
    model: String,
    tokens: usize,
    refused: bool,
    tools: Vec<String>,
    messages: Vec<Message>,
}

/// Refuses every request over `limit` with Groq's wording, and the first `busy` others with its
/// 429. Otherwise plays a model fixing `area.py`, which can only act on what the request shows it.
struct SmallQuota {
    limit: usize,
    busy: std::sync::atomic::AtomicUsize,
    seen: Arc<std::sync::Mutex<Vec<Seen>>>,
}

impl SmallQuota {
    fn error(&self, message: String) -> forge_provider::ProviderError {
        forge_provider::ProviderError::RateLimited {
            message,
            retry_after: Some(std::time::Duration::from_millis(10)),
        }
    }
}

#[async_trait::async_trait]
impl Provider for SmallQuota {
    async fn complete(
        &self,
        model: &str,
        messages: &[Message],
        tools: &[ToolSpec],
        on_event: &mut forge_provider::EventSink<'_>,
    ) -> Result<forge_provider::ModelResponse, forge_provider::ProviderError> {
        use std::sync::atomic::Ordering::SeqCst;
        // The provider's own count: a little over Forge's estimate.
        let tokens = (messages.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(tools))
            * 104
            / 100;
        let limited = model == MODEL;
        let refused = limited && tokens > self.limit;
        self.seen.lock().unwrap().push(Seen {
            model: model.into(),
            tokens,
            refused,
            tools: tools.iter().map(|t| t.name.clone()).collect(),
            messages: messages.to_vec(),
        });
        let limit = self.limit;
        if refused {
            return Err(self.error(format!(
                "Request too large for model `{model}` in organization `org_x` service tier \
                 `on_demand` on tokens per minute (TPM): Limit {limit}, Requested {tokens}, please \
                 reduce your message size and try again."
            )));
        }
        if limited && self.busy.load(SeqCst) > 0 {
            self.busy.fetch_sub(1, SeqCst);
            return Err(self.error(format!(
                "Rate limit reached for model `{model}` in organization `org_x` service tier \
                 `on_demand` on tokens per minute (TPM): Limit {limit}, Used {limit}, Requested \
                 {tokens}. Please try again in 0.01s."
            )));
        }
        let results: Vec<&str> = messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .map(|m| m.content.as_str())
            .collect();
        let call = match results.as_slice() {
            [] => Some(("read_file", serde_json::json!({"path": "area.py"}))),
            [read] if read.contains("return w + h") => Some((
                "write_file",
                serde_json::json!({"path": "area.py", "content": FIXED}),
            )),
            _ => None,
        };
        let content = if call.is_some() {
            ""
        } else {
            "Fixed the area."
        };
        if !content.is_empty() {
            on_event(StreamEvent::Text(content.into()));
        }
        Ok(forge_provider::ModelResponse {
            reasoning: String::new(),
            reasoning_items: Vec::new(),
            content: content.into(),
            tool_calls: call
                .into_iter()
                .map(|(name, args)| forge_types::ToolCall {
                    id: format!("call_{}", results.len()),
                    name: name.into(),
                    args,
                })
                .collect(),
            usage: forge_types::Usage::default(),
            quotas: Vec::new(),
        })
    }
}

struct Run {
    dir: tempfile::TempDir,
    session: Session,
    seen: Arc<std::sync::Mutex<Vec<Seen>>>,
    events: Arc<std::sync::Mutex<Vec<PresenterEvent>>>,
}

impl Run {
    fn new(limit: usize, busy: usize, instructions: &str, fallbacks: Vec<String>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("area.py"), ORIGINAL).unwrap();
        if !instructions.is_empty() {
            std::fs::write(dir.path().join("AGENTS.md"), instructions).unwrap();
        }
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let capture = CapturePresenter::default();
        let events = capture.events.clone();
        let mut session = Session::start(
            Arc::new(Store::open_in_memory().unwrap()),
            Arc::new(SmallQuota {
                limit,
                busy: busy.into(),
                seen: seen.clone(),
            }),
            Arc::new(PinnedRouter {
                model: MODEL.into(),
                fallbacks,
            }),
            ToolRegistry::with_core_tools_in(dir.path()),
            Box::new(capture),
            Config::default(),
            dir.path().to_str().unwrap(),
        )
        .unwrap();
        session.set_mode(PermissionMode::Bypass);
        Self {
            dir,
            session,
            seen,
            events,
        }
    }

    async fn fix(&mut self) -> Result<String, CoreError> {
        let prompt = "Fix the bug in area.py";
        self.session.run_turn(prompt).await.map(|a| a.to_string())
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("area.py")).unwrap()
    }

    fn warnings(&self) -> Vec<String> {
        let events = self.events.lock().unwrap();
        events
            .iter()
            .filter_map(|e| match e {
                PresenterEvent::Warning(w) => Some(w.clone()),
                _ => None,
            })
            .collect()
    }
}

fn large_instructions() -> String {
    (0..1_500)
        .map(|i| format!("- Rule {i}: keep function {i} small and tested.\n"))
        .collect()
}

/// The number this feature exists for: what Forge sends in an empty project, before a limit.
#[test]
fn a_default_request_in_an_empty_project_is_most_of_an_8000_token_limit() {
    let run = Run::new(8_000, 0, "", vec![]);
    let specs = run.session.tool_specs();
    let sent = run
        .session
        .transcript_with_preamble_and_tools(MODEL, &specs);
    let total = sent.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(&specs);
    println!("default request: {total} tokens");
    assert!((5_500..7_500).contains(&total), "{total}");
}

#[tokio::test]
async fn a_read_then_edit_turn_finishes_under_the_limit_with_large_instructions() {
    let mut run = Run::new(8_000, 0, &large_instructions(), vec![]);
    let answer = run.fix().await;
    let warnings = run.warnings();
    assert_eq!(answer.expect("the turn finishes"), "Fixed the area.");
    assert_eq!(run.file(), FIXED, "{warnings:?}");

    let seen = run.seen.lock().unwrap();
    let sizes: Vec<(usize, bool)> = seen.iter().map(|s| (s.tokens, s.refused)).collect();
    println!("requests (tokens, refused): {sizes:?}");
    assert!(seen[0].refused, "the first request is the default one");
    assert!(
        seen[1..].iter().all(|s| !s.refused),
        "one refusal is enough to learn the limit: {sizes:?}"
    );
    let fitted = &seen[1];
    for name in crate::request_limit::LIMIT_DEFERRED {
        assert!(seen[0].tools.iter().any(|t| t == name), "{name}");
        assert!(!fitted.tools.iter().any(|t| t == name), "{name}");
    }
    let pinned = fitted
        .messages
        .iter()
        .find(|m| m.content.contains("## Project instructions"))
        .unwrap();
    assert!(pinned.content.contains("Rule 0:"), "{}", pinned.content);
    assert!(
        pinned.content.contains("tokens of AGENTS.md are shown"),
        "the cut is visible to the model: {}",
        pinned.content
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("at most 8000 tokens per minute")),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("project instructions cut")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn a_limit_nothing_fits_stops_after_one_request_and_names_it() {
    let mut run = Run::new(2_000, 0, "", vec![]);
    let started = std::time::Instant::now();
    let error = run.fix().await.unwrap_err().to_string();
    assert!(error.contains("at most 2000 tokens per minute"), "{error}");
    assert!(error.contains("request too large"), "{error}");
    assert_eq!(run.seen.lock().unwrap().len(), 1, "nothing was retried");
    assert!(started.elapsed() < std::time::Duration::from_secs(4));

    run.fix().await.unwrap_err();
    assert_eq!(
        run.seen.lock().unwrap().len(),
        1,
        "the limit is remembered: the next turn does not send the request at all"
    );
}

#[tokio::test]
async fn a_limit_nothing_fits_moves_a_pinned_set_to_its_next_model() {
    let mut run = Run::new(2_000, 0, "", vec!["pin::big".into()]);
    assert_eq!(run.fix().await.unwrap(), "Fixed the area.");
    let seen = run.seen.lock().unwrap();
    // Requests with tools are the turn's own; the session's title and recap calls carry none.
    let own = |s: &&Seen| s.model == MODEL && !s.tools.is_empty();
    let limited = seen.iter().filter(own).count();
    assert_eq!(limited, 1);
    let specs = run.session.tool_specs();
    let big = seen.iter().find(|s| s.model == "pin::big").unwrap();
    assert_eq!(
        big.tools,
        specs.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        "another model's limit does not change what this one is sent"
    );
}

#[tokio::test]
async fn a_throttle_inside_the_limit_waits_without_compacting() {
    let mut run = Run::new(8_000, 3, "", vec![]);
    assert_eq!(run.fix().await.unwrap(), "Fixed the area.");
    assert_eq!(run.file(), FIXED);
    let warnings = run.warnings();
    let waits = warnings
        .iter()
        .filter(|w| w.contains("retrying pinned model in"));
    assert_eq!(waits.count(), 3, "{warnings:?}");
    assert!(
        !warnings.iter().any(|w| w.contains("compacted")),
        "{warnings:?}"
    );
    assert!(run.seen.lock().unwrap().iter().all(|s| !s.refused));
}

#[tokio::test]
async fn a_long_file_is_shortened_instead_of_dropped() {
    let mut run = Run::new(8_000, 0, &large_instructions(), vec![]);
    let long = format!(
        "{ORIGINAL}{}",
        "# padding line for a long file\n".repeat(1_200)
    );
    std::fs::write(run.dir.path().join("area.py"), long).unwrap();
    assert_eq!(run.fix().await.unwrap(), "Fixed the area.");
    assert_eq!(run.file(), FIXED);
    let seen = run.seen.lock().unwrap();
    assert_eq!(seen.iter().filter(|s| s.refused).count(), 1);
}

#[tokio::test]
async fn a_deferred_tool_stays_reachable_through_tool_search() {
    let mut run = Run::new(8_000, 0, &large_instructions(), vec![]);
    run.fix().await.unwrap();
    let call = forge_types::ToolCall {
        id: "s".into(),
        name: crate::deferred_tools::TOOL_SEARCH.into(),
        args: serde_json::json!({"query": "spawn_agents"}),
    };
    let msg = run
        .session
        .store
        .add_message(&run.session.id, 99, Role::Assistant, "", None);
    let found = run.session.invoke_tool(&msg.unwrap(), &call).await.unwrap();
    assert!(found.contains("spawn_agents"), "{found}");
    assert!(found.contains("schema"), "{found}");
}

#[test]
fn a_model_without_a_limit_is_sent_exactly_what_it_was() {
    let mut run = Run::new(8_000, 0, &large_instructions(), vec![]);
    let session = &mut run.session;
    let specs = session.tool_specs();
    let before = session.transcript_with_preamble_and_tools("pin::other", &specs);
    let error = forge_provider::ProviderError::RateLimited {
        message: "Request too large on tokens per minute (TPM): Limit 8000, Requested 30000".into(),
        retry_after: None,
    };
    assert!(session.learn_request_limit(MODEL, &error, &before, &specs));
    assert!(session.specs_within_limit(MODEL, &specs).len() < specs.len());

    let fitted = session.specs_within_limit("pin::other", &specs);
    assert!(matches!(fitted, std::borrow::Cow::Borrowed(_)));
    let after = session.transcript_with_preamble_and_tools("pin::other", &specs);
    assert_eq!(
        serde_json::to_value(&before).unwrap(),
        serde_json::to_value(&after).unwrap()
    );
    assert!(session
        .over_request_limit("pin::other", &after, &specs)
        .is_none());
    assert!(session
        .limited_output_cap("pin::other", &after, &specs)
        .is_none());
}

#[test]
fn a_configured_reply_cap_is_lowered_to_what_the_limit_leaves() {
    let mut run = Run::new(8_000, 0, "", vec![]);
    run.session.config.mesh.max_output_tokens = 12_000;
    let specs = run.session.tool_specs();
    let sent = run
        .session
        .transcript_with_preamble_and_tools(MODEL, &specs);
    let input = sent.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(&specs);
    assert_eq!(run.session.limited_output_cap(MODEL, &sent, &specs), None);
    // A provider that counts the cap reports input and cap together.
    let error = forge_provider::ProviderError::RateLimited {
        message: format!(
            "Request too large on tokens per minute (TPM): Limit 8000, Requested {}",
            input + 12_000
        ),
        retry_after: None,
    };
    assert!(run
        .session
        .learn_request_limit(MODEL, &error, &sent, &specs));
    let budget = run.session.request_budget(MODEL).unwrap();
    assert!((7_500..8_000).contains(&budget), "{budget}");
    let specs = run.session.specs_within_limit(MODEL, &specs).into_owned();
    let sent = run
        .session
        .transcript_with_preamble_and_tools(MODEL, &specs);
    let input = sent.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(&specs);
    let cap = run
        .session
        .limited_output_cap(MODEL, &sent, &specs)
        .unwrap();
    assert!(input + cap as usize <= 8_000, "{input} + {cap}");
}
