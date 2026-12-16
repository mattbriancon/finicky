# Build and install locally

This fork uses a native SwiftUI menu-bar interface (macOS 14+) and TOML/CEL routing. It preserves the
Chrome profile handoff. The local validation covers Apple Silicon; Intel binaries
can be built with `BUILD_TARGET_ARCH=amd64`, but are not validated on this machine.

## Build

Requires macOS 14 or later, Go 1.23.4 or newer, and Swift via the Xcode Command
Line Tools (no full Xcode installation required). From the checkout:

```bash
bash scripts/build-local.sh
```

The script downloads the pinned Go dependencies, runs offline Go tests and
`swift test` (Swift Testing), builds the app, and ad-hoc signs and verifies it. The result is
`build/local/Finicky.app`. No Node toolchain, Apple Developer account, or sudo is
required. It does not replace the installed app or open browser links.

Set `SDKROOT` explicitly if the selected developer tools and default SDK differ.
The helper otherwise uses the selected tools' `MacOSX.sdk` alias.

## Install

1. Back up the current `/Applications/Finicky.app` and its routing config.
2. Create `~/.config/finicky/finicky.toml` using [the example](examples/finicky.toml)
   and your actual Chrome profile names. JavaScript and TypeScript configs are not
   loaded by this version.
3. Validate before replacing the running app:

```bash
build/local/Finicky.app/Contents/MacOS/Finicky --check-config
build/local/Finicky.app/Contents/MacOS/Finicky --explain https://app.ddog-gov.com/
```

4. Quit Finicky, copy the built app into `/Applications`, and reopen it. Keep it as
   your default browser. Chrome does not need to restart.

Click the menu-bar icon for configuration status and error details. **Config → Open**
opens the file in TextEdit; **View Logs** opens its diagnostic log in Console. Invalid reloads keep the last
working config. Errors on startup temporarily fall back to Safari.

## Undo

Quit Finicky, restore the backed-up app and the config format that app expects,
and reopen it. Keep both the previous TypeScript config and app when migrating.

The app is ad-hoc signed rather than notarized. Managed-device policy can still
block execution. Upstream updates are disabled; rebuild intentionally. See
[CHROME-HANDOFF.md](CHROME-HANDOFF.md) for Chrome compatibility limitations.
