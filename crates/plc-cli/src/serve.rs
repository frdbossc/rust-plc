//! `plcctl serve`: a project folder over HTTP, for the Workbench and for agents. The rules are in
//! docs/design/serve.md. Nothing is decided here: the commands are those of the command line.

mod files;
mod forward;

use std::fs::{File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use plc_http::body::{self, Limit};
use plc_http::{connections, error, is_stop, parse_object};
use plc_project::Project;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use self::files::{hash_of, Files, List, Refused, MAX_FILE};
use self::forward::Forward;
use crate::args::DeployOptions;
use crate::client::Plc;
use crate::output::Outcome;
use crate::{project, testing};

/// S-1.1: never another one.
const HOST: &str = "127.0.0.1";
const SHORT_BODY: Limit = Limit {
    bytes: body::SHORT,
    time: Duration::from_secs(5),
    hint: "",
};
/// JSON takes more bytes than the text in it.
const FILE_BODY: Limit = Limit {
    bytes: 4 * MAX_FILE,
    ..SHORT_BODY
};
/// The largest program that a PLC takes, with the highest `memory_kib`.
const PLC_BODY: Limit = Limit {
    bytes: 40 * 1024 * 1024,
    time: Duration::from_secs(30),
    hint: "",
};
/// At the same time. More of them wait.
const FILE_REQUESTS: usize = 4;
/// Far fewer than there are connections, so a PLC that doesn't answer keeps nobody else out.
const PLC_REQUESTS: usize = 32;
const PLC_STATUS_TIMEOUT: Duration = Duration::from_secs(3);

struct Service {
    dir: PathBuf,
    files: Files,
    plc: Plc,
    forward: Forward,
    file_requests: Arc<Semaphore>,
    online: Arc<Semaphore>,
    /// S-3.2
    command: Arc<Semaphore>,
    plc_requests: Arc<Semaphore>,
    /// Bodies with a program for the PLC. It takes one at a time too.
    long_bodies: Arc<Semaphore>,
}

type Shared = State<Arc<Service>>;

/// Ends only when it can't start.
pub fn run(dir: &Path, port: u16, url: &str, json: bool) -> ExitCode {
    if !dir.is_dir() {
        return Outcome::failed(format!("{} is not a folder", dir.display())).emit(json);
    }
    let started = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| {
            let listener = runtime.block_on(TcpListener::bind((HOST, port)))?;
            let address = listener.local_addr()?;
            Ok((runtime, listener, address))
        });
    let (runtime, listener, address) = match started {
        Ok(started) => started,
        Err(e) => return Outcome::failed(format!("cannot serve on {HOST}:{port}: {e}")).emit(json),
    };
    let _lock = match lock(dir) {
        Ok(lock) => lock,
        Err(e) => return Outcome::failed(e).emit(json),
    };
    let service = Service::new(dir, Plc::new(url));
    let (page, plc_url) = (format!("http://{address}"), service.plc.url());
    let name = name_of(dir).unwrap_or_else(|| dir.display().to_string());
    let code = Outcome::ok()
        .field("url", &page)
        .field("plc", plc_url)
        .text(format!(
            "the Workbench for {name} is on {page}, the PLC is {plc_url}"
        ))
        .emit(json);
    runtime.block_on(connections::serve(listener, router(service)));
    code
}

/// S-1.7: one service for a folder. The system releases the lock when the process ends, however
/// it ends. The file stays behind, and that doesn't matter.
fn lock(dir: &Path) -> Result<File, String> {
    let cannot = |e| format!("cannot lock {}: {e}", dir.display());
    // Every path to the folder gives the same name.
    let real = dir.canonicalize().map_err(cannot)?;
    let hash = hash_of(real.as_os_str().as_encoded_bytes());
    let path = std::env::temp_dir().join(format!("plcctl-serve-{}.lock", &hash[..16]));
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .or_else(|_| File::open(&path)) // of another user
        .map_err(cannot)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(format!(
            "another plcctl serve has {} open already",
            dir.display()
        )),
        Err(TryLockError::Error(e)) => Err(cannot(e)),
    }
}

impl Service {
    fn new(dir: &Path, plc: Plc) -> Service {
        let places = |count| Arc::new(Semaphore::new(count));
        Service {
            dir: dir.to_path_buf(),
            files: Files::new(dir),
            forward: Forward::new(&plc),
            plc,
            file_requests: places(FILE_REQUESTS),
            online: places(1),
            command: places(1),
            plc_requests: places(PLC_REQUESTS),
            long_bodies: places(1),
        }
    }
}

fn router(service: Service) -> Router {
    let router = Router::new()
        .merge(plc_http::workbench())
        .route("/api/project", get(get_project))
        .route(
            "/api/project/files/{*path}",
            get(get_file).put(put_file).delete(delete_file),
        )
        .route("/api/project/rename", post(rename_file))
        .route("/api/project/check", post(check))
        .route("/api/project/build", post(build))
        .route("/api/project/test", post(test))
        .route("/api/project/plan", post(plan))
        .route("/api/project/deploy", post(deploy))
        .route("/api/project/online", get(get_online))
        .fallback(others)
        .with_state(Arc::new(service));
    plc_http::protect(router, HOST)
}

/// Runs `work` where it may block. It goes on when the client has gone.
async fn run_work<T: Send + 'static>(
    places: Option<&Arc<Semaphore>>,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Response> {
    let place = connections::begin_work(places).await.ok_or_else(|| {
        let text = "there are too many requests at the moment";
        error(StatusCode::SERVICE_UNAVAILABLE, text)
    })?;
    let work = move || {
        let _place = place;
        work()
    };
    tokio::task::spawn_blocking(work).await.map_err(|_| {
        let text = "internal error in this request";
        error(StatusCode::INTERNAL_SERVER_ERROR, text)
    })
}

fn json_response(status: StatusCode, body: &impl Serialize) -> Response {
    match serde_json::to_string(body) {
        Ok(body) => {
            let headers = [(header::CONTENT_TYPE, "application/json")];
            (status, headers, body).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// The body as JSON. An empty one is `{}`.
async fn read_body<T: DeserializeOwned>(request: Request, limit: Limit) -> Result<T, Response> {
    let (bytes, _) = body::take(request.into_body(), limit, || Some(())).await?;
    let bytes = if bytes.is_empty() { b"{}" } else { &bytes[..] };
    parse_object(bytes).map_err(|e| error(StatusCode::BAD_REQUEST, &e))
}

/// A line on stderr.
fn log(text: &str) {
    let text = text.replace(|c: char| c.is_control(), " ");
    let _ = writeln!(io::stderr(), "{text}");
}

/// A request about the files.
async fn with_files<T: Serialize + Send + 'static>(
    service: Arc<Service>,
    work: impl FnOnce(&Service) -> Result<T, Refused> + Send + 'static,
) -> Response {
    let places = Arc::clone(&service.file_requests);
    let refused = match run_work(Some(&places), move || work(&service)).await {
        Ok(Ok(answer)) => return json_response(StatusCode::OK, &answer),
        Ok(Err(refused)) => refused,
        Err(response) => return response,
    };
    let status = match &refused {
        Refused::Path(_) => StatusCode::BAD_REQUEST,
        Refused::Missing(_) => StatusCode::NOT_FOUND,
        Refused::Changed(..) | Refused::Exists(_) | Refused::InUse(_) => StatusCode::CONFLICT,
        Refused::TooLong(_) => StatusCode::PAYLOAD_TOO_LARGE,
        Refused::NotText(_) => StatusCode::UNPROCESSABLE_ENTITY,
        Refused::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    match &refused {
        Refused::Changed(text, hash) => {
            json_response(status, &json!({ "error": text, "hash": hash }))
        }
        refused => error(status, refused.text()),
    }
}

fn name_of(dir: &Path) -> Option<String> {
    Project::load(dir).ok().map(|p| p.config.plc.name)
}

async fn get_project(State(s): Shared) -> Response {
    #[derive(Serialize)]
    struct Answer {
        name: Option<String>,
        root: String,
        url: String,
        #[serde(flatten)]
        list: List,
    }
    with_files(s, |s| {
        let root = std::path::absolute(&s.dir).unwrap_or_else(|_| s.dir.clone());
        Ok(Answer {
            name: name_of(&s.dir),
            root: root.display().to_string(),
            url: s.plc.url().to_string(),
            list: s.files.list()?,
        })
    })
    .await
}

async fn get_file(State(s): Shared, UrlPath(path): UrlPath<String>) -> Response {
    with_files(s, move |s| s.files.read(&path)).await
}

async fn put_file(State(s): Shared, UrlPath(path): UrlPath<String>, request: Request) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        text: String,
        // Without this a missing `hash` would be a new file.
        #[serde(deserialize_with = "Option::deserialize")]
        hash: Option<String>,
    }
    let file: File = match read_body(request, FILE_BODY).await {
        Ok(file) => file,
        Err(refused) => return refused,
    };
    with_files(s, move |s| {
        let written = s.files.write(&path, &file.text, file.hash.as_deref())?;
        log(&format!("saved {path}"));
        Ok(written)
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    hash: String,
}

async fn delete_file(
    State(s): Shared,
    UrlPath(path): UrlPath<String>,
    Query(seen): Query<Seen>,
) -> Response {
    with_files(s, move |s| {
        s.files.remove(&path, &seen.hash)?;
        log(&format!("removed {path}"));
        Ok(json!({}))
    })
    .await
}

async fn rename_file(State(s): Shared, request: Request) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Rename {
        from: String,
        to: String,
        hash: String,
    }
    let Rename { from, to, hash } = match read_body(request, SHORT_BODY).await {
        Ok(rename) => rename,
        Err(refused) => return refused,
    };
    with_files(s, move |s| {
        let written = s.files.rename(&from, &to, &hash)?;
        log(&format!("renamed {from} to {to}"));
        Ok(written)
    })
    .await
}

/// Runs a command of `plcctl` with the options in the body, and gives what `--json` prints.
async fn command<T: DeserializeOwned + Send + 'static>(
    service: Arc<Service>,
    request: Request,
    name: &'static str,
    work: impl FnOnce(&Service, T) -> Outcome + Send + 'static,
) -> Response {
    let options = match read_body(request, SHORT_BODY).await {
        Ok(options) => options,
        Err(refused) => return refused,
    };
    let Ok(turn) = Arc::clone(&service.command).try_acquire_owned() else {
        let text = "another command runs at the moment. Try it again when that has ended";
        return error(StatusCode::CONFLICT, text);
    };
    let work = move || {
        let _turn = turn; // until the end of the command, also when the client has gone
        let outcome = work(&service, options);
        log(&match outcome.error() {
            None => format!("{name}: ok"),
            Some(e) => format!("{name}: error: {e}"),
        });
        outcome.document()
    };
    match run_work(None, work).await {
        Ok(document) => json_response(StatusCode::OK, &document),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoOptions {}

async fn check(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, NoOptions {}| project::check_command(&s.dir);
    command(s, request, "check", work).await
}

async fn build(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, NoOptions {}| project::build_command(&s.dir);
    command(s, request, "build", work).await
}

async fn test(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, NoOptions {}| testing::test_command(&s.dir, None);
    command(s, request, "test", work).await
}

async fn plan(State(s): Shared, request: Request) -> Response {
    #[derive(Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    struct Options {
        other_machine: bool,
    }
    let work =
        |s: &Service, o: Options| testing::plan_command(&s.dir, o.other_machine, s.plc.url());
    command(s, request, "plan", work).await
}

async fn deploy(State(s): Shared, request: Request) -> Response {
    let work = |s: &Service, options: DeployOptions| {
        if options.skip_tests {
            log("deploy: without tests");
        }
        if options.other_machine {
            log("deploy: also to a PLC with another name or scan period");
        }
        testing::deploy_command(&s.dir, &options, s.plc.url())
    };
    command(s, request, "deploy", work).await
}

async fn get_online(State(s): Shared) -> Response {
    let places = Arc::clone(&s.online);
    match run_work(Some(&places), move || online(&s)).await {
        Ok(answer) => json_response(StatusCode::OK, &answer),
        Err(response) => response,
    }
}

/// Section 4 of the rules.
fn online(service: &Service) -> Json {
    let checked = project::load(&service.dir);
    let status = service.plc.status_within(PLC_STATUS_TIMEOUT);
    let crc = checked.as_ref().ok().map(|c| c.artifact.program.id);
    let (state, reason) = match (&checked, &status) {
        (Err(problems), _) => {
            let first = problems.first().map(ToString::to_string);
            let reason = format!("the files have mistakes: {}", first.unwrap_or_default());
            ("unknown", Some(reason))
        }
        (_, Err(e)) => ("unknown", Some(e.clone())),
        (Ok(checked), Ok(status)) => {
            let other = testing::is_other_machine(&service.plc, status, &checked.project);
            match other {
                Some(why) => ("other_machine", Some(why)),
                None if crc.map(u64::from) == Some(status.crc) => ("same", None),
                None => ("different", None),
            }
        }
    };
    let status = status.ok();
    json!({
        "state": state,
        "crc": crc,
        "plc_crc": status.as_ref().map(|s| s.crc),
        "plc": status.map(|s| json!({ "name": s.name, "state": s.state })),
        "reason": reason,
    })
}

/// S-1.3: what isn't about the project is for the PLC.
async fn others(State(s): Shared, request: Request) -> Response {
    let path = request.uri().path();
    if !path.starts_with("/api/") || path.starts_with("/api/project/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (head, body) = request.into_parts();
    let permit = || Arc::clone(&s.long_bodies).try_acquire_owned().ok();
    let (body, long) = match body::take(body, PLC_BODY, permit).await {
        Ok(taken) => taken,
        Err(refused) => return refused,
    };
    let is_stop =
        head.method == Method::POST && head.uri.path() == "/api/command" && is_stop(&body);
    let places = Arc::clone(&s.plc_requests);
    let work = move || {
        let _long = long; // until the PLC has it
        s.forward.send(&head, &body)
    };
    match run_work((!is_stop).then_some(&places), work).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) => error(StatusCode::BAD_GATEWAY, &e),
        Err(response) => response,
    }
}
