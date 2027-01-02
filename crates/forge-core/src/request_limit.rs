//! Requests sized to a tokens-per-minute limit the provider named in its own rejection.
//!
//! An account limit can be far below the model's window: Groq's free tier takes 8,000 tokens per
//! minute and answers a larger request with 413, whatever was sent before it. Shrinking the window
//! by a percentage never gets there (131K, 72K, 40K, 22K), and the fixed part of a request, which
//! no transcript trim touches, can be over the limit by itself. So the limit is read from the error
//! (`ProviderError::token_limit`), kept per model for the session, and every later request to that
//! model is built to fit it: [`LIMIT_DEFERRED`] tools move behind `tool_search`, project
//! instructions are cut with a note saying so, the reply reserve is scaled down and long tool
//! results are shortened. When the rest still does not fit, the turn ends with the limit in the
//! message and nothing is sent. A model with no such error is not affected by anything here.

use std::borrow::Cow;
use std::collections::HashMap;

use forge_provider::{ProviderError, ToolSpec};
use forge_types::{Message, PresenterEvent, Role};

use crate::context_pipeline::{elide_tool_result, message_tokens, tool_spec_tokens};
use crate::Session;

/// Large schemas a small request can do without: still callable, through `tool_call`.
pub(crate) const LIMIT_DEFERRED: &[&str] = &[
    crate::subagent::SPAWN_AGENTS_TOOL,
    crate::codemode::RUN_CODE_TOOL,
    crate::worktree_ops::WORKTREE_TOOL,
];

/// Smallest share of the remaining room one tool result may be shortened to.
const MIN_RESULT_TOKENS: usize = 128;

#[derive(Default)]
pub(crate) struct RequestLimits(HashMap<String, Learned>);

struct Learned {
    /// The provider's number, for what the person and the model are told.
    limit: u32,
    /// The same limit in Forge's own token count, which can differ from the provider's.
    budget: usize,
    /// The fixed part was too large for the limit, so the smaller request shape is in use. Stays
    /// on: switching back and forth would rewrite the cached prompt prefix.
    slim: bool,
    instruction_tokens: Option<usize>,
}

/// `limit` in Forge's count, from one request both sides counted. 3% is left for the difference
/// between that request and the next. `output_cap` is the reply cap that request carried: a
/// provider that counts it toward the limit reports it inside `requested`.
fn budget_in_our_tokens(named: forge_provider::TokenLimit, sent: usize, output_cap: u32) -> usize {
    let (requested, cap) = (named.requested as usize, output_cap as usize);
    let input = if cap > 0 && requested >= sent + cap / 2 {
        requested.saturating_sub(cap).max(1)
    } else {
        requested
    };
    let ours_per_theirs = (sent as f64 / input as f64).clamp(0.25, 1.25);
    (f64::from(named.limit) * ours_per_theirs * 0.97) as usize
}

fn request_tokens(sent: &[Message], specs: &[ToolSpec]) -> usize {
    sent.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(specs)
}

impl Session {
    /// The budget for a whole request to `model`, when its provider named a limit this session.
    pub(crate) fn request_budget(&self, model: &str) -> Option<usize> {
        self.request_limits.0.get(model).map(|l| l.budget)
    }

    /// Reply room kept free when a request to `model` is fitted. Never sent to the provider.
    pub(crate) fn reply_reserve(&self, model: &str) -> u32 {
        let planned = crate::output_planning_reserve_tokens(self.config.mesh.max_output_tokens);
        match self.request_budget(model) {
            Some(budget) => {
                planned.min((budget as u32 / 8).max(crate::MIN_OUTPUT_PLANNING_RESERVE))
            }
            None => planned,
        }
    }

    /// The reply cap to send with a request of this size: a configured cap is lowered to what the
    /// limit leaves, since a provider may count it up front. With none configured none is sent.
    pub(crate) fn limited_output_cap(
        &self,
        model: &str,
        sent: &[Message],
        specs: &[ToolSpec],
    ) -> Option<u32> {
        let configured = self.config.mesh.effective_max_output_tokens();
        let budget = self.request_budget(model).filter(|_| configured > 0)?;
        let left = budget.saturating_sub(request_tokens(sent, specs)).max(256);
        Some(configured.min(u32::try_from(left).unwrap_or(u32::MAX)))
    }

    /// Learn from a rejection that names the account's limit. True when the request was over the
    /// limit by itself: waiting cannot admit it, a smaller one can be sent straight away. A
    /// rejection inside the limit only teaches it, and the caller waits for the window as usual.
    pub(crate) fn learn_request_limit(
        &mut self,
        model: &str,
        error: &ProviderError,
        sent: &[Message],
        specs: &[ToolSpec],
    ) -> bool {
        let Some(named) = error.token_limit() else {
            return false;
        };
        if forge_provider::is_cli_bridge(model) {
            return false;
        }
        let known = self.request_limits.0.contains_key(model);
        // A limit the model's own window already keeps every request under changes nothing.
        let moot = named.limit >= self.base_context_window(model);
        if !named.is_exceeded() && (known || moot) {
            return false;
        }
        let ours = request_tokens(sent, specs);
        let output_cap = self
            .limited_output_cap(model, sent, specs)
            .unwrap_or_else(|| self.config.mesh.effective_max_output_tokens());
        let learned = self
            .request_limits
            .0
            .entry(model.to_string())
            .or_insert(Learned {
                limit: named.limit,
                budget: usize::MAX,
                slim: false,
                instruction_tokens: None,
            });
        learned.limit = named.limit;
        learned.budget = learned
            .budget
            .min(budget_in_our_tokens(named, ours, output_cap));
        // What was cut to fit the old budget is measured again against the new one.
        learned.slim = false;
        self.gauge_model = Some(model.to_string());
        if named.is_exceeded() {
            self.presenter.emit(PresenterEvent::Warning(format!(
                "{model}: the provider takes at most {} tokens per minute and this request was {}; \
                 sending smaller requests to this model for the rest of the session",
                named.limit, named.requested
            )));
        }
        named.is_exceeded()
    }

    /// The tools to advertise to `model` on this request: `specs` unchanged unless a learned limit
    /// makes them too expensive. Also settles how much of the project instructions is sent, so it
    /// runs before the transcript is built.
    pub(crate) fn specs_within_limit<'a>(
        &mut self,
        model: &str,
        specs: &'a [ToolSpec],
    ) -> Cow<'a, [ToolSpec]> {
        let Some(learned) = self.request_limits.0.get(model) else {
            return Cow::Borrowed(specs);
        };
        let (limit, budget, slim) = (learned.limit, learned.budget, learned.slim);
        if slim {
            return Cow::Owned(self.limit_deferred_specs(specs));
        }
        let fixed = |session: &Self, specs: &[ToolSpec]| {
            let head = session.request_head(model, specs);
            head.iter().map(message_tokens).sum::<usize>() + tool_spec_tokens(specs)
        };
        // History can be trimmed; the fixed part is re-sent every time. Past half the limit it
        // leaves too little room to work in.
        if fixed(self, specs) <= budget / 2 {
            return Cow::Borrowed(specs);
        }
        let slimmed = self.limit_deferred_specs(specs);
        let whole = self.instruction_tokens(model);
        self.set_instruction_cap(model, Some(0));
        let room = budget
            .saturating_sub(self.reply_reserve(model) as usize)
            .saturating_sub(fixed(self, &slimmed));
        let cap = room / 4;
        self.set_instruction_cap(model, (whole > cap).then_some(cap));
        if let Some(learned) = self.request_limits.0.get_mut(model) {
            learned.slim = true;
        }

        let mut cuts = Vec::new();
        let moved: Vec<&str> = LIMIT_DEFERRED
            .iter()
            .copied()
            .filter(|name| specs.iter().any(|s| s.name == *name))
            .collect();
        if !moved.is_empty() {
            cuts.push(format!("{} moved behind tool_search", moved.join(", ")));
        }
        if whole > cap {
            cuts.push(format!(
                "project instructions cut from ~{whole} to ~{cap} tokens"
            ));
        }
        if !cuts.is_empty() {
            self.presenter.emit(PresenterEvent::Warning(format!(
                "{model}: to fit the provider's limit of {limit} tokens per minute: {}",
                cuts.join("; ")
            )));
        }
        Cow::Owned(slimmed)
    }

    fn set_instruction_cap(&mut self, model: &str, cap: Option<usize>) {
        if let Some(learned) = self.request_limits.0.get_mut(model) {
            learned.instruction_tokens = cap;
        }
    }

    /// How many tokens of project instructions a request to `model` carries and the limit that
    /// says so; `None` sends them whole.
    pub(crate) fn instruction_cap(&self, model: &str) -> Option<(usize, u32)> {
        let learned = self.request_limits.0.get(model)?;
        Some((learned.instruction_tokens?, learned.limit))
    }

    fn instruction_tokens(&self, model: &str) -> usize {
        let files = self
            .instructions
            .files
            .iter()
            .filter(|f| !(f.claude_loads && model.starts_with("claude-cli::")));
        crate::instructions::render(files, self.workspace.root())
            .map_or(0, |body| crate::tokens::count_text(&body))
    }

    /// Whether a tool is currently behind `tool_search` only because of a learned limit.
    pub(crate) fn deferred_by_limit(&self, name: &str) -> bool {
        LIMIT_DEFERRED.contains(&name) && self.request_limits.0.values().any(|l| l.slim)
    }

    /// The transcript with tool results shortened so the newest round fits beside the task in
    /// `room` tokens. The window trim drops a round that does not fit, and a model that never sees
    /// the file it just read asks for it again until the turn runs out.
    pub(crate) fn transcript_within_limit(&self, model: &str, room: usize) -> Cow<'_, [Message]> {
        if self.request_budget(model).is_none() {
            return Cow::Borrowed(&self.transcript);
        }
        let task: usize = self.task_tokens();
        let newest = self
            .transcript
            .iter()
            .rev()
            .take_while(|m| !matches!(m.role, Role::User | Role::Assistant))
            .filter(|m| m.role == Role::Tool)
            .count()
            .max(1);
        let each = (room.saturating_sub(task) * 6 / 10 / newest).max(MIN_RESULT_TOKENS);
        Cow::Owned(
            self.transcript
                .iter()
                .map(|m| match m.role {
                    Role::Tool => elide_tool_result(m, each),
                    _ => m.clone(),
                })
                .collect(),
        )
    }

    /// The person's messages in the current turn. They are the task, so they are never shortened
    /// to fit a limit.
    fn task_tokens(&self) -> usize {
        crate::context_floor::turn_protected(&self.transcript)
            .into_iter()
            .map(|i| message_tokens(&self.transcript[i]))
            .sum()
    }

    /// The error that ends the attempt when the smallest request Forge can build for `model` is
    /// still over its learned limit. Sending it would only be rejected again.
    pub(crate) fn over_request_limit(
        &self,
        model: &str,
        sent: &[Message],
        specs: &[ToolSpec],
    ) -> Option<ProviderError> {
        let learned = self.request_limits.0.get(model)?;
        let standing: Vec<Message> = sent
            .iter()
            .filter(|m| m.role == Role::System)
            .cloned()
            .collect();
        let need =
            request_tokens(sent, specs).max(request_tokens(&standing, specs) + self.task_tokens());
        if need <= learned.budget {
            return None;
        }
        let theirs = need as f64 * f64::from(learned.limit) / learned.budget.max(1) as f64;
        Some(ProviderError::Request(format!(
            "request too large for {model}: its provider takes at most {} tokens per minute, and \
             the smallest request Forge can send for this turn is about {} tokens. Retrying cannot \
             help; use a plan with a higher limit or another model",
            learned.limit,
            theirs.ceil() as u64
        )))
    }
}
