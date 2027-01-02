#!/usr/bin/env bash
set -euo pipefail
python3 "$TASK_DIR/../gen.py" check python-references "$WORKSPACE"
