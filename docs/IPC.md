# pwn-broker Co-Evolution IPC Specification (v1)

`pwn-term` works out of the box against an unmodified `pwn-broker` installation by reading `/opt/pwn-broker/run/` and `~/pwn-broker/active/` directly (including over `\\wsl.localhost\<distro>\` from Windows 11).

To support multi-pane Windows WSL recording locks cleanly alongside Linux PID markers, `pwn-broker` can expose an optional local NDJSON request/response IPC listener.

## Transport

- **Linux:** Unix domain socket at `/opt/pwn-broker/run/broker.sock` (created with `umask 0o177` / mode `0600` on box open and unlinked on `quit`/`finish`).
- **Windows <-> Kali WSL 2:** Optional loopback TCP listener (`127.0.0.1:47391`, configured via `ipc_endpoint = "tcp://127.0.0.1:47391"` in `pwn-term`'s `config.toml`), restricted strictly to loopback addresses (`127.0.0.1` / `::1` / `localhost`).
- **Framing & Safety:** One UTF-8 JSON object per line (`\n`-delimited), capped at `64 KiB` per message with a `500 ms` connect/I/O timeout. The server closes the connection immediately on any malformed or non-JSON line (blocking cross-protocol HTTP smuggling) and only permits the explicit v1 operations below (no arbitrary command execution op).

## Client Requests (`pwn-term` -> `pwn-broker`)

Every recording registration carries a unique per-process `client_id` paired with `pane_id` so multiple concurrent `pwn-term` windows never overwrite or clear each other's recording locks. `pwn-term` currently dispatches `ping`, `register_recording`, and `unregister_recording`; `get_status` and `switch_target` are reserved in the v1 schema for future broker hooks.

```json
{"op":"ping","version":1}
{"op":"get_status"}
{"op":"switch_target","target":"dc01"}
{"op":"register_recording","client_id":"pwn-term-4210-1a2b","pane_id":3,"target":"dc01","cast_path":"/home/kali/pwn-broker/active/2026-12-17_htb_forest/targets/dc01/recordings/2026-12-17_0532.cast"}
{"op":"unregister_recording","client_id":"pwn-term-4210-1a2b","pane_id":3}
```

## Server Responses (`pwn-broker` -> `pwn-term`)

```json
{"event":"pong","version":1,"broker_version":"0.1.17"}
{"event":"ok","message":"registered pwn-term-4210-1a2b:3 (dc01)"}
{"event":"error","message":"no target named dc99"}
```

## Recommended `pwn-broker` Hooks

1. **`recstate.py`:** Merge `BrokerIpcServer.active_recordings()` (keyed by `(client_id, pane_id)` with TTL expiry) alongside PID markers so Windows WSL `pwn-term` panes block `finish` cleanly while recording without relying on Win32 PIDs in Linux `/proc`.
2. **Reference module:** Drop [broker_ipc_reference.py](broker_ipc_reference.py) into `src/pwn_broker/ipc.py` as the starting point for v1 request/response integration.
