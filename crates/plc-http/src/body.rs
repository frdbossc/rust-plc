//! The bodies of requests, with a limit on the memory of all of them together.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use http_body_util::BodyExt;
use hyper::body::Body as _;
use tokio::time::{timeout, timeout_at, Instant};

use crate::error;

/// Of every request that isn't for a file, a program or an MCP message. Far more than the longest
/// one needs: all simulated inputs at once.
pub const SHORT: usize = 16 * 1024;
/// How long a client that is refused may go on sending, so that it gets to read the answer.
const REFUSE_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Limit {
    pub bytes: usize,
    /// For the whole body to arrive.
    pub time: Duration,
    /// The end of the sentence that refuses a longer one.
    pub hint: &'static str,
}

/// The whole body, or the answer that refuses it. `permit` is asked before a body gets longer
/// than [`SHORT`], and gives `None` when there are too many of these. The permit comes back with
/// the body and is for as long as the body is needed.
pub async fn take<P>(
    mut body: Body,
    Limit {
        bytes: limit,
        time,
        hint,
    }: Limit,
    permit: impl Fn() -> Option<P>,
) -> Result<(Bytes, Option<P>), Response> {
    let deadline = Instant::now() + time;
    let announced = usize::try_from(body.size_hint().lower()).unwrap_or(usize::MAX);
    let mut permitted = None;
    let mut whole = Vec::new();
    let mut next = Bytes::new();
    loop {
        // Nothing is kept before it is looked at.
        let len = announced.max(whole.len() + next.len());
        if len > limit {
            let text =
                format!("the body has more than {limit} bytes, which is the limit here{hint}");
            return Err(refuse(body, error(StatusCode::PAYLOAD_TOO_LARGE, &text)).await);
        }
        if len > SHORT && permitted.is_none() {
            permitted = permit();
            if permitted.is_none() {
                let text = "there are too many long requests at the moment";
                let answer = error(StatusCode::SERVICE_UNAVAILABLE, text);
                return Err(refuse(body, answer).await);
            }
        }
        if whole.capacity() == 0 {
            whole.reserve_exact(announced);
        }
        whole.extend_from_slice(&next);
        next = match timeout_at(deadline, body.frame()).await {
            Ok(None) => return Ok((whole.into(), permitted)),
            // Anything else than data is a trailer, which nobody needs.
            Ok(Some(Ok(frame))) => frame.into_data().unwrap_or_default(),
            Ok(Some(Err(e))) => {
                let text = format!("the body is not complete: {e}");
                return Err(closing(error(StatusCode::BAD_REQUEST, &text)));
            }
            Err(_) => {
                let text = "the body did not arrive";
                return Err(closing(error(StatusCode::REQUEST_TIMEOUT, text)));
            }
        };
    }
}

/// Reads the rest of the body and forgets it. A client that finds its connection broken while it
/// sends would never see the answer.
pub async fn refuse(mut body: Body, answer: Response) -> Response {
    let rest = async { while let Some(Ok(_)) = body.frame().await {} };
    match timeout(REFUSE_TIMEOUT, rest).await {
        Ok(()) => answer,
        Err(_) => closing(answer),
    }
}

fn closing(mut answer: Response) -> Response {
    let close = HeaderValue::from_static("close");
    answer.headers_mut().insert(header::CONNECTION, close);
    answer
}
