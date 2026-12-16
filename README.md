# Finicky: native URL routing with TOML and CEL

Finicky receives macOS browser links, selects a browser/profile, and forwards the
URL. This fork keeps the fast Chrome profile handoff and replaces the web interface
and JavaScript config runtime with a native SwiftUI menu bar and TOML/CEL.

## Source branch

`main` in [mattbriancon/finicky](https://github.com/mattbriancon/finicky) is the
maintained branch for this fork. It contains the native menu, TOML/CEL routing,
and Chrome profile handoff. Build local updates from `main`.

The `upstream` remote tracks johnste/finicky; `fisherevans` tracks the original
Chrome handoff fork. Their default branches are separate from this fork's `main`.

## Build and install

Run `bash scripts/build-local.sh` on Apple Silicon running macOS 27 or later with
stable Rust (Cargo) and Swift via the Xcode Command Line Tools (no full Xcode
installation required). The build runs `cargo test --manifest-path apps/finicky/core/Cargo.toml` and `swift test --package-path apps/finicky` (Swift Testing),
generates UniFFI Swift bindings, and signs `build/local/Finicky.app`. Go, Node,
npm, and WebKit are no longer needed.

Follow [LOCAL-INSTALL.md](LOCAL-INSTALL.md) to back up and replace an existing app.
The build script does not install or launch it. Set Finicky as the default browser
when macOS asks.

## Configuration

Create `~/.config/finicky/finicky.toml`. See [the example](examples/finicky.toml).
The app searches, in order:

1. `~/.finicky.toml`
2. `~/.config/finicky.toml`
3. `~/.config/finicky/finicky.toml`

`--config /absolute/path.toml` overrides discovery. JavaScript and TypeScript
configs are no longer loaded. There is no automatic converter or URL rewrite
pipeline in this version.

Define named `[browsers.NAME]` tables, a `default_browser`, and ordered `[[rules]]`
with a unique `name`, a CEL `when` expression, and a `browser` target. The first
matching rule wins. A browser with no profile uses that browser's normal external
link behavior. Profile names must match an installed Chromium profile.

CEL receives these typed inputs:

| Input | Meaning |
| --- | --- |
| `url.scheme` | Lowercase scheme without the colon. |
| `url.host` | Lowercase hostname without the port. |
| `url.port` | Port string, or empty. |
| `url.path` | Escaped pathname; `/` for an empty hierarchical path. |
| `url.query` | Decoded query map; the first value wins for repeated keys. Check membership before reading optional keys. |
| `url.full` | Original URL, including query and fragment. |
| `opener.name`, `opener.bundle_id`, `opener.path` | Opening application, or empty strings when unavailable. |
| `modifiers.shift`, `.option`, `.command`, `.control`, `.caps_lock`, `.fn` | Modifier key state. |

CEL predicates must return bool. Unknown TOML fields, unknown URL/opener fields,
invalid regex literals, missing browser references, and missing profiles reject
the replacement config. Expressions have execution-cost and input-size limits.
Expressions cannot access the filesystem or network. Short-link expansion runs in the
Rust core before routing; offline explanations skip expansion.

## Status and diagnostics

The menu-bar menu contains **Config**, **View Logs**, and **Quit**. The Config
submenu shows loaded/error status, rule count, config path, browser profiles,
build, and error diagnostics. Below a separator, **Open**, **Reload**, and **Copy**
open the config in TextEdit, reload it, and copy the diagnostic details. View Logs
opens the current log in Console. There is no status window. Reopening the app
opens its menu.

Errors change the menu-bar icon to an exclamation mark and make it visible even
when `hide_icon` is enabled. A successful routed open clears a previous link-opening
error; configuration errors remain until a valid reload. Long diagnostics are bounded in the submenu; Copy
preserves the complete text. Errors opening the config or log also appear
in the menu.

The app polls for changes once per second, including atomic edits and symlink
changes. Invalid edits retain the last valid configuration. A bad startup config
shows an error in the menu and temporarily sends links to Safari. Errors never
open windows or pop up the menu automatically.

Diagnostics live in `~/Library/Logs/Finicky/Finicky.log`, capped at 2 MiB plus three
backups. They remain available with `log_requests = false`. URL paths, credentials,
queries, and launch commands are omitted from diagnostic output. `log_requests`
enables additional debug detail; it does not enable raw URL logging.

Optional commands are available inside the bundle; no CLI installation is required:

```bash
/Applications/Finicky.app/Contents/MacOS/Finicky --check-config
/Applications/Finicky.app/Contents/MacOS/Finicky --explain https://app.ddog-gov.com/
```

`hide_icon` takes effect at launch; errors override it until resolved.
`keep_running` defaults to true. Interacting with the menu keeps the app running
until Quit, including when `keep_running` is false. Automatic
upstream update checks are disabled; `check_for_updates = true` is rejected.

## Chrome handoff

See [CHROME-HANDOFF.md](CHROME-HANDOFF.md) for the native protocol, verification,
and fallback behavior, and [PASSIVE-TIMING.md](PASSIVE-TIMING.md) for bounded timing
metadata. Chrome does not need to restart when replacing Finicky.

## License

[MIT](LICENSE). Based on [johnste/finicky](https://github.com/johnste/finicky) and
[fisherevans/finicky](https://github.com/fisherevans/finicky). Original icon by @uetchy.
