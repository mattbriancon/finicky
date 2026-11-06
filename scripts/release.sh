#!/bin/bash
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
bash scripts/build-local.sh
mkdir -p apps/finicky/build dist
ditto build/local/Finicky.app apps/finicky/build/Finicky.app
gon scripts/gon-config.json
