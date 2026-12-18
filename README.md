# pwn-term

Cross-platform native terminal for the pwn-broker suite

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.svg">
  <img alt="pwn-term native terminal showing live pentest semantic highlighting, target header, and pwn-broker status HUD" src="docs/assets/cover-dark.svg">
</picture>

```sh
cargo run --release
```

## Capabilities

- **Native Rust terminal:** Runs on Kali Linux and Windows 11 (auto-connecting to Kali WSL 2 or SSH) with embedded Cyclorama Dawn typography and zero browser or GPU-driver dependencies.
- **Live `pwn-broker` HUD:** Reads active box, target, VPN tunnel, background scans, HTTP `serve`, installed playbooks, and recording count from `/opt/pwn-broker` or optional local IPC.
- **Per-pane target recording:** Press `Ctrl+Shift+R` to write asciicast v3 `.cast` and timed `.txt` transcripts directly into `targets/<target>/recordings/` for `pwn-broker` and `pwn-report`.
- **Semantic highlighting:** Non-destructively highlights target IPs and hostnames, VPN IP, IPv4/CIDR, IPv6, MAC addresses, ports, URLs, NTLM/Kerberos hashes, flags, CVEs, and custom regexes, with `Ctrl+Click` copy.
- **Quick-insert palette (`Ctrl+K`):** Fuzzy-search `@targets`, masked `#creds` (NetExec and Impacket), `?playbooks` with inline placeholder fill, and `/serve` transfer commands.
- **Drop-in broker terminal:** Supports `pwn-term -e <cmd...>` (`terminal = "pwn-term"`), multi-tab BSP splits, and Cyclorama Dawn (`LX 263`), Steel, and Alabaster Day (`LX 512`) themes.

## CLI subcommands

- `pwn-term status [--json]` — Inspect detected `pwn-broker` box, targets, VPN, scans, serve, and playbooks.
- `pwn-term playbooks [name] [--json]` — List playbooks or render auto-filled commands (secrets masked by default).
- `pwn-term config [--init]` — Print effective TOML configuration or write a starter config file.
- `pwn-term cast-text <file.cast>` — Render a `pwn-broker`-compatible timed `.txt` transcript from an asciicast v3 file.

## Documentation

- [Project page](https://real-fruit-snacks.github.io/pwn-term/)
- [Usage, Backends & Keybindings](docs/USAGE.md)
- [Configuration & Custom Highlight Rules](docs/CONFIGURATION.md)
- [pwn-broker Co-Evolution IPC Spec](docs/IPC.md)
- [Issues](https://github.com/Real-Fruit-Snacks/pwn-term/issues)

## License

Free to use, modify, and share under the [MIT License](LICENSE).
