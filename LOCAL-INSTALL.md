# Build and install locally

This fork uses a Rust core (via UniFFI) with a native SwiftUI menu-bar shell for
Apple Silicon on macOS 27+ and TOML/CEL routing. It preserves the Chrome profile
handoff.

## Build

Requires Apple Silicon running macOS 27 or later, stable Rust (Cargo), and Swift
via the Xcode Command Line Tools (no full Xcode installation required). From the
checkout:

```bash
bash scripts/build-local.sh
```

The script runs offline `cargo test --manifest-path apps/finicky/core/Cargo.toml` and `swift test --package-path apps/finicky` (Swift Testing), compiles
the Rust core and generated UniFFI Swift bindings, links and strips the app, and
signs and verifies it. The result is `build/local/Finicky.app`. No Go
toolchain, Node toolchain, Apple Developer account, or sudo is required. It does
not replace the installed app or open browser links.

### Stable local code signing

Ad-hoc signatures bind macOS privacy grants (Full Disk Access / Chrome App Data
needed to read Google Chrome's `Local State`) to the binary's `cdhash`, so
every rebuild loses those grants. Run the one-time setup script to create a
self-signed `Finicky Local Signing` certificate in your login keychain:

```bash
bash scripts/setup-local-signing.sh
```

`scripts/build-local.sh` automatically signs with `Finicky Local Signing` when
present (falling back to ad-hoc signing with a warning if absent). The first
build signed with this certificate is a new code identity, so macOS privacy
grants need to be re-granted once after switching from ad-hoc signing. Set
`FINICKY_SIGN_IDENTITY` to override the signing identity (`setup-local-signing.sh`
takes a certificate name/CN; `build-local.sh` accepts any `codesign` specifier,
including a name, SHA-1 hash, or `-` for ad-hoc).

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

Local builds are signed with your local certificate (or ad-hoc if none is
configured), not notarized. Managed-device policy can still
block execution. Upstream updates are disabled; rebuild intentionally. See
[CHROME-HANDOFF.md](CHROME-HANDOFF.md) for Chrome compatibility limitations.
