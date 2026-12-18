# Contributing to pwn-term

Bug reports, focused pull requests, and documentation fixes are welcome.

## Development Setup

Requirements:

- Rust `1.88+` (with `clippy`)
- Linux display/clipboard headers on Ubuntu/Debian/Kali:
  `libx11-dev libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev`

Run checks locally before opening a pull request:

```sh
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release
```

## Guidelines

- Keep changes focused and add unit or integration tests in `tests/integration.rs` for behavioral changes.
- Preserve local-first defaults: no telemetry, no external font CDNs, secrets masked by default in UI and CLI output, and `OSC 52` clipboard writes disabled by default.
- Use UTF-8 without BOM and Unix LF (`\n`) line endings.
