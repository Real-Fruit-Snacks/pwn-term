"""Reference NDJSON IPC server module for co-evolving `Real-Fruit-Snacks/pwn-broker`.

Drop into `src/pwn_broker/ipc.py` and call `start_server(session)` when a box opens.
Speaks request/response protocol v1 matching `pwn-term/src/broker/ipc.rs`:
  - Linux default: Unix domain socket `/opt/pwn-broker/run/broker.sock` (mode 0600)
  - Optional WSL bridge: loopback TCP (`127.0.0.1:47391`, opt-in via config.toml)
"""

from __future__ import annotations

import json
import os
import socket
import threading
import time
from pathlib import Path
from typing import Any, Callable

PROTOCOL_VERSION = 1
MAX_LINE_BYTES = 64 * 1024
MAX_CONCURRENT_CLIENTS = 16
MAX_RECORDINGS = 256
DEFAULT_RECORDING_TTL_SECS = 6 * 3600


class BrokerIpcServer:
    """Lightweight newline-delimited JSON IPC server for `pwn-term`."""

    def __init__(
        self,
        socket_path: Path | None,
        *,
        tcp_port: int | None = None,
        broker_version: str = "0.1.x",
        recording_ttl_secs: float = DEFAULT_RECORDING_TTL_SECS,
        on_request: Callable[[dict[str, Any]], dict[str, Any]],
    ) -> None:
        self._socket_path = socket_path
        self._tcp_port = tcp_port
        self._broker_version = broker_version
        self._recording_ttl_secs = recording_ttl_secs
        self._on_request = on_request
        self._stop = threading.Event()
        self._sockets: list[socket.socket] = []
        self._threads: list[threading.Thread] = []
        # Keyed by (client_id, pane_id) -> (target, cast_path, updated_monotonic)
        self._recordings: dict[tuple[str, int], tuple[str, str, float]] = {}
        self._lock = threading.Lock()
        self._client_sem = threading.Semaphore(MAX_CONCURRENT_CLIENTS)

    def start(self) -> None:
        if self._socket_path is not None and hasattr(socket, "AF_UNIX"):
            self._socket_path.parent.mkdir(parents=True, exist_ok=True)
            try:
                self._socket_path.unlink(missing_ok=True)
            except OSError:
                pass
            old_umask = os.umask(0o177)
            try:
                sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                sock.bind(str(self._socket_path))
                os.chmod(self._socket_path, 0o600)
            finally:
                os.umask(old_umask)
            sock.listen(8)
            sock.settimeout(0.5)
            self._sockets.append(sock)
            self._spawn_accept(sock, "pwn-broker-ipc-unix")

        if self._tcp_port:
            sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            sock.bind(("127.0.0.1", int(self._tcp_port)))
            sock.listen(8)
            sock.settimeout(0.5)
            self._sockets.append(sock)
            self._spawn_accept(sock, "pwn-broker-ipc-tcp")

    def active_recordings(self) -> list[tuple[str, int, str, str]]:
        """Live `pwn-term` pane recordings registered over IPC: (client_id, pane_id, target, cast_path)."""
        now = time.monotonic()
        with self._lock:
            expired = [
                k for k, (_, _, ts) in self._recordings.items() if now - ts > self._recording_ttl_secs
            ]
            for k in expired:
                self._recordings.pop(k, None)
            return [
                (cid, pid, tgt, cast)
                for (cid, pid), (tgt, cast, _) in sorted(self._recordings.items())
            ]

    def stop(self) -> None:
        self._stop.set()
        for sock in self._sockets:
            try:
                sock.close()
            except OSError:
                pass
        if self._socket_path is not None:
            try:
                self._socket_path.unlink(missing_ok=True)
            except OSError:
                pass

    def _spawn_accept(self, sock: socket.socket, name: str) -> None:
        t = threading.Thread(target=self._accept_loop, args=(sock,), name=name, daemon=True)
        t.start()
        self._threads.append(t)

    def _accept_loop(self, sock: socket.socket) -> None:
        while not self._stop.is_set():
            try:
                conn, _ = sock.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            if not self._client_sem.acquire(blocking=False):
                try:
                    conn.close()
                except OSError:
                    pass
                continue
            threading.Thread(target=self._serve_client, args=(conn,), daemon=True).start()

    def _send_json(self, wfile: Any, payload: dict[str, Any]) -> bool:
        try:
            wfile.write(json.dumps(payload) + "\n")
            wfile.flush()
            return True
        except OSError:
            return False

    def _serve_client(self, conn: socket.socket) -> None:
        try:
            with conn:
                conn.settimeout(2.0)
                try:
                    with conn.makefile("rb") as rfile, conn.makefile("w", encoding="utf-8") as wfile:
                        while True:
                            raw = rfile.readline(MAX_LINE_BYTES + 1)
                            if not raw:
                                break
                            if len(raw) > MAX_LINE_BYTES or not raw.endswith(b"\n"):
                                self._send_json(
                                    wfile,
                                    {"event": "error", "message": "request exceeds 64 KiB limit"},
                                )
                                break
                            line = raw.decode("utf-8", errors="replace").strip()
                            if not line:
                                continue
                            try:
                                req = json.loads(line)
                                if not isinstance(req, dict):
                                    raise ValueError("request must be a JSON object")
                            except Exception as exc:
                                # Close immediately on any malformed/non-JSON line (e.g. HTTP headers)
                                # to prevent cross-protocol request smuggling over loopback TCP.
                                self._send_json(
                                    wfile,
                                    {"event": "error", "message": f"invalid framing: {exc}"},
                                )
                                break
                            try:
                                resp = self._dispatch(req)
                            except Exception as exc:
                                resp = {"event": "error", "message": str(exc)}
                            if not self._send_json(wfile, resp):
                                break
                except (socket.timeout, OSError):
                    pass
        finally:
            self._client_sem.release()

    def _dispatch(self, req: dict[str, Any]) -> dict[str, Any]:
        op = req.get("op")
        if op == "ping":
            return {
                "event": "pong",
                "version": PROTOCOL_VERSION,
                "broker_version": self._broker_version,
            }
        if op == "register_recording":
            client_id = str(req.get("client_id") or "").strip()
            if not client_id:
                return {"event": "error", "message": "client_id is required"}
            pane_id = int(req["pane_id"])
            target = str(req["target"])
            cast_path = str(req["cast_path"])
            now = time.monotonic()
            with self._lock:
                expired = [
                    k for k, (_, _, ts) in self._recordings.items() if now - ts > self._recording_ttl_secs
                ]
                for k in expired:
                    self._recordings.pop(k, None)
                key = (client_id, pane_id)
                if key not in self._recordings and len(self._recordings) >= MAX_RECORDINGS:
                    return {"event": "error", "message": "recording table full"}
                self._recordings[key] = (target, cast_path, now)
            return {"event": "ok", "message": f"registered {client_id}:{pane_id} ({target})"}
        if op == "unregister_recording":
            client_id = str(req.get("client_id") or "").strip()
            if not client_id:
                return {"event": "error", "message": "client_id is required"}
            pane_id = int(req["pane_id"])
            with self._lock:
                self._recordings.pop((client_id, pane_id), None)
            return {"event": "ok", "message": f"unregistered {client_id}:{pane_id}"}
        if op not in {"get_status", "switch_target"}:
            return {"event": "error", "message": f"unsupported op: {op!r}"}
        return self._on_request(req)
