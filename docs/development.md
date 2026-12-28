# Development

Windows prerequisites: Rust stable (MSVC target), Node.js 20, Microsoft WebView2, NSIS (installed automatically by the Tauri bundler in CI).

```sh
cd apps/desktop && npm install
npm run tauri dev
```

Run all checks:
```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cd apps/desktop && npm run typecheck && npm run test && npm run build
```

Releases: push a tag like `v0.1.0` (or run the "Windows Build" workflow manually). CI builds on `windows-latest`, uploads the NSIS/MSI artifacts, and on tags publishes a draft GitHub Release with SHA256 checksums.
