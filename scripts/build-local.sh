#!/bin/bash
# Build and sign locally without replacing the installed application.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
if [ "$(uname -s)" != Darwin ]; then
	echo 'This build requires macOS.' >&2
	exit 1
fi
if [ "$(uname -m)" != arm64 ]; then
	echo 'This build requires Apple Silicon (arm64).' >&2
	exit 1
fi
if ! command -v cargo >/dev/null && [ -d "$HOME/.cargo/bin" ]; then
	export PATH="$HOME/.cargo/bin:$PATH"
fi
for build_tool in cargo swift swiftc ar strip xcrun codesign security; do
	command -v "$build_tool" >/dev/null || {
		echo "Missing dependency: $build_tool" >&2
		exit 1
	}
done
# Prefer the SDK alias shipped with the selected developer tools over a stray newer SDK.
if [ -z "${SDKROOT:-}" ]; then
	developer_dir=$(xcode-select -p)
	for sdk in "$developer_dir/SDKs/MacOSX.sdk" "$developer_dir/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"; do
		if [ -d "$sdk" ]; then
			export SDKROOT="$sdk"
			break
		fi
	done
fi
export MACOSX_DEPLOYMENT_TARGET=27.0

echo 'Running offline tests; no browser is opened...'
cargo test --manifest-path "$repo_root/apps/finicky/core/Cargo.toml"
bash scripts/test-native-ui.sh

mkdir -p build/local
build_stage=$(mktemp -d "$repo_root/build/local/.build.XXXXXX")
trap 'rm -rf "$build_stage"' EXIT
app_name=Finicky.app
app="$build_stage/$app_name"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp -R apps/finicky/assets/. "$app/Contents/"
if [ -f "$app/Contents/template-icon.pdf" ]; then mv "$app/Contents/template-icon.pdf" "$app/Contents/Resources/"; fi
cp examples/finicky.toml "$app/Contents/Resources/finicky-example.toml"
revision=source-archive
if [ -e .git ]; then
	revision=$(git rev-parse --short=12 HEAD)
	if [ -n "$(git status --porcelain --untracked-files=normal)" ]; then revision="$revision-dirty"; fi
elif [ -f SOURCE_REVISION ]; then
	revision=$(head -n 1 SOURCE_REVISION)
	case "$revision" in *[!0-9a-f]* | '')
		echo 'Invalid SOURCE_REVISION.' >&2
		exit 1
		;;
	esac
fi
build_date=$(date -u '+%Y-%m-%dT%H:%M:%SZ')

export FINICKY_REVISION="$revision"
export FINICKY_BUILD_DATE="$build_date"
cargo build --manifest-path "$repo_root/apps/finicky/core/Cargo.toml" --release --lib
cargo build --manifest-path "$repo_root/apps/finicky/core/Cargo.toml" --bin uniffi-bindgen --features cli

uniffi_stage="$build_stage/uniffi"
mkdir -p "$uniffi_stage"
(
	cd "$repo_root/apps/finicky/core"
	./target/debug/uniffi-bindgen generate \
		--library target/release/libfinicky_core.dylib \
		--language swift \
		--out-dir "$uniffi_stage"
)
mv "$uniffi_stage/FinickyCoreFFI.modulemap" "$uniffi_stage/module.modulemap"

swiftc_args=(
	-O
	-parse-as-library
	-module-name FinickyCore
	-target arm64-apple-macosx27.0
	-I "$uniffi_stage"
	-emit-module
	-emit-module-path "$uniffi_stage/FinickyCore.swiftmodule"
	-emit-object
	-o "$uniffi_stage/FinickyCore.o"
)
if [ -n "${SDKROOT:-}" ]; then
	swiftc_args+=(-sdk "$SDKROOT")
fi
swiftc "${swiftc_args[@]}" "$uniffi_stage/FinickyCore.swift"
ar rcs "$uniffi_stage/libFinickyCoreSwift.a" "$uniffi_stage/FinickyCore.o"

swift_stage="$build_stage/swift-build"
swift build -c release \
	--package-path "$repo_root/apps/finicky" \
	--scratch-path "$swift_stage" \
	--arch arm64 \
	-Xswiftc -DFINICKY_WITH_RUST \
	-Xswiftc -I -Xswiftc "$uniffi_stage" \
	-Xlinker "$uniffi_stage/libFinickyCoreSwift.a" \
	-Xlinker "$repo_root/apps/finicky/core/target/release/libfinicky_core.a"
swift_bin_dir=$(swift build -c release \
	--package-path "$repo_root/apps/finicky" \
	--scratch-path "$swift_stage" \
	--arch arm64 \
	--show-bin-path)
cp "$swift_bin_dir/Finicky" "$app/Contents/MacOS/Finicky"
strip -x "$app/Contents/MacOS/Finicky"

default_sign_identity='Finicky Local Signing'
sign_identity=''
if [ -n "${FINICKY_SIGN_IDENTITY:-}" ]; then
	sign_identity="$FINICKY_SIGN_IDENTITY"
else
	sign_identity=$(security find-identity -p codesigning 2>/dev/null \
		| awk -v name="\"$default_sign_identity\"" '
			$2 ~ /^[0-9A-F]{40}$/ && index($0, name) > 0 {
				q = index($0, "\"")
				if (q > 0 && substr($0, q, length(name)) == name) {
					print $2
					exit
				}
			}
		' || true)
fi

if [ -z "$sign_identity" ]; then
	echo "Warning: signing identity \"$default_sign_identity\" not found; falling back to ad-hoc signing (run bash scripts/setup-local-signing.sh so macOS privacy grants survive rebuilds)." >&2
	sign_identity='-'
fi

codesign --force --sign "$sign_identity" --options runtime --timestamp=none "$app"
codesign --verify --deep --strict "$app"
output="$repo_root/build/local/$app_name"
if [ -e "$output" ] || [ -L "$output" ]; then rm -rf "$output"; fi
mv "$app" "$output"
echo "Built and verified: $output"
