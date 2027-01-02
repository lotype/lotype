//! Dedicated bounded stdin writer thread for [`super::LspSession`].
//!
//! Decouples `stdin` writes from the `stdout` reader thread so replying to a
//! server-initiated JSON-RPC request can never deadlock against a full pipe,
//! and lets foreground requests time out if a stalled server stops draining
//! `stdin`.

use std::io::Write;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

use super::protocol::{write_msg, write_null_response};

const WRITE_QUEUE_CAPACITY: usize = 64;

enum WriteJob {
    Request {
        msg: Value,
        done: mpsc::SyncSender<Result<(), String>>,
    },
    Reply {
        id: Value,
    },
}

#[derive(Clone)]
pub(super) struct StdinWriter {
    tx: mpsc::SyncSender<WriteJob>,
}

impl StdinWriter {
    pub(super) fn spawn(mut writer: impl Write + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<WriteJob>(WRITE_QUEUE_CAPACITY);
        std::thread::spawn(move || {
            while let Ok(job) = rx.recv() {
                match job {
                    WriteJob::Request { msg, done } => {
                        let res = write_msg(&mut writer, &msg);
                        let failed = res.is_err();
                        let _ = done.send(res);
                        if failed {
                            break;
                        }
                    }
                    WriteJob::Reply { id } => {
                        if write_null_response(&mut writer, &id).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self { tx }
    }

    /// Enqueues a null response for a server-initiated request without ever
    /// blocking the stdout reader thread.
    pub(super) fn try_reply(&self, id: Value) {
        let _ = self.tx.try_send(WriteJob::Reply { id });
    }

    /// Writes a foreground request or notification and waits up to `timeout`
    /// for the writer thread to finish flushing it.
    pub(super) fn send_timed(&self, msg: &Value, timeout: Duration) -> Result<(), String> {
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let job = WriteJob::Request {
            msg: msg.clone(),
            done: done_tx,
        };
        self.tx.try_send(job).map_err(|err| match err {
            mpsc::TrySendError::Full(_) => "LSP stdin write queue full".to_owned(),
            mpsc::TrySendError::Disconnected(_) => "LSP stdin writer closed".to_owned(),
        })?;
        done_rx.recv_timeout(timeout).map_err(|err| match err {
            mpsc::RecvTimeoutError::Timeout => "LSP stdin write timed out".to_owned(),
            mpsc::RecvTimeoutError::Disconnected => "LSP stdin writer closed".to_owned(),
        })?
    }
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::json;

    use super::*;

    struct BlockedWriter {
        release: Arc<(Mutex<bool>, std::sync::Condvar)>,
    }

    impl Write for BlockedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let (lock, cvar) = &*self.release;
            let mut ready = lock.lock().unwrap();
            while !*ready {
                ready = cvar.wait(ready).unwrap();
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn send_timed_and_try_reply_do_not_deadlock_on_stalled_stdin() {
        let gate = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let writer = StdinWriter::spawn(BlockedWriter {
            release: gate.clone(),
        });

        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
        let err = writer
            .send_timed(&msg, Duration::from_millis(25))
            .expect_err("stalled writer must time out");
        assert!(err.contains("timed out"), "unexpected error: {err}");

        // Filling the queue with server replies never blocks the caller.
        for i in 0..(WRITE_QUEUE_CAPACITY * 2) {
            writer.try_reply(json!(i));
        }

        // Unblock the mock writer so its thread exits cleanly.
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
}
