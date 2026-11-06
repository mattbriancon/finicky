#!/bin/bash
# Exercise the native menu without opening windows or links.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
test_dir=$(mktemp -d "${TMPDIR:-/tmp}/finicky-native-test.XXXXXX")
trap 'rm -rf "$test_dir"' EXIT
xcrun clang -fobjc-arc -framework Cocoa \
	"$repo_root/apps/finicky/tests/native-menu.m" -o "$test_dir/native-menu"
for scenario in early late; do "$test_dir/native-menu" "$scenario"; done
