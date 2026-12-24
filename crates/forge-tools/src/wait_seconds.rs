//! Bounded, non-executable elapsed-time observation for read-only turns.
//!
//! A user can request a real wait without granting a general shell, Python,
//! background job, filesystem write, or network capability. Cancellation of
//! the tool future never returns a false successful completion.

use std::time::{Duration, Instant};

use async_trait::async_trait;
use forge_types::SideEffect;
use serde_json::{json, Value};

use crate::{Tool, ToolError};

const MAX_SECONDS: u64 = 3_600;

/// Wait for a fixed number of real seconds, with no external command execution.
pub struct WaitSecondsTool;

fn requested_duration(args: &Value) -> Result<Duration, ToolError> {
    let Some(object) = args.as_object() else {
        return Err(ToolError::BadArgs(
            "expected { seconds: integer }".to_string(),
        ));
    };
    if object.len() != 1 {
        return Err(ToolError::BadArgs(
            "only the seconds argument is accepted".to_string(),
        ));
    }
    let Some(seconds) = object.get("seconds").and_then(Value::as_u64) else {
        return Err(ToolError::BadArgs(
            "seconds must be a positive integer".to_string(),
        ));
    };
    if !(1..=MAX_SECONDS).contains(&seconds) {
        return Err(ToolError::BadArgs(
            "seconds must be in the inclusive range 1..=3600".to_string(),
        ));
    }
    Ok(Duration::from_secs(seconds))
}

#[async_trait]
impl Tool for WaitSecondsTool {
    fn name(&self) -> &str {
        "wait_seconds"
    }

    fn description(&self) -> &str {
        "Wait for a requested number of real seconds (integer 1..=3600) and report          the measured elapsed time. This is a native timer, not a shell, code          interpreter, filesystem operation, network request, or background job.          Available in read-only turns. Use it only when an actual fixed-duration          wait is required for the task; prefer condition-based polling for jobs."
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::ReadOnly
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "seconds": {
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_SECONDS,
                    "description": "Real seconds to wait; only a fixed integer is accepted."
                }
            },
            "required": ["seconds"],
            "additionalProperties": false
        })
    }

    async fn run(&self, args: &Value) -> Result<String, ToolError> {
        let requested = requested_duration(args)?;
        let started = Instant::now();
        tokio::time::sleep(requested).await;
        let elapsed = started.elapsed();
        if elapsed < requested {
            return Err(ToolError::Failed(
                "timer returned before the requested duration".to_string(),
            ));
        }
        Ok(format!(
            "wait_seconds: COMPLETED requested_seconds={} elapsed_ms={}",
            requested.as_secs(),
            elapsed.as_millis()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_or_executable_inputs() {
        let bad = [
            json!({}),
            json!({"seconds": 0}),
            json!({"seconds": -1}),
            json!({"seconds": 3601}),
            json!({"seconds": 1.5}),
            json!({"seconds": "1"}),
            json!({"seconds": true}),
            json!({"seconds": 1, "command": "echo unsafe"}),
            json!({"seconds": 1, "background": true}),
            json!({"seconds": 1, "cwd": "/tmp"}),
            Value::Null,
        ];
        for value in bad {
            assert!(requested_duration(&value).is_err(), "accepted {value}");
        }
        assert_eq!(
            requested_duration(&json!({"seconds": 120})).unwrap(),
            Duration::from_secs(120)
        );
        assert_eq!(WaitSecondsTool.side_effect(), SideEffect::ReadOnly);
    }

    #[tokio::test]
    async fn a_real_wait_reports_measured_completion() {
        let started = Instant::now();
        let result = WaitSecondsTool.run(&json!({"seconds": 1})).await.unwrap();
        assert!(started.elapsed() >= Duration::from_secs(1));
        assert!(result.starts_with("wait_seconds: COMPLETED requested_seconds=1 elapsed_ms="));
        let elapsed_ms: u128 = result.split("elapsed_ms=").nth(1).unwrap().parse().unwrap();
        assert!(elapsed_ms >= 1000, "{result}");
    }
}
