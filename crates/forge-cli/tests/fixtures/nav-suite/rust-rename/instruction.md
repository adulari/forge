Rename the method `close` of the struct `Ledger` (`src/ledger.rs`) to `settle`.

Update every call of it in the project. Other types also have a method named `close`; those and
their calls must keep their name. Change nothing else, and do not leave an alias for the old name.
