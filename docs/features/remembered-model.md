# Remembering the selected model

An explicitly accepted local model selection via the interactive model picker or `/model provider::model` is remembered in the Forge database. A subsequent fresh local session (including `forge run --session-id UUID`) uses that selection, regardless of working directory. Selecting Mesh remembers the choice to use automatic routing.

An existing resumed session retains its historical pin, including an unpinned Mesh session. A `--model` argument overrides the model for that session only. Starting a new conversation with `/new` reads the current preference. A rejected switch, automatic failover, child-session switch, or remote SDK switch does not replace the local user's preference.

The preference is stored independently of conversation history and provider credentials. Existing databases start with no remembered preference; choose a model once to initialize it. This behavior applies when sessions share the same Forge database; isolated databases have independent preferences.

The preference does not guarantee provider availability or override disabled-model controls, permissions, or pre-switch hooks.
