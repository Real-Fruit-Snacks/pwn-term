# pwn-term Configuration Reference

Run `pwn-term config --init` to create a starter file at:

- Linux: `~/.config/pwn-term/config.toml`
- Windows: `%APPDATA%\pwn-term\config.toml`

## Full Example

```toml
# Cyclorama Dawn (dark default): "cyclorama-dawn" | "cyclorama-steel" | "alabaster-day"
theme = "cyclorama-dawn"

[font]
size = 14.5
line_height = 1.25
# custom_mono_path = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"

[window]
width = 1360
height = 840
scrollback_lines = 10000
copy_on_select = false
padding_px = 8
# "disabled" | "focused-only"
osc52_clipboard = "disabled"
# Set false to pass Ctrl+K through to readline (Ctrl+Shift+P always opens the palette)
ctrl_k_opens_palette = true

[backend]
# "auto" | "local" | "wsl" | "ssh"
default_mode = "auto"
wsl_distro = "kali-linux"
# wsl_user = "kali"
# ssh_host = "kali@10.10.14.5"
ssh_args = []

[broker]
# Leave unset to auto-resolve /opt/pwn-broker and ~/pwn-broker (including \\wsl.localhost\kali-linux on Windows)
# opt_path = "/opt/pwn-broker"
# home_path = "/home/kali/pwn-broker"
poll_ms = 1500
# Optional co-evolved pwn-broker IPC endpoint (Unix socket on Linux or local TCP bridge)
# ipc_endpoint = "/opt/pwn-broker/run/broker.sock"
default_lport = 4444

[highlight]
enabled = true
pause_in_alt_screen = true
highlight_box_targets = true
highlight_vpn_ip = true
highlight_ips = true
highlight_macs = true
highlight_ports_and_urls = true
highlight_secrets_and_cves = true
highlight_keywords = true

# Add custom pentest regex highlight rules:
[[highlight.custom_rules]]
name = "kerberoastable"
pattern = "\\bSPN:|servicePrincipalName\\b"
fg = "#FF9254"
bg = "#2B1910"
bold = true
underline = false
case_insensitive = true

[record]
auto_render_text = true
write_broker_marker = true
```

## Using `pwn-term` as `pwn-broker`'s Note Terminal

In `/opt/pwn-broker/config.toml`:

```toml
terminal = "pwn-term"
```

Because each `pwn-term -e ...` invocation runs as an independent process, `pwn-broker finish` closes the note window cleanly without the single-process limitation seen in `gnome-terminal`.
