#!/bin/bash
# Download the Go modules pinned in go.mod/go.sum. No Node toolchain is needed.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
go -C "$repo_root/apps/finicky/src" mod download
