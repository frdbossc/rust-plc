//! OPC UA server on 127.0.0.1, read only. It copies the values of [`Service`] a few times per
//! second.
//!
//! | Name | Value |
//! |---|---|
//! | `PLC.*` | state, cycle, fault, forces, program, scan timing |
//! | `Var.NAME` | a variable of the program |
//! | `Tag.NAME` | a tag of the project that has a value |
//! | `IO.DI0`, `IO.DQ0`, `IO.AI0`, `IO.AQ0`, `IO.ENC0`, ... | the process image |

use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opcua_kit::server::{Server, ServerError, Variable};
use plc_vm::Value;

use crate::events::Severity;
use crate::service::Service;

pub const NAMESPACE: &str = "urn:rust-plc:runtime";
const UPDATE_INTERVAL: Duration = Duration::from_millis(50);

/// Serves until it is dropped.
pub struct OpcUaServer {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl OpcUaServer {
    /// A port that can't open is reported in the events: the library opens it only later.
    pub fn start(port: u16, service: Arc<Service>) -> Result<Self, String> {
        let port = NonZeroU16::new(port).ok_or("the OPC UA port must not be 0")?;
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let failed = |e: ServerError| format!("cannot serve OPC UA on {url}: {e}");
        let (server, runner) = Server::loopback(port, NAMESPACE).map_err(failed)?;
        let nodes = values(&service)
            .into_iter()
            .map(|(name, value)| Node::add(&server, &name, value))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;

        let stop = Arc::new(AtomicBool::new(false));
        let (stop_runner, stop_updates) = (Arc::clone(&stop), Arc::clone(&stop));
        let (for_runner, for_updates) = (Arc::clone(&service), service);
        let failed_url = url.clone();
        let runner = thread::Builder::new()
            .name("plc-opcua".to_string())
            .spawn(move || {
                if let Err(e) = runner.run_until(|| stop_runner.load(Ordering::Acquire)) {
                    let text = format!("cannot serve OPC UA on {failed_url}: {e}");
                    for_runner.log(Severity::Warn, "OPC UA", text);
                }
            })
            .map_err(|e| failed(e.into()))?;
        let updates = thread::Builder::new()
            .name("plc-opcua-values".to_string())
            .spawn(move || {
                while !stop_updates.load(Ordering::Acquire) {
                    // Always the same names in the same order: an online change keeps them.
                    for (node, (_, value)) in nodes.iter().zip(values(&for_updates)) {
                        node.set(value);
                    }
                    thread::park_timeout(UPDATE_INTERVAL);
                }
            });
        let mut server = Self {
            stop,
            threads: vec![runner],
        };
        // On an error here, dropping `server` stops the first thread.
        server.threads.push(updates.map_err(|e| failed(e.into()))?);
        Ok(server)
    }
}

impl Drop for OpcUaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Scalar {
    Plc(Value),
    Count(u64),
    Text(String),
}

enum Node {
    Bool(Variable<bool>),
    Int(Variable<i32>),
    Real(Variable<f64>),
    Count(Variable<u64>),
    Text(Variable<String>),
}

impl Node {
    fn add(server: &Server, name: &str, value: Scalar) -> Result<Node, ServerError> {
        Ok(match value {
            Scalar::Plc(Value::Bool(v)) => Node::Bool(server.add_variable(name, v)?),
            Scalar::Plc(Value::Int(v)) => Node::Int(server.add_variable(name, v)?),
            Scalar::Plc(Value::Real(v)) => Node::Real(server.add_variable(name, v)?),
            Scalar::Count(v) => Node::Count(server.add_variable(name, v)?),
            Scalar::Text(v) => Node::Text(server.add_variable(name, v)?),
        })
    }

    fn set(&self, value: Scalar) {
        // Setting fails only for a text that is too long, and ours are short.
        let _ = match (self, value) {
            (Node::Bool(node), Scalar::Plc(Value::Bool(v))) => node.set(v),
            (Node::Int(node), Scalar::Plc(Value::Int(v))) => node.set(v),
            (Node::Real(node), Scalar::Plc(Value::Real(v))) => node.set(v),
            (Node::Count(node), Scalar::Count(v)) => node.set(v),
            (Node::Text(node), Scalar::Text(v)) => node.set(v),
            _ => Ok(()),
        };
    }
}

/// Everything the server shows.
fn values(service: &Service) -> Vec<(String, Scalar)> {
    let status = service.status();
    let io = service.io();
    let real = |v: f64| Scalar::Plc(Value::Real(v));
    let int = |v: i32| Scalar::Plc(Value::Int(v));
    let (code, message) = status
        .fault
        .map_or((0, String::new()), |fault| (fault.code, fault.message));
    let t = &status.timing;

    let mut values: Vec<(String, Scalar)> = [
        ("PLC.Name", Scalar::Text(status.name)),
        ("PLC.State", Scalar::Text(status.state.to_string())),
        ("PLC.Cycle", Scalar::Count(status.cycle)),
        ("PLC.FaultCode", int(code.into())),
        ("PLC.FaultText", Scalar::Text(message)),
        ("PLC.ActiveForces", int(status.active_forces as i32)),
        ("PLC.ProgramCrc", Scalar::Count(status.program.crc.into())),
        ("PLC.PeriodUs", Scalar::Count(status.period_us)),
        ("PLC.AvgExecUs", real(t.avg_exec_us)),
        ("PLC.MaxExecUs", real(t.max_exec_us)),
        ("PLC.P99JitterUs", Scalar::Count(t.p99_jitter_us)),
        ("PLC.MaxJitterUs", real(t.max_jitter_us)),
        ("PLC.Overruns", Scalar::Count(t.overruns)),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into();

    let mut add_io = |area: &str, channels: &[i32]| {
        for (i, value) in channels.iter().enumerate() {
            values.push((format!("IO.{area}{i}"), int(*value)));
        }
    };
    add_io("DI", &io.di.map(i32::from));
    add_io("DQ", &io.dq.map(i32::from));
    add_io("AI", &io.ai);
    add_io("AQ", &io.aq);
    add_io("ENC", &io.encoders);

    let variables = service.variable_values();
    values.extend(
        variables
            .into_iter()
            .map(|(name, value)| (format!("Var.{name}"), Scalar::Plc(value))),
    );
    let tags = service.tag_values().into_iter();
    values.extend(
        tags.filter_map(|(name, value)| Some((format!("Tag.{name}"), Scalar::Plc(value?)))),
    );
    values
}

#[cfg(test)]
mod tests;
