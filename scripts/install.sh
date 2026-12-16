#!/bin/bash
# Fetch the Rust crates pinned in Cargo.lock. No Go or Node toolchain is needed.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
if ! command -v cargo >/dev/null && [ -d "$HOME/.cargo/bin" ]; then
	export PATH="$HOME/.cargo/bin:$PATH"
fi
cargo fetch --manifest-path "$repo_root/apps/finicky/core/Cargo.toml"
