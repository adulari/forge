//! The `lsp` tool: definition, implementation, hover, references and workspace symbols from a language
//! server (Python; Rust, TypeScript and JavaScript in a trusted project).
//!
//! `ReadOnly`. The model names a position as path + 1-based line + the identifier as written;
//! Forge works out the UTF-16 column. A definition that lands outside the workspace (installed
//! packages, the stdlib) comes back with its body inlined, because `read_file` cannot reach it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use forge_lsp::nav::{Location, NavFailure, NavOp, NavPayload, NavRequest, NavResult};
use forge_lsp::nav_ops::SymbolHit;
use forge_lsp::LspRegistry;
use forge_types::SideEffect;
use serde_json::{json, Value};

use crate::{str_arg, Tool, ToolError, ToolRegistry};

/// Lines of a library definition's body that are inlined.
const INLINE_LINES: usize = 40;
const INLINE_BYTES: usize = 2560;
/// Lines shown for a definition inside the workspace; `read_file` gets the rest.
const WORKSPACE_WINDOW: usize = 3;
const MAX_DEFINITIONS: usize = 3;
const MAX_REFERENCE_ROWS: usize = 40;
const REFERENCE_LINE_CHARS: usize = 120;
const MAX_SYMBOL_ROWS: usize = 40;
const OUTPUT_CAP: usize = 6 * 1024;

type PathAllowed = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

pub struct LspTool {
    lsp: Arc<LspRegistry>,
    path_allowed: PathAllowed,
}

/// Register `lsp` (deferred unless `mesh.lean_core_extra` lists it). `path_allowed` is the
/// session's read_file rule check: inlined source counts as a read.
pub fn register(
    tools: &mut ToolRegistry,
    lsp: Arc<LspRegistry>,
    path_allowed: impl Fn(&Path) -> bool + Send + Sync + 'static,
) {
    tools.register(Box::new(LspTool {
        lsp,
        path_allowed: Arc::new(path_allowed),
    }));
}

fn workspace() -> PathBuf {
    crate::SESSION_WORKSPACE
        .try_with(Clone::clone)
        .ok()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

fn shown(path: &Path, workspace: &Path) -> String {
    path.strip_prefix(workspace)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn clip(line: &str, chars: usize) -> String {
    let line = line.trim();
    match line.char_indices().nth(chars) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_string(),
    }
}

fn read_lines(path: &Path) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(text.lines().map(str::to_string).collect())
}

impl LspTool {
    fn definitions(&self, found: &[Location], workspace: &Path) -> String {
        if found.is_empty() {
            return "no definition found".to_string();
        }
        let mut out = String::new();
        for location in found.iter().take(MAX_DEFINITIONS) {
            let Some(path) = &location.path else {
                out.push_str(&format!("{} (not a file; nothing to read)\n", location.uri));
                continue;
            };
            let label = shown(path, workspace);
            out.push_str(&format!("{label}:{}:{}\n", location.line, location.col));
            if !(self.path_allowed)(path) {
                out.push_str("  (source withheld by path rules)\n");
                continue;
            }
            let Some(lines) = read_lines(path) else {
                out.push_str("  (file not readable)\n");
                continue;
            };
            if path.starts_with(workspace) {
                let from = location.line as usize;
                for (offset, text) in lines
                    .iter()
                    .skip(from - 1)
                    .take(WORKSPACE_WINDOW)
                    .enumerate()
                {
                    out.push_str(&format!("  {:>5}  {text}\n", from + offset));
                }
                let end = (location.body_end as usize).min(from + 79).max(from);
                out.push_str(&format!(
                    "  read_file {label} start_line={from} end_line={end}\n"
                ));
            } else {
                let start = location.body_start.max(1) as usize;
                let end = (location.body_end as usize).min(start + INLINE_LINES - 1);
                let mut used = 0;
                for (offset, text) in lines
                    .iter()
                    .skip(start - 1)
                    .take(end + 1 - start)
                    .enumerate()
                {
                    used += text.len() + 1;
                    if used > INLINE_BYTES {
                        out.push_str("  …\n");
                        break;
                    }
                    out.push_str(&format!("  {:>5}  {text}\n", start + offset));
                }
            }
        }
        if found.len() > MAX_DEFINITIONS {
            out.push_str(&format!(
                "[{} more definitions not shown]\n",
                found.len() - MAX_DEFINITIONS
            ));
        }
        out
    }

    fn references(&self, found: &[Location], symbol: &str, workspace: &Path) -> String {
        if found.is_empty() {
            return "no references found".to_string();
        }
        let mut by_file: Vec<(PathBuf, Vec<&Location>)> = Vec::new();
        for location in found {
            let Some(path) = &location.path else { continue };
            match by_file.iter_mut().find(|(file, _)| file == path) {
                Some((_, rows)) => rows.push(location),
                None => by_file.push((path.clone(), vec![location])),
            }
        }
        let total_files = by_file.len();
        let mut out = String::new();
        let mut shown_rows = 0;
        let mut cache: HashMap<PathBuf, Option<Vec<String>>> = HashMap::new();
        'files: for (path, rows) in &by_file {
            out.push_str(&format!("{}\n", shown(path, workspace)));
            let allowed = (self.path_allowed)(path);
            let lines = cache.entry(path.clone()).or_insert_with(|| {
                if allowed {
                    read_lines(path)
                } else {
                    None
                }
            });
            for location in rows {
                if shown_rows == MAX_REFERENCE_ROWS {
                    break 'files;
                }
                shown_rows += 1;
                let source = lines
                    .as_ref()
                    .and_then(|lines| lines.get(location.line as usize - 1))
                    .map(|text| clip(text, REFERENCE_LINE_CHARS))
                    .unwrap_or_default();
                let is_def = ["def ", "class ", "async def "]
                    .iter()
                    .any(|kw| source.starts_with(&format!("{kw}{symbol}")));
                let tag = if is_def { " (def)" } else { "" };
                out.push_str(&format!(
                    "  L{}:{} {source}{tag}\n",
                    location.line, location.col
                ));
            }
        }
        if found.len() > shown_rows {
            out.push_str(&format!(
                "[{shown_rows} of {} refs in {total_files} files shown; narrow with search]\n",
                found.len()
            ));
        }
        out
    }

    fn symbols(&self, found: &[SymbolHit], workspace: &Path) -> String {
        if found.is_empty() {
            return "no symbols found".to_string();
        }
        let mut out = String::new();
        let mut withheld = 0;
        let mut shown_rows = 0;
        for hit in found {
            let Some(path) = &hit.path else { continue };
            if !(self.path_allowed)(path) {
                withheld += 1;
                continue;
            }
            if shown_rows == MAX_SYMBOL_ROWS {
                continue;
            }
            shown_rows += 1;
            let container = hit
                .container
                .as_deref()
                .map(|name| format!(" (in {name})"))
                .unwrap_or_default();
            out.push_str(&format!(
                "{}:{} {} {}{container}\n",
                shown(path, workspace),
                hit.line,
                hit.kind,
                hit.name
            ));
        }
        let listed = found.len() - withheld;
        if listed > shown_rows {
            out.push_str(&format!(
                "[{shown_rows} of {listed} symbols shown; narrow the query]\n"
            ));
        }
        if withheld > 0 {
            out.push_str(&format!("[{withheld} symbols withheld by path rules]\n"));
        }
        out
    }

    fn render(&self, req: &NavRequest<'_>, result: NavResult, workspace: &Path) -> String {
        let origin = format!("{}:{}", shown(req.path, workspace), req.line);
        let mut out = if req.op == NavOp::Symbols {
            format!(
                "[lsp:{}] symbols matching `{}` in the project of {}\n",
                result.server,
                req.symbol,
                shown(req.path, workspace)
            )
        } else {
            format!(
                "[lsp:{}] {} of `{}` ← {origin}\n",
                result.server,
                req.op.label(),
                req.symbol
            )
        };
        if let Some(line) = result.moved_to {
            out.push_str(&format!(
                "(symbol found on line {line}, not {})\n",
                req.line
            ));
        }
        match &result.payload {
            NavPayload::Locations(found) if req.op == NavOp::References => {
                out.push_str(&self.references(found, req.symbol, workspace));
            }
            NavPayload::Locations(found) => out.push_str(&self.definitions(found, workspace)),
            NavPayload::Hover(Some(text)) => {
                out.push_str(text);
                out.push('\n');
            }
            NavPayload::Hover(None) => out.push_str("no hover information\n"),
            NavPayload::Symbols(found) => out.push_str(&self.symbols(found, workspace)),
        }
        if let Some(note) = result.note {
            out.push_str(&format!("[{note}]\n"));
        }
        if out.len() > OUTPUT_CAP {
            let mut cut = OUTPUT_CAP;
            while !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
            out.push_str("\n[output truncated]\n");
        }
        out
    }
}

#[async_trait]
impl Tool for LspTool {
    fn name(&self) -> &str {
        "lsp"
    }

    fn description(&self) -> &str {
        "Semantic code navigation via the language server (Python; Rust, TypeScript and JavaScript in a trusted project). Symbol \
         questions — where is it defined/implemented, who uses it, what is its type/signature → lsp; \
         literal text/regex → search. Give path + line + symbol (the identifier exactly as written \
         on that line); never a column. definition and hover also resolve into installed libraries \
         and the stdlib and return the source inline. symbols finds declarations by name across the \
         project: symbol is the query, path any file in it, line not needed. Read-only."
    }

    fn side_effect(&self) -> SideEffect {
        SideEffect::ReadOnly
    }

    fn schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "op": { "type": "string", "enum": ["definition", "implementation", "hover", "references", "symbols"] },
                "path": { "type": "string", "description": "File the symbol is written in (for symbols: any file of the project)." },
                "line": { "type": "integer", "minimum": 1, "description": "1-based line of the symbol (not needed for symbols)." },
                "symbol": { "type": "string", "description": "The identifier exactly as written on that line (for symbols: the name query)." },
                "occurrence": { "type": "integer", "minimum": 1, "description": "Which occurrence on the line. Default 1." }
            },
            "required": ["op", "path", "symbol"]
        })
    }

    async fn run(&self, args: &Value) -> Result<String, ToolError> {
        let op = match str_arg(args, "op")? {
            "definition" => NavOp::Definition,
            "implementation" => NavOp::Implementation,
            "hover" => NavOp::Hover,
            "references" => NavOp::References,
            "symbols" => NavOp::Symbols,
            other => {
                return Err(ToolError::BadArgs(format!(
                    "unknown op '{other}' (expected definition|implementation|hover|references|symbols)"
                )))
            }
        };
        let path = str_arg(args, "path")?;
        let symbol = str_arg(args, "symbol")?;
        let line = match args.get("line").and_then(Value::as_u64) {
            Some(line) if line >= 1 => line,
            _ if op == NavOp::Symbols => 1,
            _ => return Err(ToolError::BadArgs("expected integer 'line' >= 1".into())),
        };
        let occurrence = args
            .get("occurrence")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let workspace = workspace();
        let path = {
            let path = Path::new(path);
            if path.is_absolute() {
                path.to_path_buf()
            } else {
                workspace.join(path)
            }
        };
        let request = NavRequest {
            op,
            path: &path,
            workspace: &workspace,
            line: line as u32,
            symbol,
            occurrence: occurrence as usize,
        };
        match self.lsp.navigate(&request).await {
            Ok(result) => Ok(self.render(&request, result, &workspace)),
            Err(NavFailure::Unavailable(reason)) => {
                Ok(format!("[lsp:unavailable] {reason} — use search/read_file"))
            }
            Err(NavFailure::TimedOut(secs)) => Ok(format!(
                "[lsp:timeout] timed out after {secs}s (server cancelled) — use search"
            )),
            Err(NavFailure::Failed(message)) => {
                Ok(format!("[lsp:error] {message} — use search/read_file"))
            }
            Err(NavFailure::BadPosition(message)) => Err(ToolError::Failed(message)),
        }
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

    fn tool(dir: &Path, answer: Value, allowed: bool) -> LspTool {
        tool_for(dir, "python", answer, allowed)
    }

    fn tool_for(dir: &Path, lang: &str, answer: Value, allowed: bool) -> LspTool {
        let replay = dir.join("replay");
        let mut frames = vec![json!({"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}})];
        if lang == "typescript" {
            // A cold tsserver gets a throwaway hover before the real request.
            frames.push(json!({"jsonrpc":"2.0","id":2,"result":null}));
        }
        let answer_id = frames.len() + 1;
        frames.push(json!({"jsonrpc":"2.0","id":answer_id,"result":answer}));
        std::fs::write(&replay, frames.iter().flat_map(frame).collect::<Vec<u8>>()).unwrap();
        let mut config = LspConfig::default();
        config.servers.insert(
            lang.into(),
            LspServerEntry {
                command: "/bin/sh".into(),
                args: vec![
                    "-c".into(),
                    format!("cat {}; exec sleep 30", replay.display()),
                ],
            },
        );
        LspTool {
            lsp: Arc::new(LspRegistry::from_config_nav(&config)),
            path_allowed: Arc::new(move |_| allowed),
        }
    }

    fn link(uri: &str, start: u32, end: u32) -> Value {
        json!({
            "targetUri": uri,
            "targetRange": {"start": {"line": start, "character": 0}, "end": {"line": end, "character": 0}},
            "targetSelectionRange": {"start": {"line": start, "character": 4}, "end": {"line": start, "character": 9}}
        })
    }

    async fn call(tool: &LspTool, workspace: &Path, args: Value) -> Result<String, ToolError> {
        crate::SESSION_WORKSPACE
            .scope(workspace.to_path_buf(), tool.run(&args))
            .await
    }

    fn args(op: &str, line: u32, symbol: &str) -> Value {
        json!({"op": op, "path": "main.py", "line": line, "symbol": symbol})
    }

    #[tokio::test]
    async fn out_of_workspace_definition_inlines_its_body_unless_paths_deny_it() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("ws");
        let lib = dir.path().join("site").join("lib.py");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(lib.parent().unwrap()).unwrap();
        std::fs::write(workspace.join("main.py"), "import lib\nlib.dumps(1)\n").unwrap();
        let body: String = (1..=60).map(|n| format!("line{n}\n")).collect();
        std::fs::write(&lib, body).unwrap();
        let uri = format!("file://{}", lib.display());
        let answer = json!([link(&uri, 4, 59)]);

        let allowed = tool(dir.path(), answer.clone(), true);
        let out = call(&allowed, &workspace, args("definition", 2, "lib.dumps"))
            .await
            .unwrap();
        assert!(
            out.starts_with("[lsp:sh] definition of `lib.dumps` ← main.py:2\n"),
            "{out}"
        );
        assert!(out.contains("line5"), "{out}");
        assert!(
            out.contains("line44") && !out.contains("line45"),
            "40 lines max: {out}"
        );
        drop(allowed);

        let denied = tool(dir.path(), answer, false);
        let out = call(&denied, &workspace, args("definition", 2, "lib.dumps"))
            .await
            .unwrap();
        assert!(
            out.contains("source withheld by path rules") && !out.contains("line5"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn in_workspace_definitions_obey_the_path_rules_too() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().to_path_buf();
        std::fs::write(workspace.join("main.py"), "from secrets import KEY\nKEY\n").unwrap();
        std::fs::write(workspace.join("secrets.pem"), "KEY = 'hunter2'\n").unwrap();
        let uri = format!("file://{}", workspace.join("secrets.pem").display());
        let answer = json!([link(&uri, 0, 0)]);
        let denied = LspTool {
            path_allowed: Arc::new(|p| p.extension().is_none_or(|e| e != "pem")),
            ..tool(dir.path(), answer, true)
        };
        let out = call(&denied, &workspace, args("definition", 2, "KEY"))
            .await
            .unwrap();
        assert!(out.contains("secrets.pem:1:5"), "{out}");
        assert!(out.contains("source withheld by path rules"), "{out}");
        assert!(
            !out.contains("hunter2") && !out.contains("read_file"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn references_group_by_file_and_cap_rows() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().to_path_buf();
        let text: String = (0..60).map(|n| format!("x{n} = f()\n")).collect();
        std::fs::write(workspace.join("main.py"), format!("def f(): ...\n{text}")).unwrap();
        let uri = format!("file://{}", workspace.join("main.py").display());
        let refs: Vec<Value> = (0..50)
            .map(|n| json!({"uri": uri, "range": {"start": {"line": n + 1, "character": 5}, "end": {"line": n + 1, "character": 6}}}))
            .collect();
        let tool = tool(dir.path(), Value::Array(refs), true);
        let out = call(&tool, &workspace, args("references", 1, "f"))
            .await
            .unwrap();
        assert!(out.contains("main.py\n  L2:6 x0 = f()"), "{out}");
        assert!(
            out.contains("[40 of 50 refs in 1 files shown; narrow with search]"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn failures_are_reported_with_the_unavailable_header() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.py"), "a = 1\n").unwrap();
        let mut config = LspConfig::default();
        config.servers.insert(
            "python".into(),
            LspServerEntry {
                command: "/nonexistent/ty".into(),
                args: vec![],
            },
        );
        let missing = LspTool {
            lsp: Arc::new(LspRegistry::from_config_nav(&config)),
            path_allowed: Arc::new(|_| true),
        };
        let out = call(&missing, dir.path(), args("hover", 1, "a"))
            .await
            .unwrap();
        assert!(
            out.starts_with("[lsp:unavailable]") && out.ends_with("use search/read_file"),
            "{out}"
        );

        let err = call(&missing, dir.path(), args("hover", 1, "zzz"))
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("symbol 'zzz' not on line 1"),
            "{err}"
        );
    }

    fn ts_tool(dir: &Path, answer: Value, allowed: bool) -> LspTool {
        tool_for(dir, "typescript", answer, allowed)
    }

    fn ts_args(op: &str, line: u32, symbol: &str) -> Value {
        json!({"op": op, "path": "src/app.ts", "line": line, "symbol": symbol})
    }

    fn ts_project(dir: &Path) -> PathBuf {
        let workspace = dir.join("ws");
        std::fs::create_dir_all(workspace.join("src")).unwrap();
        std::fs::write(workspace.join("tsconfig.json"), "{}").unwrap();
        std::fs::write(
            workspace.join("src/app.ts"),
            "import { helper } from './util';\nhelper();\n",
        )
        .unwrap();
        std::fs::write(
            workspace.join("src/util.ts"),
            "export function helper() {}\n",
        )
        .unwrap();
        workspace
    }

    #[tokio::test]
    async fn typescript_needs_trust_and_names_forge_trust() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let workspace = ts_project(dir.path());
        std::env::remove_var(forge_config::project_trust::TRUST_ENV);
        let tool = ts_tool(dir.path(), Value::Null, true);
        let out = call(&tool, &workspace, ts_args("definition", 2, "helper"))
            .await
            .unwrap();
        assert!(
            out.starts_with("[lsp:unavailable]") && out.contains("forge trust"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn typescript_definition_symbols_and_implementation_render() {
        let _gate = GATE.lock().await;
        std::env::set_var(forge_config::project_trust::TRUST_ENV, "1");
        let dir = tempfile::tempdir().unwrap();
        let workspace = ts_project(dir.path());
        let util = format!("file://{}", workspace.join("src/util.ts").display());
        let loc = json!([{"uri": util, "range": {"start": {"line": 0, "character": 16}, "end": {"line": 0, "character": 22}}}]);

        let tool_def = ts_tool(dir.path(), loc.clone(), true);
        let out = call(&tool_def, &workspace, ts_args("definition", 2, "helper")).await;
        let out = out.unwrap();
        assert!(
            out.contains("definition of `helper` ← src/app.ts:2")
                && out.contains("src/util.ts:1:17")
                && out.contains("export function helper"),
            "{out}"
        );
        drop(tool_def);

        let tool_impl = ts_tool(dir.path(), loc, true);
        let out = call(
            &tool_impl,
            &workspace,
            ts_args("implementation", 2, "helper"),
        )
        .await
        .unwrap();
        assert!(
            out.contains("implementation of `helper`") && out.contains("src/util.ts:1:17"),
            "{out}"
        );
        drop(tool_impl);

        let hits: Vec<Value> = (0..45)
            .map(|n| {
                let file = if n == 3 { "secret.pem" } else { "util.ts" };
                json!({"name": format!("helper{n}"), "kind": 12, "containerName": "util",
                    "location": {"uri": format!("file://{}", workspace.join("src").join(file).display()),
                    "range": {"start": {"line": n, "character": 0}, "end": {"line": n, "character": 1}}}})
            })
            .collect();
        let tool_sym = LspTool {
            path_allowed: Arc::new(|p| p.extension().is_none_or(|e| e != "pem")),
            ..ts_tool(dir.path(), Value::Array(hits), true)
        };
        let args = json!({"op": "symbols", "path": "src/app.ts", "symbol": "helper"});
        let out = call(&tool_sym, &workspace, args).await.unwrap();
        std::env::remove_var(forge_config::project_trust::TRUST_ENV);
        assert!(
            out.starts_with("[lsp:sh] symbols matching `helper` in the project of src/app.ts\n"),
            "{out}"
        );
        assert!(
            out.contains("src/util.ts:1 function helper0 (in util)\n"),
            "{out}"
        );
        assert!(
            !out.contains("secret.pem") && !out.contains("helper3 "),
            "{out}"
        );
        assert!(
            out.contains("[40 of 44 symbols shown; narrow the query]"),
            "{out}"
        );
        assert!(out.contains("[1 symbols withheld by path rules]"), "{out}");
    }

    #[tokio::test]
    async fn symbols_does_not_need_a_line_and_other_ops_still_do() {
        let _gate = GATE.lock().await;
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.py"), "a = 1\n").unwrap();
        let tool = tool(dir.path(), json!([]), true);
        let err = call(
            &tool,
            dir.path(),
            json!({"op": "hover", "path": "main.py", "symbol": "a"}),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("'line'"), "{err}");
        let out = call(
            &tool,
            dir.path(),
            json!({"op": "symbols", "path": "main.py", "symbol": "a"}),
        )
        .await
        .unwrap();
        assert!(out.contains("no symbols found"), "{out}");
    }

    #[test]
    fn output_is_capped() {
        let tool = LspTool {
            lsp: Arc::new(LspRegistry::from_config_nav(&LspConfig::default())),
            path_allowed: Arc::new(|_| true),
        };
        let request = NavRequest {
            op: NavOp::Hover,
            path: Path::new("/w/a.py"),
            workspace: Path::new("/w"),
            line: 1,
            symbol: "a",
            occurrence: 1,
        };
        let result = NavResult {
            server: "ty".into(),
            payload: NavPayload::Hover(Some("é".repeat(10_000))),
            note: None,
            moved_to: None,
        };
        let out = tool.render(&request, result, Path::new("/w"));
        assert!(out.len() < OUTPUT_CAP + 40 && out.ends_with("[output truncated]\n"));
    }
}
