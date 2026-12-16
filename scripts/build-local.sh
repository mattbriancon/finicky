#!/bin/bash
# Build and ad-hoc sign locally without replacing the installed application.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
if [ "$(uname -s)" != Darwin ]; then
	echo 'This build requires macOS.' >&2
	exit 1
fi
for build_tool in go swift xcrun codesign ditto; do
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
export CGO_ENABLED=1
export GOOS=darwin
export CGO_CFLAGS="${CGO_CFLAGS:-} -mmacosx-version-min=14.0"
export CGO_LDFLAGS="${CGO_LDFLAGS:-} -mmacosx-version-min=14.0"
host_arch=$(go env GOHOSTARCH)
target_arch=${BUILD_TARGET_ARCH:-$host_arch}
case "$target_arch" in
arm64) swift_arch=arm64 ;;
amd64) swift_arch=x86_64 ;;
*)
	echo "Unsupported architecture: $target_arch" >&2
	exit 1
	;;
esac

echo 'Running offline tests; no browser is opened...'
GOARCH="$host_arch" go test -C apps/finicky/src -mod=readonly ./...
bash scripts/test-native-ui.sh

mkdir -p build/local
build_stage=$(mktemp -d "$repo_root/build/local/.build.XXXXXX")
trap 'rm -rf "$build_stage"' EXIT
app_name=Finicky.app
if [ -n "${BUILD_TARGET_ARCH:-}" ]; then app_name="Finicky-$target_arch.app"; fi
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

go_stage="$build_stage/go"
mkdir -p "$go_stage"
GOARCH="$target_arch" go build -C apps/finicky/src -mod=readonly -buildmode=c-archive \
	-ldflags "-X finicky/version.commitHash=$revision -X finicky/version.buildDate=$build_date" \
	-o "$go_stage/libfinickycore.a" .
cat >"$go_stage/module.modulemap" <<'EOF'
module FinickyCore {
    header "libfinickycore.h"
    export *
}
EOF

swift_stage="$build_stage/swift-build"
swift build -c release \
	--package-path "$repo_root/apps/finicky" \
	--scratch-path "$swift_stage" \
	--arch "$swift_arch" \
	-Xswiftc -DFINICKY_WITH_GO \
	-Xswiftc -I -Xswiftc "$go_stage" \
	-Xlinker -L -Xlinker "$go_stage" \
	-Xlinker -lfinickycore
swift_bin_dir=$(swift build -c release \
	--package-path "$repo_root/apps/finicky" \
	--scratch-path "$swift_stage" \
	--arch "$swift_arch" \
	--show-bin-path)
cp "$swift_bin_dir/Finicky" "$app/Contents/MacOS/Finicky"

codesign --force --sign - --options runtime --timestamp=none "$app"
codesign --verify --deep --strict "$app"
output="$repo_root/build/local/$app_name"
if [ -e "$output" ] || [ -L "$output" ]; then rm -rf "$output"; fi
mv "$app" "$output"
echo "Built and verified: $output"
