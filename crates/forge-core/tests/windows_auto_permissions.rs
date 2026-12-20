//! Cross-platform integration test of the production permission broker.
//! A separate integration target avoids unrelated Unix-only lib-test fixtures.
use forge_core::permission::{decide_in_auto, AutoVerdict};
use forge_types::{PermissionDecision, PermissionMode, SideEffect};
use serde_json::json;

#[test]
fn windows_auto_permission_chains() {
    let workspace = tempfile::tempdir().expect("isolated workspace");
    let decide = |command: &str| {
        decide_in_auto(
            PermissionMode::Auto,
            SideEffect::Shell,
            "shell",
            &json!({ "command": command }),
            &[],
            Some(workspace.path()),
        )
    };

    for command in [
        "ver",
        "VER",
        "type probe.txt && ver",
        "echo ACP_LIVE_OK>>probe.txt && type probe.txt && ver",
    ] {
        let expected = if cfg!(windows) {
            (PermissionDecision::Allow, Some(AutoVerdict::Safe))
        } else {
            (PermissionDecision::Ask, Some(AutoVerdict::Unknown))
        };
        assert_eq!(decide(command), expected, "{command}");
    }
    for command in ["./ver", "ver --unexpected", "ver && ./unrecognised-script"] {
        assert_eq!(
            decide(command),
            (PermissionDecision::Ask, Some(AutoVerdict::Unknown)),
            "{command}"
        );
    }
    // The broker intentionally allows scratch writes anywhere under the OS temp
    // directory, so a sibling of this tempfile is NOT an outside-write test.
    // These hypothetical destinations are outside both the workspace and scratch;
    // the broker only classifies the strings and never executes them.
    let outside = if cfg!(windows) {
        r"ver > C:\forge-auto-permission-outside-probe.txt"
    } else {
        "ver > /forge-auto-permission-outside-probe.txt"
    };
    for command in ["ver && rm -rf target", outside] {
        let (decision, verdict) = decide(command);
        assert_ne!(decision, PermissionDecision::Allow, "{command}");
        assert!(
            decision == PermissionDecision::Deny || matches!(verdict, Some(AutoVerdict::Risky(_))),
            "{command}: {decision:?} {verdict:?}"
        );
    }
}
