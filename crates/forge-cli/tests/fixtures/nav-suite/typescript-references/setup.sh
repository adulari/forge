#!/usr/bin/env bash
set -euo pipefail
python3 "$TASK_DIR/../gen.py" setup typescript-references "$WORKSPACE"
