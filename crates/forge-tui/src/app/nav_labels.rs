//! One-line labels for the code-navigation tool (`lsp`) and the symbol rename: what a person
//! reads at a glance instead of the raw argument JSON.

use super::tool_cards::display_path;
use crate::theme::glyphs::g;
use serde_json::Value;

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// `Definition of add · src/math.ts:3`, `Symbols matching "parse"`; the tool's name when the op
/// is missing or unknown.
pub(crate) fn lsp_label(value: &Value) -> String {
    let op = text(value, "op").unwrap_or_default();
    if op == "symbols" {
        return match text(value, "symbol").or_else(|| text(value, "query")) {
            Some(query) => format!("Symbols matching \"{query}\""),
            None => "Symbols".to_string(),
        };
    }
    let (lead, object) = match op {
        "definition" => ("Definition", "of"),
        "references" => ("References", "to"),
        "implementation" => ("Implementations", "of"),
        "hover" => ("Type", "of"),
        _ => return "lsp".to_string(),
    };
    let what = match text(value, "symbol") {
        Some(symbol) => format!("{lead} {object} {symbol}"),
        None => lead.to_string(),
    };
    let Some(path) = text(value, "path") else {
        return what;
    };
    let path = display_path(path, text(value, "cwd"));
    let at = match value.get("line") {
        Some(Value::Number(n)) => format!("{path}:{n}"),
        Some(Value::String(s)) if !s.trim().is_empty() => format!("{path}:{}", s.trim()),
        _ => path,
    };
    format!("{what} {} {at}", g().sep)
}

/// `add -> sum`; the tool's name when either side is missing.
pub(crate) fn rename_label(value: &Value) -> String {
    match (text(value, "symbol"), text(value, "new_name")) {
        (Some(from), Some(to)) => format!("{from} -> {to}"),
        _ => "rename_symbol".to_string(),
    }
}

/// The files a finished rename touched, from its result's first line
/// (`renamed add -> sum: 6 edits in 4 files`).
pub(crate) fn renamed_files(summary: &str) -> Option<usize> {
    let line = summary.lines().next()?;
    let rest = line.strip_prefix("renamed ")?;
    let (_, counts) = rest.rsplit_once(": ")?;
    let (_, files) = counts.split_once(" in ")?;
    files.split_whitespace().next()?.parse().ok()
}

/// A rename's label with its file count once the result is known: `add -> sum · 4 files`.
pub(crate) fn with_files(label: String, summary: &str) -> String {
    match renamed_files(summary) {
        Some(1) => format!("{label} {} 1 file", g().sep),
        Some(n) => format!("{label} {} {n} files", g().sep),
        None => label,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lsp_ops_read_as_sentences() {
        let at = |op: &str, symbol: &str| {
            lsp_label(&json!({"op": op, "path": "src/math.ts", "line": 3, "symbol": symbol}))
        };
        assert_eq!(at("definition", "add"), "Definition of add · src/math.ts:3");
        assert_eq!(at("references", "add"), "References to add · src/math.ts:3");
        assert_eq!(
            at("implementation", "Shape"),
            "Implementations of Shape · src/math.ts:3"
        );
        assert_eq!(at("hover", "add"), "Type of add · src/math.ts:3");
        assert_eq!(
            lsp_label(&json!({"op": "symbols", "path": "src/a.ts", "symbol": "parse"})),
            "Symbols matching \"parse\""
        );
        assert_eq!(
            lsp_label(&json!({"op": "symbols", "query": "parse"})),
            "Symbols matching \"parse\""
        );
    }

    #[test]
    fn missing_arguments_fall_back_without_panicking() {
        assert_eq!(lsp_label(&json!({})), "lsp");
        assert_eq!(lsp_label(&json!({"op": "teleport", "symbol": "a"})), "lsp");
        assert_eq!(lsp_label(&json!({"op": "definition"})), "Definition");
        assert_eq!(
            lsp_label(&json!({"op": "definition", "symbol": "add"})),
            "Definition of add"
        );
        assert_eq!(
            lsp_label(&json!({"op": "hover", "path": "a.ts"})),
            "Type · a.ts"
        );
        assert_eq!(lsp_label(&json!({"op": "symbols"})), "Symbols");
        assert_eq!(rename_label(&json!({"symbol": "add"})), "rename_symbol");
    }

    #[test]
    fn rename_label_gains_the_file_count_from_the_result() {
        let args = json!({"path": "a.ts", "line": 2, "symbol": "add", "new_name": "sum"});
        let label = rename_label(&args);
        assert_eq!(label, "add -> sum");
        assert_eq!(
            with_files(label.clone(), "renamed add -> sum: 6 edits in 4 files"),
            "add -> sum · 4 files"
        );
        assert_eq!(
            with_files(label.clone(), "renamed add -> sum: 1 edit in 1 file"),
            "add -> sum · 1 file"
        );
        assert_eq!(with_files(label.clone(), "error: no symbol"), label);
        assert_eq!(with_files(label.clone(), ""), label);
    }
}
