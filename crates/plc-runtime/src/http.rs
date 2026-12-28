//! The HTTP API and the web page. Runs on its own thread, and only translates between HTTP and
//! [`Service`].

mod body;
mod connections;
mod guard;

use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Map, Value as Json};
use tokio::sync::oneshot;

use self::body::Limit;
use self::connections::Lane;
use crate::mcp;
use crate::service::{Result, Service, ServiceError, Upload, DEFAULT_HISTORY, DEFAULT_PAGE};

const BODY: Limit = Limit {
    bytes: body::SHORT,
    time: Duration::from_secs(5),
    hint: "",
};
const MCP_BODY: Limit = Limit {
    bytes: mcp::MAX_MESSAGE,
    hint: ". Send a program of more than about 750 KB with PUT /api/program or plcctl deploy",
    ..BODY
};
const PROGRAM_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRAM_PATH: &str = "/api/program";
const PLAN_PATH: &str = "/api/program/plan";
const MCP_PATH: &str = "/mcp";
/// An answer longer than this is a large one, and only some of these may be on their way.
const SHORT_ANSWER: usize = 64 * 1024;
/// A command is much shorter than this. Longer bodies are not read to find out what they are.
const SHORT_BODY: usize = 1024;

/// Serves until it is dropped.
pub struct HttpServer {
    address: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl HttpServer {
    /// `address` is `HOST:PORT`. The error text is for the user.
    pub fn start(address: &str, service: Arc<Service>) -> std::result::Result<Self, String> {
        let host = address.rsplit_once(':').map_or(address, |(host, _)| host);
        Self::serve(address, router(service, host))
            .map_err(|e| format!("cannot serve HTTP on {address}: {e}"))
    }

    fn serve(address: &str, router: Router) -> std::io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(connections::THREADS)
            .build()?;
        let (stop, stopped) = oneshot::channel();
        let thread = thread::Builder::new()
            .name("plc-http".to_string())
            .spawn(move || {
                runtime.block_on(async {
                    // This only fails without a tokio runtime or with a blocking listener.
                    let Ok(listener) = tokio::net::TcpListener::from_std(listener) else {
                        return;
                    };
                    tokio::select! {
                        () = connections::serve(listener, router) => {}
                        _ = stopped => {}
                    }
                });
                // Don't wait for a request that hangs.
                runtime.shutdown_timeout(Duration::from_secs(1));
            })?;
        Ok(Self {
            address,
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

type Shared = State<Arc<Service>>;

/// `host` is the name or address the server listens on.
fn router(service: Arc<Service>, host: &str) -> Router {
    let router = Router::new()
        .route(
            "/",
            get(|| page("text/html", include_str!("workbench/index.html"))),
        )
        .route(
            "/workbench.css",
            get(|| page("text/css", include_str!("workbench/workbench.css"))),
        )
        .route(
            "/workbench.js",
            get(|| page("text/javascript", include_str!("workbench/workbench.js"))),
        )
        .route(
            "/api/status",
            get(|State(s): Shared| read(s, Service::status)),
        )
        .route("/api/variables", get(get_variables))
        .route("/api/variables/{path}", get(get_variable).put(put_variable))
        .route(
            "/api/io",
            get(|State(s): Shared| read_or_fail(s, Service::io)),
        )
        .route("/api/sim/inputs", put(put_inputs))
        .route(
            "/api/tags",
            get(|State(s): Shared| read_or_fail(s, Service::tags)),
        )
        .route(
            "/api/hardware",
            get(|State(s): Shared| read(s, |s| s.hardware().to_vec())),
        )
        .route(
            "/api/forces",
            get(|State(s): Shared| read(s, Service::forces))
                .delete(|State(s): Shared| change(s, |s| s.unforce(None))),
        )
        .route(
            "/api/forces/{address}",
            put(put_force).merge(delete(delete_force)),
        )
        .route("/api/command", post(post_command))
        .route("/api/alarms", get(get_alarms))
        .route("/api/alarms/history", get(get_alarm_history))
        .route(
            "/api/alarms/ack",
            post(|State(s): Shared| read_or_fail(s, |s| s.acknowledge(None))),
        )
        .route("/api/alarms/{path}/ack", post(post_acknowledge))
        .route(PROGRAM_PATH, put(put_program))
        .route(PLAN_PATH, post(post_plan))
        .route(
            "/api/trace",
            get(|State(s): Shared| read(s, Service::trace)),
        )
        .route(
            "/api/trace.csv",
            get(|State(s): Shared| text(s, "text/csv; charset=utf-8", Service::trace_csv)),
        )
        .route(
            "/api/trace/rearm",
            post(|State(s): Shared| change(s, Service::rearm_trace)),
        )
        .route(
            "/api/events",
            get(|State(s): Shared| read(s, Service::events)),
        )
        .route(
            "/metrics",
            get(|State(s): Shared| text(s, "text/plain; version=0.0.4", |s| s.status().metrics())),
        )
        .route(MCP_PATH, post(post_mcp))
        .with_state(service);
    protect(router, host)
}

/// What counts for every request, also one for an address that doesn't exist.
fn protect(router: Router, host: &str) -> Router {
    let guard = Arc::new(guard::Guard::new(host));
    router
        .layer(middleware::from_fn(receive))
        .layer(middleware::from_fn_with_state(guard, guard::check))
        .layer(middleware::from_fn(finish))
}

/// Takes the whole body before anything else happens, and not for ever. Bodies that may be long
/// are for their handler, which first makes sure that there are not too many of them.
async fn receive(request: Request, next: Next) -> Response {
    connections::request_begins();
    let is_long = matches!(
        (request.method(), request.uri().path()),
        (&Method::PUT, PROGRAM_PATH) | (&Method::POST, PLAN_PATH | MCP_PATH)
    );
    if is_long {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    match body::take(body, BODY, || Some(())).await {
        Ok((body, _)) => next.run(Request::from_parts(parts, body.into())).await,
        Err(refused) => refused,
    }
}

/// Turns every error into `{"error": text}`, also those of axum itself.
async fn finish(method: Method, uri: Uri, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let status = response.status();
    let is_json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|t| t == "application/json");
    if (status.is_client_error() || status.is_server_error()) && !is_json {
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
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn error(status: StatusCode, text: &str) -> Response {
    json_response(status, &json!({ "error": text }))
}

fn json_response(status: StatusCode, body: &Json) -> Response {
    answer(status, "application/json", body.to_string())
}

/// A slow client can keep its answer in memory for a while, so there is a limit on large ones.
fn answer(status: StatusCode, content_type: &'static str, body: String) -> Response {
    let headers = [(header::CONTENT_TYPE, content_type)];
    if body.len() <= SHORT_ANSWER {
        return (status, headers, body).into_response();
    }
    match connections::large_answer(body) {
        Some(body) => (status, headers, body).into_response(),
        None => {
            let text = "the PLC sends too many large answers at the moment";
            error(StatusCode::SERVICE_UNAVAILABLE, text)
        }
    }
}

async fn page(content_type: &'static str, content: &'static str) -> Response {
    let content_type = format!("{content_type}; charset=utf-8");
    ([(header::CONTENT_TYPE, content_type)], content).into_response()
}

/// Runs `work` where it may block. A panic in it becomes an error 500.
async fn run<T: Send + 'static>(
    service: Arc<Service>,
    lane: Lane,
    work: impl FnOnce(&Service) -> T + Send + 'static,
) -> std::result::Result<T, Response> {
    let place = connections::begin_work(lane).await.ok_or_else(|| {
        let text = "the PLC has too many requests at the moment";
        error(StatusCode::SERVICE_UNAVAILABLE, text)
    })?;
    let work = move || {
        let _place = place; // also when nobody waits for the result any more
        work(&service)
    };
    tokio::task::spawn_blocking(work).await.map_err(|_| {
        let text = "internal error in this request. The PLC goes on";
        error(StatusCode::INTERNAL_SERVER_ERROR, text)
    })
}

async fn read<T: serde::Serialize>(
    service: Arc<Service>,
    work: impl FnOnce(&Service) -> T + Send + 'static,
) -> Response {
    // Serialized on the other thread too, so this one stays free for other requests.
    match run(service, Lane::Request, |s| serde_json::to_string(&work(s))).await {
        Ok(Ok(body)) => answer(StatusCode::OK, "application/json", body),
        Ok(Err(e)) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        Err(response) => response,
    }
}

/// As [`read`], for what the PLC may refuse.
async fn read_or_fail<T: serde::Serialize>(
    service: Arc<Service>,
    work: impl FnOnce(&Service) -> Result<T> + Send + 'static,
) -> Response {
    let work = |s: &Service| work(s).map(|value| serde_json::to_string(&value));
    match run(service, Lane::Request, work).await {
        Ok(Ok(Ok(body))) => answer(StatusCode::OK, "application/json", body),
        Ok(Ok(Err(e))) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        Ok(Err(e)) => error(status_of(&e), e.text()),
        Err(response) => response,
    }
}

async fn text(
    service: Arc<Service>,
    content_type: &'static str,
    work: impl FnOnce(&Service) -> String + Send + 'static,
) -> Response {
    match run(service, Lane::Request, work).await {
        Ok(body) => answer(StatusCode::OK, content_type, body),
        Err(response) => response,
    }
}

async fn change(
    service: Arc<Service>,
    work: impl FnOnce(&Service) -> Result<()> + Send + 'static,
) -> Response {
    change_in(Lane::Request, service, work).await
}

async fn change_in(
    lane: Lane,
    service: Arc<Service>,
    work: impl FnOnce(&Service) -> Result<()> + Send + 'static,
) -> Response {
    match run(service, lane, work).await {
        Ok(Ok(())) => json_response(StatusCode::OK, &json!({})),
        Ok(Err(e)) => error(status_of(&e), e.text()),
        Err(response) => response,
    }
}

fn status_of(error: &ServiceError) -> StatusCode {
    match error {
        ServiceError::Invalid(_) => StatusCode::BAD_REQUEST,
        ServiceError::NotFound(_) => StatusCode::NOT_FOUND,
        ServiceError::Conflict(_) => StatusCode::CONFLICT,
        ServiceError::BadProgram(_) => StatusCode::UNPROCESSABLE_ENTITY,
        ServiceError::NoAnswer(_) | ServiceError::Busy(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// The body as JSON. The content type doesn't matter, so `curl -d` works as it is.
fn parse<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T> {
    serde_json::from_slice(body)
        .map_err(|e| ServiceError::Invalid(format!("the body is not what is expected here: {e}")))
}

/// A body like `{"value": true}`.
fn parse_value(body: &[u8]) -> Result<Json> {
    let mut fields = parse::<Map<String, Json>>(body)?;
    let value = fields
        .remove("value")
        .ok_or_else(|| ServiceError::Invalid("the body has no \"value\"".to_string()))?;
    match fields.keys().next() {
        None => Ok(value),
        Some(other) => {
            let text = format!("the body has {other:?}, and only \"value\" belongs in it");
            Err(ServiceError::Invalid(text))
        }
    }
}

/// Which part of the list of variables.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Part {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    DEFAULT_PAGE
}

async fn get_variables(State(s): Shared, Query(part): Query<Part>) -> Response {
    read_or_fail(s, move |s| {
        s.variables(&part.prefix, part.offset, part.limit)
    })
    .await
}

async fn get_variable(State(s): Shared, Path(path): Path<String>) -> Response {
    read_or_fail(s, move |s| s.variable(&path)).await
}

async fn put_variable(State(s): Shared, Path(path): Path<String>, body: Bytes) -> Response {
    change(s, move |s| s.write_variable(&path, &parse_value(&body)?)).await
}

/// Which part of the list of alarms.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AlarmPart {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    offset: usize,
    #[serde(default = "default_limit")]
    limit: usize,
}

async fn get_alarms(State(s): Shared, Query(part): Query<AlarmPart>) -> Response {
    read_or_fail(s, move |s| s.alarms(part.all, part.offset, part.limit)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryPart {
    #[serde(default = "default_history")]
    limit: usize,
}

fn default_history() -> usize {
    DEFAULT_HISTORY
}

async fn get_alarm_history(State(s): Shared, Query(part): Query<HistoryPart>) -> Response {
    read_or_fail(s, move |s| s.alarm_history(part.limit)).await
}

async fn post_acknowledge(State(s): Shared, Path(path): Path<String>) -> Response {
    read_or_fail(s, move |s| s.acknowledge(Some(&path))).await
}

async fn put_inputs(State(s): Shared, body: Bytes) -> Response {
    change(s, move |s| s.set_inputs(&parse(&body)?)).await
}

async fn put_force(State(s): Shared, Path(address): Path<String>, body: Bytes) -> Response {
    change(s, move |s| s.force(&address, &parse_value(&body)?)).await
}

async fn delete_force(State(s): Shared, Path(address): Path<String>) -> Response {
    change(s, move |s| s.unforce(Some(&address))).await
}

async fn post_command(State(s): Shared, body: Bytes) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Command {
        command: String,
    }
    let is_stop = body.len() <= SHORT_BODY
        && parse::<Command>(&body).is_ok_and(|body| body.command == "stop");
    let lane = if is_stop { Lane::Stop } else { Lane::Request };
    change_in(lane, s, move |s| {
        s.command(&parse::<Command>(&body)?.command)
    })
    .await
}

async fn put_program(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, upload: &Upload, plcb: &[u8]| s.change_program(upload, plcb);
    with_program(s, request, work).await
}

async fn post_plan(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, upload: &Upload, plcb: &[u8]| s.plan_change(upload, plcb);
    with_program(s, request, work).await
}

/// A program and what is made of it take a lot of memory, so there is one at a time.
async fn with_program<T: serde::Serialize>(
    service: Arc<Service>,
    request: Request,
    work: impl FnOnce(&Service, &Upload, &[u8]) -> Result<T> + Send + 'static,
) -> Response {
    let upload = match service.begin_upload() {
        Ok(upload) => upload,
        Err(e) => return body::refuse(request.into_body(), error(status_of(&e), e.text())).await,
    };
    let limit = Limit {
        bytes: service.program_limit(),
        time: PROGRAM_TIMEOUT,
        hint: ": the memory_kib of machine.toml, and 27 MiB for the instructions and names",
    };
    match body::take(request.into_body(), limit, || Some(())).await {
        // The upload ends with the work, also when the client has gone.
        Ok((plcb, _)) => read_or_fail(service, move |s| work(s, &upload, &plcb)).await,
        Err(refused) => refused,
    }
}

/// Sets the flag when the request is dropped, because its client has gone.
struct GoneOnDrop(Arc<AtomicBool>);

impl Drop for GoneOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

async fn post_mcp(State(s): Shared, request: Request) -> Response {
    let long = connections::long_message;
    let message = body::take(request.into_body(), MCP_BODY, long);
    let (body, long) = match message.await {
        Ok(message) => message,
        Err(refused) => return refused,
    };
    let is_stop = body.len() <= SHORT_BODY && mcp::is_stop(&body);
    let lane = if is_stop { Lane::Stop } else { Lane::Mcp };
    let gone = Arc::new(AtomicBool::new(false));
    let _guard = GoneOnDrop(Arc::clone(&gone));
    let work = move |s: &Service| {
        let _long = long; // until the message isn't needed any more
        mcp::handle(s, &body, || gone.load(Ordering::Acquire))
    };
    match run(s, lane, work).await {
        Ok(Some(answer)) => json_response(StatusCode::OK, &answer),
        Ok(None) => (StatusCode::ACCEPTED, Body::empty()).into_response(),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests;
