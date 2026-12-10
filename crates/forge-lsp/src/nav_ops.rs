//! Request building and answer parsing for the nav ops that are not tied to one language.

use serde_json::{json, Value};

use crate::nav::{parse_hover, parse_locations, NavOp, NavPayload};
use crate::position::{uri_to_path, Located};
use crate::server::{LspServer, NavError};

/// Rows `workspace/symbol` answers are cut to before they reach the tool.
pub const MAX_SYMBOLS: usize = 200;
/// How often an unsettled answer is asked again while the server is still loading.
const INDEX_POLL: std::time::Duration = std::time::Duration::from_millis(250);
/// Polls after which a server that has reported neither progress nor a status is taken at its word.
const SILENT_POLLS: u32 = 8;
const COLD_RETRIES: usize = 6;
const COLD_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolHit {
    pub name: String,
    pub kind: &'static str,
    pub container: Option<String>,
    pub uri: String,
    pub path: Option<std::path::PathBuf>,
    /// 1-based.
    pub line: u32,
}

pub(crate) async fn request_op(
    server: &mut LspServer,
    op: NavOp,
    uri: &str,
    located: &Located,
    query: &str,
    deadline: tokio::time::Instant,
) -> Result<Value, NavError> {
    if op == NavOp::Symbols {
        let params = json!({ "query": query });
        return server.request("workspace/symbol", params, deadline).await;
    }
    let mut params = json!({
        "textDocument": { "uri": uri },
        "position": { "line": located.line0, "character": located.col16 }
    });
    let method = match op {
        NavOp::Definition => "textDocument/definition",
        NavOp::Implementation => "textDocument/implementation",
        NavOp::Hover => "textDocument/hover",
        NavOp::References => {
            params["context"] = json!({ "includeDeclaration": true });
            "textDocument/references"
        }
        NavOp::Symbols => unreachable!("handled above"),
    };
    server.request(method, params, deadline).await
}

/// The first requests after `didOpen` on a cold tsserver are answered before it has loaded the
/// program, so a use of an imported name resolves to its own import line. Retry a few times while
/// a `definition` answers with an import line of the file it was asked in.
pub(crate) async fn request_cold_ts(
    server: &mut LspServer,
    op: NavOp,
    uri: &str,
    located: &Located,
    query: &str,
    text: &str,
    deadline: tokio::time::Instant,
) -> Result<Value, NavError> {
    let _ = request_op(server, NavOp::Hover, uri, located, "", deadline).await;
    let mut value = request_op(server, op, uri, located, query, deadline).await?;
    for _ in 0..COLD_RETRIES {
        let only_import = op == NavOp::Definition
            && matches!(parse_locations(&value).as_slice(),
                [only] if only.uri == uri && text
                    .lines()
                    .nth(only.line as usize - 1)
                    .is_some_and(|line| line.trim_start().starts_with("import ")));
        if !only_import || tokio::time::Instant::now() >= deadline {
            break;
        }
        tokio::time::sleep(COLD_RETRY_WAIT).await;
        value = request_op(server, op, uri, located, query, deadline).await?;
    }
    Ok(value)
}

/// Re-ask while the server is still loading. Returns the last answer and whether the server had
/// settled when it was given.
///
/// A warm server's non-empty answer is final. A newly started rust-analyzer's first answer is
/// not: before it has loaded the workspace it says "nothing", and while the standard library is
/// still loading it leaves out uses it cannot type yet. So that one is asked again until the
/// server has been quiet for [`crate::nav_rust::QUIET_POLLS`] polls.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn settle(
    server: &mut LspServer,
    op: NavOp,
    uri: &str,
    located: &Located,
    query: &str,
    deadline: tokio::time::Instant,
    mut payload: NavPayload,
    cold_rust: bool,
) -> (NavPayload, bool) {
    let quiet_polls = crate::nav_rust::QUIET_POLLS;
    let mut quiet = if cold_rust { 0 } else { quiet_polls };
    let mut silent = 0;
    loop {
        // A server that never reports its state cannot be waited on.
        if silent == SILENT_POLLS {
            quiet = quiet_polls;
        }
        let loading = server.is_indexing() || quiet < quiet_polls;
        let provisional = cold_rust || payload_is_empty(&payload);
        if !loading || !provisional || tokio::time::Instant::now() >= deadline {
            return (payload, !loading);
        }
        tokio::time::sleep(INDEX_POLL).await;
        match request_op(server, op, uri, located, query, deadline).await {
            Ok(next) => payload = parse_payload(op, &next),
            Err(_) => return (payload, false),
        }
        quiet = if server.has_settled_once() {
            quiet + 1
        } else {
            0
        };
        silent = if server.reports_state() {
            0
        } else {
            silent + 1
        };
    }
}

pub(crate) fn parse_payload(op: NavOp, value: &Value) -> NavPayload {
    match op {
        NavOp::Hover => NavPayload::Hover(parse_hover(value)),
        NavOp::Symbols => NavPayload::Symbols(parse_symbols(value)),
        _ => NavPayload::Locations(parse_locations(value)),
    }
}

pub(crate) fn payload_is_empty(payload: &NavPayload) -> bool {
    match payload {
        NavPayload::Locations(found) => found.is_empty(),
        NavPayload::Hover(text) => text.is_none(),
        NavPayload::Symbols(found) => found.is_empty(),
    }
}

fn kind_name(kind: u64) -> &'static str {
    match kind {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        15 => "string",
        16 => "number",
        17 => "boolean",
        18 => "array",
        19 => "object",
        20 => "key",
        21 => "null",
        22 => "enum-member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type-parameter",
        _ => "symbol",
    }
}

/// `SymbolInformation[] | WorkspaceSymbol[] | null`.
pub(crate) fn parse_symbols(value: &Value) -> Vec<SymbolHit> {
    let Value::Array(items) = value else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let location = item.get("location")?;
            let uri = location.get("uri")?.as_str()?;
            let line = location
                .get("range")
                .and_then(|range| range.get("start")?.get("line")?.as_u64())
                .map_or(1, |line| line as u32 + 1);
            Some(SymbolHit {
                name: item.get("name")?.as_str()?.to_string(),
                kind: kind_name(item.get("kind").and_then(Value::as_u64).unwrap_or(0)),
                container: item
                    .get("containerName")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .map(str::to_string),
                uri: uri.to_string(),
                path: uri_to_path(uri),
                line,
            })
        })
        .take(MAX_SYMBOLS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbols_parse_both_shapes_and_skip_junk() {
        let value = json!([
            {"name": "helper", "kind": 12, "containerName": "util",
             "location": {"uri": "file:///w/util.ts", "range": {"start": {"line": 4, "character": 0}, "end": {"line": 6, "character": 1}}}},
            {"name": "Box", "kind": 5, "location": {"uri": "file:///w/box.ts"}},
            {"kind": 5, "location": {"uri": "file:///w/x.ts"}},
        ]);
        let found = parse_symbols(&value);
        assert_eq!(found.len(), 2);
        assert_eq!(
            (found[0].name.as_str(), found[0].kind, found[0].line),
            ("helper", "function", 5)
        );
        assert_eq!(found[0].container.as_deref(), Some("util"));
        assert_eq!((found[1].kind, found[1].line), ("class", 1));
        assert!(parse_symbols(&Value::Null).is_empty());
    }

    #[test]
    fn symbols_are_capped() {
        let many: Vec<Value> = (0..MAX_SYMBOLS + 50)
            .map(|n| json!({"name": format!("s{n}"), "kind": 13, "location": {"uri": "file:///a.ts"}}))
            .collect();
        assert_eq!(parse_symbols(&Value::Array(many)).len(), MAX_SYMBOLS);
    }
}
