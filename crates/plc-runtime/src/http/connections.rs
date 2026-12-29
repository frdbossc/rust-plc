//! The threads and the memory that the requests to the PLC may take together.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use plc_http::connections::{self, Work};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const REQUEST_THREADS: usize = 8;
const MCP_THREADS: usize = 4;
const STOP_THREADS: usize = 4;
/// MCP messages with a program in it, that are there at the same time.
const LONG_MESSAGES: usize = 4;
/// Large answers that wait for their client to take them.
const LARGE_ANSWERS: usize = 16;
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

pub struct Lanes {
    requests: Arc<Semaphore>,
    mcp: Arc<Semaphore>,
    long_messages: Arc<Semaphore>,
    large_answers: Arc<Semaphore>,
}

tokio::task_local! {
    static LANES: Arc<Lanes>;
}

impl Lanes {
    /// For one server.
    pub fn new() -> Arc<Lanes> {
        let semaphore = |permits| Arc::new(Semaphore::new(permits));
        Arc::new(Lanes {
            requests: semaphore(REQUEST_THREADS),
            mcp: semaphore(MCP_THREADS),
            long_messages: semaphore(LONG_MESSAGES),
            large_answers: semaphore(LARGE_ANSWERS),
        })
    }
}

/// Lets the functions below find the lanes of the server that has this request.
pub async fn with_lanes(State(lanes): State<Arc<Lanes>>, request: Request, next: Next) -> Response {
    LANES.scope(lanes, next.run(request)).await
}

/// For an MCP message that isn't short. `None` when there are enough of them.
pub fn long_message() -> Option<OwnedSemaphorePermit> {
    let messages = LANES.with(|lanes| Arc::clone(&lanes.long_messages));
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
    let answers = LANES.with(|lanes| Arc::clone(&lanes.large_answers));
    let permit = answers.try_acquire_owned().ok()?;
    Some(Bytes::from_owner(Answer {
        text,
        _permit: permit,
    }))
}

/// Waits for a thread. `None` when that takes too long.
pub async fn begin_work(lane: Lane) -> Option<Work> {
    let lanes = LANES.get();
    let places = match lane {
        Lane::Request => Some(&lanes.requests),
        Lane::Mcp => Some(&lanes.mcp),
        Lane::Stop => None,
    };
    connections::begin_work(places).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_answer_counts_until_it_is_dropped() {
        LANES.sync_scope(Lanes::new(), || {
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
