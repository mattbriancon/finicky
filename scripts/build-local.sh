#!/bin/bash
# Build and ad-hoc sign locally without replacing the installed application.
set -euo pipefail
repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo_root"
if [ "$(uname -s)" != Darwin ]; then
	echo 'This build requires macOS.' >&2
	exit 1
fi
for build_tool in go xcrun codesign ditto; do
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
export CGO_CFLAGS="${CGO_CFLAGS:-} -mmacosx-version-min=12.0"
export CGO_LDFLAGS="${CGO_LDFLAGS:-} -mmacosx-version-min=12.0"
host_arch=$(go env GOHOSTARCH)
target_arch=${BUILD_TARGET_ARCH:-$host_arch}
case "$target_arch" in arm64 | amd64) ;; *)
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
GOARCH="$target_arch" go build -C apps/finicky/src -mod=readonly \
	-ldflags "-X finicky/version.commitHash=$revision -X finicky/version.buildDate=$build_date" \
	-o "$app/Contents/MacOS/Finicky"
codesign --force --sign - --options runtime --timestamp=none "$app"
codesign --verify --deep --strict "$app"
output="$repo_root/build/local/$app_name"
if [ -e "$output" ] || [ -L "$output" ]; then rm -rf "$output"; fi
mv "$app" "$output"
echo "Built and verified: $output"
