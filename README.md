# pwn-term

Cross-platform native terminal for the pwn-broker suite

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/assets/cover-light.svg">
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.svg">
  <img alt="pwn-term native terminal showing live pentest semantic highlighting, split panes, and pwn-broker status HUD" src="docs/assets/cover-dark.svg">
</picture>

```sh
cargo run --release
```

Runs natively on Kali Linux and Windows 11 (auto-connecting into Kali WSL 2 or SSH), built in Rust with embedded Cyclorama Dawn typography and zero browser or GPU-driver dependencies.

- **Live pwn-broker HUD:** Reads active box, target, VPN tunnel, background nmap scans, HTTP `serve` status, installed playbooks, and recording count directly from `/opt/pwn-broker` (including `\\wsl.localhost\kali-linux` on Windows) or optional push IPC.
- **Per-pane target tagging and recording:** Press `Ctrl+Shift+R` to record any pane directly into `targets/<target>/recordings/` as asciicast v3 `.cast` plus a `pwn-broker`-compatible timed plain-text `.txt` copy for `search`, `replay`, `finish`, and `pwn-report`.
- **Pentest semantic highlighting:** Non-destructively highlights active box target IPs and hostnames, VPN tunnel IP, IPv4/CIDR, IPv6, MAC addresses, ports, URLs, NTLM/Kerberos hashes, flags, CVEs, and win/fault keywords, with `Ctrl+Click` instant copy and user regex rules.
- **Quick-insert command palette (`Ctrl+K`):** Fuzzy-search `@targets`, masked `#creds` (NetExec and Impacket formats), `?playbooks` with automatic `<TargetIP>`/`<Domain>`/`<LHOST>` substitution and inline placeholder fill, and `/serve` download/upload one-liners.
- **Drop-in `pwn-broker` note terminal:** Supports `pwn-term -e <cmd...>` (`terminal = "pwn-term"` in `/opt/pwn-broker/config.toml`) alongside multi-tab BSP splits and Cyclorama Dawn (`LX 263`), Steel, and Alabaster Day (`LX 512`) themes.

## Documentation

- [Usage, Backends & Keybindings](docs/USAGE.md)
- [Configuration & Custom Highlight Rules](docs/CONFIGURATION.md)
- [pwn-broker Co-Evolution IPC Spec](docs/IPC.md)
- [Issues](https://github.com/Real-Fruit-Snacks/pwn-term/issues): questions and bug reports

## License

Free to use, modify, and share under the [MIT License](LICENSE).
