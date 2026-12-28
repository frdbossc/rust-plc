//! Accepts connections and limits what they can take: files, threads and time.
//!
//! A new client always gets in. When there are too many connections, the one that keeps the server
//! waiting for the longest time is closed. So clients that send nothing, or never finish a
//! request, can't keep others out.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::{sleep, timeout};

use crate::lock;

const CONNECTIONS: usize = 64;
/// For a client to send a request, to take an answer, or to do nothing.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(10);
/// For a request to get a thread.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(5);

const REQUEST_THREADS: usize = 8;
const MCP_THREADS: usize = 4;
const STOP_THREADS: usize = 4;
/// MCP messages with a program in it, that are there at the same time.
const LONG_MESSAGES: usize = 4;
/// Large answers that wait for their client to take them.
const LARGE_ANSWERS: usize = 16;
/// For the head of a request. A path with 32 names of 128 characters fits in it.
const HEAD_LIMIT: usize = 32 * 1024;
pub const THREADS: usize = REQUEST_THREADS + MCP_THREADS + STOP_THREADS;

/// Which threads a request may use. Requests wait for the scan, and one MCP request can be a
/// batch, so each kind has its own.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Lane {
    Request,
    Mcp,
    /// Never waits for the others.
    Stop,
}

struct Lanes {
    requests: Arc<Semaphore>,
    mcp: Arc<Semaphore>,
    long_messages: Arc<Semaphore>,
    large_answers: Arc<Semaphore>,
}

struct Connection {
    /// Since when the server waits for this client. `None` while it works on a request.
    waits_since: Mutex<Option<Instant>>,
    lanes: Arc<Lanes>,
}

tokio::task_local! {
    static CONNECTION: Arc<Connection>;
}

impl Connection {
    fn set_waiting(&self, waiting: bool) {
        *lock(&self.waits_since) = waiting.then(Instant::now);
    }

    fn waits_since(&self) -> Option<Instant> {
        *lock(&self.waits_since)
    }

    /// Ends when the client has kept the server waiting for too long.
    async fn client_timeout(&self) {
        loop {
            let waited = self.waits_since().map_or(Duration::ZERO, |t| t.elapsed());
            let left = CLIENT_TIMEOUT.saturating_sub(waited);
            if left.is_zero() {
                return;
            }
            sleep(left).await;
        }
    }
}

/// Runs until it is dropped.
pub async fn serve(listener: TcpListener, router: Router) {
    let lanes = Arc::new(Lanes {
        requests: Arc::new(Semaphore::new(REQUEST_THREADS)),
        mcp: Arc::new(Semaphore::new(MCP_THREADS)),
        long_messages: Arc::new(Semaphore::new(LONG_MESSAGES)),
        large_answers: Arc::new(Semaphore::new(LARGE_ANSWERS)),
    });
    let service = TowerToHyperService::new(router);
    let mut open: Vec<(Arc<Connection>, AbortHandle)> = Vec::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Such as too many open files in the process.
            sleep(Duration::from_millis(50)).await;
            continue;
        };
        open.retain(|(_, task)| !task.is_finished());
        if open.len() >= CONNECTIONS && !close_the_slowest(&mut open) {
            continue; // the server works on a request of each
        }
        let connection = Arc::new(Connection {
            waits_since: Mutex::new(Some(Instant::now())),
            lanes: Arc::clone(&lanes),
        });
        let http = http1::Builder::new()
            .max_buf_size(HEAD_LIMIT)
            .serve_connection(TokioIo::new(stream), service.clone());
        let task = tokio::spawn(CONNECTION.scope(Arc::clone(&connection), async {
            tokio::select! {
                _ = http => {} // an error is for the client
                () = async { CONNECTION.get().client_timeout().await } => {}
            }
        }));
        open.push((connection, task.abort_handle()));
    }
}

fn close_the_slowest(open: &mut Vec<(Arc<Connection>, AbortHandle)>) -> bool {
    let waiting = open
        .iter()
        .enumerate()
        .filter_map(|(i, (connection, _))| Some((connection.waits_since()?, i)));
    let Some((_, slowest)) = waiting.min() else {
        return false;
    };
    open.swap_remove(slowest).1.abort();
    true
}

/// Called when the head of a request is complete.
pub fn request_begins() {
    CONNECTION.with(|c| c.set_waiting(true));
}

/// For an MCP message that isn't short. `None` when there are enough of them.
pub fn long_message() -> Option<OwnedSemaphorePermit> {
    let messages = CONNECTION.with(|c| Arc::clone(&c.lanes.long_messages));
    messages.try_acquire_owned().ok()
}

/// A text that counts as a large answer until the client has it, or has gone. `None` when there
/// are enough of them.
pub fn large_answer(text: String) -> Option<Bytes> {
    struct Answer {
        text: String,
        _permit: OwnedSemaphorePermit,
    }
    impl AsRef<[u8]> for Answer {
        fn as_ref(&self) -> &[u8] {
            self.text.as_bytes()
        }
    }
    let answers = CONNECTION.with(|c| Arc::clone(&c.lanes.large_answers));
    let permit = answers.try_acquire_owned().ok()?;
    Some(Bytes::from_owner(Answer {
        text,
        _permit: permit,
    }))
}

/// A place on one of the threads. The connection stays open while this exists.
pub struct Work {
    connection: Arc<Connection>,
    _permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.connection.set_waiting(true);
    }
}

/// Waits for a thread. `None` when that takes too long.
pub async fn begin_work(lane: Lane) -> Option<Work> {
    let connection = CONNECTION.get();
    let permits = match lane {
        Lane::Request => Some(&connection.lanes.requests),
        Lane::Mcp => Some(&connection.lanes.mcp),
        Lane::Stop => None,
    };
    let permit = match permits {
        None => None,
        Some(permits) => {
            let permit = Arc::clone(permits).acquire_owned();
            Some(timeout(QUEUE_TIMEOUT, permit).await.ok()?.ok()?)
        }
    };
    connection.set_waiting(false);
    Some(Work {
        connection,
        _permit: permit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_answer_counts_until_it_is_dropped() {
        let semaphore = |permits| Arc::new(Semaphore::new(permits));
        let lanes = Lanes {
            requests: semaphore(1),
            mcp: semaphore(1),
            long_messages: semaphore(LONG_MESSAGES),
            large_answers: semaphore(LARGE_ANSWERS),
        };
        let connection = Arc::new(Connection {
            waits_since: Mutex::new(None),
            lanes: Arc::new(lanes),
        });
        CONNECTION.sync_scope(connection, || {
            let answer = || large_answer("text".to_string());
            let mut answers: Vec<_> = (0..LARGE_ANSWERS).map(|_| answer().unwrap()).collect();
            assert_eq!(answers[0], "text");
            assert!(answer().is_none());
            // A copy of the same bytes, as hyper has it while it sends them.
            let copy = answers[0].clone();
            answers.remove(0);
            assert!(answer().is_none());
            drop(copy);
            assert!(answer().is_some());
        });
    }
}
