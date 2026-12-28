//! Accepts connections and limits what they can take: files, and time.
//!
//! A new client always gets in. When there are too many connections, the one that keeps the server
//! waiting for the longest time is closed. So clients that send nothing, or never finish a
//! request, can't keep others out.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::Router;
use hyper::server::conn::http1;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::{sleep, timeout};

const CONNECTIONS: usize = 64;
/// For a client to send a request, to take an answer, or to do nothing.
const CLIENT_TIMEOUT: Duration = Duration::from_secs(10);
/// For a request to get a place.
const QUEUE_TIMEOUT: Duration = Duration::from_secs(5);
/// For the head of a request. A path with 32 names of 128 characters fits in it.
const HEAD_LIMIT: usize = 32 * 1024;

struct Connection {
    /// Since when the server waits for this client. `None` while it works on a request.
    waits_since: Mutex<Option<Instant>>,
}

tokio::task_local! {
    static CONNECTION: Arc<Connection>;
}

impl Connection {
    fn lock(&self) -> MutexGuard<'_, Option<Instant>> {
        self.waits_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn set_waiting(&self, waiting: bool) {
        *self.lock() = waiting.then(Instant::now);
    }

    fn waits_since(&self) -> Option<Instant> {
        *self.lock()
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
pub(crate) fn request_begins() {
    CONNECTION.with(|c| c.set_waiting(true));
}

/// Work on a request. The connection stays open while this exists.
pub struct Work {
    connection: Arc<Connection>,
    _permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Work {
    fn drop(&mut self) {
        self.connection.set_waiting(true);
    }
}

/// Waits for one of the `places`, or for nothing without them. `None` when that takes too long.
pub async fn begin_work(places: Option<&Arc<Semaphore>>) -> Option<Work> {
    let permit = match places {
        None => None,
        Some(places) => {
            let permit = Arc::clone(places).acquire_owned();
            Some(timeout(QUEUE_TIMEOUT, permit).await.ok()?.ok()?)
        }
    };
    let connection = CONNECTION.get();
    connection.set_waiting(false);
    Some(Work {
        connection,
        _permit: permit,
    })
}
