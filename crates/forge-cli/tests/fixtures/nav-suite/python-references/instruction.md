The function `normalize` in `shop/money.py` is used all over this project, often through re-exports and
under other names. There is an unrelated `normalize` in `shop/text.py`.

Write `callers.txt` in the project root: one line for every function in the `shop/handler_*.py` files
that calls the `normalize` of `shop/money.py`, under any name. Use the form `shop/handler_00.py:step_0`.
List nothing else, and do not change the source files.
