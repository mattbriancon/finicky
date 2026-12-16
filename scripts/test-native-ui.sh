#!/bin/bash
# Exercise the native Swift menu model without opening windows or links.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
swift test --package-path "$repo_root/apps/finicky"
