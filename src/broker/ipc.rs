//! Optional co-evolved `pwn-broker` NDJSON IPC client (protocol v1).
//!
//! Works over a Unix domain socket (`/opt/pwn-broker/run/broker.sock`) on Linux
//! or an explicit local TCP endpoint (e.g. `127.0.0.1:47391`) when bridged from
//! Windows 11 to Kali WSL 2. If `pwn-broker` does not expose the socket, `pwn-term`
//! gracefully uses on-disk state polling with zero errors.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;
const MAX_RESPONSE_BYTES: u64 = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const IO_TIMEOUT: Duration = Duration::from_millis(500);

static CLIENT_ID: LazyLock<String> = LazyLock::new(|| {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("pwn-term-{}-{:x}", std::process::id(), nanos)
});

/// Unique identifier for this `pwn-term` process so multiple instances never collide on `pane_id`.
pub fn process_client_id() -> &'static str {
    &CLIENT_ID
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum IpcRequest {
    Ping {
        version: u32,
    },
    GetStatus,
    SwitchTarget {
        target: String,
    },
    RegisterRecording {
        client_id: String,
        pane_id: u64,
        target: String,
        cast_path: String,
    },
    UnregisterRecording {
        client_id: String,
        pane_id: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum IpcResponse {
    Pong {
        version: u32,
        broker_version: String,
    },
    Ok {
        #[serde(default)]
        message: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum IpcEndpoint {
    #[cfg(unix)]
    Unix(std::path::PathBuf),
    Tcp(String),
}

impl IpcEndpoint {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(addr) = trimmed.strip_prefix("tcp://") {
            return is_loopback_tcp(addr).then(|| Self::Tcp(addr.to_string()));
        }
        if trimmed.contains(':') && !trimmed.starts_with('/') {
            return is_loopback_tcp(trimmed).then(|| Self::Tcp(trimmed.to_string()));
        }
        #[cfg(unix)]
        {
            let p = trimmed.strip_prefix("unix://").unwrap_or(trimmed);
            Some(Self::Unix(std::path::PathBuf::from(p)))
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    pub fn send(&self, req: &IpcRequest) -> Option<IpcResponse> {
        let mut line = serde_json::to_string(req).ok()?;
        line.push('\n');

        match self {
            Self::Tcp(addr) => {
                if !is_loopback_tcp(addr) {
                    return None;
                }
                let sock_addr = addr
                    .to_socket_addrs()
                    .ok()?
                    .find(|a| a.ip().is_loopback())?;
                let mut stream = TcpStream::connect_timeout(&sock_addr, CONNECT_TIMEOUT).ok()?;
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                stream.write_all(line.as_bytes()).ok()?;
                stream.flush().ok()?;
                read_bounded_response(stream)
            }
            #[cfg(unix)]
            Self::Unix(path) => {
                use std::os::unix::net::UnixStream;
                if !path.exists() {
                    return None;
                }
                let mut stream = UnixStream::connect(path).ok()?;
                let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
                let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                stream.write_all(line.as_bytes()).ok()?;
                stream.flush().ok()?;
                read_bounded_response(stream)
            }
        }
    }

    pub fn ping(&self) -> bool {
        matches!(
            self.send(&IpcRequest::Ping {
                version: PROTOCOL_VERSION
            }),
            Some(IpcResponse::Pong { .. })
        )
    }
}

fn is_loopback_tcp(addr: &str) -> bool {
    let lower = addr.trim().to_ascii_lowercase();
    if let Some((host, port)) = lower.rsplit_once(':') {
        if port.parse::<u16>().is_err() {
            return false;
        }
        let h = host.trim_matches(['[', ']']);
        return h == "127.0.0.1" || h == "::1" || h == "localhost";
    }
    false
}

fn read_bounded_response<R: Read>(stream: R) -> Option<IpcResponse> {
    let mut reader = BufReader::new(stream.take(MAX_RESPONSE_BYTES + 1));
    let mut resp = String::new();
    let n = reader.read_line(&mut resp).ok()?;
    if n == 0 || (n as u64) > MAX_RESPONSE_BYTES || !resp.ends_with('\n') {
        return None;
    }
    serde_json::from_str(&resp).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_messages_serialize_as_ndjson() {
        let req = IpcRequest::RegisterRecording {
            client_id: process_client_id().to_string(),
            pane_id: 7,
            target: "dc01".into(),
            cast_path:
                "/home/kali/pwn-broker/active/forest/targets/dc01/recordings/2026-12-17_0532.cast"
                    .into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"op\":\"register_recording\""));
        assert!(json.contains("\"client_id\":\"pwn-term-"));
        let round: IpcRequest = serde_json::from_str(&json).unwrap();
        match round {
            IpcRequest::RegisterRecording {
                client_id,
                pane_id,
                target,
                ..
            } => {
                assert!(client_id.starts_with("pwn-term-"));
                assert_eq!(pane_id, 7);
                assert_eq!(target, "dc01");
            }
            _ => panic!("wrong variant"),
        }
    }

    #[test]
    fn bounded_response_rejects_oversized_line() {
        let huge = format!(
            "{{\"event\":\"ok\",\"message\":\"{}\"}}\n",
            "a".repeat(70_000)
        );
        assert!(read_bounded_response(huge.as_bytes()).is_none());
    }

    /// Answers one connection with `reply` and returns the request it got.
    fn broker(reply: &'static str) -> (IpcEndpoint, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let served = std::thread::spawn(move || {
            let asked = std::time::Instant::now();
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) => {
                        assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock, "{e}");
                        assert!(asked.elapsed().as_secs() < 10, "nobody asked");
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            // On Windows it doesn't block either, like the listener it comes from.
            stream.set_nonblocking(false).unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            stream.write_all(reply.as_bytes()).unwrap();
            line
        });
        (IpcEndpoint::parse(&addr).unwrap(), served)
    }

    #[test]
    fn a_broker_on_this_computer_answers_a_ping() {
        const PONG: &str = "{\"event\":\"pong\",\"version\":1,\"broker_version\":\"2.0\"}\n";
        // A busy computer can take longer to answer than the client waits, so it gets a few tries.
        let answered = (0..20).any(|_| {
            let (endpoint, served) = broker(PONG);
            let pong = endpoint.ping();
            let request = served.join().unwrap();
            assert!(request.contains("\"op\":\"ping\""), "{request}");
            pong
        });
        assert!(answered);

        for reply in ["", "not json\n", PONG.trim_end()] {
            let (endpoint, served) = broker(reply);
            assert!(!endpoint.ping(), "{reply:?}");
            served.join().unwrap();
        }
    }

    /// Requests name boxes, targets and recording paths, so they stay on this computer.
    #[test]
    fn only_addresses_on_this_computer_are_accepted() {
        for addr in [
            "127.0.0.1:47391",
            "tcp://127.0.0.1:47391",
            " LOCALHOST:47391 ",
            "[::1]:47391",
        ] {
            assert!(
                matches!(IpcEndpoint::parse(addr), Some(IpcEndpoint::Tcp(_))),
                "{addr}"
            );
        }
        for addr in [
            "",
            "  ",
            "10.10.10.5:47391",
            "0.0.0.0:47391",
            "tcp://broker.lab:47391",
            "127.0.0.1.evil.example:47391",
            "localhost@10.10.10.5:47391",
            "127.0.0.1:99999",
            "tcp://127.0.0.1",
        ] {
            assert!(IpcEndpoint::parse(addr).is_none(), "{addr:?}");
        }
        let direct = IpcEndpoint::Tcp("10.10.10.5:47391".into());
        assert!(!direct.ping());
    }
}
