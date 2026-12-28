//! What the web servers of `plc-runtime` and `plcctl serve` have in common: who may ask something,
//! how long a body may be, how many connections there are, how an error looks, and the Workbench.
//! It knows nothing of a PLC.

#![forbid(unsafe_code)]

pub mod body;
pub mod connections;
mod guard;

use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::Request;
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::json;

/// A command is much shorter than this. Longer bodies are not read to find out what they are.
const SHORT_COMMAND: usize = 1024;

/// The web page.
pub fn workbench<S: Clone + Send + Sync + 'static>() -> Router<S> {
    macro_rules! file {
        ($type:literal, $name:literal) => {
            get(|| async {
                let content = include_str!(concat!("../../plc-runtime/src/workbench/", $name));
                let content_type = concat!($type, "; charset=utf-8");
                ([(header::CONTENT_TYPE, content_type)], content)
            })
        };
    }
    Router::new()
        .route("/", file!("text/html", "index.html"))
        .route("/workbench.css", file!("text/css", "workbench.css"))
        .route("/workbench.js", file!("text/javascript", "workbench.js"))
}

/// What counts for every request, also one for an address that doesn't exist. `host` is the name
/// or address the server listens on.
pub fn protect(router: Router, host: &str) -> Router {
    let guard = Arc::new(guard::Guard::new(host));
    router
        .layer(middleware::from_fn_with_state(guard, guard::check))
        .layer(middleware::from_fn(finish))
}

/// In the extensions of an answer: it comes from another server and stays as it is.
#[derive(Clone)]
pub struct Unchanged;

/// Turns every error into `{"error": text}`, also those of axum itself.
async fn finish(method: Method, uri: Uri, request: Request, next: Next) -> Response {
    connections::request_begins();
    let mut response = next.run(request).await;
    let status = response.status();
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|t| t == "application/json");
    let is_done = is_json || response.extensions().get::<Unchanged>().is_some();
    if (status.is_client_error() || status.is_server_error()) && !is_done {
        let allow = response.headers_mut().remove(header::ALLOW); // of a 405
        let detail = to_bytes(response.into_body(), 4096)
            .await
            .unwrap_or_default();
        let detail = match String::from_utf8_lossy(&detail).trim() {
            "" => format!(
                "{method} {}: {}",
                uri.path(),
                status.canonical_reason().unwrap_or("error")
            ),
            text => text.to_string(),
        };
        response = error(status, &detail);
        if let Some(allow) = allow {
            response.headers_mut().insert(header::ALLOW, allow);
        }
    }
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Another web page could show this one in a frame, and lead a click to its buttons.
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static("frame-ancestors 'none'"));
    response
}

/// The body of a request as JSON. Only an object: serde would also take a list, with the fields in
/// the order in which the code has them.
pub fn parse_object<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T, String> {
    let parsed = match body.trim_ascii_start().first() {
        Some(b'{') => serde_json::from_slice(body).map_err(|e| e.to_string()),
        _ => Err("it is no JSON object".to_string()),
    };
    parsed.map_err(|e| format!("the body is not what is expected here: {e}"))
}

/// Whether this body of `POST /api/command` stops the PLC. Such a request waits for no other one.
pub fn is_stop(body: &[u8]) -> bool {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Command<'a> {
        command: &'a str,
    }
    body.len() <= SHORT_COMMAND
        && parse_object::<Command>(body).is_ok_and(|body| body.command == "stop")
}

pub fn error(status: StatusCode, text: &str) -> Response {
    let headers = [(header::CONTENT_TYPE, "application/json")];
    (status, headers, json!({ "error": text }).to_string()).into_response()
}
