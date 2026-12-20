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
    for command in ["ver && rm -rf target", "ver > ../outside.txt"] {
        let (decision, verdict) = decide(command);
        assert_ne!(decision, PermissionDecision::Allow, "{command}");
        assert!(
            decision == PermissionDecision::Deny || matches!(verdict, Some(AutoVerdict::Risky(_))),
            "{command}: {decision:?} {verdict:?}"
        );
    }
}
