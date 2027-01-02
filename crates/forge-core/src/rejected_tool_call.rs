//! A provider that validates tool calls itself discarded the reply: the model named a tool the
//! request did not offer.
//!
//! gpt-oss on Groq does this after a tool result, inventing `send_message` or `send_output` to
//! deliver its answer. Resending the same transcript tends to produce the same call, so the retry
//! carries a correction. It lives only in the resent request, never in the stored transcript.

use super::*;

/// Corrections one request may spend. A model that still calls missing tools after this is not
/// going to stop.
pub(crate) const MAX_CORRECTIONS: u32 = 3;

/// What one request has been told about its rejected tool calls.
#[derive(Default)]
pub(crate) struct Corrections {
    spent: u32,
    /// The tool name in the latest rejected call, empty when the provider did not report one.
    rejected: Option<String>,
}

impl Corrections {
    /// Whether `error` is a rejected tool call that is still worth correcting. Records it for
    /// [`note`](Self::note) and tells the user about the retry.
    pub(crate) fn accept(
        &mut self,
        session: &mut Session,
        model: &str,
        error: &forge_provider::ProviderError,
    ) -> bool {
        let Some(name) = error.rejected_tool_call_name() else {
            return false;
        };
        if self.spent >= MAX_CORRECTIONS {
            return false;
        }
        self.spent += 1;
        self.rejected = Some(name.to_string());
        let what = if name.is_empty() {
            "made an invalid tool call".to_string()
        } else {
            format!("made an invalid call to `{name}`")
        };
        session.presenter.emit(PresenterEvent::Warning(format!(
            "{model}: {what}, correcting it and retrying ({}/{MAX_CORRECTIONS})",
            self.spent
        )));
        true
    }

    /// The note appended to the resent request; nothing before the first rejection.
    pub(crate) fn note(&self) -> Option<Message> {
        let name = self.rejected.as_deref()?;
        let what = if name.is_empty() {
            "it contained an invalid tool call".to_string()
        } else {
            format!("its call to `{name}` was invalid")
        };
        Some(Message::user(format!(
            "[harness] Your previous reply was discarded because {what}. Only the tools listed in \
             this request exist. To answer, write the answer as plain text; there is no tool for \
             sending it."
        )))
    }
}
