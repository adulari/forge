# `lsp` and `rename_symbol` on navigation-heavy tasks, January 2027

## Decision rule, written before the first run

Suite: `crates/forge-cli/tests/fixtures/nav-suite`. Same pinned model in every arm, 3 attempts per
task. Arms: `off` (`FORGE_HARNESS__LSP_NAV=false`), `deferred` (`=true`), and, only if the model
never calls a deferred tool, `promoted` (`=true` with
`mesh.lean_core_extra = ["lsp", "rename_symbol"]`; `lsp` alone cannot help the rename tasks).

Default-on needs all of these, comparing an arm with `off` on the same tasks:

1. **Used:** `lsp` or `rename_symbol` is called in at least a third of the attempts. An arm that does
   not use the tools cannot show a win, whatever its other numbers are.
2. **Solve rate:** not lower than `off`.
3. **A win:** at least two more solved attempts out of every nine, or the median input tokens or the
   median agent wall time at least 15% lower.
4. **No cost elsewhere:** neither median is more than 15% higher.

Python runs first. If no arm calls the tools there, the Rust and TypeScript tasks are not run.

Fixed before the first run: model `gemini::gemini-3.8-flash`, and the released Forge 2.31.0 for
Python. That release has `lsp` for Python but not `rename_symbol`, TypeScript or Rust, which need a
build of `main`; so in the Python rename task the tool under test is `lsp references`.

Changed during the run: the Gemini key ran out of prepaid credit after 11 attempts. The full
3-attempt comparison therefore uses `codex-oauth::gpt-6-luna`, fixed before its first benchmark
attempt, with all three arms run side by side. The Gemini attempts are reported separately.
