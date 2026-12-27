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
//! The library can't take a name away again. So when an online change adds or removes a variable,
//! the server starts again on the same port, and clients have to connect again.

use std::num::NonZeroU16;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opcua_kit::server::{Server, ServerError, Variable};
use plc_vm::v2::{Elementary, Leaf, TypeDef, Value};

use crate::desk::Values;
use crate::events::Severity;
use crate::service::{Service, LARGEST_PAGE};

pub const NAMESPACE: &str = "urn:rust-plc:runtime";
const UPDATE_INTERVAL: Duration = Duration::from_millis(50);

/// Serves until it is dropped.
pub struct OpcUaServer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl OpcUaServer {
    /// A port that can't open is reported in the events: the library opens it only later.
    pub fn start(port: u16, service: Arc<Service>) -> Result<Self, String> {
        let port = NonZeroU16::new(port).ok_or("the OPC UA port must not be 0")?;
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let failed = |e: String| format!("cannot serve OPC UA on {url}: {e}");
        let text = failed(String::new());
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("plc-opcua-values".to_string())
            .spawn(move || {
                while !stopped.load(Ordering::Acquire) {
                    if let Err(e) = serve(port, &service, &stopped) {
                        service.log(Severity::Warn, "OPC UA", format!("{text}{e}"));
                        return;
                    }
                }
            })
            .map_err(|e| failed(e.to_string()))?;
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

/// Runs a server with the variables of the present program. Ends without an error when `stop` is
/// set, or when a program with other variables runs.
fn serve(port: NonZeroU16, service: &Service, stop: &AtomicBool) -> Result<(), ServerError> {
    let (mut shown, first) = loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(first) = read(service) {
            break first;
        }
        thread::park_timeout(UPDATE_INTERVAL);
    };
    let (server, runner) = Server::loopback(port, NAMESPACE)?;
    let nodes = first
        .into_iter()
        .map(|(name, value)| Node::add(&server, &name, value))
        .collect::<Result<Vec<_>, _>>()?;

    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        let runner = thread::Builder::new()
            .name("plc-opcua".to_string())
            .spawn_scoped(scope, || {
                runner.run_until(|| is_over.load(Ordering::Acquire))
            })?;
        while !stop.load(Ordering::Acquire) && !runner.is_finished() {
            // Without an answer from the scan the old values stay, with their old time.
            if let Ok(values) = service.values() {
                if !shown.fits(&values) {
                    break;
                }
                let values = shown.scalars(service, &values);
                for (node, (_, value)) in nodes.iter().zip(values.unwrap_or_default()) {
                    node.set(value);
                }
            }
            thread::park_timeout(UPDATE_INTERVAL);
        }
        is_over.store(true, Ordering::Release);
        // A panic in the library has been reported by its own thread.
        runner.join().unwrap_or(Ok(()))
    })
}

/// The names that the server has, and everything it shows at the moment. `None` when the scan
/// doesn't answer.
fn read(service: &Service) -> Option<(Shown, Vec<(String, Scalar)>)> {
    let values = service.values().ok()?;
    let shown = Shown::of(&values);
    let scalars = shown.scalars(service, &values)?;
    Some((shown, scalars))
}

/// The variables that the server has names for.
struct Shown {
    generation: u32,
    variables: Vec<Shape>,
}

struct Shape {
    path: String,
    /// In a program that has the same variables this can be another place.
    leaf: Leaf,
    ty: String,
}

impl Shown {
    fn of(values: &Values) -> Self {
        let symbols = &values.artifact.symbols;
        let leaves = symbols.leaves("").take(LARGEST_PAGE);
        let shape = |(path, leaf): (String, Leaf)| Shape {
            ty: symbols.type_name(leaf.ty),
            path,
            leaf,
        };
        Self {
            generation: values.generation,
            variables: leaves.map(shape).collect(),
        }
    }

    /// Whether the program of `values` has the same variables. Then their places are up to date
    /// afterwards.
    fn fits(&mut self, values: &Values) -> bool {
        if values.generation == self.generation {
            return true;
        }
        let new = Self::of(values);
        let names = |shown: &Shown| -> Vec<(String, String)> {
            let variables = shown.variables.iter();
            variables.map(|v| (v.path.clone(), v.ty.clone())).collect()
        };
        let fits = names(self) == names(&new);
        if fits {
            *self = new;
        }
        fits
    }

    /// Everything the server shows, always in the same order.
    fn scalars(&self, service: &Service, values: &Values) -> Option<Vec<(String, Scalar)>> {
        let symbols = &values.artifact.symbols;
        let mut all = status(service);
        for Shape { path, leaf, .. } in &self.variables {
            let value = symbols.read(leaf, &values.data)?;
            all.push((format!("Var.{path}"), scalar(symbols.get(leaf.ty)?, value)));
        }
        let tags = service.tag_values(Some(values)).ok()?;
        for (tag, value) in service.tag_list().iter().zip(tags) {
            if let Some((ty, value)) = value {
                all.push((format!("Tag.{}", tag.name), scalar(&ty, value)));
            }
        }
        Some(all)
    }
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

            fn set(&self, value: Scalar) {
                // Setting fails only for a text that is too long, and ours are short.
                let _ = match (self, value) {
                    $((Node::$name(node), Scalar::$name(v)) => node.set(v),)*
                    _ => Ok(()),
                };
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

/// Everything that doesn't come from the program.
fn status(service: &Service) -> Vec<(String, Scalar)> {
    let status = service.status();
    let io = service.io();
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
    values
}

#[cfg(test)]
mod tests;
