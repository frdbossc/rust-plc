//! Starts everything for one project, and stops it again.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plc_project::Project;
use plc_rt::{EngineConfig, RtConfig};

use crate::bus::{self, BusOptions, OpenBus};
use crate::events::Severity;
use crate::host::State;
use crate::http::HttpServer;
#[cfg(feature = "opcua")]
use crate::opcua::OpcUaServer;
use crate::program_file;
use crate::scan::{self, ScanConfig};
use crate::service::{Service, Setup};

const SAVE_INTERVAL: Duration = Duration::from_secs(5);
const WATCH_INTERVAL: Duration = Duration::from_millis(50);
/// Time between two copies of the trace out of the scan.
const TRACE_INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Debug)]
pub struct Options {
    pub project: PathBuf,
    /// STOP or RUN.
    pub start: State,
    /// Instead of `scan_period_us` of the project.
    pub period: Option<Duration>,
    pub bus: BusOptions,
    pub rt: RtConfig,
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
    // Dropping a server stops it.
    http: Option<HttpServer>,
    #[cfg(feature = "opcua")]
    opcua: Option<OpcUaServer>,
}

impl Runtime {
    /// The error is for the user, and nothing runs then. A port that can't open is only a
    /// warning in the events.
    pub fn start(options: Options) -> Result<Runtime, String> {
        let project = Project::load(&options.project)
            .map_err(|e| format!("cannot load {}:\n{e}", options.project.display()))?;
        let artifact = program_file::load(&project)?;
        let period = options
            .period
            .unwrap_or(Duration::from_micros(project.config.plc.scan_period_us));
        let OpenBus { bus, kind, sim } = bus::open(&project.config, &options.bus, period)?;

        let started = format!(
            "{} starts in {} with program 0x{:08X}, a scan every {} us, fieldbus {}",
            project.config.plc.name,
            options.start,
            artifact.program.crc32,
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
            retain_path: options
                .retain_path
                .unwrap_or_else(|| project.root.join("retain.bin")),
        });
        let service = Arc::new(service);
        service.log(Severity::Info, "PLC", started);

        let stop = Arc::new(AtomicBool::new(false));
        let config = ScanConfig {
            engine: EngineConfig {
                period,
                watchdog_timeout: (period * 20)
                    .max(Duration::from_millis(20))
                    .max(options.min_watchdog_timeout),
                trace_divider: (TRACE_INTERVAL.as_nanos() / period.as_nanos()).max(1) as u64,
                max_consecutive_bus_errors: options.bus.max_bus_errors,
                max_consecutive_overruns: options.max_overruns,
                ..EngineConfig::default()
            },
            rt: options.rt,
            hw_watchdog: options.hw_watchdog,
        };
        let scan = scan::spawn(config, bus, side, Arc::clone(&service), Arc::clone(&stop))
            .map_err(|e| format!("cannot start the scan thread: {e}"))?;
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
            http,
            #[cfg(feature = "opcua")]
            opcua,
        })
    }

    pub fn service(&self) -> &Arc<Service> {
        &self.service
    }

    /// `None` when there is no HTTP server.
    pub fn http_address(&self) -> Option<SocketAddr> {
        self.http.as_ref().map(HttpServer::address)
    }

    /// Stops everything: outputs off, retained variables saved. Returns false when the scan had
    /// ended by itself before.
    pub fn shutdown(self) -> bool {
        // First the ways in, so nobody gets an answer from a PLC that is half gone.
        drop(self.http);
        #[cfg(feature = "opcua")]
        drop(self.opcua);
        self.stop.store(true, Ordering::Release);
        // Both threads handle their own panics or have nothing to lose.
        let _ = self.scan.join();
        self.keeper.thread().unpark();
        let _ = self.keeper.join();
        self.service.save_retained();
        !self.service.has_ended()
    }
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
            service.frame();
            if saved.elapsed() >= SAVE_INTERVAL {
                service.save_retained();
                saved = Instant::now();
            }
        }
    })
}
