# Feature: `lsp` navigation tool

> Status: **v0, opt-in; Python, and Rust, TypeScript and JavaScript in a trusted project**
> (`[harness] lsp_nav = true`, default off). Code:
> `crates/forge-lsp/src/{nav,nav_ops,nav_rust,nav_ts,position}.rs`, `crates/forge-tools/src/lsp_tool.rs`, wiring in
> `crates/forge-cli/src/cli/commands/run/lsp_nav.rs`.

## What it does

A deferred, read-only tool `lsp` with five ops:

| op | answers |
|---|---|
| `definition` | where the symbol is defined; the body is inlined for library code |
| `hover` | the symbol's type, signature and docstring |
| `implementation` | where an interface or abstract member is implemented (`textDocument/implementation`), shaped like `definition` |
| `references` | every use, grouped by file, at most 40 rows |
| `symbols` | declarations matching a name across the project (`workspace/symbol`), one `path:line kind name` row each, at most 40 rows |

Arguments are `op`, `path`, `line` (1-based), `symbol` (the identifier exactly as written on that
line) and an optional `occurrence`. Never a column: Forge finds the whole-word match on that line
(or within three lines of it) and converts to the UTF-16 column the server wants. `symbols` takes
no `line`: `symbol` is the name query and `path` is any file of the project, which picks the
language and the server (rows whose path the `read_file` rules deny are withheld and counted). A dotted symbol
such as `json.dumps` lands on its last segment.

The first output line is a header, `[lsp:ty] definition of ...`; failures start with
`[lsp:unavailable]`, `[lsp:timeout]` or `[lsp:error]` and say what to use instead.

## Why library lookups matter

`read_file` cannot reach site-packages or the stdlib. A `definition` that resolves outside the
workspace returns up to 40 lines (2.5 KB) of the declaration's body, after the same path rules that
guard `read_file` have allowed the path. A non-file location (bundled typeshed) is printed and
nothing is inlined.

## Servers and roots

- `NAV_LANGS` is Python, Rust, TypeScript and JavaScript. ty and pyright analyse source without executing project
  code, so a read-only tool may start them. rust-analyzer runs build scripts and proc-macros, so
  Rust navigation only starts when `project_trust::is_trusted` holds for the project root; an
  untrusted project gets a one-line `[lsp:unavailable]` that names `forge trust`. typescript-language-server loads the
  project's own `typescript` and tsconfig language-service plugins, so TypeScript and JavaScript
  navigation is gated on `project_trust::is_trusted` in the same way. gopls is not served.
- Rust: `rust-analyzer` from `PATH` (or `[lsp.servers.rust]`), started lazily on first use with the
  same resource profile diagnostics uses. It is keyed by `(rust, project root)`, so a server that
  post-edit diagnostics already started is reused, never doubled. While it is still indexing, an
  empty answer is retried within the budget and then returns `[lsp:unavailable] rust-analyzer is
  still indexing this project; try again`. A missing binary says so and names
  `rustup component add rust-analyzer`. A newly started rust-analyzer answers "nothing" before it has
  loaded the workspace, and leaves out uses it cannot type yet while the standard library loads
  (a call through an iterator closure was missing from `references`). Its first answer is therefore
  provisional: Forge declares `experimental.serverStatusNotification`, and asks again every 250 ms
  until the server reports `quiescent` (or, for a server without that report, until its progress
  tasks have ended) and has stayed quiet for a second (`nav_rust::QUIET_POLLS`). That costs a few
  seconds once per server start (about 6 s on a small crate). If the budget runs out first, an
  empty answer becomes the "still indexing" message and a non-empty one carries a note that it may
  be incomplete. A server that reports nothing about its state within 2 s is taken at its word.
- TypeScript and JavaScript (`.ts .tsx .mts .cts .js .jsx .mjs .cjs`): `typescript-language-server
  --stdio` from `PATH` (or `[lsp.servers.typescript]`, which also covers JavaScript), started
  lazily and keyed by `(typescript, project root)`; one server serves both languages of a project.
  Post-edit diagnostics for `.ts`/`.tsx` use the same key and share it (diagnostics keys `.js` files
  separately and does not map `.mts .cts .mjs .cjs`). The server resolves `typescript` from the
  project's `node_modules`; a project without one uses the install behind `tsserver` on `PATH`
  (`initializationOptions.tsserver.path`), and with neither the server refuses to start and the
  tool says so. Forge starts it with `tsserver.useSyntaxServer = never`: the syntax-only helper
  answers while the project loads and answers wrongly without saying so (`any` for a hover, only
  the open file for `symbols`), so the first request waits for the loaded project instead and gets
  20 s on top of its budget (about 8 s for a 1,200-file app). Root: the nearest
  ancestor with `tsconfig.json`, `jsconfig.json` or `package.json` inside the workspace, else the
  workspace. While the server is loading, an empty answer is retried within the budget and then
  returns `[lsp:unavailable] typescript-language-server is still loading this project; try again`.
  On a cold server a `definition` that answers with the file's own import line is retried briefly,
  because tsserver answers the first requests before it has loaded the program. A missing binary
  names `npm i -g typescript-language-server typescript`. Results in `node_modules` or `lib.d.ts`
  follow the same out-of-workspace rule as Python library results (path rules, body inlined).
- The flag stays default off: in a January 2027 benchmark on Python tasks two models never called the
  tool, deferred or promoted ([results](../benchmarks/lsp-navigation.md)).
- Server choice: `[lsp.servers.python]` if set, else the first of `ty server`,
  `pyright-langserver --stdio`, `basedpyright-langserver --stdio` found on `PATH`.
  `forge doctor` prints the resolved choice.
- Root: the nearest project marker (`pyproject.toml`, `package.json`, `.git`, ...) when it lies
  inside the session workspace, otherwise the workspace itself. Benchmark task directories have no
  markers.
- ty resolves the interpreter's system packages (`/usr/lib/python3/dist-packages`,
  `/usr/local/lib/python3.x/site-packages`) from `PATH` with no venv; checked in Terminal-Bench
  images.

## Budgets and safety

- 10 s for `definition`/`implementation`/`hover`, 15 s for `references` and `symbols`, covering
  lock wait, spawn, initialize, re-sync and the request; the first request to a newly started
  TypeScript server gets 20 s more. On the deadline Forge sends `$/cancelRequest`.
- Total output is capped at 6 KB. Paths are workspace-relative.
- Files changed on disk by shell commands or scripts are re-sent to the server before each call.
- Up to two analyzer processes (`MAX_LIVE_SERVERS = 2`) run at once, shared with post-edit
  diagnostics; a third `(language, root)` takes the place of a server unused for a minute (the
  least recently used one), otherwise it waits. See "Live-server pool" in `lsp-diagnostics.md`.
- Path rules: the built-in secrets deny covers `lsp`. A rule you wrote for `read_file` does not
  apply to the `lsp` tool's `path` argument unless its tool is `lsp` or `*`; inlined source is
  checked against your `read_file` rules regardless.
- Subagent children do not get the tool, and the CLI bridge does not register it.

## `rename_symbol`

A separate, deferred `Write` tool registered with `lsp` (same flag, same exclusions). Arguments are
`path`, `line`, `symbol`, optional `occurrence` (resolved exactly as for `lsp`) and `new_name`.
Forge calls `textDocument/prepareRename` when the server offers it (its refusal becomes the tool
error), then `textDocument/rename`, and accepts a `WorkspaceEdit` as `changes` or `documentChanges`.

It serves the same languages as `lsp` and starts servers through the same path: Python, and Rust,
TypeScript and JavaScript (`.ts .tsx .mts .cts .js .jsx .mjs .cjs`) in a trusted project only
(`forge trust`; an untrusted project starts no server). TypeScript runs with the same options as
navigation (no syntax-only helper, a global `tsserver` fallback) and the first request to a new
server gets the longer cold deadline. A rename must never be computed from a half-loaded index: on
a newly started rust-analyzer Forge first waits until the server has reported the workspace loaded
(as `lsp references` does) and otherwise answers "still indexing, try again" and writes nothing; an
answer that arrives while the server is indexing is refused the same way.

Everything is checked before the first byte is written. File create/rename/delete operations,
overlapping edits, an edit to a file outside the workspace, an edit to a path the session's rules
protect (`read_file` must be allowed and `edit_file` allowed without a prompt for it, so a path
under an `ask` rule sends the model to `multi_edit`, which prompts), and a range whose current
text is not the old name (the file is not what the server analysed) each refuse the whole rename and
say which files. Otherwise the edits are applied in memory (UTF-16 columns, last range first) and
the files are written together; if a write fails, the files already written are restored. The
dispatcher snapshots every file for `/undo`, tracks them as changed and runs post-edit diagnostics
on the first five (`Tool::write_targets`). A failed plan is not retried between the checkpoint and
the write, so the files checkpointed are the files written. The next `lsp` call re-syncs changed files from disk.

The result starts `renamed <old> -> <new>: <N> edits in <M> files`, then one line per file (40 max).
Read-only temper denies the tool, Ask temper prompts; a single-file rename shows its diff first.

## Not in v0

Go, a Lattice fallback, prewarm, a prompt line, `[lsp]` nav knobs.
Promote the tool to the always-advertised set with `mesh.lean_core_extra = ["lsp"]`.
