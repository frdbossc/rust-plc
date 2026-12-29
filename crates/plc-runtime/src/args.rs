//! The command line.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use plc_rt::RtConfig;

use crate::bus::{BusKind, BusOptions};
use crate::state::State;
use crate::Options;

/// Without real-time priority the PC may hold up the scan this long.
const NO_RT_WATCHDOG: Duration = Duration::from_millis(500);
/// In a row. With a scan every millisecond the PLC is then 20 ms behind.
const DEFAULT_MAX_OVERRUNS: u32 = 20;
const YEAR_S: u64 = 366 * 24 * 3600;

#[derive(Copy, Clone, Debug, ValueEnum)]
pub enum Start {
    Run,
    Stop,
}

/// Runs the compiled program of a PLC project.
///
/// Compile it first with `plcctl build DIR`. Messages go to stderr.
#[derive(Parser, Debug)]
#[command(name = "plc-runtime", version)]
pub struct Args {
    /// Project folder
    #[arg(long, value_name = "DIR")]
    pub project: PathBuf,
    /// State after the start
    #[arg(long, value_enum, default_value = "run")]
    pub start: Start,
    /// Scan time in microseconds, instead of scan_period_us of the project
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(250..=1_000_000))]
    pub period_us: Option<u64>,
    /// Fieldbus, instead of the one of the project
    #[arg(long, value_enum)]
    pub fieldbus: Option<BusKind>,
    /// Network interface for EtherCAT, instead of the one of the project
    #[arg(long, value_name = "NAME")]
    pub interface: Option<String>,
    /// Address of the Modbus device, instead of the one of the project
    #[arg(long, value_name = "IP:PORT")]
    pub modbus_addr: Option<String>,
    /// This many bus errors in a row end the scan
    #[arg(long, value_name = "N", default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
    pub max_bus_errors: u32,
    /// This many scans in a row that end too late end the scan; 0 means no limit [default: 20,
    /// no limit with --no-rt]
    #[arg(long, value_name = "N")]
    pub max_overruns: Option<u32>,

    /// Address of the web page and API, or "off"
    #[arg(long, value_name = "HOST:PORT", default_value = "127.0.0.1:8080")]
    pub http: String,
    /// Port of the OPC UA server on 127.0.0.1; off when left out
    #[cfg(feature = "opcua")]
    #[arg(long, value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    pub opcua_port: Option<u16>,
    /// Talk MCP on stdin and stdout, and stop when stdin closes
    #[arg(long)]
    pub mcp_stdio: bool,

    /// File for the retained variables [default: retain.bin in the project folder]
    #[arg(long, value_name = "FILE")]
    pub retain_path: Option<PathBuf>,
    /// Stop after this many seconds, a year at most. In FAULT the exit code is then 1
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(..=YEAR_S))]
    pub duration_s: Option<u64>,

    /// CPU core for the scan
    #[arg(long, value_name = "CORE")]
    pub cpu: Option<usize>,
    /// SCHED_FIFO priority of the scan
    #[arg(long, value_name = "N", default_value_t = 80, value_parser = clap::value_parser!(i32).range(1..=99))]
    pub priority: i32,
    /// No real-time priority and no locked memory, for tests on any PC. The watchdog then allows
    /// at least 500 ms between two scans
    #[arg(long)]
    pub no_rt: bool,
    /// Refuse RUN when any requested real-time setting fails at startup
    #[arg(long, conflicts_with = "no_rt")]
    pub require_rt: bool,
    /// Don't lock the memory
    #[arg(long)]
    pub no_mlock: bool,
    /// Hardware watchdog to use, such as /dev/watchdog
    #[arg(long, value_name = "DEVICE")]
    pub watchdog: Option<PathBuf>,
}

impl Args {
    pub fn options(&self) -> Options {
        Options {
            project: self.project.clone(),
            start: match self.start {
                Start::Run => State::Run,
                Start::Stop => State::Stop,
            },
            period: self.period_us.map(Duration::from_micros),
            bus: BusOptions {
                kind: self.fieldbus,
                interface: self.interface.clone(),
                modbus_addr: self.modbus_addr.clone(),
                max_bus_errors: self.max_bus_errors,
                tx_rx_cpu_core: self.cpu.map(|core| core.saturating_add(1)),
            },
            rt: RtConfig {
                cpu_core: self.cpu,
                fifo_priority: (!self.no_rt).then_some(self.priority),
                lock_memory: !self.no_rt && !self.no_mlock,
                ..RtConfig::default()
            },
            require_rt: self.require_rt,
            hw_watchdog: self.watchdog.clone(),
            min_watchdog_timeout: if self.no_rt {
                NO_RT_WATCHDOG
            } else {
                Duration::ZERO
            },
            max_overruns: match self.max_overruns {
                // Without real-time priority another program can hold up any number of scans.
                None => (!self.no_rt).then_some(DEFAULT_MAX_OVERRUNS),
                Some(limit) => (limit > 0).then_some(limit),
            },
            http: (self.http != "off").then(|| self.http.clone()),
            #[cfg(feature = "opcua")]
            opcua_port: self.opcua_port,
            retain_path: self.retain_path.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::error::ErrorKind;
    use clap::CommandFactory;

    use super::*;

    fn parse(args: &str) -> Result<Args, clap::Error> {
        Args::try_parse_from(std::iter::once("plc-runtime").chain(args.split_whitespace()))
    }

    #[test]
    fn the_definition_is_sound() {
        Args::command().debug_assert();
    }

    #[test]
    fn a_project_is_required() {
        let error = parse("--no-rt").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("--project <DIR>"));
    }

    #[test]
    fn the_defaults_are_local_and_real_time() {
        let options = parse("--project p").unwrap().options();
        assert_eq!(options.start, State::Run);
        assert_eq!(options.period, None);
        assert_eq!(options.bus.kind, None);
        assert_eq!(options.http.as_deref(), Some("127.0.0.1:8080"));
        assert_eq!(options.rt.fifo_priority, Some(80));
        assert!(options.rt.lock_memory);
        assert_eq!(options.min_watchdog_timeout, Duration::ZERO);
        assert_eq!(options.max_overruns, Some(20));
    }

    #[test]
    fn overruns_have_a_limit_only_with_real_time() {
        let limit = |args: &str| {
            let args = parse(&format!("--project p {args}")).unwrap();
            args.options().max_overruns
        };
        assert_eq!(limit("--no-rt"), None);
        assert_eq!(limit("--no-rt --max-overruns 5"), Some(5));
        assert_eq!(limit("--max-overruns 0"), None);
    }

    #[test]
    fn options_are_passed_on() {
        let options = parse(
            "--project p --start stop --period-us 250 --fieldbus ethercat --http off --no-rt --cpu 2",
        )
        .unwrap()
        .options();
        assert_eq!(options.start, State::Stop);
        assert_eq!(options.period, Some(Duration::from_micros(250)));
        assert_eq!(options.bus.kind, Some(BusKind::EtherCat));
        assert_eq!(options.bus.tx_rx_cpu_core, Some(3));
        assert_eq!(options.http, None);
        assert_eq!(options.rt.fifo_priority, None);
        assert!(!options.rt.lock_memory);
        assert_eq!(options.min_watchdog_timeout, NO_RT_WATCHDOG);
    }

    #[test]
    fn wrong_values_are_refused() {
        for args in [
            "--period-us 10",
            "--fieldbus canopen",
            "--start pause",
            "--vm",
            "--duration-s 31622401",
            "--duration-s 18446744073709551615",
        ] {
            assert!(parse(&format!("--project p {args}")).is_err(), "{args}");
        }
    }

    #[test]
    fn require_rt_is_parsed_and_conflicts_with_no_rt() {
        assert!(!parse("--project p").unwrap().options().require_rt);
        assert!(
            parse("--project p --require-rt")
                .unwrap()
                .options()
                .require_rt
        );
        assert!(parse("--project p --require-rt --no-rt").is_err());
    }
}
