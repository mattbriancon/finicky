#!/bin/bash
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
fd . --type f apps/finicky/Package.swift apps/finicky/Sources apps/finicky/Tests apps/finicky/src examples | entr -r bash -c 'bash scripts/build-local.sh && build/local/Finicky.app/Contents/MacOS/Finicky --menu'
