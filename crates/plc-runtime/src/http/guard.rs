//! Refuses requests that a web page of someone else made the browser send.
//!
//! Listening on 127.0.0.1 doesn't stop those: the browser runs on this PC. Such a request has an
//! `Origin` of another site. With DNS rebinding the site gives its own name the address of this
//! PC; then `Origin` looks right, but `Host` has the name of the site.

use std::net::{IpAddr, Ipv6Addr};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::Response;

pub struct Guard {
    /// The name or address that the server was told to listen on.
    bind_host: String,
}

impl Guard {
    pub fn new(bind_host: &str) -> Self {
        Self {
            bind_host: bind_host.to_string(),
        }
    }

    fn allows_host(&self, host: &str) -> bool {
        let Some(name) = host_name(host) else {
            return false;
        };
        name.eq_ignore_ascii_case("localhost")
            || name.eq_ignore_ascii_case(&self.bind_host)
            || name.parse::<IpAddr>().is_ok()
    }

    fn check(&self, headers: &HeaderMap) -> Result<(), &'static str> {
        let host = single(headers, header::HOST).ok_or("the Host header is missing or wrong")?;
        if !self.allows_host(host) {
            return Err("this Host is not allowed. Use the IP address of the PLC or localhost");
        }
        if headers.contains_key(header::ORIGIN) {
            let same = single(headers, header::ORIGIN)
                .and_then(|origin| origin.strip_prefix("http://"))
                .is_some_and(|origin| origin.eq_ignore_ascii_case(host));
            if !same {
                return Err("requests from another web page are not allowed");
            }
        }
        Ok(())
    }
}

/// The value of a header that is there exactly once.
fn single(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

/// `host` without its port. `None` when it isn't a valid `Host`.
fn host_name(host: &str) -> Option<&str> {
    if let Some(rest) = host.strip_prefix('[') {
        let (address, port) = rest.split_once(']')?;
        address.parse::<Ipv6Addr>().ok()?;
        return (port.is_empty() || is_port(port.strip_prefix(':')?)).then_some(address);
    }
    match host.split_once(':') {
        Some((name, port)) => is_port(port).then_some(name),
        None => Some(host),
    }
}

fn is_port(text: &str) -> bool {
    text.parse::<u16>().is_ok()
}

pub async fn check(State(guard): State<Arc<Guard>>, request: Request, next: Next) -> Response {
    match guard.check(request.headers()) {
        Ok(()) => next.run(request).await,
        Err(text) => super::error(StatusCode::FORBIDDEN, text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(header::HeaderName, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in list {
            headers.append(name, value.parse().unwrap());
        }
        headers
    }

    fn allowed(list: &[(header::HeaderName, &str)]) -> bool {
        Guard::new("plc7.plant.local").check(&headers(list)).is_ok()
    }

    #[test]
    fn hosts_are_addresses_localhost_or_the_bind_address() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:8080",
            "192.168.1.5:80",
            "localhost:8080",
            "LocalHost",
            "[::1]:8080",
            "[fe80::1]",
            "plc7.plant.local:8080",
        ] {
            assert!(allowed(&[(header::HOST, host)]), "{host}");
        }
        for host in [
            "evil.example",
            "evil.example:8080",
            "127.0.0.1.evil.example",
            "localhost.evil.example",
            "evil.example@127.0.0.1",
            "127.0.0.1:8080:1",
            "127.0.0.1:x",
            "[::1",
            "[evil.example]",
            "[::1]x",
            "",
        ] {
            assert!(!allowed(&[(header::HOST, host)]), "{host}");
        }
        assert!(!allowed(&[]));
        assert!(!allowed(&[
            (header::HOST, "127.0.0.1"),
            (header::HOST, "evil.example")
        ]));
    }

    #[test]
    fn an_origin_must_be_this_server() {
        let origin =
            |origin| allowed(&[(header::HOST, "127.0.0.1:8080"), (header::ORIGIN, origin)]);
        assert!(origin("http://127.0.0.1:8080"));
        for other in [
            "http://evil.example",
            "http://127.0.0.1",
            "http://127.0.0.1:3000",
            "https://127.0.0.1:8080",
            "http://127.0.0.1:8080.evil.example",
            "null",
            "",
        ] {
            assert!(!origin(other), "{other}");
        }
        // DNS rebinding: Origin and Host agree, but on a foreign name.
        assert!(!allowed(&[
            (header::HOST, "evil.example:8080"),
            (header::ORIGIN, "http://evil.example:8080")
        ]));
    }
}
