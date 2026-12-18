# pwn-broker Co-Evolution IPC Specification (v1)

`pwn-term` works out of the box against an unmodified `pwn-broker` installation by reading `/opt/pwn-broker/run/` and `~/pwn-broker/active/` directly (including over `\\wsl.localhost\<distro>\` from Windows 11).

To unlock zero-latency push updates, multi-pane Windows WSL recording locks, and in-window `notes.md` panes, `pwn-broker` can expose an optional local NDJSON IPC listener.

## Transport

- **Linux:** Unix domain socket at `/opt/pwn-broker/run/broker.sock` (`chmod 0600`, created on box open and unlinked on `quit`/`finish`).
- **Windows <-> Kali WSL 2:** Optional loopback TCP listener (`127.0.0.1:47391`, configured via `ipc_endpoint = "tcp://127.0.0.1:47391"` in `pwn-term`'s `config.toml`), bound to loopback only.
- **Framing:** One UTF-8 JSON object per line (`\n`-delimited).

## Client Requests (`pwn-term` -> `pwn-broker`)

```json
{"op":"ping","version":1}
{"op":"get_status"}
{"op":"switch_target","target":"dc01"}
{"op":"register_recording","pane_id":3,"target":"dc01","cast_path":"/home/kali/pwn-broker/active/2026-12-17_htb_forest/targets/dc01/recordings/2026-12-17_0532.cast"}
{"op":"unregister_recording","pane_id":3}
{"op":"run_broker_command","line":"serve"}
```

## Server Responses & Events (`pwn-broker` -> `pwn-term`)

```json
{"event":"pong","version":1,"broker_version":"0.1.17"}
{"event":"ok","message":"target switched to dc01"}
{"event":"error","message":"no target named dc99"}
{"event":"open_note","box_id":"box-1","note_path":"/home/kali/pwn-broker/active/2026-12-17_htb_forest/notes.md","vimrc_path":"/opt/pwn-broker/vim/vimrc"}
{"event":"close_note","box_id":"box-1"}
```

## Recommended `pwn-broker` Hooks

1. **`recstate.py`:** Accept `register_recording` / `unregister_recording` alongside PID markers so Windows WSL `pwn-term` panes block `finish` cleanly while recording without relying on Win32 PIDs in Linux `/proc`.
2. **`notewindow.py`:** When `broker.sock` has a connected `pwn-term` client, send `{"event":"open_note",...}` so `notes.md` opens in a dedicated split pane instead of spawning an external terminal window; fall back to `[settings.terminal, "-e", ...]` otherwise.
3. **`shell/app.py`:** Broadcast `snapshot_changed` after `target`, `cred`, `serve`, `scan`, and `vpn` mutations so the `pwn-term` HUD updates immediately without waiting for the poll interval.
