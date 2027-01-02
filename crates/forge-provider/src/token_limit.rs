//! The tokens-per-minute limit a provider names when it rejects a request.
//!
//! Groq's free tier answers 413 `Request too large for model ... on tokens per minute (TPM): Limit
//! 8000, Requested 8598` for a request no wait can admit, and 429 `Rate limit reached ... Limit
//! 8000, Used 6379, Requested 7046` for one the next window can. OpenAI words both the same way
//! (`tokens per min (TPM): Limit 30000, Requested 35000`). The numbers are the only place the
//! account's real limit appears, so they are read from the text.

use crate::ProviderError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenLimit {
    /// Tokens the account may send to the model per minute.
    pub limit: u32,
    /// The provider's own count for the rejected request.
    pub requested: u32,
}

impl TokenLimit {
    /// Read both numbers from a provider's message. `None` unless it names a per-minute limit on
    /// tokens with both of them: daily and output-only limits say nothing about request size.
    pub fn parse(message: &str) -> Option<Self> {
        let m = message.to_lowercase();
        let per_minute = m.contains("tokens per min") || m.contains("(tpm)");
        if !per_minute || m.contains("output tokens per min") || m.contains("(otpm)") {
            return None;
        }
        let limit = number_after(&m, "limit")?;
        let requested = number_after(&m, "requested")?;
        (limit > 0 && requested > 0).then_some(Self { limit, requested })
    }

    /// Whether the request is over the limit on its own, so waiting cannot admit it.
    pub fn is_exceeded(&self) -> bool {
        self.requested > self.limit
    }
}

/// The number right after the first `word` that has one (`limit 8000`, `limit: 30,000`).
fn number_after(text: &str, word: &str) -> Option<u32> {
    text.match_indices(word).find_map(|(at, _)| {
        let rest = text[at + word.len()..].trim_start_matches([' ', ':', '=']);
        let digits: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == ',')
            .filter(char::is_ascii_digit)
            .collect();
        digits.parse().ok()
    })
}

impl ProviderError {
    /// The tokens-per-minute limit this error names, if it does.
    pub fn token_limit(&self) -> Option<TokenLimit> {
        match self {
            Self::RateLimited { message, .. } | Self::Request(message) => {
                TokenLimit::parse(message)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groq_and_openai_wordings_name_both_numbers() {
        for (text, limit, requested, exceeded) in [
            (
                "Request too large for model `openai/gpt-oss-20b` in organization `org_x` service \
                 tier `on_demand` on tokens per minute (TPM): Limit 8000, Requested 8598, please \
                 reduce your message size and try again.",
                8_000,
                8_598,
                true,
            ),
            (
                "Rate limit reached for model `openai/gpt-oss-20b` in organization `org_x` service \
                 tier `on_demand` on tokens per minute (TPM): Limit 8000, Used 6379, Requested \
                 7046. Please try again in 40.6875s.",
                8_000,
                7_046,
                false,
            ),
            (
                "Request too large for gpt-4.1 in organization org-x on tokens per min (TPM): \
                 Limit 30,000, Requested 35,120. The input or output tokens must be reduced.",
                30_000,
                35_120,
                true,
            ),
        ] {
            let parsed = TokenLimit::parse(text).unwrap();
            assert_eq!(parsed, TokenLimit { limit, requested }, "{text}");
            assert_eq!(parsed.is_exceeded(), exceeded, "{text}");
        }
    }

    #[test]
    fn other_limits_teach_nothing_about_request_size() {
        for text in [
            "Rate limit reached on tokens per day (TPD): Limit 200000, Used 199000, Requested 7046",
            "Rate limit reached on requests per minute (RPM): Limit 30, Used 30, Requested 1",
            "Rate limit reached on output tokens per minute (OTPM): Limit 1000, Requested 4096",
            "Request too large for model on tokens per minute (TPM)",
            "Too many tokens, please wait before trying again.",
        ] {
            assert_eq!(TokenLimit::parse(text), None, "{text}");
        }
    }
}
