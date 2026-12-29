//! The HTTP API of a running PLC.

use std::time::Duration;

use serde_json::Value;
use ureq::config::ConfigBuilder;
use ureq::typestate::AgentScope;

const TIMEOUT: Duration = Duration::from_secs(10);
/// Longest answer that is read. A full trace is the largest one.
const MAX_ANSWER: u64 = 64 * 1024 * 1024;

pub struct Plc {
    base: String,
    agent: ureq::Agent,
}

/// Why the PLC didn't do something.
pub struct Failure {
    pub text: String,
    /// The PLC took the request, but nobody knows whether it still does it: it answered 503, or
    /// not at all.
    pub is_open: bool,
}

impl From<Failure> for String {
    fn from(failure: Failure) -> String {
        failure.text
    }
}

/// Per-task runtime counters from `GET /api/status`.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)]
pub struct TaskStatus {
    pub name: String,
    pub every_ms: f64,
    pub starts: u64,
    pub ends: u64,
    pub left_out: u64,
    pub open_ms: Option<f64>,
    pub longest_ms: f64,
    pub longest_steps: u64,
}

/// What `plcctl` needs of `GET /api/status`.
pub struct Status {
    pub name: String,
    /// `STARTING`, `STOP`, `RUN` or `FAULT`.
    pub state: String,
    /// As in the answer: `null`, or an object with `code` and `message`.
    pub fault: Value,
    pub cycle: u64,
    /// False when the device has not confirmed it.
    pub outputs_off: bool,
    pub period_us: Option<u64>,
    /// The checksum of the program that runs.
    pub crc: u64,
    /// Per-task counters (empty when omitted by an older server).
    pub tasks: Vec<TaskStatus>,
    /// Longest scan in which the slow-task slice was used up, in microseconds.
    pub full_slice_us: Option<u64>,
    /// True while an online change is waiting for open slow tasks to finish.
    pub change_waiting: bool,
    /// Names of tasks that a waiting online change is waiting for.
    pub change_waits_for: Vec<String>,
}

impl Status {
    /// `None` when the answer is not the status of a PLC.
    fn read(answer: &Value) -> Option<Status> {
        let state = answer["state"].as_str()?;
        if !matches!(state, "STARTING" | "STOP" | "RUN" | "FAULT") {
            return None;
        }
        let tasks = answer["tasks"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|item| {
                        Some(TaskStatus {
                            name: item["name"].as_str()?.to_string(),
                            every_ms: item["every_ms"].as_f64().unwrap_or(0.0),
                            starts: item["starts"].as_u64().unwrap_or(0),
                            ends: item["ends"].as_u64().unwrap_or(0),
                            left_out: item["left_out"].as_u64().unwrap_or(0),
                            open_ms: item["open_ms"].as_f64(),
                            longest_ms: item["longest_ms"].as_f64().unwrap_or(0.0),
                            longest_steps: item["longest_steps"].as_u64().unwrap_or(0),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let change_waiting = answer["change"].is_object();
        let change_waits_for = answer["change"]["waits_for"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Some(Status {
            name: answer["name"].as_str()?.to_string(),
            state: state.to_string(),
            fault: answer["fault"].clone(),
            cycle: answer["cycle"].as_u64().unwrap_or(0),
            outputs_off: answer["outputs_off"] != false,
            period_us: answer["period_us"].as_u64(),
            crc: answer["program"]["crc"].as_u64()?,
            tasks,
            full_slice_us: answer["full_slice_us"].as_u64(),
            change_waiting,
            change_waits_for,
        })
    }

    pub fn is_in(&self, state: &str) -> bool {
        self.state == state
    }

    pub fn fault_text(&self) -> &str {
        self.fault["message"].as_str().unwrap_or("no reason given")
    }

    /// The time of a few scans.
    pub fn few_scans(&self) -> Duration {
        3 * Duration::from_micros(self.period_us.unwrap_or(0))
    }
}

/// How every request to a PLC is sent.
pub fn agent_config() -> ConfigBuilder<AgentScope> {
    // No proxy from the environment: the PLC is on the local network or behind a tunnel.
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(TIMEOUT))
}

impl Plc {
    /// `url` may leave out `http://`.
    pub fn new(url: &str) -> Plc {
        let url = url.trim_end_matches('/');
        let base = if url.contains("://") {
            url.to_string()
        } else {
            format!("http://{url}")
        };
        let agent = agent_config().build().into();
        Plc { base, agent }
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    /// `GET` with a JSON answer.
    pub fn get(&self, path: &str) -> Result<Value, String> {
        let text = self.get_text(path)?;
        serde_json::from_str(&text)
            .map_err(|e| format!("{}{path} did not answer with JSON: {e}", self.base))
    }

    pub fn get_text(&self, path: &str) -> Result<String, String> {
        Ok(self.answer(self.agent.get(self.full(path)).call())?)
    }

    /// Asks for the status and checks that it is one of a PLC. Every change starts with this.
    pub fn status(&self) -> Result<Status, String> {
        self.status_within(TIMEOUT)
    }

    pub fn status_within(&self, timeout: Duration) -> Result<Status, String> {
        let request = self.agent.get(self.full("/api/status"));
        let request = request.config().timeout_global(Some(timeout)).build();
        let text = self.answer(request.call())?;
        serde_json::from_str(&text)
            .ok()
            .and_then(|answer| Status::read(&answer))
            .ok_or_else(|| {
                format!(
                    "this is not a PLC: {}/api/status did not answer with the status of one",
                    self.base
                )
            })
    }

    pub fn put_json(&self, path: &str, body: &Value) -> Result<(), String> {
        let request = self
            .agent
            .put(self.full(path))
            .content_type("application/json");
        self.answer(request.send(body.to_string().as_str()))?;
        Ok(())
    }

    /// Sends a program. The answer tells what became of the variables.
    pub fn put_program(&self, bytes: &[u8]) -> Result<Value, Failure> {
        let request = self.agent.put(self.full("/api/program"));
        self.program(request, bytes)
    }

    /// Asks what would become of the variables.
    pub fn plan_program(&self, bytes: &[u8]) -> Result<Value, String> {
        let request = self.agent.post(self.full("/api/program/plan"));
        Ok(self.program(request, bytes)?)
    }

    fn program(
        &self,
        request: ureq::RequestBuilder<ureq::typestate::WithBody>,
        bytes: &[u8],
    ) -> Result<Value, Failure> {
        let request = request.content_type("application/octet-stream");
        let text = self.answer(request.send(bytes))?;
        serde_json::from_str(&text).map_err(|e| Failure {
            text: format!("{} did not answer with JSON: {e}", self.base),
            is_open: true,
        })
    }

    pub fn post_json(&self, path: &str, body: &Value) -> Result<(), String> {
        let request = self
            .agent
            .post(self.full(path))
            .content_type("application/json");
        self.answer(request.send(body.to_string().as_str()))?;
        Ok(())
    }

    /// `POST` without a body, and with a JSON answer.
    pub fn post(&self, path: &str) -> Result<Value, String> {
        let text = self.answer(self.agent.post(self.full(path)).send_empty())?;
        serde_json::from_str(&text)
            .map_err(|e| format!("{}{path} did not answer with JSON: {e}", self.base))
    }

    pub fn post_empty(&self, path: &str) -> Result<(), String> {
        self.answer(self.agent.post(self.full(path)).send_empty())?;
        Ok(())
    }

    pub fn delete(&self, path: &str) -> Result<(), String> {
        self.answer(self.agent.delete(self.full(path)).call())?;
        Ok(())
    }

    fn full(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    /// The body of a 2xx answer, or the error text of the server.
    fn answer(
        &self,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<String, Failure> {
        let unreachable = |e: ureq::Error| Failure {
            text: format!("cannot reach the PLC at {}: {e}", self.base),
            is_open: true,
        };
        let mut response = response.map_err(unreachable)?;
        let status = response.status();
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_ANSWER)
            .read_to_string()
            .map_err(unreachable)?;
        if status.is_success() {
            return Ok(body);
        }
        let error = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| v.get("error")?.as_str().map(str::to_string))
            .unwrap_or_else(|| body.trim().chars().take(200).collect());
        let status = status.as_u16();
        Err(Failure {
            text: format!("the PLC at {} answered {status}: {error}", self.base),
            is_open: status == 503,
        })
    }
}

/// A name or address as one part of a URL path.
pub fn segment(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{segment, Plc};

    #[test]
    fn url_without_scheme_and_with_slash() {
        assert_eq!(Plc::new("127.0.0.1:80/").url(), "http://127.0.0.1:80");
        assert_eq!(Plc::new("http://[::1]:8080").url(), "http://[::1]:8080");
    }

    #[test]
    fn path_parts_are_encoded() {
        assert_eq!(segment("Count_1"), "Count_1");
        assert_eq!(segment("IX0.0"), "IX0.0");
        assert_eq!(segment("a/b ?é"), "a%2Fb%20%3F%C3%A9");
    }
}
