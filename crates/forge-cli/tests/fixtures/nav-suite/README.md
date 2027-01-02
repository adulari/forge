`forge bench tasks` suite where finding or renaming a symbol is the hard part, in Python, Rust and
TypeScript. It measures the `lsp` and `rename_symbol` tools; see `docs/benchmarks/lsp-navigation.md`.

- `*-rename`: rename one type's `close` among 91 calls of `close` on three types.
- `*-references`: list the callers of one `normalize` through re-exports that change its name, next
  to an unrelated `normalize`.
- `python-library`: reproduce the behaviour of a library that lives outside the workspace.

`gen.py` writes the workspaces, grades them and holds the reference solutions. Setup and grading
need only `python3`. Rust and TypeScript navigation need a trusted project, and a bench workspace is
a fresh temp directory, so run the suite with `FORGE_TRUST_PROJECT=1`.
