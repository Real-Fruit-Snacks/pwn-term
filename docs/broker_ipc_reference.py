"""Reference NDJSON IPC server module for co-evolving `Real-Fruit-Snacks/pwn-broker`.

Drop into `src/pwn_broker/ipc.py` and call `start_server(session)` when a box opens.
Speaks protocol v1 matching `pwn-term/src/broker/ipc.rs`:
  - Linux default: Unix domain socket `/opt/pwn-broker/run/broker.sock` (mode 0600)
  - Optional WSL bridge: loopback TCP (`127.0.0.1:47391`, opt-in via config.toml)
"""

from __future__ import annotations

import json
import os
import socket
import threading
from pathlib import Path
from typing import Any, Callable

PROTOCOL_VERSION = 1


class BrokerIpcServer:
    """Lightweight newline-delimited JSON IPC server for `pwn-term`."""

    def __init__(
        self,
        socket_path: Path | None,
        *,
        tcp_port: int | None = None,
        broker_version: str = "0.1.x",
        on_request: Callable[[dict[str, Any]], dict[str, Any]],
    ) -> None:
        self._socket_path = socket_path
        self._tcp_port = tcp_port
        self._broker_version = broker_version
        self._on_request = on_request
        self._stop = threading.Event()
        self._sockets: list[socket.socket] = []
        self._threads: list[threading.Thread] = []
        self._recordings: dict[int, tuple[str, str]] = {}
        self._lock = threading.Lock()

    def start(self) -> None:
        if self._socket_path is not None and hasattr(socket, "AF_UNIX"):
            self._socket_path.parent.mkdir(parents=True, exist_ok=True)
            try:
                self._socket_path.unlink(missing_ok=True)
            except OSError:
                pass
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.bind(str(self._socket_path))
            os.chmod(self._socket_path, 0o600)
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

    def active_recordings(self) -> list[tuple[int, str, str]]:
        """Live `pwn-term` pane recordings registered over IPC (pane_id, target, cast_path)."""
        with self._lock:
            return [(pid, tgt, cast) for pid, (tgt, cast) in sorted(self._recordings.items())]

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
            threading.Thread(target=self._serve_client, args=(conn,), daemon=True).start()

    def _serve_client(self, conn: socket.socket) -> None:
        with conn:
            conn.settimeout(2.0)
            rfile = conn.makefile("r", encoding="utf-8", errors="replace")
            wfile = conn.makefile("w", encoding="utf-8")
            for raw in rfile:
                line = raw.strip()
                if not line:
                    continue
                try:
                    req = json.loads(line)
                    resp = self._dispatch(req)
                except Exception as exc:
                    resp = {"event": "error", "message": str(exc)}
                wfile.write(json.dumps(resp) + "\n")
                wfile.flush()

    def _dispatch(self, req: dict[str, Any]) -> dict[str, Any]:
        op = req.get("op")
        if op == "ping":
            return {
                "event": "pong",
                "version": PROTOCOL_VERSION,
                "broker_version": self._broker_version,
            }
        if op == "register_recording":
            pane_id = int(req["pane_id"])
            target = str(req["target"])
            cast_path = str(req["cast_path"])
            with self._lock:
                self._recordings[pane_id] = (target, cast_path)
            return {"event": "ok", "message": f"registered pane {pane_id} ({target})"}
        if op == "unregister_recording":
            pane_id = int(req["pane_id"])
            with self._lock:
                self._recordings.pop(pane_id, None)
            return {"event": "ok", "message": f"unregistered pane {pane_id}"}
        return self._on_request(req)
