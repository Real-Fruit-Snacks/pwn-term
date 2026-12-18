//! Optional co-evolved `pwn-broker` NDJSON IPC protocol.
//!
//! Works over a Unix domain socket (`/opt/pwn-broker/run/broker.sock`) on Linux
//! or an explicit local TCP endpoint (e.g. `127.0.0.1:47391`) when bridged from
//! Windows 11 to Kali WSL 2. If `pwn-broker` does not expose the socket, `pwn-term`
//! gracefully uses on-disk state polling with zero errors.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const PROTOCOL_VERSION: u32 = 1;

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
        pane_id: u64,
        target: String,
        cast_path: String,
    },
    UnregisterRecording {
        pane_id: u64,
    },
    RunBrokerCommand {
        line: String,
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
    OpenNote {
        box_id: String,
        note_path: String,
        vimrc_path: String,
    },
    CloseNote {
        box_id: String,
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
            return Some(Self::Tcp(addr.to_string()));
        }
        if trimmed.contains(':') && !trimmed.starts_with('/') {
            return Some(Self::Tcp(trimmed.to_string()));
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
                let mut stream = TcpStream::connect(addr).ok()?;
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                stream.write_all(line.as_bytes()).ok()?;
                stream.flush().ok()?;
                let mut reader = BufReader::new(stream);
                let mut resp = String::new();
                reader.read_line(&mut resp).ok()?;
                serde_json::from_str(&resp).ok()
            }
            #[cfg(unix)]
            Self::Unix(path) => {
                use std::os::unix::net::UnixStream;
                if !path.exists() {
                    return None;
                }
                let mut stream = UnixStream::connect(path).ok()?;
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                stream.write_all(line.as_bytes()).ok()?;
                stream.flush().ok()?;
                let mut reader = BufReader::new(stream);
                let mut resp = String::new();
                reader.read_line(&mut resp).ok()?;
                serde_json::from_str(&resp).ok()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_messages_serialize_as_ndjson() {
        let req = IpcRequest::RegisterRecording {
            pane_id: 7,
            target: "dc01".into(),
            cast_path: "/home/kali/pwn-broker/active/forest/targets/dc01/recordings/2026-12-17_0532.cast".into(),
        };
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"op\":\"register_recording\""));
        let round: IpcRequest = serde_json::from_str(&json).unwrap();
        match round {
            IpcRequest::RegisterRecording { pane_id, target, .. } => {
                assert_eq!(pane_id, 7);
                assert_eq!(target, "dc01");
            }
            _ => panic!("wrong variant"),
        }
    }
}
