# `lsp` and `rename_symbol` on navigation-heavy tasks, January 2027

**Result: no, keep `[harness] lsp_nav` off.** The models never used the tool. In 25 attempts that had
`lsp` available, on two models, it was called zero times, and nothing looked it up with
`tool_search`. Showing it up front instead of behind `tool_search` did not change that.

Only Python was measured. `rename_symbol`, Rust and TypeScript were not run: the rule below stops when
Python shows no calls.

## Numbers

`codex-oauth::gpt-6-luna`, Forge 2.31.0, `ty` 1.5.0, 3 tasks x 3 attempts per arm, 2027-01-02:

| Arm | Solved | Attempts calling `lsp` | Median input tokens | Median agent time |
|---|---:|---:|---:|---:|
| `off` | 6/9 | n/a | 97k | 33 s |
| `deferred` | 5/9 | 0 of 9 | 120k | 41 s |
| `promoted` | 5/9 | 0 of 9 | 122k | 39 s |

Per task, as solved, median input tokens, median agent time:

| Task | `off` | `deferred` | `promoted` |
|---|---|---|---|
| `python-library` | 3/3, 57k, 23 s | 3/3, 112k, 33 s | 3/3, 76k, 28 s |
| `python-references` | 1/3, 97k, 33 s | 2/3, 120k, 38 s | 1/3, 122k, 39 s |
| `python-rename` | 2/3, 664k, 145 s | 0/3, 692k, 186 s | 1/3, 422k, 99 s |

Since the tool was never called, the differences between arms are not an effect of using it. They are
run-to-run noise, plus at most the cost of carrying a tool description nobody uses.

`gemini::gemini-3.8-flash` gave 11 attempts before its credit ran out (4 `off`, 4 `deferred`, 3
`promoted`). All 11 were solved, again with zero `lsp` calls.

## Was the tool really there?

Yes. A local endpoint that records requests showed what Forge sends in each arm: no `lsp` in `off`;
`lsp (Semantic code navigation via the language server (Python))` inside `tool_search` in `deferred`;
`lsp` as a full tool in `promoted`. Asked directly to call it, Luna did, and got an answer from `ty`.

Python navigation needs no project trust. Rust and TypeScript do, and a bench workspace is never a
trusted project, so there the tool would answer `[lsp:unavailable]` unless the run sets
`FORGE_TRUST_PROJECT=1`.

## Would it have helped?

One scripted `lsp` call per task, compared with the known answer:

| Task | What one call returned |
|---|---|
| `python-rename` | 36 of the 37 lines to change, none wrong, in 1.5 s including start-up. Missing: the override in the subclass `Till`, which the prompt names. Luna failed 6 of 9 attempts here. |
| `python-references` | Led to 27 of 44 callers, none wrong. `references` stops where a re-export gives the function a new name, so the callers behind `norm_amount` and `tidy` are missing and need more calls. |
| `python-library` | The body of `Client.backoff`. The values it depends on are two files further, so more calls are needed. Every attempt solved this through the shell anyway. |

So the rename task has room for a win, and the obstacle is that models do not reach for the tool. What
to try before measuring again: a line in the system prompt that says when to use `lsp` (the feature
doc lists this as not done), and a build that has `rename_symbol`.

## Limits

- Two small, fast models. A stronger one may choose differently.
- The workspaces are generated and regular, about 35 files, which suits `search` and scripts.
- Three attempts per cell only detect large differences. The zero-call result does not depend on that.
- Gemini and Luna ran with different configuration: Gemini with an empty one, Luna with the operator's
  `config.toml` (Anywhere, diagnostics and auto-orchestration switched off). All arms of one model
  shared the same configuration.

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

## Reproduce

```
export FORGE_DB="$(mktemp -d)/forge.db" FORGE_TRUST_PROJECT=1
FORGE_HARNESS__LSP_NAV=true forge bench tasks --tasks 'python-*' --attempts 3 \
  --suite crates/forge-cli/tests/fixtures/nav-suite --model codex-oauth::gpt-6-luna
```

Add `FORGE_MESH__LEAN_CORE_EXTRA='["lsp", "rename_symbol"]'` for `promoted`. Tool calls per attempt are
in the store's `tool_call` table.

## Every attempt

`codex-oauth::gpt-6-luna`:

| Task | Arm | Attempt | Solved | Input tokens | of which cached | Output tokens | Model calls | Agent seconds |
|---|---|---:|---|---:|---:|---:|---:|---:|
| python-library | off | 1 | yes | 55,096 | 0 | 732 | 7 | 21 |
| python-library | off | 2 | yes | 57,432 | 22,016 | 1,085 | 7 | 26 |
| python-library | off | 3 | yes | 72,034 | 44,032 | 737 | 9 | 23 |
| python-library | deferred | 1 | yes | 111,716 | 8,320 | 1,212 | 13 | 157 |
| python-library | deferred | 2 | yes | 97,818 | 70,784 | 975 | 12 | 29 |
| python-library | deferred | 3 | yes | 112,074 | 61,312 | 1,193 | 13 | 33 |
| python-library | promoted | 1 | yes | 75,293 | 0 | 1,086 | 9 | 30 |
| python-library | promoted | 2 | yes | 75,775 | 31,104 | 1,059 | 9 | 28 |
| python-library | promoted | 3 | yes | 82,371 | 55,936 | 929 | 10 | 25 |
| python-references | off | 1 | no | 96,742 | 22,016 | 916 | 8 | 24 |
| python-references | off | 2 | no | 93,351 | 29,184 | 1,331 | 9 | 33 |
| python-references | off | 3 | yes | 193,885 | 75,392 | 1,959 | 13 | 47 |
| python-references | deferred | 1 | no | 114,376 | 19,712 | 1,352 | 9 | 34 |
| python-references | deferred | 2 | yes | 144,810 | 38,528 | 1,650 | 11 | 41 |
| python-references | deferred | 3 | yes | 119,508 | 38,528 | 1,638 | 9 | 38 |
| python-references | promoted | 1 | no | 121,529 | 12,928 | 1,074 | 9 | 30 |
| python-references | promoted | 2 | no | 139,653 | 28,800 | 1,530 | 10 | 39 |
| python-references | promoted | 3 | yes | 114,294 | 46,720 | 2,984 | 7 | 61 |
| python-rename | off | 1 | no | 325,417 | 75,392 | 3,985 | 18 | 89 |
| python-rename | off | 2 | yes | 664,336 | 218,752 | 5,974 | 31 | 145 |
| python-rename | off | 3 | yes | 842,483 | 361,728 | 6,150 | 32 | 148 |
| python-rename | deferred | 1 | no | 691,935 | 164,480 | 8,333 | 29 | 186 |
| python-rename | deferred | 2 | no | 1,091,642 | 385,792 | 10,741 | 41 | 240 |
| python-rename | deferred | 3 | no | 426,682 | 121,216 | 5,930 | 20 | 129 |
| python-rename | promoted | 1 | no | 421,770 | 100,864 | 4,012 | 23 | 99 |
| python-rename | promoted | 2 | yes | 342,512 | 125,696 | 4,087 | 16 | 91 |
| python-rename | promoted | 3 | no | 580,563 | 159,872 | 8,735 | 25 | 185 |

`gemini::gemini-3.8-flash`:

| Task | Arm | Attempt | Solved | Input tokens | of which cached | Output tokens | Model calls | Agent seconds |
|---|---|---:|---|---:|---:|---:|---:|---:|
| python-library | off | 1 | yes | 140,559 | 106,530 | 3,427 | 15 | 59 |
| python-library | off | 2 | yes | 144,856 | 106,530 | 3,364 | 15 | 52 |
| python-library | deferred | 1 | yes | 198,326 | 135,166 | 5,585 | 19 | 195 |
| python-library | deferred | 2 | yes | 154,568 | 120,955 | 1,402 | 17 | 64 |
| python-library | promoted | 1 | yes | 149,623 | 109,995 | 2,734 | 15 | 63 |
| python-references | off | 1 | yes | 115,014 | 85,212 | 4,276 | 12 | 55 |
| python-references | deferred | 1 | yes | 124,503 | 85,380 | 3,231 | 12 | 48 |
| python-references | promoted | 1 | yes | 95,205 | 73,330 | 2,393 | 10 | 43 |
| python-rename | off | 1 | yes | 1,400,977 | 337,995 | 16,467 | 45 | 350 |
| python-rename | deferred | 1 | yes | 338,905 | 142,975 | 6,447 | 19 | 83 |
| python-rename | promoted | 1 | yes | 451,733 | 178,135 | 6,480 | 23 | 90 |
