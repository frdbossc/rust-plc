//! OPC UA server on 127.0.0.1, read only. It copies the values of [`Service`] a few times per
//! second.
//!
//! | Name | Value |
//! |---|---|
//! | `PLC.*` | state, cycle, fault, forces, program, scan timing |
//! | `Var.PATH` | a variable of the program, such as `Var.Main.Count`; at most 10,000 |
//! | `Tag.NAME` | a tag of the project that has a value |
//! | `IO.DI0`, `IO.DQ0`, `IO.AI0`, `IO.AQ0`, `IO.ENC0`, ... | the process image |
//!
//! The library can't take a name away again or change its type. So when an online change does that
//! to a variable or a tag, the server starts again on the same port, and clients have to connect
//! again.

use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use opcua_kit::server::{Server, ServerError, Variable};
use plc_vm::{Elementary, TypeDef, Value};

use crate::events::Severity;
use crate::service::{Service, LARGEST_PAGE};

pub const NAMESPACE: &str = "urn:rust-plc:runtime";
const UPDATE_INTERVAL: Duration = Duration::from_millis(50);
/// After a port that can't open.
const RETRY_INTERVAL: Duration = Duration::from_secs(10);
/// A port that is taken shows sooner than this.
const OPENS_WITHIN: Duration = Duration::from_secs(1);
/// The library refuses longer ones.
const LONGEST_NAME: usize = 4096;

/// Serves until it is dropped.
pub struct OpcUaServer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl OpcUaServer {
    /// A port that can't open is reported in the events, and tried again now and then.
    pub fn start(port: u16, service: Arc<Service>) -> Result<Self, String> {
        let port = NonZeroU16::new(port).ok_or("the OPC UA port must not be 0")?;
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let error = format!("cannot serve OPC UA on {url}");
        let text = error.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("plc-opcua-values".to_string())
            .spawn(move || {
                let mut is_failing = false;
                while !stopped.load(Ordering::Acquire) {
                    let works = || {
                        let text = format!("OPC UA is there again on {url}");
                        service.log(Severity::Info, "OPC UA", text);
                    };
                    let result = serve(port, &service, &stopped, &mut is_failing, works);
                    if let Err(e) = result {
                        if !std::mem::replace(&mut is_failing, true) {
                            let every = RETRY_INTERVAL.as_secs();
                            let text = format!("{text}: {e}. It is tried again every {every} s");
                            service.log(Severity::Warn, "OPC UA", text);
                        }
                        let start = Instant::now();
                        while start.elapsed() < RETRY_INTERVAL && !stopped.load(Ordering::Acquire) {
                            thread::park_timeout(UPDATE_INTERVAL);
                        }
                    }
                }
            })
            .map_err(|e| format!("{error}: {e}"))?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for OpcUaServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

/// Runs a server with the names of the present program. Ends without an error when `stop` is set,
/// or when there are other names or types. `works` is called once after a failure.
fn serve(
    port: NonZeroU16,
    service: &Service,
    stop: &AtomicBool,
    is_failing: &mut bool,
    works: impl Fn(),
) -> Result<(), ServerError> {
    let first = loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(first) = read(service) {
            break first;
        }
        thread::park_timeout(UPDATE_INTERVAL);
    };
    let (server, runner) = Server::loopback(port, NAMESPACE)?;
    if first.left_out > 0 && !*is_failing {
        let text = format!(
            "{} variables have no name in OPC UA: there are too many, or the name is too long",
            first.left_out
        );
        service.log(Severity::Warn, "OPC UA", text);
    }
    let node = |(name, value): (String, Scalar)| {
        let node = Node::add(&server, &name, value)?;
        Ok::<_, ServerError>((name, node))
    };
    let nodes = first.values.into_iter().map(node);
    let nodes = nodes.collect::<Result<Vec<_>, _>>()?;

    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        let runner = thread::Builder::new()
            .name("plc-opcua".to_string())
            .spawn_scoped(scope, || {
                runner.run_until(|| is_over.load(Ordering::Acquire))
            })?;
        let start = Instant::now();
        while !stop.load(Ordering::Acquire) && !runner.is_finished() {
            // Without an answer from the scan the old values stay, with their old time.
            if read(service).is_some_and(|now| !update(&nodes, now.values)) {
                break;
            }
            if *is_failing && start.elapsed() > OPENS_WITHIN {
                *is_failing = false;
                works();
            }
            thread::park_timeout(UPDATE_INTERVAL);
        }
        is_over.store(true, Ordering::Release);
        // A panic in the library has been reported by its own thread.
        runner.join().unwrap_or(Ok(()))
    })
}

/// Gives each node its value. False when these aren't the nodes for the values: another name, or
/// another type.
fn update(nodes: &[(String, Node)], values: Vec<(String, Scalar)>) -> bool {
    let mut pairs = nodes.iter().zip(&values);
    if nodes.len() != values.len() || !pairs.all(|((a, _), (b, _))| a == b) {
        return false;
    }
    let mut pairs = nodes.iter().zip(values);
    pairs.all(|((_, node), (_, value))| node.set(value))
}

/// Everything the server shows, with its name.
struct Now {
    values: Vec<(String, Scalar)>,
    /// Variables without a name in the server.
    left_out: usize,
}

/// `None` when the scan doesn't answer.
fn read(service: &Service) -> Option<Now> {
    let values = service.values().ok()?;
    let symbols = &values.artifact.symbols;
    let mut all = status(service)?;
    let before = all.len();
    for (path, leaf) in symbols.leaves("").take(LARGEST_PAGE) {
        let value = symbols.read(&leaf, &values.data)?;
        let name = format!("Var.{path}");
        if name.len() <= LONGEST_NAME {
            all.push((name, scalar(symbols.get(leaf.ty)?, value)));
        }
    }
    let left_out = symbols.count("") - (all.len() - before);
    // The tags of a project never change, and `tag_values` gives them in the same order.
    let forces = service.current_forces();
    let forces = values.runs.then_some(&forces);
    let tags = service.tag_values(&values.artifact, &values.data, forces);
    let tags = service.tag_list().iter().zip(tags);
    for (tag, value) in tags {
        if let Some((ty, value)) = value {
            all.push((format!("Tag.{}", tag.name), scalar(&ty, value)));
        }
    }
    Some(Now {
        values: all,
        left_out,
    })
}

/// `ty` is the type of the variable.
fn scalar(ty: &TypeDef, value: Value) -> Scalar {
    let elementary = match ty {
        TypeDef::Elementary(elementary) => *elementary,
        // As OPC UA does it: the number.
        _ => Elementary::Dint,
    };
    match value {
        Value::Bool(v) => Scalar::Bool(v),
        Value::Real(v) => Scalar::Real(v),
        Value::Lreal(v) => Scalar::Lreal(v),
        // The type `Duration` of OPC UA: milliseconds.
        Value::Time(ns) => Scalar::Lreal(ns as f64 / 1e6),
        // A text that can't be written, as every variable here. Empty for `NULL`.
        Value::Path(path) => Scalar::Text(path.unwrap_or_default()),
        Value::Text(bytes) => Scalar::Text(bytes.into_iter().map(char::from).collect()),
        Value::Enumeration(v) => Scalar::Int32(v.into()),
        Value::Int(v) => match elementary {
            Elementary::Sint => Scalar::Int8(v as i8),
            Elementary::Int => Scalar::Int16(v as i16),
            Elementary::Dint => Scalar::Int32(v as i32),
            _ => Scalar::Int64(v),
        },
        Value::Uint(v) => match elementary {
            Elementary::Usint | Elementary::Byte => Scalar::Uint8(v as u8),
            Elementary::Uint | Elementary::Word => Scalar::Uint16(v as u16),
            Elementary::Udint | Elementary::Dword => Scalar::Uint32(v as u32),
            _ => Scalar::Uint64(v),
        },
    }
}

macro_rules! scalars {
    ($($name:ident($ty:ty),)*) => {
        #[derive(Clone, Debug, PartialEq)]
        enum Scalar { $($name($ty),)* }

        /// A name in the server. Its type never changes.
        enum Node { $($name(Variable<$ty>),)* }

        impl Node {
            fn add(server: &Server, name: &str, value: Scalar) -> Result<Node, ServerError> {
                Ok(match value {
                    $(Scalar::$name(v) => Node::$name(server.add_variable(name, v)?),)*
                })
            }

            /// False when the value has another type.
            fn set(&self, value: Scalar) -> bool {
                match (self, value) {
                    // This fails only for a text that is too long, and ours are short.
                    $((Node::$name(node), Scalar::$name(v)) => node.set(v).is_ok(),)*
                    _ => false,
                }
            }
        }
    };
}
scalars! {
    Bool(bool),
    Int8(i8), Int16(i16), Int32(i32), Int64(i64),
    Uint8(u8), Uint16(u16), Uint32(u32), Uint64(u64),
    Real(f32), Lreal(f64),
    Text(String),
}

/// Everything that doesn't come from the program. `None` when the scan doesn't answer.
fn status(service: &Service) -> Option<Vec<(String, Scalar)>> {
    let status = service.status();
    let io = service.io().ok()?;
    let (code, message) = status
        .fault
        .map_or((0, String::new()), |fault| (fault.code, fault.message));
    let t = &status.timing;
    let mut values: Vec<(String, Scalar)> = [
        ("PLC.Name", Scalar::Text(status.name)),
        ("PLC.State", Scalar::Text(status.state.to_string())),
        ("PLC.Cycle", Scalar::Uint64(status.cycle)),
        ("PLC.FaultCode", Scalar::Int32(code.into())),
        ("PLC.FaultText", Scalar::Text(message)),
        (
            "PLC.ActiveForces",
            Scalar::Int32(status.active_forces as i32),
        ),
        ("PLC.ProgramCrc", Scalar::Uint64(status.program.crc.into())),
        ("PLC.PeriodUs", Scalar::Uint64(status.period_us)),
        ("PLC.AvgExecUs", Scalar::Lreal(t.avg_exec_us)),
        ("PLC.MaxExecUs", Scalar::Lreal(t.max_exec_us)),
        ("PLC.P99JitterUs", Scalar::Uint64(t.p99_jitter_us)),
        ("PLC.MaxJitterUs", Scalar::Lreal(t.max_jitter_us)),
        ("PLC.Overruns", Scalar::Uint64(t.overruns)),
    ]
    .map(|(name, value)| (name.to_string(), value))
    .into();

    let mut add_io = |area: &str, channels: &[i32]| {
        for (i, value) in channels.iter().enumerate() {
            values.push((format!("IO.{area}{i}"), Scalar::Int32(*value)));
        }
    };
    add_io("DI", &io.di.map(i32::from));
    add_io("DQ", &io.dq.map(i32::from));
    add_io("AI", &io.ai);
    add_io("AQ", &io.aq);
    add_io("ENC", &io.encoders);
    Some(values)
}

#[cfg(test)]
mod tests;
