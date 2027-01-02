The function `normalize` in `src/money.ts` is used all over this project, often through re-exports and
under other names. There is an unrelated `normalize` in `src/text.ts`.

Write `callers.txt` in the project root: one line for every function in the `src/handler_*.ts` files
that calls the `normalize` of `src/money.ts`, under any name. Use the form `src/handler_00.ts:step0`.
List nothing else, and do not change the source files.
