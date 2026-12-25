//! Writes to a pane's PTY from a thread of its own, so a program that has stopped reading its
//! input never blocks the window.

use std::io::{self, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread;

/// Terminal query replies that may wait to be written. More are dropped, so a flood of
/// queries from a program that never reads the answers cannot pile up in memory.
const MAX_QUEUED_REPLIES: usize = 64;

enum Message {
    Input(Vec<u8>),
    Reply(Vec<u8>),
    Close,
}

/// Queues bytes for the PTY. Clones write to the same PTY, in the order they are called.
#[derive(Clone)]
pub struct PtyInput {
    queue: Sender<Message>,
    queued_replies: Arc<AtomicUsize>,
}

impl PtyInput {
    /// Start the thread that owns `writer`. It ends, dropping `writer`, after [`Self::close`].
    pub fn spawn(pane_id: u64, mut writer: Box<dyn Write + Send>) -> io::Result<Self> {
        let (queue, messages) = mpsc::channel();
        let queued_replies = Arc::new(AtomicUsize::new(0));
        let replies = Arc::clone(&queued_replies);
        thread::Builder::new()
            .name(format!("pty-write-{pane_id}"))
            .spawn(move || {
                for message in messages {
                    let bytes = match message {
                        Message::Input(bytes) => bytes,
                        Message::Reply(bytes) => {
                            replies.fetch_sub(1, Ordering::Relaxed);
                            bytes
                        }
                        Message::Close => break,
                    };
                    let _ = writer.write_all(&bytes);
                    let _ = writer.flush();
                }
            })?;
        Ok(Self {
            queue,
            queued_replies,
        })
    }

    /// Queue typed or pasted input. Returns at once; input for a closed PTY is dropped.
    pub fn send(&self, bytes: &[u8]) {
        let _ = self.queue.send(Message::Input(bytes.to_vec()));
    }

    /// Queue the answer to a terminal query (`DSR`/`DA`), or drop it when too many wait.
    pub fn reply(&self, bytes: Vec<u8>) {
        if self.queued_replies.fetch_add(1, Ordering::Relaxed) >= MAX_QUEUED_REPLIES
            || self.queue.send(Message::Reply(bytes)).is_err()
        {
            self.queued_replies.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Close the PTY's input once everything queued so far is written.
    pub fn close(&self) {
        let _ = self.queue.send(Message::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Condvar, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Pipe {
        open: bool,
        dropped: bool,
        written: Vec<u8>,
    }

    /// A PTY whose program reads nothing until `open` is set.
    #[derive(Clone, Default)]
    struct StuckPty(Arc<(Mutex<Pipe>, Condvar)>);

    impl StuckPty {
        fn update(&self, change: impl FnOnce(&mut Pipe)) {
            change(&mut self.0 .0.lock().unwrap());
            self.0 .1.notify_all();
        }

        fn wait_until_dropped(&self) -> Vec<u8> {
            let (lock, changed) = &*self.0;
            let (pipe, timeout) = changed
                .wait_timeout_while(lock.lock().unwrap(), Duration::from_secs(10), |p| {
                    !p.dropped
                })
                .unwrap();
            assert!(!timeout.timed_out(), "the writer thread did not end");
            pipe.written.clone()
        }
    }

    struct StuckWriter(StuckPty);

    impl Write for StuckWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let (lock, changed) = &*self.0 .0;
            let mut pipe = changed
                .wait_while(lock.lock().unwrap(), |p| !p.open)
                .unwrap();
            pipe.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for StuckWriter {
        fn drop(&mut self) {
            self.0.update(|p| p.dropped = true);
        }
    }

    #[test]
    fn a_paste_into_a_program_that_reads_nothing_returns_at_once() {
        let pty = StuckPty::default();
        let input = PtyInput::spawn(1, Box::new(StuckWriter(pty.clone()))).unwrap();
        let paste = vec![b'x'; 4 * 1024 * 1024];
        let start = Instant::now();
        input.send(&paste);
        input.send(b"typed after");
        input.close();
        input.send(b"after close");
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "sending blocked on the program"
        );

        pty.update(|p| p.open = true);
        let written = pty.wait_until_dropped();
        assert_eq!(written.len(), paste.len() + b"typed after".len());
        assert!(written.ends_with(b"xtyped after"));
    }

    #[test]
    fn a_flood_of_queries_keeps_only_a_few_replies() {
        let pty = StuckPty::default();
        let input = PtyInput::spawn(2, Box::new(StuckWriter(pty.clone()))).unwrap();
        for _ in 0..100_000 {
            input.reply(b"r".to_vec());
        }
        input.close();
        pty.update(|p| p.open = true);
        // One more than the limit when the thread already holds a reply.
        assert!(pty.wait_until_dropped().len() <= MAX_QUEUED_REPLIES + 1);
    }
}
