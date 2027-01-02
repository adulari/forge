The function `normalize` in `src/money.rs` is used all over this project, often through re-exports and
under other names. There is an unrelated `normalize` in `src/text.rs`.

Write `callers.txt` in the project root: one line for every function in the `src/handler_*.rs` files
that calls the `normalize` of `src/money.rs`, under any name. Use the form `src/handler_00.rs:step_0`.
List nothing else, and do not change the source files.
