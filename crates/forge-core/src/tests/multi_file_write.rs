//! A write tool that names more files than its `path` argument (`rename_symbol`): every one of
//! them gets a checkpoint, so `/undo` restores them all.

use super::*;
use forge_tools::{Tool, ToolError};

struct TwoFileWrite {
    files: [std::path::PathBuf; 2],
}

#[async_trait::async_trait]
impl Tool for TwoFileWrite {
    fn name(&self) -> &str {
        "two_file_write"
    }
    fn description(&self) -> &str {
        "writes two files"
    }
    fn side_effect(&self) -> forge_types::SideEffect {
        forge_types::SideEffect::Write
    }
    fn schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }
    async fn run(&self, _args: &serde_json::Value) -> Result<String, ToolError> {
        for file in &self.files {
            std::fs::write(file, "new\n")?;
        }
        Ok("written".into())
    }
    async fn write_targets(&self, _args: &serde_json::Value) -> Vec<std::path::PathBuf> {
        self.files.to_vec()
    }
}

struct CallOnce;

#[async_trait::async_trait]
impl Provider for CallOnce {
    async fn complete(
        &self,
        _model: &str,
        messages: &[Message],
        _tools: &[ToolSpec],
        _on_event: &mut forge_provider::EventSink<'_>,
    ) -> Result<forge_provider::ModelResponse, forge_provider::ProviderError> {
        let done = messages.iter().any(|m| m.role == Role::Tool);
        Ok(forge_provider::ModelResponse {
            reasoning: String::new(),
            reasoning_items: Vec::new(),
            content: if done { "done" } else { "writing" }.into(),
            tool_calls: if done {
                vec![]
            } else {
                vec![forge_types::ToolCall {
                    id: forge_types::new_id(),
                    name: "two_file_write".into(),
                    args: serde_json::json!({}),
                }]
            },
            usage: forge_types::Usage::default(),
            quotas: Vec::new(),
        })
    }
}

#[tokio::test]
async fn undo_restores_every_file_a_write_tool_names() {
    let dir = std::env::temp_dir().join(format!("forge-multi-write-{}", forge_types::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = [dir.join("a.txt"), dir.join("b.txt")];
    for file in &files {
        std::fs::write(file, "old\n").unwrap();
    }
    let config = Config {
        permission_mode: PermissionMode::Bypass,
        ..Config::default()
    };
    let mut tools = ToolRegistry::with_core_tools_in(&dir);
    tools.register(Box::new(TwoFileWrite {
        files: files.clone(),
    }));
    let mut session = Session::start(
        Arc::new(Store::open_in_memory().unwrap()),
        Arc::new(CallOnce),
        Arc::new(HeuristicRouter::new(config.clone())),
        tools,
        Box::new(HeadlessPresenter::new(false)),
        config,
        dir.to_str().unwrap(),
    )
    .unwrap();
    session.set_checkpoint_root(dir.join("snaps"));
    session.run_turn("write both").await.unwrap();
    for file in &files {
        assert_eq!(std::fs::read_to_string(file).unwrap(), "new\n");
    }
    session.undo().unwrap().unwrap();
    for file in &files {
        assert_eq!(std::fs::read_to_string(file).unwrap(), "old\n");
    }
    let _ = std::fs::remove_dir_all(dir);
}
