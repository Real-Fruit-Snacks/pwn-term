# Changelog

All notable changes to `pwn-term` are documented in this file.

## 0.2.1 (2026-12-26)

- Pasted text can no longer press keys. Control characters other than tab and
  return are dropped, so a hidden Ctrl+C can't end the paste and run what follows.
- Transcripts of fish and Neovim sessions no longer lose lines at the prompt.
- The Windows program is 7% smaller.

## 0.2.0 (2026-12-25)

- The native title bar uses the new folded prompt icon. Tab controls share a
  common baseline and compact labels leave more room for the active tab.
- The status bar shows the palette shortcut that works with either Ctrl+K setting.
- The project page adds an interactive layout preview, a visible shortcut guide
  and separate downloads for each platform.
- The Linux build starts on glibc 2.35 and newer, such as Ubuntu 22.04 and Debian 12.
  The 0.1.0 build needs glibc 2.43, which most systems don't have yet.
- The Windows build no longer needs the Visual C++ Redistributable.
- Both archives include the licences of the crates and fonts inside pwn-term.
- A large paste into a program that isn't reading its input no longer freezes the window.
- Closing a pane no longer freezes the window while Windows ends its console.
- Watching pwn-broker is much lighter. Playbooks are read again only when they change,
  one helper replaces the `wsl.exe` calls made on every refresh, and Linux no longer
  starts `ip`.
- Input methods work: Japanese, Chinese, Korean and other composed text can be typed in
  the terminal, the search bar and the palette. Text that isn't finished when its prompt
  closes, or when another tab, pane or window gets the keyboard, is thrown away.

## 0.1.0 (2026-12-18)

### Terminal & Platform Backends
- Added native cross-platform Rust terminal emulator using `alacritty_terminal`, `portable-pty`, `winit`, `softbuffer`, and embedded Cyclorama Dawn variable fonts (`Big Shoulders Stencil`, `Albert Sans`, `Azeret Mono` 600).
- Added session backends for native Linux shells, Windows 11 auto-bridged Kali WSL 2 (`--cd`, `WSLENV` forwarding), SSH (`--` argument isolation), local host shells, and `pwn-broker` drop-in `-e <cmd...>` execution.
- Added multi-tab BSP split panes (`Ctrl+Shift+D`, `Ctrl+Shift+E`, directional focus/resize, pane zoom) with active-tab-preserving narrow windowing down to `480px`.

### Semantic Highlighting & Visual Brand
- Added non-destructive semantic highlighting for active box target IPs and hostnames, VPN tunnel IP, IPv4/CIDR, IPv6, MAC addresses, open ports, URLs, Kerberos/NTLM hashes, CTF flags, CVEs, status keywords, and custom `config.toml` regex rules, with `Ctrl+Click` copy and inverse-cell contrast preservation.
- Added Cyclorama Dawn (`LX 263` Dark default), Cyclorama Steel, and Alabaster Day (`LX 512` Light opt-in) themes, 21 canonical Precision Silkscreen vector icons, adaptive dark/light `[dwg] rfs-06` Product Tiles, and Win32 DWM dark caption integration.

### `pwn-broker` Integration, Recording & Security
- Added live `pwn-broker` status HUD (box, target, VPN, active recordings, scans, HTTP `serve`, playbooks, credentials, box uptime) via filesystem polling and optional loopback NDJSON IPC.
- Added quick-insert command palette (`Ctrl+K`) covering `@targets`, masked `#creds` (NetExec and Impacket), `?playbooks` with single-pass quote-safe placeholder substitution and masked secret prompts, `/serve` commands, and `>actions`.
- Added per-pane asciicast v3 `.cast` recording (`Ctrl+Shift+R`) with exclusive file creation, canonical box-root path confinement, ConPTY exit drain, and bounded `cast-text` timed `.txt` rendering compatible with `pwn-broker` and `pwn-report`.
- Added `pwn-term status [--json]`, `playbooks [name] [--json]`, `config [--init]`, and `cast-text <file.cast>` CLI subcommands with `NO_COLOR`, `COLORFGBG`, `PWN_TERM=1` ANSI-16 tracking, secret redaction, and `OSC 52` disabled by default.
