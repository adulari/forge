//! Semantic rename: ask the language server for the edits, and apply them to text in memory.
//!
//! The server only answers (`textDocument/rename`); writing files, confinement and path rules
//! belong to the caller. A server-side refusal (`prepareRename`, an error reply) is a
//! [`RenameFailure::Refused`] carrying the server's own message.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::time::timeout_at;

use crate::nav::{nav_root, NAV_LANGS};
use crate::nav_rust;
use crate::position::{locate_symbol, uri_to_path};
use crate::registry::{
    arm_idle_timer, global_permits, initialization_options_for, lang_from_ext, path_to_uri,
    uses_rust_analyzer_profile, LspRegistry,
};
use crate::server::{LspServer, NavError};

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
        let lang = lang_from_ext(req.path)
            .filter(|lang| NAV_LANGS.contains(lang))
            .ok_or_else(|| RenameFailure::Unavailable(nav_rust::UNSUPPORTED_MSG.into()))?;
        let text = std::fs::read_to_string(req.path).map_err(|error| {
            RenameFailure::Failed(format!("cannot read {}: {error}", req.path.display()))
        })?;
        let located =
            locate_symbol(&text, req.line, req.symbol, req.occurrence).map_err(|error| {
                RenameFailure::BadPosition(format!(
                    "symbol '{}' not on line {} {error}",
                    req.symbol, req.line
                ))
            })?;
        let root = nav_root(req.path, req.workspace);
        nav_rust::gate(lang, &root, forge_config::project_trust::is_trusted)
            .map_err(RenameFailure::Unavailable)?;
        let (cmd, args) = self.nav_server(lang).map_err(RenameFailure::Unavailable)?;
        let server_name = Path::new(&cmd)
            .file_stem()
            .map_or_else(|| cmd.clone(), |stem| stem.to_string_lossy().into_owned());
        let ttl = self.idle_ttl();
        let rust_profile = uses_rust_analyzer_profile(lang, &cmd);
        let Some(entry) = self.slot_for((lang.to_string(), root.clone()), ttl).await else {
            return Err(RenameFailure::Unavailable(
                "all language-server slots are busy".into(),
            ));
        };
        let mut slot = timeout_at(deadline, entry.clone().lock_owned())
            .await
            .map_err(|_| {
                RenameFailure::Unavailable("language server is busy with another request".into())
            })?;
        let generation = slot.touch();
        arm_idle_timer(&mut slot, entry.clone(), generation, ttl);

        if slot.server.is_none() {
            let now = Instant::now();
            if let Some(reason) = slot.abandoned.clone() {
                return Err(RenameFailure::Unavailable(reason));
            }
            if slot.cooling_down(now) {
                return Err(RenameFailure::Unavailable(format!(
                    "{lang} language server is recovering from a previous failure"
                )));
            }
            let Ok(permit) = global_permits().clone().try_acquire_owned() else {
                return Err(RenameFailure::Unavailable(
                    "the language-server capacity is full".into(),
                ));
            };
            slot.permit = Some(permit);
            let mut server = match LspServer::spawn_with_memory_limit(
                &cmd,
                &args,
                self.memory_limit_bytes(),
                rust_profile,
            )
            .await
            {
                Ok(server) => server,
                Err(error) => {
                    slot.record_failure(now);
                    return Err(RenameFailure::Unavailable(format!(
                        "could not start `{cmd}`: {error}"
                    )));
                }
            };
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let options = initialization_options_for(rust_profile);
            if let Err(error) = server
                .initialize_nav(&path_to_uri(&root), remaining, options)
                .await
            {
                slot.record_failure(now);
                return Err(RenameFailure::Unavailable(format!(
                    "{lang} language server initialization failed: {error}"
                )));
            }
            slot.server = Some(server);
        }

        let uri = path_to_uri(req.path);
        let server = slot.server.as_mut().expect("server set above");
        let sync = async {
            server.resync_from_disk().await?;
            server.sync_if_changed(&uri, lang, &text).await
        };
        let synced = match timeout_at(deadline, sync).await {
            Ok(done) => done,
            Err(_) => {
                slot.record_failure(Instant::now());
                return Err(RenameFailure::Unavailable(
                    "language server stopped accepting documents (killed)".into(),
                ));
            }
        };
        let server = slot.server.as_mut().expect("server set above");
        if let Err(error) = synced {
            slot.record_failure(Instant::now());
            return Err(RenameFailure::Unavailable(format!(
                "{lang} language server failed: {error}"
            )));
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
        let timeout_secs = RENAME_BUDGET.as_secs();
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
        if lang == "rust" && slot.server.as_ref().is_some_and(LspServer::is_indexing) {
            return Err(RenameFailure::Unavailable(nav_rust::INDEXING_MSG.into()));
        }
        let files = parse_workspace_edit(&answer).map_err(RenameFailure::Refused)?;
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
}
