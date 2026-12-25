# pwn-term Usage Guide

Native cross-platform terminal built for `pwn-broker`, `pwn-playbooks`, `pwn-shop`, and `pwn-report`.

## Desktop setup

[Download pwn-term](https://real-fruit-snacks.github.io/pwn-term/#downloads) for
Windows 11 or Linux on x86-64. Extract the archive and open a shell in the folder
that contains the executable. Linux requires a graphical desktop and glibc 2.35
or newer, as in Ubuntu 22.04 and Debian 12. The v0.1.0 build is an exception: it
needs glibc 2.43. `ldd --version` prints the version you have. On an older system,
[build pwn-term yourself](../CONTRIBUTING.md#development-setup).

To check a download, compare it with `SHA256SUMS.txt` from the same release. Releases
after v0.1.0 also carry a signed record of the workflow run that built them:

```sh
sha256sum --ignore-missing -c SHA256SUMS.txt
gh attestation verify pwn-term-*.tar.gz --repo Real-Fruit-Snacks/pwn-term
```

On Windows, use PowerShell.

```powershell
.\pwn-term.exe --backend local
```

On Linux, use your shell.

```sh
./pwn-term --backend local
```

Press **Ctrl+Shift+D** for a side-by-side split or **Ctrl+Shift+E** to stack
the panes. **Ctrl+Shift+Z** switches between the focused pane and the full
layout. **Ctrl+Shift+P** always opens the palette.

If the command cannot be found, check that you are in the extracted folder.
To run it from elsewhere, add that folder to your PATH. To update, close the
app and extract the new version into a separate folder. To uninstall, remove
the program folder and its PATH entry. Keep any configuration and recordings
you want to reuse. See [configuration](CONFIGURATION.md) for the file locations.

## Launch & Backends

```sh
# Auto-detect: launches Kali WSL 2 on Windows when installed, or $SHELL on Linux
pwn-term

# Explicit backends
pwn-term --backend wsl --wsl-distro kali-linux
pwn-term --backend local
pwn-term --backend ssh --ssh kali@10.10.14.5

# Tag initial pane and start recording immediately
pwn-term --target dc01 --record

# Use as pwn-broker's note-window terminal (`terminal = "pwn-term"` in /opt/pwn-broker/config.toml)
pwn-term -e vim -u /opt/pwn-broker/vim/vimrc ~/pwn-broker/active/forest/notes.md
```

### Headless CLI Subcommands

```sh
pwn-term status [--json]            # Inspect live pwn-broker box, targets, VPN, scans, serve, recordings
pwn-term playbooks [name] [--json] [--include-secrets]  # List or render playbooks (secrets masked unless --include-secrets)
pwn-term config [--init]            # Print effective config.toml (or write starter config)
pwn-term cast-text <file.cast> [--force]                # Render timed .txt copy (infers box/target from header; --force overwrites)
```

## Keybindings

### Command Palette & Quick-Insert

| Shortcut | Action |
|---|---|
| `Ctrl+K` or `Ctrl+Shift+P` | Open Quick-Insert Command Palette (`Ctrl+K` passes through in alt-screen or when `ctrl_k_opens_palette = false`) |
| `Ctrl+Shift+G` | Open Targets (`@`) — tag pane, insert IP/hostname, `cd` to target folder |
| `Ctrl+Shift+U` | Open Credentials (`#`) — masked by default; `Tab` reveals; insert secret, NetExec flags, or Impacket spec |
| `Ctrl+Shift+B` | Open Playbooks (`?`) — browse installed `pwn-playbooks`, auto-fill `<TargetIP>`/`<Domain>`/`<LHOST>`, prompt inline for remaining placeholders |
| `Ctrl+Shift+S` | Open Serve URLs (`/`) — insert `wget`, PowerShell `iwr`/`WebClient`, or `curl -T` loot upload one-liners |

### Recording & Semantic Highlighting

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+R` | Start or stop per-pane asciicast v3 recording (`.cast` + timed `.txt` into `targets/<target>/recordings/`) |
| `Ctrl+Shift+H` | Toggle pentest semantic highlighting (active target IPs/hosts, VPN IP, IPv4/CIDR, IPv6, MACs, ports, URLs, NTLM/Kerberos hashes, flags, CVEs, win/fail/warn keywords) |
| `Ctrl+Click` | Copy any highlighted IP, MAC, URL, hash, CVE, or target hostname under the cursor |

### Tabs, Splits & Navigation

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+T` | New tab (inherits current backend) |
| `Ctrl+Shift+W` | Close focused pane (or tab if last pane) |
| `Ctrl+Shift+D` | Split pane horizontally (side-by-side) |
| `Ctrl+Shift+E` | Split pane vertically (top/bottom) |
| `Ctrl+Shift+Z` | Zoom / unzoom focused split pane |
| `Alt+Arrow` | Focus neighbor split pane |
| `Alt+Shift+Arrow` | Resize active split divider |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous tab |
| `Alt+1` .. `Alt+9` | Jump directly to tab 1–9 |

### Editing, Search & Display

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy selection / paste (respects bracketed paste) |
| `Right Click` / `Shift+Insert` | Paste from clipboard |
| `Double Click` / `Triple Click` | Select word / select whole line |
| `Ctrl+Shift+F` | Viewport search bar |
| `Shift+PageUp` / `Shift+PageDown` | Scroll history up / down |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Increase / decrease / reset font size |
| `Ctrl+Shift+L` | Cycle theme (`LX 263 Dawn` -> `LX 263 Steel` -> `LX 512 Day`) |

## Recording Compatibility with `pwn-broker` and `pwn-report`

When a box is open in `pwn-broker`, pressing `Ctrl+Shift+R` writes:

1. An asciicast v3 file at `targets/<target>/recordings/<YYYY-MM-DD_HHMM>[-n].cast` with exact `pwn-broker` header fields (`version: 3`, `term.cols`, `term.rows`, `timestamp`, `title: "<box> <target> <box_id>"`) and microsecond delta `"o"` / `"r"` events.
2. On Linux, a live `recstate` marker at `/opt/pwn-broker/run/recordings/<pid>` so `pwn-broker status` counts the pane and `pwn-broker finish` prevents closing the box while recording. On Windows driving Kali WSL 2, Win32 PIDs do not exist in Linux `/proc`, so live lock reporting uses the optional local IPC bridge documented in [IPC.md](IPC.md).
3. On stop (or pane exit), a sibling `<name>.txt` timed plain-text transcript matching `pwn-broker/casttext.py` (`box`, `target`, `started`, `cast` header lines, `HH:MM:SS` per-line timestamps, `---- YYYY-MM-DD ----` day dividers, and `[full-screen program until HH:MM:SS, see the cast]` notices).

Both files are ingested directly by `pwn-broker search`, `pwn-broker replay`, `pwn-broker finish`, and `pwn-report build`.
