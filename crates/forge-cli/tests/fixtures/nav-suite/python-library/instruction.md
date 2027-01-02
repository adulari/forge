`shop/fetch.py` uses the installed library `ratekit` for its retry delays. We are dropping that
dependency.

Implement `local_delay(attempt)` in `shop/delay.py` so that it returns exactly what
`ratekit.Client().backoff(attempt)` returns for every attempt from 0 up, without using `ratekit`.
Leave the other files alone. `. ./env.sh` makes `ratekit` and `shop` importable for `python3`.
