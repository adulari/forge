//! The `rename_symbol` tool: a semantic rename across files through the language server.
//!
//! `Write`. The model names the symbol the way the `lsp` tool does (path + 1-based line + the
//! identifier as written + optional occurrence). The server answers with the edits; every file
//! they touch is checked against workspace confinement and the session's path rules BEFORE
//! anything is written, the edits are applied in memory, and the files are then written together,
//! restoring the earlier ones if a later write fails.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use forge_lsp::rename::{apply_edits, RenameFailure, RenameRequest};
use forge_lsp::LspRegistry;
use forge_types::{DiffKind, FileDiff, SideEffect};
use serde_json::{json, Value};

use crate::core_tools::{check_readable_size, confine, lang_from_path, shown};
use crate::{str_arg, Tool, ToolError, ToolRegistry};

const MAX_FILE_ROWS: usize = 40;
/// How long a planning outcome stays usable by `run`: the dispatcher calls `preview`,
/// `write_targets` and `run` back to back, so anything older is a leftover of an abandoned call.
const KEEP_FOR: Duration = Duration::from_secs(30);
const MAX_KEPT: usize = 16;

type PathAllowed = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

#[derive(Clone)]
struct PlannedFile {
    path: PathBuf,
    original: String,
    updated: String,
    edits: usize,
}

struct Plan {
    old_name: String,
    new_name: String,
    files: Vec<PlannedFile>,
}

struct Kept {
    at: Instant,
    outcome: Result<Plan, ToolError>,
}

pub struct RenameSymbolTool {
    lsp: Arc<LspRegistry>,
    path_allowed: PathAllowed,
    /// What `preview` or `write_targets` planned (a plan or its error), per workspace and args.
    /// `run` takes its entry as is, so the files the dispatcher checkpointed are the files
    /// written and a failed plan is never retried behind the checkpoint's back.
    planned: Mutex<HashMap<String, Kept>>,
}

/// Register `rename_symbol`. `path_allowed` says whether a file may be rewritten under the
/// session's path rules; every file the rename touches must pass it.
pub fn register(
    tools: &mut ToolRegistry,
    lsp: Arc<LspRegistry>,
    path_allowed: impl Fn(&Path) -> bool + Send + Sync + 'static,
) {
    tools.register(Box::new(RenameSymbolTool::new(lsp, Arc::new(path_allowed))));
}

fn workspace() -> PathBuf {
    crate::SESSION_WORKSPACE
        .try_with(Clone::clone)
        .ok()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

fn display(path: &Path) -> String {
    shown(&path.display().to_string())
}

fn refused(reason: impl std::fmt::Display) -> ToolError {
    ToolError::Failed(format!("rename refused, nothing was written: {reason}"))
}

fn is_identifier(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(char::is_numeric)
        && name.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Write every file; on the first failure put the earlier ones back.
fn write_all(
    files: &[PlannedFile],
    write: impl Fn(&Path, &str) -> std::io::Result<()>,
) -> Result<(), String> {
    for (done, file) in files.iter().enumerate() {
        let Err(error) = write(&file.path, &file.updated) else {
            continue;
        };
        let stuck: Vec<String> = files[..=done]
            .iter()
            .filter(|earlier| write(&earlier.path, &earlier.original).is_err())
            .map(|earlier| display(&earlier.path))
            .collect();
        let restored = if stuck.is_empty() {
            format!("the {done} files already written were restored")
        } else {
            format!("COULD NOT restore: {}", stuck.join(", "))
        };
        return Err(format!(
            "could not write {}: {error}; {restored}",
            display(&file.path)
        ));
    }
    Ok(())
}

impl RenameSymbolTool {
    fn new(lsp: Arc<LspRegistry>, path_allowed: PathAllowed) -> Self {
        Self {
            lsp,
            path_allowed,
            planned: Mutex::new(HashMap::new()),
        }
    }

    async fn plan(&self, args: &Value) -> Result<Plan, ToolError> {
        let symbol = str_arg(args, "symbol")?;
        let new_name = str_arg(args, "new_name")?;
        let line = args
            .get("line")
            .and_then(Value::as_u64)
            .filter(|line| *line >= 1)
            .ok_or_else(|| ToolError::BadArgs("expected integer 'line' >= 1".into()))?;
        if !is_identifier(new_name) {
            return Err(ToolError::BadArgs(format!(
                "new_name '{new_name}' must be a single identifier (letters, digits, underscore)"
            )));
        }
        let occurrence = args
            .get("occurrence")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let origin = confine(str_arg(args, "path")?)?;
        let workspace = workspace();
        let request = RenameRequest {
            path: &origin,
            workspace: &workspace,
            line: line as u32,
            symbol,
            occurrence: occurrence as usize,
            new_name,
        };
        let edits = match self.lsp.rename_edits(&request).await {
            Ok(edits) => edits,
            Err(RenameFailure::Unavailable(reason)) => {
                return Err(ToolError::Failed(format!(
                    "[lsp:unavailable] {reason}; use multi_edit"
                )))
            }
            Err(RenameFailure::TimedOut(secs)) => {
                return Err(ToolError::Failed(format!(
                    "[lsp:timeout] the rename timed out after {secs}s (server cancelled); \
                     nothing was changed"
                )))
            }
            Err(RenameFailure::Refused(message)) => {
                return Err(ToolError::Failed(format!(
                    "the language server refused the rename: {message}"
                )))
            }
            Err(RenameFailure::BadPosition(message) | RenameFailure::Failed(message)) => {
                return Err(ToolError::Failed(message))
            }
        };
        if edits.old_name == new_name {
            return Err(ToolError::BadArgs(format!(
                "new_name is already '{new_name}'"
            )));
        }

        let mut outside = Vec::new();
        let mut protected = Vec::new();
        let mut targets = Vec::new();
        for (path, file_edits) in &edits.files {
            match confine(&path.display().to_string()) {
                Err(_) => outside.push(path.display().to_string()),
                Ok(resolved) if !(self.path_allowed)(&resolved) => {
                    protected.push(display(&resolved))
                }
                Ok(resolved) => targets.push((resolved, file_edits)),
            }
        }
        if !outside.is_empty() || !protected.is_empty() {
            let mut reasons = Vec::new();
            if !outside.is_empty() {
                reasons.push(format!(
                    "edits outside the workspace: {}",
                    outside.join(", ")
                ));
            }
            if !protected.is_empty() {
                reasons.push(format!(
                    "edits to protected paths: {}",
                    protected.join(", ")
                ));
            }
            return Err(refused(reasons.join("; ")));
        }

        let mut files = Vec::with_capacity(targets.len());
        for (path, file_edits) in targets {
            let name = path.display().to_string();
            check_readable_size(&name).await?;
            let original = tokio::fs::read_to_string(&path).await?;
            let updated = apply_edits(&original, file_edits, &edits.old_name)
                .map_err(|error| refused(format!("{error} (in {})", display(&path))))?;
            files.push(PlannedFile {
                path,
                original,
                updated,
                edits: file_edits.len(),
            });
        }
        Ok(Plan {
            old_name: edits.old_name,
            new_name: new_name.to_string(),
            files,
        })
    }

    fn key(args: &Value) -> String {
        format!("{}\n{args}", workspace().display())
    }

    /// Plan once per key and keep the outcome; true when it is a plan.
    async fn plan_and_keep(&self, args: &Value) -> bool {
        let key = Self::key(args);
        if let Some(kept) = self
            .planned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .filter(|kept| kept.at.elapsed() < KEEP_FOR)
        {
            match &kept.outcome {
                Ok(plan) if plan.files.iter().all(unchanged_on_disk) => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        let outcome = self.plan(args).await;
        let planned = outcome.is_ok();
        let mut kept = self.planned.lock().unwrap_or_else(|e| e.into_inner());
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        kept.insert(
            key,
            Kept {
                at: Instant::now(),
                outcome,
            },
        );
        planned
    }

    fn kept_files(&self, args: &Value) -> Option<Vec<PlannedFile>> {
        let kept = self.planned.lock().unwrap_or_else(|e| e.into_inner());
        match &kept.get(&Self::key(args))?.outcome {
            Ok(plan) => Some(plan.files.clone()),
            Err(_) => None,
        }
    }

    /// What `preview`/`write_targets` kept for these args: a plan or the error it failed with.
    /// `None` when nothing was kept (or it is a leftover), and `run` plans fresh.
    fn take_kept(&self, args: &Value) -> Option<Result<Plan, ToolError>> {
        let kept = self
            .planned
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&Self::key(args))?;
        (kept.at.elapsed() < KEEP_FOR).then_some(kept.outcome)
    }
}

fn unchanged_on_disk(file: &PlannedFile) -> bool {
    std::fs::read_to_string(&file.path).is_ok_and(|now| now == file.original)
}

fn summary(plan: &Plan) -> String {
    let total: usize = plan.files.iter().map(|file| file.edits).sum();
    let mut out = format!(
        "renamed {} -> {}: {total} edits in {} files",
        plan.old_name,
        plan.new_name,
        plan.files.len()
    );
    for file in plan.files.iter().take(MAX_FILE_ROWS) {
        out.push_str(&format!("\n  {} ({})", display(&file.path), file.edits));
    }
    if plan.files.len() > MAX_FILE_ROWS {
        out.push_str(&format!(
            "\n[{MAX_FILE_ROWS} of {} files shown]",
            plan.files.len()
        ));
    }
    out
}

#[async_trait]
impl Tool for RenameSymbolTool {
    fn name(&self) -> &str {
        "rename_symbol"
    }

    fn description(&self) -> &str {
        "Rename a symbol everywhere it is used, through the language server (Python, and Rust, TypeScript and \
         JavaScript in a trusted project): every definition, use and import across files in one atomic change. \
         Prefer this over multi_edit or sed for renaming a function, class, method, variable or \
         field, because it skips same-named but unrelated identifiers. Give path + line + symbol \
         (the identifier exactly as written on that line, as for lsp) and new_name. All files are \
         checked before any is written; a refusal names why and changes nothing."
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::Write
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File the symbol is written in." },
                "line": { "type": "integer", "minimum": 1, "description": "1-based line of the symbol." },
                "symbol": { "type": "string", "description": "The identifier exactly as written on that line." },
                "occurrence": { "type": "integer", "minimum": 1, "description": "Which occurrence on the line. Default 1." },
                "new_name": { "type": "string", "description": "The new identifier." }
            },
            "required": ["path", "line", "symbol", "new_name"]
        })
    }

    async fn run(&self, args: &Value) -> Result<String, ToolError> {
        let plan = match self.take_kept(args) {
            Some(outcome) => outcome?,
            None => self.plan(args).await?,
        };
        if let Some(changed) = plan.files.iter().find(|file| !unchanged_on_disk(file)) {
            return Err(refused(format!(
                "{} changed on disk while the rename was being prepared; retry",
                display(&changed.path)
            )));
        }
        let files = plan.files.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            write_all(&files, |path, text| {
                crate::fs_write::write_through(path, text.as_bytes())
            })
        })
        .await
        .map_err(|error| ToolError::Failed(format!("rename write task failed: {error}")))?;
        outcome.map_err(ToolError::Failed)?;
        Ok(summary(&plan))
    }

    async fn preview(&self, args: &Value) -> Option<FileDiff> {
        if !self.plan_and_keep(args).await {
            return None;
        }
        let [file] = self.kept_files(args)?.try_into().ok()?;
        let path = file.path.display().to_string();
        Some(FileDiff {
            lang: lang_from_path(&path),
            path,
            kind: DiffKind::Modified,
            old: Some(file.original),
            new: Some(file.updated),
            binary: false,
        })
    }

    async fn write_targets(&self, args: &Value) -> Vec<PathBuf> {
        if !self.plan_and_keep(args).await {
            return Vec::new();
        }
        self.kept_files(args)
            .map(|files| files.into_iter().map(|file| file.path).collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use forge_config::{LspConfig, LspServerEntry};

    static GATE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn frame(value: &Value) -> Vec<u8> {
        let body = serde_json::to_vec(value).unwrap();
        let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        out.extend(body);
        out
    }

    /// A tool whose Python server replays `answers` after an initialize reply carrying `caps`.
    fn tool(dir: &Path, caps: Value, answers: &[Value], allowed: PathAllowed) -> RenameSymbolTool {
        let replay = dir.join("replay");
        let mut frames = vec![json!({"jsonrpc":"2.0","id":1,"result":{"capabilities": caps}})];
        for (index, answer) in answers.iter().enumerate() {
            let id = index + 2;
            frames.push(match answer.get("error") {
                Some(error) => json!({"jsonrpc":"2.0","id":id,"error":error}),
                None => json!({"jsonrpc":"2.0","id":id,"result":answer}),
            });
        }
        std::fs::write(&replay, frames.iter().flat_map(frame).collect::<Vec<u8>>()).unwrap();
        let mut config = LspConfig::default();
        config.servers.insert(
            "python".into(),
            LspServerEntry {
                command: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    format!("cat {}; exec sleep 30", replay.display()),
                ],
            },
        );
        RenameSymbolTool::new(Arc::new(LspRegistry::from_config_nav(&config)), allowed)
    }

    fn allow_all() -> PathAllowed {
        Arc::new(|_| true)
    }

    fn plain_caps() -> Value {
        json!({"renameProvider": true})
    }

    fn edit(line: u32, from: u32, to: u32, new: &str) -> Value {
        json!({"range": {"start": {"line": line, "character": from}, "end": {"line": line, "character": to}}, "newText": new})
    }

    fn uri(path: &Path) -> String {
        format!("file://{}", path.display())
    }

    fn args(path: &str, line: u32, symbol: &str) -> Value {
        json!({"path": path, "line": line, "symbol": symbol, "new_name": "renamed"})
    }

    async fn call(tool: &RenameSymbolTool, ws: &Path, args: Value) -> Result<String, ToolError> {
        crate::SESSION_WORKSPACE
            .scope(ws.to_path_buf(), tool.run(&args))
            .await
    }

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        (dir, ws)
    }

    fn two_files(ws: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let (a, b, c) = (ws.join("a.py"), ws.join("b.py"), ws.join("c.py"));
        std::fs::write(&a, "def helper():\n    return 'helper'\n").unwrap();
        std::fs::write(&b, "from a import helper\nhelper()\n").unwrap();
        std::fs::write(&c, "helper = 1\n").unwrap();
        (a, b, c)
    }

    #[tokio::test]
    async fn a_rename_across_two_files_applies_every_edit_and_nothing_else() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, c) = two_files(&ws);
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(0, 14, 20, "renamed"), edit(1, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let out = call(&tool, &ws, args("a.py", 1, "helper")).await.unwrap();
        assert!(
            out.starts_with(
                "renamed helper -> renamed: 3 edits in 2 files\n  a.py (1)\n  b.py (2)"
            ),
            "{out}"
        );
        assert_eq!(
            std::fs::read_to_string(&a).unwrap(),
            "def renamed():\n    return 'helper'\n"
        );
        assert_eq!(
            std::fs::read_to_string(&b).unwrap(),
            "from a import renamed\nrenamed()\n"
        );
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "helper = 1\n");
    }

    #[tokio::test]
    async fn document_changes_with_prepare_rename_work_too() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let versioned = |path: &Path, edits: Vec<Value>| json!({"textDocument": {"uri": uri(path), "version": 1}, "edits": edits});
        let answers = [
            json!({"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 10}}),
            json!({"documentChanges": [
                versioned(&a, vec![edit(0, 4, 10, "renamed")]),
                versioned(&b, vec![edit(0, 14, 20, "renamed"), edit(1, 0, 6, "renamed")]),
            ]}),
        ];
        let caps = json!({"renameProvider": {"prepareProvider": true}});
        let tool = tool(dir.path(), caps, &answers, allow_all());
        let out = call(&tool, &ws, args("a.py", 1, "helper")).await.unwrap();
        assert!(out.contains("3 edits in 2 files"), "{out}");
        assert!(std::fs::read_to_string(&b)
            .unwrap()
            .ends_with("renamed()\n"));
    }

    #[tokio::test]
    async fn a_prepare_rename_refusal_surfaces_and_writes_nothing() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, _, _) = two_files(&ws);
        let answers = [json!({"error": {"code": -32600, "message": "cannot rename a builtin"}})];
        let caps = json!({"renameProvider": {"prepareProvider": true}});
        let tool = tool(dir.path(), caps, &answers, allow_all());
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("cannot rename a builtin"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[tokio::test]
    async fn overlapping_edits_are_refused_before_any_write() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(1, 0, 6, "renamed"), edit(1, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("overlapping"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[tokio::test]
    async fn an_edit_outside_the_workspace_refuses_everything() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, _, _) = two_files(&ws);
        let (other_dir, other) = workspace();
        let outside = other.join("lib.py");
        std::fs::write(&outside, "helper = 2\n").unwrap();
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&outside): [edit(0, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains("outside the workspace") && text.contains("lib.py"),
            "{text}"
        );
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "helper = 2\n");
        drop(other_dir);
    }

    #[tokio::test]
    async fn a_protected_path_refuses_everything() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(1, 0, 6, "renamed")],
        }});
        let deny_b: PathAllowed = Arc::new(|path| !path.ends_with("b.py"));
        let tool = tool(dir.path(), plain_caps(), &[answer], deny_b);
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("protected paths: b.py"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[tokio::test]
    async fn file_operations_refuse_the_whole_rename() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, _, _) = two_files(&ws);
        let answer = json!({"documentChanges": [
            {"textDocument": {"uri": uri(&a), "version": 1}, "edits": [edit(0, 4, 10, "renamed")]},
            {"kind": "rename", "oldUri": uri(&a), "newUri": uri(&ws.join("renamed.py"))},
        ]});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("file operations"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[tokio::test]
    async fn utf16_columns_after_non_ascii_text_land_on_the_symbol() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let a = ws.join("a.py");
        std::fs::write(&a, "s = '日本😀'; helper()\n").unwrap();
        let col = "s = '日本😀'; ".encode_utf16().count() as u32;
        let answer = json!({"changes": { uri(&a): [edit(0, col, col + 6, "renamed")] }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        call(&tool, &ws, args("a.py", 1, "helper")).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&a).unwrap(),
            "s = '日本😀'; renamed()\n"
        );
    }

    #[tokio::test]
    async fn a_file_that_differs_from_what_the_server_saw_is_refused() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        std::fs::write(
            &b,
            format!("# {}\nfrom a import helper\nhelper()\n", "m".repeat(30)),
        )
        .unwrap();
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(0, 14, 20, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let err = call(&tool, &ws, args("a.py", 1, "helper"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not `helper`"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[tokio::test]
    async fn preview_shows_a_single_file_and_write_targets_list_every_file() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(1, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let args = args("a.py", 1, "helper");
        let targets = crate::SESSION_WORKSPACE
            .scope(ws.clone(), tool.write_targets(&args))
            .await;
        assert_eq!(targets, vec![a.clone(), b.clone()]);
        let diff = crate::SESSION_WORKSPACE
            .scope(ws.clone(), tool.preview(&args))
            .await;
        assert!(diff.is_none(), "a multi-file rename has no single diff");
        // The server answered once; run reuses the kept plan instead of asking again.
        call(&tool, &ws, args.clone()).await.unwrap();
        assert!(std::fs::read_to_string(&a).unwrap().contains("renamed"));
    }

    #[test]
    fn a_failed_write_restores_the_files_already_written() {
        let (_dir, ws) = workspace();
        let make = |name: &str, new: &str| {
            let path = ws.join(name);
            std::fs::write(&path, "old").unwrap();
            PlannedFile {
                path,
                original: "old".into(),
                updated: new.into(),
                edits: 1,
            }
        };
        let files = vec![
            make("one", "new1"),
            make("two", "new2"),
            make("three", "new3"),
        ];
        let err = write_all(&files, |path, text| {
            if path.ends_with("three") && text == "new3" {
                return Err(std::io::Error::other("disk full"));
            }
            std::fs::write(path, text)
        })
        .unwrap_err();
        assert!(
            err.contains("disk full") && err.contains("restored"),
            "{err}"
        );
        for name in ["one", "two", "three"] {
            assert_eq!(std::fs::read_to_string(ws.join(name)).unwrap(), "old");
        }
    }

    #[tokio::test]
    async fn bad_new_names_are_rejected_before_asking_the_server() {
        let (dir, ws) = workspace();
        two_files(&ws);
        let tool = tool(dir.path(), plain_caps(), &[], allow_all());
        let mut bad = args("a.py", 1, "helper");
        bad["new_name"] = json!("two words");
        let err = call(&tool, &ws, bad).await.unwrap_err();
        assert!(err.to_string().contains("single identifier"), "{err}");
    }

    #[tokio::test]
    async fn a_real_pyright_renames_a_function_in_both_files() {
        let Some(server) = ["pyright-langserver", "basedpyright-langserver"]
            .into_iter()
            .find(|name| forge_lsp::registry::which(name).is_some())
        else {
            eprintln!("skipped: no pyright-langserver on PATH");
            return;
        };
        let _gate = GATE.lock().await;
        let (_dir, ws) = workspace();
        let (a, b) = (ws.join("util.py"), ws.join("main.py"));
        std::fs::write(&a, "def compute_total(x):\n    return x + 1\n").unwrap();
        std::fs::write(
            &b,
            "from util import compute_total\n\nprint(compute_total(2))\n",
        )
        .unwrap();
        let mut config = LspConfig::default();
        config.servers.insert(
            "python".into(),
            LspServerEntry {
                command: server.into(),
                args: vec!["--stdio".into()],
            },
        );
        let tool =
            RenameSymbolTool::new(Arc::new(LspRegistry::from_config_nav(&config)), allow_all());
        let mut request = args("util.py", 1, "compute_total");
        request["new_name"] = json!("sum_plus_one");
        let out = call(&tool, &ws, request).await.unwrap();
        assert!(
            out.starts_with("renamed compute_total -> sum_plus_one: "),
            "{out}"
        );
        for file in [&a, &b] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(
                !text.contains("compute_total") && text.contains("sum_plus_one"),
                "{text}"
            );
        }
    }

    #[test]
    fn it_is_a_write_tool() {
        let tool = RenameSymbolTool::new(
            Arc::new(LspRegistry::from_config_nav(&LspConfig::default())),
            allow_all(),
        );
        assert_eq!(tool.side_effect(), SideEffect::Write);
        assert_eq!(tool.name(), "rename_symbol");
    }

    #[tokio::test]
    async fn a_failed_plan_is_not_retried_behind_the_checkpoint() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let refusal = json!({"error": {"code": -32600, "message": "still loading"}});
        let success = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(1, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[refusal, success], allow_all());
        let args = args("a.py", 1, "helper");
        let targets = crate::SESSION_WORKSPACE
            .scope(ws.clone(), tool.write_targets(&args))
            .await;
        assert!(targets.is_empty());
        let err = call(&tool, &ws, args).await.unwrap_err();
        assert!(err.to_string().contains("still loading"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
        assert!(std::fs::read_to_string(&b).unwrap().contains("helper()"));
    }

    #[tokio::test]
    async fn a_kept_plan_whose_file_changed_is_refused_by_run() {
        let _gate = GATE.lock().await;
        let (dir, ws) = workspace();
        let (a, b, _) = two_files(&ws);
        let answer = json!({"changes": {
            uri(&a): [edit(0, 4, 10, "renamed")],
            uri(&b): [edit(1, 0, 6, "renamed")],
        }});
        let tool = tool(dir.path(), plain_caps(), &[answer], allow_all());
        let args = args("a.py", 1, "helper");
        let targets = crate::SESSION_WORKSPACE
            .scope(ws.clone(), tool.write_targets(&args))
            .await;
        assert_eq!(targets.len(), 2);
        std::fs::write(
            &b,
            "from a import helper
helper()  # edited
",
        )
        .unwrap();
        let err = call(&tool, &ws, args).await.unwrap_err();
        assert!(err.to_string().contains("changed on disk"), "{err}");
        assert!(std::fs::read_to_string(&a).unwrap().contains("def helper"));
    }

    #[test]
    fn identifiers_cannot_start_with_a_digit() {
        assert!(is_identifier("_a1") && is_identifier("sumAreas"));
        assert!(!is_identifier("1a") && !is_identifier("") && !is_identifier("a b"));
    }

    #[tokio::test]
    async fn plans_are_kept_per_workspace() {
        let tool = RenameSymbolTool::new(
            Arc::new(LspRegistry::from_config_nav(&LspConfig::default())),
            allow_all(),
        );
        let args = args("a.py", 1, "helper");
        let one = crate::SESSION_WORKSPACE
            .scope(PathBuf::from("/w/one"), async {
                RenameSymbolTool::key(&args)
            })
            .await;
        let two = crate::SESSION_WORKSPACE
            .scope(PathBuf::from("/w/two"), async {
                RenameSymbolTool::key(&args)
            })
            .await;
        assert_ne!(one, two);
        assert!(tool.take_kept(&args).is_none());
    }

    #[tokio::test]
    async fn a_real_typescript_server_renames_across_two_files_without_node_modules() {
        let _gate = GATE.lock().await;
        if forge_lsp::registry::which("typescript-language-server").is_none()
            || forge_lsp::registry::which("tsserver").is_none()
        {
            eprintln!("skipped: no typescript-language-server or tsserver on PATH");
            return;
        }
        let previous = std::env::var_os("FORGE_TRUST_PROJECT");
        std::env::set_var("FORGE_TRUST_PROJECT", "1");
        let (_dir, ws) = workspace();
        std::fs::write(
            ws.join("tsconfig.json"),
            r#"{"compilerOptions": {"strict": true, "module": "esnext", "target": "es2020"}, "include": ["src"]}"#,
        )
        .unwrap();
        std::fs::create_dir(ws.join("src")).unwrap();
        let (shape, app) = (ws.join("src/shape.ts"), ws.join("src/app.ts"));
        std::fs::write(
            &shape,
            "export function totalArea(xs: number[]): number {\n  return xs.reduce((a, b) => a + b, 0);\n}\n",
        )
        .unwrap();
        std::fs::write(
            &app,
            "import { totalArea } from './shape';\n\nexport const one = totalArea([1, 2]);\nexport const two = totalArea([3]);\n",
        )
        .unwrap();
        let tool = RenameSymbolTool::new(
            Arc::new(LspRegistry::from_config_nav(&LspConfig::default())),
            allow_all(),
        );
        let mut request = args("src/shape.ts", 1, "totalArea");
        request["new_name"] = json!("sumAreas");
        let outcome = call(&tool, &ws, request).await;
        match previous {
            Some(value) => std::env::set_var("FORGE_TRUST_PROJECT", value),
            None => std::env::remove_var("FORGE_TRUST_PROJECT"),
        }
        let out = outcome.unwrap();
        assert!(
            out.starts_with("renamed totalArea -> sumAreas: 4 edits in 2 files"),
            "{out}"
        );
        for file in [&shape, &app] {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(
                !text.contains("totalArea") && text.contains("sumAreas"),
                "{text}"
            );
        }
    }
}
