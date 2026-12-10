//! Registers the `lsp` navigation tool (`[harness] lsp_nav`) and builds the language-server pool
//! it shares with post-edit diagnostics.

use std::sync::Arc;

use forge_config::Config;
use forge_tools::ToolRegistry;

/// The pool for this session: present when diagnostics or navigation is on. With `lsp_nav` the
/// `lsp` tool is registered (deferred, unless `mesh.lean_core_extra` promotes it); inlined library
/// source is checked against the session's `read_file` rules, since it is a read.
pub(super) fn build(
    config: &Config,
    tools: &mut ToolRegistry,
) -> Option<Arc<forge_lsp::LspRegistry>> {
    let nav = config.harness.lsp_nav;
    if !config.lsp.enabled && !nav {
        return None;
    }
    let registry = Arc::new(if nav {
        forge_lsp::LspRegistry::from_config_nav(&config.lsp)
    } else {
        forge_lsp::LspRegistry::from_config(&config.lsp)
    });
    if nav {
        let rules = config.permission_rules();
        forge_tools::lsp_tool::register(tools, Arc::clone(&registry), move |path| {
            let args = serde_json::json!({ "path": path.display().to_string() });
            forge_core::permission::decide(
                forge_types::PermissionMode::Default,
                forge_types::SideEffect::ReadOnly,
                "read_file",
                &args,
                &rules,
            ) == forge_types::PermissionDecision::Allow
        });
        forge_tools::rename_tool::register(
            tools,
            Arc::clone(&registry),
            rename_path_allowed(config.permission_rules()),
        );
    }
    Some(registry)
}

/// Whether `rename_symbol` may rewrite a file it did not start from: readable, and writable
/// without a prompt. Judged under `bypass`, where only a deny or a rule-driven ask stands in the
/// way, so a user's `ask` rule on a path sends the rename to `multi_edit`, which prompts.
fn rename_path_allowed(
    rules: Vec<forge_types::PermissionRule>,
) -> impl Fn(&std::path::Path) -> bool + Send + Sync + 'static {
    move |path| {
        let args = serde_json::json!({ "path": path.display().to_string() });
        let decide = |mode, effect, tool| {
            forge_core::permission::decide(mode, effect, tool, &args, &rules)
                == forge_types::PermissionDecision::Allow
        };
        decide(
            forge_types::PermissionMode::Default,
            forge_types::SideEffect::ReadOnly,
            "read_file",
        ) && decide(
            forge_types::PermissionMode::Bypass,
            forge_types::SideEffect::Write,
            "edit_file",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_only_when_the_flag_is_on() {
        let mut config = Config::default();
        let mut tools = ToolRegistry::with_core_tools();
        assert!(build(&config, &mut tools).is_none());
        assert!(tools.get("lsp").is_none());
        assert!(tools.get("rename_symbol").is_none());

        config.harness.lsp_nav = true;
        assert!(build(&config, &mut tools).is_some());
        assert!(tools.get("lsp").is_some());
        assert_eq!(
            tools.get("rename_symbol").unwrap().side_effect(),
            forge_types::SideEffect::Write
        );
    }

    #[test]
    fn read_file_deny_and_ask_rules_withhold_inlined_source() {
        let config = Config::default();
        let rules = config.permission_rules();
        let allowed = |p: &str| {
            let args = serde_json::json!({ "path": p });
            forge_core::permission::decide(
                forge_types::PermissionMode::Default,
                forge_types::SideEffect::ReadOnly,
                "read_file",
                &args,
                &rules,
            ) == forge_types::PermissionDecision::Allow
        };
        assert!(allowed("/w/app.py"));
        assert!(!allowed("/w/.env"));
    }

    #[test]
    fn diagnostics_alone_builds_the_pool_without_the_tool() {
        let mut config = Config::default();
        config.lsp.enabled = true;
        let mut tools = ToolRegistry::with_core_tools();
        assert!(build(&config, &mut tools).is_some());
        assert!(tools.get("lsp").is_none());
    }

    #[test]
    fn an_ask_rule_on_a_path_stops_the_rename_from_writing_it() {
        let mut config = Config::default();
        config.permissions.rules.push(forge_config::RuleConfig {
            tool: "edit_file".into(),
            allow: None,
            ask: Some(forge_config::OneOrMany::One("migrations/**".into())),
            deny: None,
            reason: None,
        });
        let allowed = rename_path_allowed(config.permission_rules());
        assert!(allowed(std::path::Path::new("src/app.py")));
        assert!(!allowed(std::path::Path::new("migrations/0001.py")));
        assert!(!allowed(std::path::Path::new(".env")));
    }
}
