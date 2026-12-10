//! Semantic rename: ask the language server for the edits, and apply them to text in memory.
//!
//! The server only answers (`textDocument/rename`); writing files, confinement and path rules
//! belong to the caller. A server-side refusal (`prepareRename`, an error reply) is a
//! [`RenameFailure::Refused`] carrying the server's own message.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::nav::{NavFailure, NavOp, NavPayload};
use crate::nav_ops::settle;
use crate::nav_rust;
use crate::position::{locate_symbol, uri_to_path};
#[cfg(test)]
use crate::registry::path_to_uri;
use crate::registry::{arm_idle_timer, LspRegistry};
use crate::server::NavError;

fn rename_failure(failure: NavFailure) -> RenameFailure {
    match failure {
        NavFailure::Unavailable(message) => RenameFailure::Unavailable(message),
        NavFailure::BadPosition(message) => RenameFailure::BadPosition(message),
        NavFailure::TimedOut(secs) => RenameFailure::TimedOut(secs),
        NavFailure::Failed(message) => RenameFailure::Failed(message),
    }
}

const RENAME_BUDGET: Duration = Duration::from_secs(15);

pub struct RenameRequest<'a> {
    pub path: &'a Path,
    pub workspace: &'a Path,
    /// 1-based line.
    pub line: u32,
    pub symbol: &'a str,
    pub occurrence: usize,
    pub new_name: &'a str,
}

/// One replacement; lines are 0-based and columns are UTF-16 code units, as on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub new_text: String,
}

#[derive(Debug)]
pub struct RenameEdits {
    pub server: String,
    /// The identifier being replaced (the last segment of a dotted `symbol`).
    pub old_name: String,
    pub files: Vec<(PathBuf, Vec<TextEdit>)>,
}

#[derive(Debug)]
pub enum RenameFailure {
    Unavailable(String),
    BadPosition(String),
    /// The server declined, or answered with something that must not be applied.
    Refused(String),
    TimedOut(u64),
    Failed(String),
}

fn text_edit(value: &Value) -> Option<TextEdit> {
    let range = value.get("range")?;
    let number = |edge: &str, field: &str| {
        range
            .get(edge)?
            .get(field)?
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
    };
    Some(TextEdit {
        start_line: number("start", "line")?,
        start_col: number("start", "character")?,
        end_line: number("end", "line")?,
        end_col: number("end", "character")?,
        new_text: value.get("newText")?.as_str()?.to_string(),
    })
}

fn file_edits(uri: &str, edits: &Value) -> Result<(PathBuf, Vec<TextEdit>), String> {
    let path =
        uri_to_path(uri).ok_or_else(|| format!("the rename touches a non-file URI ({uri})"))?;
    let parsed = edits
        .as_array()
        .ok_or_else(|| format!("malformed edits for {uri}"))?
        .iter()
        .map(|edit| text_edit(edit).ok_or_else(|| format!("unsupported edit for {uri}")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((path, parsed))
}

const FILE_OPERATION_MSG: &str = "the rename needs file operations (create, rename or delete a \
file), which rename_symbol does not perform; nothing was changed";

/// A `WorkspaceEdit` in either form (`documentChanges` wins when both are present). File
/// operations anywhere in it refuse the whole edit.
pub(crate) fn parse_workspace_edit(value: &Value) -> Result<Vec<(PathBuf, Vec<TextEdit>)>, String> {
    let mut files: Vec<(PathBuf, Vec<TextEdit>)> = Vec::new();
    let mut add = |(path, edits): (PathBuf, Vec<TextEdit>)| match files
        .iter_mut()
        .find(|(existing, _)| *existing == path)
    {
        Some((_, all)) => all.extend(edits),
        None => files.push((path, edits)),
    };
    if let Some(changes) = value.get("documentChanges").and_then(Value::as_array) {
        for change in changes {
            if change.get("kind").is_some() {
                return Err(FILE_OPERATION_MSG.to_string());
            }
            let uri = change
                .pointer("/textDocument/uri")
                .and_then(Value::as_str)
                .ok_or("malformed documentChanges entry")?;
            add(file_edits(
                uri,
                change.get("edits").unwrap_or(&Value::Null),
            )?);
        }
    } else if let Some(changes) = value.get("changes").and_then(Value::as_object) {
        for (uri, edits) in changes {
            add(file_edits(uri, edits)?);
        }
    }
    files.retain(|(_, edits)| !edits.is_empty());
    if files.is_empty() {
        return Err("the language server returned no edits for this rename".to_string());
    }
    Ok(files)
}

/// Byte offset of an LSP position, clamping a column past the end of its line to the line end.
fn byte_offset(text: &str, starts: &[usize], line: u32, col16: u32) -> Result<usize, String> {
    let line = line as usize;
    let Some(&start) = starts.get(line) else {
        return Err(format!(
            "edit targets line {} past the end of the file",
            line + 1
        ));
    };
    let end = starts.get(line + 1).copied().unwrap_or(text.len());
    let content = text[start..end].trim_end_matches(['\n', '\r']);
    let mut units = 0u32;
    for (index, ch) in content.char_indices() {
        if units == col16 {
            return Ok(start + index);
        }
        units += ch.len_utf16() as u32;
        if units > col16 {
            return Err(format!(
                "edit column {col16} on line {} splits a character",
                line + 1
            ));
        }
    }
    Ok(start + content.len())
}

/// Apply `edits` to `text`, last range first. Refuses overlapping edits, and any replacement
/// whose current text is not `old_name`: that means the file is not what the server analysed.
pub fn apply_edits(text: &str, edits: &[TextEdit], old_name: &str) -> Result<String, String> {
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
    let mut spans = Vec::with_capacity(edits.len());
    for edit in edits {
        let from = byte_offset(text, &starts, edit.start_line, edit.start_col)?;
        let to = byte_offset(text, &starts, edit.end_line, edit.end_col)?;
        if to < from {
            return Err("an edit ends before it starts".to_string());
        }
        if from < to && &text[from..to] != old_name {
            return Err(format!(
                "the text at line {} is `{}`, not `{old_name}`: the file changed after the \
                 server analysed it, or the server edit is not a plain rename",
                edit.start_line + 1,
                &text[from..to]
            ));
        }
        spans.push((from, to, edit.new_text.as_str()));
    }
    spans.sort_by_key(|(from, to, _)| (*from, *to));
    if spans.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return Err("the server returned overlapping edits".to_string());
    }
    let mut out = text.to_string();
    for (from, to, replacement) in spans.into_iter().rev() {
        out.replace_range(from..to, replacement);
    }
    Ok(out)
}

fn renamed_symbol(symbol: &str) -> String {
    let symbol = symbol.trim();
    symbol.rsplit('.').next().unwrap_or(symbol).to_string()
}

impl LspRegistry {
    /// Ask the server to rename the symbol at `req`. Nothing is written.
    pub async fn rename_edits(
        &self,
        req: &RenameRequest<'_>,
    ) -> Result<RenameEdits, RenameFailure> {
        let started = Instant::now();
        let deadline = tokio::time::Instant::now() + RENAME_BUDGET;
        let outcome = self.rename_inner(req, deadline).await;
        tracing::debug!(
            ms = started.elapsed().as_millis() as u64,
            ok = outcome.is_ok(),
            "lsp rename"
        );
        outcome
    }

    async fn rename_inner(
        &self,
        req: &RenameRequest<'_>,
        deadline: tokio::time::Instant,
    ) -> Result<RenameEdits, RenameFailure> {
        let mut opened = self
            .open_document(req.path, req.workspace, deadline, RENAME_BUDGET, |text| {
                locate_symbol(text, req.line, req.symbol, req.occurrence).map_err(|error| {
                    NavFailure::BadPosition(format!(
                        "symbol '{}' not on line {} {error}",
                        req.symbol, req.line
                    ))
                })
            })
            .await
            .map_err(rename_failure)?;
        let located = opened.located;
        let (uri, lang, deadline, server_name) = (
            opened.uri.clone(),
            opened.lang,
            opened.deadline,
            opened.server_name.clone(),
        );
        let server = opened
            .slot
            .server
            .as_mut()
            .expect("server set by open_document");
        if opened.cold_start && lang == "rust" {
            // A server that has not loaded the workspace answers with part of the uses; a rename
            // computed then would be written as a partial rename.
            let (_, settled) = settle(
                server,
                NavOp::References,
                &uri,
                &located,
                req.symbol,
                deadline,
                NavPayload::Locations(Vec::new()),
                true,
            )
            .await;
            if !settled {
                return Err(RenameFailure::Unavailable(nav_rust::INDEXING_MSG.into()));
            }
        }
        let provider = server.capabilities.get("renameProvider").cloned();
        let has_prepare = match &provider {
            None | Some(Value::Null) | Some(Value::Bool(false)) => {
                return Err(RenameFailure::Unavailable(format!(
                    "{server_name} does not support rename"
                )));
            }
            Some(provider) => {
                provider.get("prepareProvider").and_then(Value::as_bool) == Some(true)
            }
        };
        let position = json!({ "line": located.line0, "character": located.col16 });
        let document = json!({ "uri": uri });
        let timeout_secs = opened.budget.as_secs();
        let failure = |error: NavError| match error {
            NavError::TimedOut => RenameFailure::TimedOut(timeout_secs),
            NavError::Server(message) => RenameFailure::Refused(message),
            NavError::Transport(message) => {
                RenameFailure::Unavailable(format!("language server failed: {message}"))
            }
        };
        if has_prepare {
            let prepared = server
                .request(
                    "textDocument/prepareRename",
                    json!({ "textDocument": document, "position": position }),
                    deadline,
                )
                .await
                .map_err(failure)?;
            if prepared.is_null() {
                return Err(RenameFailure::Refused(
                    "the language server cannot rename the symbol at this position".into(),
                ));
            }
        }
        let answer = server
            .request(
                "textDocument/rename",
                json!({ "textDocument": document, "position": position, "newName": req.new_name }),
                deadline,
            )
            .await
            .map_err(failure)?;
        if lang == "rust" && server.is_indexing() {
            return Err(RenameFailure::Unavailable(nav_rust::INDEXING_MSG.into()));
        }
        let files = parse_workspace_edit(&answer).map_err(RenameFailure::Refused)?;
        let generation = opened.slot.touch();
        arm_idle_timer(
            &mut opened.slot,
            opened.entry.clone(),
            generation,
            opened.ttl,
        );
        Ok(RenameEdits {
            server: server_name,
            old_name: renamed_symbol(req.symbol),
            files,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(line: u32, from: u32, to: u32, text: &str) -> TextEdit {
        TextEdit {
            start_line: line,
            start_col: from,
            end_line: line,
            end_col: to,
            new_text: text.into(),
        }
    }

    #[test]
    fn edits_apply_last_to_first_after_non_ascii_text() {
        let text = "x = '日本😀'; foo(foo)\nfoo()\n";
        let col = "x = '日本😀'; ".encode_utf16().count() as u32;
        let edits = [
            edit(1, 0, 3, "bar"),
            edit(0, col, col + 3, "bar"),
            edit(0, col + 4, col + 7, "bar"),
        ];
        assert_eq!(
            apply_edits(text, &edits, "foo").unwrap(),
            "x = '日本😀'; bar(bar)\nbar()\n"
        );
    }

    #[test]
    fn overlapping_edits_and_stale_text_are_refused() {
        let text = "foo = 1\n";
        let overlap = [edit(0, 0, 3, "bar"), edit(0, 1, 3, "baz")];
        let err = apply_edits(text, &overlap, "foo").unwrap_err();
        assert!(err.contains("`oo`") || err.contains("overlapping"), "{err}");
        let same = [edit(0, 0, 3, "bar"), edit(0, 0, 3, "bar")];
        assert!(apply_edits(text, &same, "foo")
            .unwrap_err()
            .contains("overlapping"));
        let stale = apply_edits("changed = 1\n", &[edit(0, 0, 3, "bar")], "foo").unwrap_err();
        assert!(stale.contains("not `foo`"), "{stale}");
        assert!(apply_edits(text, &[edit(5, 0, 3, "bar")], "foo").is_err());
    }

    #[test]
    fn a_column_inside_a_surrogate_pair_is_refused() {
        let err = apply_edits("😀foo\n", &[edit(0, 1, 4, "bar")], "foo").unwrap_err();
        assert!(err.contains("splits a character"), "{err}");
    }

    #[test]
    fn both_workspace_edit_forms_parse_and_merge_per_file() {
        let range =
            json!({"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 3}});
        let one = json!({"range": range, "newText": "bar"});
        let changes =
            json!({"changes": {"file:///w/a.py": [one.clone()], "file:///w/b.py": [one.clone()]}});
        assert_eq!(parse_workspace_edit(&changes).unwrap().len(), 2);
        let versioned = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///w/a.py", "version": 3}, "edits": [one.clone()]},
            {"textDocument": {"uri": "file:///w/a.py", "version": 3}, "edits": [one.clone()]},
        ]});
        let parsed = parse_workspace_edit(&versioned).unwrap();
        assert_eq!((parsed.len(), parsed[0].1.len()), (1, 2));
    }

    #[test]
    fn file_operations_and_empty_answers_are_refused() {
        for op in ["create", "rename", "delete"] {
            let value = json!({"documentChanges": [{"kind": op, "uri": "file:///w/a.py"}]});
            let err = parse_workspace_edit(&value).unwrap_err();
            assert!(err.contains("file operations"), "{err}");
        }
        assert!(parse_workspace_edit(&Value::Null).is_err());
        assert!(parse_workspace_edit(&json!({"changes": {}})).is_err());
    }

    #[test]
    fn a_dotted_symbol_renames_its_last_segment() {
        assert_eq!(renamed_symbol("pkg.util.helper"), "helper");
        assert_eq!(renamed_symbol(" helper "), "helper");
    }

    use forge_config::{LspConfig, LspServerEntry};
    use serial_test::serial;

    struct TrustEnv(Option<std::ffi::OsString>);

    impl TrustEnv {
        fn set(on: bool) -> Self {
            let previous = std::env::var_os("FORGE_TRUST_PROJECT");
            if on {
                std::env::set_var("FORGE_TRUST_PROJECT", "1");
            } else {
                std::env::remove_var("FORGE_TRUST_PROJECT");
            }
            Self(previous)
        }
    }

    impl Drop for TrustEnv {
        fn drop(&mut self) {
            match self.0.take() {
                Some(value) => std::env::set_var("FORGE_TRUST_PROJECT", value),
                None => std::env::remove_var("FORGE_TRUST_PROJECT"),
            }
        }
    }

    fn frame(value: &Value) -> Vec<u8> {
        let body = serde_json::to_vec(value).unwrap();
        let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
        out.extend(body);
        out
    }

    fn reply(id: u64, result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "result": result})
    }

    fn status(quiescent: bool) -> Value {
        json!({"jsonrpc": "2.0", "method": "experimental/serverStatus",
               "params": {"quiescent": quiescent, "health": "ok"}})
    }

    fn range(line: u32, from: u32, to: u32) -> Value {
        json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}})
    }

    /// A registry whose `key` server records its start in `attempts`, replays `frames`, then
    /// copies everything it is sent into `received`.
    fn fake(dir: &Path, key: &str, frames: &[Value]) -> LspRegistry {
        let replay = dir.join("replay");
        std::fs::write(&replay, frames.iter().flat_map(frame).collect::<Vec<u8>>()).unwrap();
        let script = format!(
            "echo started >> {}; cat {}; exec cat > {}",
            dir.join("attempts").display(),
            replay.display(),
            dir.join("received").display()
        );
        let mut config = LspConfig::default();
        config.servers.insert(
            key.into(),
            LspServerEntry {
                command: "/bin/sh".into(),
                args: vec!["-c".into(), script],
            },
        );
        LspRegistry::from_config_nav(&config)
    }

    fn request<'a>(path: &'a Path, workspace: &'a Path, symbol: &'a str) -> RenameRequest<'a> {
        RenameRequest {
            path,
            workspace,
            line: 1,
            symbol,
            occurrence: 1,
            new_name: "renamed",
        }
    }

    fn started(dir: &Path) -> bool {
        std::fs::read_to_string(dir.join("attempts")).is_ok_and(|text| !text.is_empty())
    }

    async fn received_contains(dir: &Path, needle: &str) -> bool {
        for _ in 0..100 {
            if std::fs::read_to_string(dir.join("received")).is_ok_and(|text| text.contains(needle))
            {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    #[tokio::test]
    #[serial]
    async fn an_untrusted_typescript_project_starts_no_server() {
        let _trust = TrustEnv::set(false);
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        let file = ws.join("a.ts");
        std::fs::write(&file, "export function foo() {}\n").unwrap();
        let registry = fake(
            dir.path(),
            "typescript",
            &[reply(1, json!({"capabilities": {"renameProvider": true}}))],
        );
        let err = registry
            .rename_edits(&request(&file, &ws, "foo"))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, RenameFailure::Unavailable(m) if m.contains("forge trust")),
            "{err:?}"
        );
        assert!(!started(dir.path()));
    }

    #[tokio::test]
    #[serial]
    async fn mts_and_js_files_reach_a_trusted_server_with_their_language_ids() {
        let _trust = TrustEnv::set(true);
        for (name, language_id) in [("a.mts", "typescript"), ("a.js", "javascript")] {
            let dir = tempfile::tempdir().unwrap();
            let ws = dir.path().canonicalize().unwrap();
            let file = ws.join(name);
            std::fs::write(&file, "export function foo() {}\n").unwrap();
            let answer = json!({"changes": {path_to_uri(&file): [
                {"range": range(0, 16, 19), "newText": "renamed"}
            ]}});
            let registry = fake(
                dir.path(),
                "typescript",
                &[
                    reply(1, json!({"capabilities": {"renameProvider": true}})),
                    reply(2, answer),
                ],
            );
            let edits = registry
                .rename_edits(&request(&file, &ws, "foo"))
                .await
                .unwrap();
            assert_eq!(edits.files.len(), 1, "{name}");
            assert!(
                received_contains(dir.path(), &format!("\"languageId\":\"{language_id}\"")).await,
                "{name}"
            );
        }
    }

    fn cold_rust_frames(quiescent: bool) -> Vec<Value> {
        let uri = "file:///w/lib.rs";
        let refs = json!([{"uri": uri, "range": range(0, 3, 6)}]);
        let mut frames = vec![
            reply(1, json!({"capabilities": {"renameProvider": true}})),
            status(quiescent),
        ];
        let polls = if quiescent { 4 } else { 20 };
        for id in 2..2 + polls {
            frames.push(reply(id, refs.clone()));
        }
        if quiescent {
            let answer = json!({"changes": {"file:///w/lib.rs": [
                {"range": range(0, 3, 6), "newText": "renamed"}
            ]}});
            frames.push(reply(6, answer));
        }
        frames
    }

    #[tokio::test]
    #[serial]
    async fn a_cold_rust_server_that_never_settles_writes_no_rename() {
        let _trust = TrustEnv::set(true);
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        let file = ws.join("lib.rs");
        std::fs::write(&file, "fn foo() {}\n").unwrap();
        let registry = fake(dir.path(), "rust", &cold_rust_frames(false));
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        let err = registry
            .rename_inner(&request(&file, &ws, "foo"), deadline)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, RenameFailure::Unavailable(m) if m == nav_rust::INDEXING_MSG),
            "{err:?}"
        );
    }

    #[tokio::test]
    #[serial]
    async fn a_cold_rust_server_that_settles_returns_the_edits() {
        let _trust = TrustEnv::set(true);
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        let file = ws.join("lib.rs");
        std::fs::write(&file, "fn foo() {}\n").unwrap();
        let registry = fake(dir.path(), "rust", &cold_rust_frames(true));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        let edits = registry
            .rename_inner(&request(&file, &ws, "foo"), deadline)
            .await
            .unwrap();
        assert_eq!(edits.files.len(), 1);
        assert_eq!(edits.files[0].1[0].new_text, "renamed");
    }
}
