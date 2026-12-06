# A native client on GPUI

2026-11-04, the owner. Recorded 2026-12-07.

- The client is Rust on GPUI through gpui-kit, with no browser or web view. gpui-kit and the
  `gpui-pre` it pins are pinned exactly and upgraded only in their own commit.
- Core stays blocking; a pool of std threads runs it and hands results back to the UI thread.
- Mermaid renders in Rust; a block that fails shows its source.
- Updates are our own: `latest.json` and each package verified with minisign against a key compiled
  in, packages built by `cargo-packager` without its updater or signer.
- The terminal is libghostty-vt on a `portable-pty` PTY.
- Why: no web view's memory and startup, large logs and diffs drawn from Rust data with no IPC,
  keys reach the app first, Linux without webkit2gtk.

Rejected: keeping Tauri (its black screen on Windows was not fixed); upstream `gpui` from
crates.io (old and type-incompatible with `gpui-pre`); Zed's `terminal` crates (they need Zed's
workspace); `gpui-updater-release` (Sparkle, macOS-centric) and `cargo-bundle` (no NSIS or
AppImage).
