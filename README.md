# Mizar-Core

Cross-platform business kernel for the DSH Mizar phone clients. The SwiftUI and Compose shells render and inject platform capabilities. This repository owns the wire protocol, narrative and legacy state machines, persistence, and (in later slices) transport.

License: GPL-3.0-only.

The crate version `0.1.0` is the kernel's own initial version. It is not an iOS or Android app version. Those stay `1.0.4 (45)` and `0.12.0 (50)`.

## Layout

| Crate | Owns |
|---|---|
| `mizar-protocol` | Exact-integer JSON, 13-byte state frames, hello constants |
| `mizar-narrative` | Narrative reducer / flow and the legacy host fallback |
| `mizar-text` | Markdown blocks, syntax highlighting, unified diff |
| `mizar-session` | Directory, file aggregation, history-sync decisions |
| `mizar-store` | Cache formats compatible with iOS 1.0.4 |
| `mizar-runtime` | Commands, snapshots, events |
| `mizar-ffi` | UniFFI staticlib / cdylib for Swift and Kotlin |

`fixtures/state-frames.json` is the golden state-channel file. When `../iOS/protocol/fixtures/state-frames.json` exists, the tests require the two files to be byte-identical.

## Check

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --workspace
```

Shell integration (xcframework, 16 KB page-aligned `.so`, Xcode Cloud without a Rust toolchain) is specified in the workspace design note `docs/workspace/rust-core-decouple-design.md`.
