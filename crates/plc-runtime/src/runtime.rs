//! Starts everything for one project, and stops it again.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plc_project::Project;
use plc_rt::{EngineConfig, Pulse, RtConfig};

use crate::bus::{self, BusOptions, OpenBus, ScanSettings};
use crate::events::Severity;
use crate::exclusive::Exclusive;
use crate::hang;
use crate::http::HttpServer;
use crate::log;
#[cfg(feature = "opcua")]
use crate::opcua::OpcUaServer;
use crate::program_file;
use crate::retain::Occasion;
use crate::scan::{self, ScanConfig};
use crate::service::{Service, Setup};
use crate::state::State;

const SAVE_INTERVAL: Duration = Duration::from_secs(5);
const WATCH_INTERVAL: Duration = Duration::from_millis(50);
/// Time between two copies of the trace out of the scan.
const TRACE_INTERVAL: Duration = Duration::from_millis(50);
/// For the last scan and the stop of the bus. The engine allows a bus 60 s. A scan that hangs
/// ends the process long before.
const SCAN_STOP_LIMIT: Duration = Duration::from_secs(65);
/// For a device to confirm that its outputs are off. Enough for a new connection and two slow
/// answers, and for a second attempt.
const OUTPUTS_OFF_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub struct Options {
    pub project: PathBuf,
    /// STOP or RUN.
    pub start: State,
    /// Instead of `scan_period_us` of the project.
    pub period: Option<Duration>,
    pub bus: BusOptions,
    pub rt: RtConfig,
    /// Refuse RUN when any requested real-time setting fails at startup.
    pub require_rt: bool,
    pub hw_watchdog: Option<PathBuf>,
    /// The watchdog allows 20 periods between two scans, and at least 20 ms and this.
    pub min_watchdog_timeout: Duration,
    pub max_overruns: Option<u32>,
    /// `HOST:PORT`, port 0 for any free one. `None`: no HTTP.
    pub http: Option<String>,
    #[cfg(feature = "opcua")]
    pub opcua_port: Option<u16>,
    /// Instead of `retain.bin` in the project folder.
    pub retain_path: Option<PathBuf>,
}

/// A running PLC.
pub struct Runtime {
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
    scan: JoinHandle<()>,
    keeper: JoinHandle<()>,
    hang_watch: JoinHandle<()>,
    stop_hang_watch: Arc<AtomicBool>,
    // Dropping a server stops it.
    http: Option<HttpServer>,
    #[cfg(feature = "opcua")]
    opcua: Option<OpcUaServer>,
    /// The project and the bus. Free again when the PLC has stopped.
    _locks: (Exclusive, Option<Exclusive>),
}

impl Runtime {
    /// The error is for the user, and nothing runs then. A port that can't open is only a
    /// warning in the events.
    pub fn start(options: Options) -> Result<Runtime, String> {
        Self::start_with(options, |bus| bus)
    }

    /// As `start`, with something between the scan and the bus. For tests.
    pub fn start_with(
        options: Options,
        wrap_bus: impl FnOnce(bus::Bus) -> bus::Bus,
    ) -> Result<Runtime, String> {
        log::start();
        let project = Project::load(&options.project)
            .map_err(|e| format!("cannot load {}:\n{e}", options.project.display()))?;
        let project_lock = Exclusive::project(&project.root)?;
        let artifact = program_file::load(&project)?;
        let period = options
            .period
            .unwrap_or(Duration::from_micros(project.config.plc.scan_period_us));
        let period_us = period.as_micros() as u64;
        if u64::from(artifact.program.scan_us) != period_us {
            return Err(format!(
                "{} is made for a scan time of {} us, and --period-us is {} us. \
                 Set scan_period_us = {} in machine.toml and run: plcctl build {}",
                project.artifact_path().display(),
                artifact.program.scan_us,
                period_us,
                period_us,
                project.root.display()
            ));
        }
        let scan_settings = ScanSettings {
            period,
            watchdog_timeout: (period * 20)
                .max(Duration::from_millis(20))
                .max(options.min_watchdog_timeout),
            rt: options.rt,
        };
        let OpenBus {
            bus,
            kind,
            sim,
            status: bus_status,
            lock: bus_lock,
        } = bus::open(&project.config, &options.bus, &scan_settings)?;

        let started = format!(
            "{} starts in {} with program 0x{:08X}, a scan every {} us, fieldbus {}",
            project.config.plc.name,
            options.start,
            artifact.program.id,
            period.as_micros(),
            kind.as_str()
        );
        let (service, side) = Service::new(Setup {
            config: project.config,
            tags: project.tags,
            artifact,
            period,
            start: options.start,
            bus: kind,
            sim,
            bus_status,
            retain_path: options
                .retain_path
                .unwrap_or_else(|| project.root.join("retain.bin")),
        });
        let service = Arc::new(service);
        service.log(Severity::Info, "PLC", started);
        service.check_tags();

        let stop = Arc::new(AtomicBool::new(false));
        let hang_timeout = hang::timeout(scan_settings.watchdog_timeout);
        let pulse = Arc::new(Pulse::new(hang_timeout));
        let stop_hang_watch = Arc::new(AtomicBool::new(false));
        let hang_watch = hang::spawn(
            Arc::clone(&pulse),
            &scan_settings.rt,
            Arc::clone(&service),
            Arc::clone(&stop_hang_watch),
        )
        .map_err(|e| format!("cannot start the thread that watches the scan: {e}"))?;
        let config = ScanConfig {
            engine: EngineConfig {
                period,
                watchdog_timeout: scan_settings.watchdog_timeout,
                hang_timeout,
                trace_divider: (TRACE_INTERVAL.as_nanos() / period.as_nanos()).max(1) as u64,
                max_consecutive_bus_errors: options.bus.max_bus_errors,
                max_consecutive_overruns: options.max_overruns,
                ..EngineConfig::default()
            },
            rt: scan_settings.rt,
            require_rt: options.require_rt,
            hw_watchdog: options.hw_watchdog,
        };
        let scan = scan::spawn(
            config,
            wrap_bus(bus),
            side,
            Arc::clone(&service),
            Arc::clone(&stop),
            pulse,
        )
        .map_err(|e| {
            stop_hang_watch.store(true, Ordering::Release);
            format!("cannot start the scan thread: {e}")
        })?;
        let keeper = spawn_keeper(Arc::clone(&service), Arc::clone(&stop));

        let http = options.http.as_deref().and_then(|address| {
            let server = HttpServer::start(address, Arc::clone(&service));
            or_warn(&service, "HTTP", server)
        });
        if let Some(server) = &http {
            let text = format!("web page and API on http://{}", server.address());
            service.log(Severity::Info, "HTTP", text);
        }
        #[cfg(feature = "opcua")]
        let opcua = options.opcua_port.and_then(|port| {
            let server = OpcUaServer::start(port, Arc::clone(&service));
            or_warn(&service, "OPC UA", server)
        });

        Ok(Runtime {
            service,
            stop,
            scan,
            keeper,
            hang_watch,
            stop_hang_watch,
            http,
            #[cfg(feature = "opcua")]
            opcua,
            _locks: (project_lock, bus_lock),
        })
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    /// `None` when there is no HTTP server.
    pub fn http_address(&self) -> Option<SocketAddr> {
        self.http.as_ref().map(HttpServer::address)
    }

    /// Stops everything: outputs off, retained variables saved. Every step has a time limit.
    ///
    /// Returns false when no scan ran because of a fault, when the scan did not end now, when the
    /// device did not confirm that its outputs are off, or when the retained variables are not
    /// saved.
    pub fn shutdown(self) -> bool {
        // The outputs come first. Nothing that a client does may hold them up.
        self.service.begin_stop();
        self.stop.store(true, Ordering::Release);
        let scan_has_ended = wait_until(SCAN_STOP_LIMIT, || self.scan.is_finished());
        if scan_has_ended {
            // The thread handles its own panics.
            let _ = self.scan.join();
        } else {
            let text = "The scan does not end".to_string();
            self.service.log(Severity::Fault, "PLC", text);
        }
        let frame = self.service.frame();
        let was_scanning = scan_has_ended && (frame.state != State::Fault || frame.scan_runs);
        self.stop_hang_watch.store(true, Ordering::Release);
        self.hang_watch.thread().unpark();
        let _ = self.hang_watch.join();
        self.keeper.thread().unpark();
        let _ = self.keeper.join();
        let is_saved = self.service.save_retained(Occasion::Last);

        let outputs_are_off = wait_until(OUTPUTS_OFF_LIMIT, || self.service.outputs_off());
        if outputs_are_off {
            self.service.watch(); // for the log
        } else {
            self.service.give_up_outputs();
        }

        drop(self.http);
        #[cfg(feature = "opcua")]
        drop(self.opcua);
        was_scanning && outputs_are_off && is_saved
    }
}

/// False when it takes longer than `limit`.
fn wait_until(limit: Duration, done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() >= limit {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    true
}

fn or_warn<T>(service: &Service, source: &'static str, result: Result<T, String>) -> Option<T> {
    result
        .map_err(|e| service.log(Severity::Warn, source, e))
        .ok()
}

/// Saves the retained variables now and then, and looks at the scan so that a fault gets into
/// the events when nobody else is looking.
fn spawn_keeper(service: Arc<Service>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut saved = Instant::now();
        while !stop.load(Ordering::Acquire) {
            thread::park_timeout(WATCH_INTERVAL);
            service.watch();
            if saved.elapsed() >= SAVE_INTERVAL {
                service.save_retained(Occasion::Often);
                saved = Instant::now();
            }
        }
    })
}
