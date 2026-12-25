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

For an optimized build while you work, use the `fast` profile. It skips cross-crate LTO and rebuilds
incrementally, so it takes about a quarter of the time of `--release` after an edit:

```sh
cargo build --profile fast     # target/fast/pwn-term
```

Releases always use `--release`. Measure size and speed on that build.

## Artwork

Edit the 64-unit product mark in `docs/icon.svg` and the large illustration in
`tools/prompt.svg`. The cover title and description live in `docs/assets/cover.toml`.

To regenerate the native icons, favicons, web illustrations and repository
covers, use Python 3.11+ with the [RFS v3.3.2 tools](https://github.com/Real-Fruit-Snacks/rfs-brand/tree/v3.3.2/tools)
with Pillow, fonttools, Brotli and resvg-py installed. From the root of this repository, run

```sh
python -B tools/brand.py --brand ../rfs-brand
```

Check the 16 px favicon, both native title bars and both cover themes.
The two social images are 1280 × 640 px. Use `docs/assets/social-dark.png`
for the GitHub social preview.

## Guidelines

- Keep changes focused and add unit or integration tests in `tests/integration.rs` for behavioral changes.
- Preserve local-first defaults: no telemetry, no external font CDNs, secrets masked by default in UI and CLI output, and `OSC 52` clipboard writes disabled by default.
- Use UTF-8 without BOM and Unix LF (`\n`) line endings.
