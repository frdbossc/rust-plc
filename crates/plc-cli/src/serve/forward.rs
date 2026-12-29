//! Hands the requests for the PLC on: rules S-1.3 and S-1.6 of docs/design/serve.md.

use std::io::ErrorKind;
use std::time::Duration;

use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{header, HeaderName, HeaderValue, Method, Request};
use axum::response::Response;
use plc_http::Unchanged;
use ureq::Timeout;

use crate::client::{agent_config, Plc};

/// A PLC on a local network takes far less. One that is off would keep the page waiting.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ANSWER: u64 = 16 * 1024 * 1024;
/// All that a PLC looks at. The others are about this connection, or are for this PC: a browser
/// sends the cookies of every server on it.
const TO_PLC: [HeaderName; 2] = [header::ACCEPT, header::CONTENT_TYPE];
const FROM_PLC: [HeaderName; 2] = [header::ALLOW, header::CONTENT_TYPE];
/// An answer of the PLC that the browser shows as a page can't run a script here. It could write
/// files otherwise.
const NO_SCRIPT: &str = "sandbox; default-src 'none'; frame-ancestors 'none'";

/// Whether the PLC can't have the request, because there was no connection.
fn was_not_sent(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::BadUri(_)
        | ureq::Error::Timeout(Timeout::Resolve | Timeout::Connect) => true,
        ureq::Error::Io(e) => matches!(
            e.kind(),
            ErrorKind::ConnectionRefused
                | ErrorKind::HostUnreachable
                | ErrorKind::NetworkUnreachable
        ),
        _ => false,
    }
}

pub struct Forward {
    plc: String,
    agent: ureq::Agent,
}

impl Forward {
    pub fn new(plc: &Plc) -> Forward {
        let config = agent_config()
            .timeout_connect(Some(CONNECT_TIMEOUT))
            // The PLC closes a connection that waits, perhaps just when it is used again.
            .max_idle_connections(0)
            .allow_non_standard_methods(true)
            .build();
        Forward {
            plc: plc.url().to_string(),
            agent: config.into(),
        }
    }

    /// The error is for the user.
    pub fn send(&self, request: &Parts, body: &[u8]) -> Result<Response, String> {
        self.exchange(request, body).map_err(|e| {
            let is_change = ![Method::GET, Method::HEAD].contains(&request.method);
            let more = match is_change && !was_not_sent(&e) {
                true => ". The PLC may have done it all the same: look at its state",
                false => "",
            };
            format!("cannot reach the PLC at {}: {e}{more}", self.plc)
        })
    }

    fn exchange(&self, request: &Parts, body: &[u8]) -> Result<Response, ureq::Error> {
        let path = request.uri.path_and_query().map_or("/", |p| p.as_str());
        let mut forwarded = Request::builder()
            .method(request.method.clone())
            .uri(format!("{}{path}", self.plc));
        for name in TO_PLC {
            for value in request.headers.get_all(&name) {
                forwarded = forwarded.header(&name, value);
            }
        }
        // Without a length there is no body, which isn't the same as an empty one.
        let has_body = !body.is_empty() || request.headers.contains_key(header::CONTENT_LENGTH);
        let mut answer = match has_body {
            true => self.agent.run(forwarded.body(body)?)?,
            false => self.agent.run(forwarded.body(())?)?,
        };
        let body = answer.body_mut().with_config().limit(MAX_ANSWER);
        let mut response = Response::new(Body::from(body.read_to_vec()?));
        *response.status_mut() = answer.status();
        for name in FROM_PLC {
            for value in answer.headers().get_all(&name) {
                response.headers_mut().append(&name, value.clone());
            }
        }
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(NO_SCRIPT),
        );
        response.headers_mut().insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        response.extensions_mut().insert(Unchanged);
        Ok(response)
    }
}
