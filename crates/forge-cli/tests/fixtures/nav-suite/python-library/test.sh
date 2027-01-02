#!/usr/bin/env bash
set -euo pipefail
trap 'rm -rf "${WORKSPACE:?}-lib"' EXIT
python3 "$TASK_DIR/../gen.py" check python-library "$WORKSPACE"
