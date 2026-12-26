# Contributing to pwn-term

Bug reports, focused pull requests, and documentation fixes are welcome.

## Development Setup

Requirements:

- Rust `1.88+` (with `clippy` and `rustfmt`)
- On Linux, a C compiler for linking. No display or clipboard headers are needed: those libraries
  are loaded when a window opens.

Run checks locally before opening a pull request:

```sh
cargo fmt --check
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

## Releases

`.github/workflows/release.yml` builds and publishes a release when a `v*` tag is pushed. Prepare it on a branch,
because the website links to files that exist only once the tag is published:

1. Set the version in `Cargo.toml` and run `cargo check` to update `Cargo.lock`.
2. In `CHANGELOG.md`, turn `## Unreleased` into `## X.Y.Z (YYYY-MM-DD)`. The section becomes the release notes.
3. Move `docs/index.html` to the new version: `softwareVersion` and `downloadUrl` at the top, the links,
   the "Release" label and the note below the downloads. Read the note again, it describes one release.
   `bash .github/scripts/check-website.sh vX.Y.Z docs/index.html` lists what is left of an older version.
4. Run the Release workflow by hand on that branch: `gh workflow run release.yml --ref <branch>`. It builds the same
   files and publishes nothing.
5. Put the sizes of its two archives into `docs/index.html`, next to the download buttons.
6. Merge, then tag that commit on `main` and push the tag right away. Until the run has published, the download links
   and the link check fail.

The workflow stops if the tag, `Cargo.toml`, the changelog and the website disagree, if the Linux build
needs a newer glibc than 2.35, or if the Windows build needs the Visual C++ runtime. It also stops at a
crate under a licence that `about.toml` doesn't list.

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
