//! Entry point for `plc-runtime`: launches the deterministic RT scan thread
//! alongside the non-RT supervisory plane (CLI, Web HMI, 1 kHz Scope, IO Forcing,
//! REST, Prometheus, and MCP).

use core::sync::atomic::{AtomicBool, Ordering};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use plc_core::{ClockSyncOffset, Fieldbus, PlcError, ProcessImage};
use plc_fieldbus::{EtherCatAdapter, ModbusTcpFieldbus};
use plc_rt::{
    spsc_channel, triple_buffer, CommissioningChannels, CyclicEngine, EngineConfig, JitterSnapshot,
    OverrunPolicy, RtConfig, TraceCapture,
};
use plc_runtime::app::{OperatorCmd, PackagingCellProgram, TelemetryFrame};
use plc_runtime::http::spawn_http_server;
use plc_runtime::mcp::run_stdio_loop;
#[cfg(feature = "opcua")]
use plc_runtime::opcua_server::spawn_opcua_server;
use plc_runtime::program_spec::{parse_program_toml, CompiledProgram, DEFAULT_PROGRAM_TOML};
use plc_runtime::project_store::{
    build_ethercat_config, build_modbus_config, load_machine_config, read_project_file,
    resolve_project_dir, set_project_dir,
};
use plc_runtime::st_compiler::compile_st;
use plc_runtime::retentive::{load_verified, save_atomic, RetainData};
use plc_runtime::supervisory::{CellForceTable, SupervisoryPlane};
use plc_sim::{SimControls, SimulatedFieldbus};

enum RuntimeFieldbus {
    Sim(SimulatedFieldbus),
    EtherCat(Box<EtherCatAdapter>),
    ModbusTcp(Box<ModbusTcpFieldbus<8, 8, 8, 8, 2>>),
}

impl Fieldbus<8, 8, 8, 8, 2> for RuntimeFieldbus {
    fn init(&mut self) -> Result<(), PlcError> {
        match self {
            Self::Sim(f) => f.init(),
            Self::EtherCat(f) => <EtherCatAdapter as Fieldbus<8, 8, 8, 8, 2>>::init(f),
            Self::ModbusTcp(f) => f.init(),
        }
    }

    fn read_inputs(&mut self, image: &mut ProcessImage<8, 8, 8, 8, 2>) -> Result<(), PlcError> {
        match self {
            Self::Sim(f) => f.read_inputs(image),
            Self::EtherCat(f) => f.read_inputs(image),
            Self::ModbusTcp(f) => f.read_inputs(image),
        }
    }

    fn write_outputs(&mut self, image: &ProcessImage<8, 8, 8, 8, 2>) -> Result<(), PlcError> {
        match self {
            Self::Sim(f) => f.write_outputs(image),
            Self::EtherCat(f) => f.write_outputs(image),
            Self::ModbusTcp(f) => f.write_outputs(image),
        }
    }

    fn clock_sync_offset(&self) -> ClockSyncOffset {
        match self {
            Self::Sim(f) => f.clock_sync_offset(),
            Self::EtherCat(f) => {
                <EtherCatAdapter as Fieldbus<8, 8, 8, 8, 2>>::clock_sync_offset(f)
            }
            Self::ModbusTcp(f) => f.clock_sync_offset(),
        }
    }

    fn is_operational(&self) -> bool {
        match self {
            Self::Sim(f) => f.is_operational(),
            Self::EtherCat(f) => <EtherCatAdapter as Fieldbus<8, 8, 8, 8, 2>>::is_operational(f),
            Self::ModbusTcp(f) => f.is_operational(),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::Sim(f) => f.name(),
            Self::EtherCat(f) => <EtherCatAdapter as Fieldbus<8, 8, 8, 8, 2>>::name(f),
            Self::ModbusTcp(f) => f.name(),
        }
    }

    fn safe_stop(&mut self) {
        match self {
            Self::Sim(f) => f.safe_stop(),
            Self::EtherCat(f) => <EtherCatAdapter as Fieldbus<8, 8, 8, 8, 2>>::safe_stop(f),
            Self::ModbusTcp(f) => f.safe_stop(),
        }
    }
}

static GLOBAL_STOP: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "linux")]
mod signals {
    use core::ffi::c_int;
    use core::sync::atomic::Ordering;

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    extern "C" {
        fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    extern "C" fn on_signal(_sig: c_int) {
        super::GLOBAL_STOP.store(true, Ordering::Release);
    }

    pub fn install() {
        unsafe {
            signal(SIGINT, on_signal);
            signal(SIGTERM, on_signal);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod signals {
    pub fn install() {}
}

struct CliArgs {
    period_us: u64,
    cpu_core: Option<usize>,
    priority: Option<i32>,
    lock_memory: bool,
    hw_watchdog: Option<(PathBuf, u32)>,
    duration_s: Option<u64>,
    headless: bool,
    mcp_stdio: bool,
    http_addr: Option<String>,
    opcua_port: Option<u16>,
    project_dir: Option<PathBuf>,
    retain_path: PathBuf,
    fieldbus: String,
    interface: Option<String>,
    modbus_addr: Option<String>,
    max_bus_errors: u32,
    max_overruns: Option<u32>,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            period_us: 1_000,
            cpu_core: None,
            priority: Some(80),
            lock_memory: true,
            hw_watchdog: None,
            duration_s: None,
            headless: false,
            mcp_stdio: false,
            http_addr: None,
            opcua_port: None,
            project_dir: None,
            retain_path: PathBuf::from("plc_retain.bin"),
            fieldbus: "sim".into(),
            interface: None,
            modbus_addr: None,
            max_bus_errors: 3,
            max_overruns: None,
        }
    }
}

fn parse_args() -> Result<Option<CliArgs>, String> {
    let mut cfg = CliArgs::default();
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--period-us" => {
                let v = args.next().ok_or("missing value for --period-us")?;
                cfg.period_us = v.parse::<u64>().map_err(|_| "invalid --period-us")?;
                if cfg.period_us < 50 {
                    return Err("--period-us must be >= 50".into());
                }
            }
            "--cpu" => {
                let v = args.next().ok_or("missing value for --cpu")?;
                cfg.cpu_core = Some(v.parse::<usize>().map_err(|_| "invalid --cpu")?);
            }
            "--priority" => {
                let v = args.next().ok_or("missing value for --priority")?;
                cfg.priority = Some(v.parse::<i32>().map_err(|_| "invalid --priority")?);
            }
            "--watchdog" => {
                let v = args
                    .next()
                    .ok_or("missing device path for --watchdog (e.g. /dev/watchdog)")?;
                cfg.hw_watchdog = Some((PathBuf::from(v), 5));
            }
            "--no-rt" => {
                cfg.priority = None;
                cfg.lock_memory = false;
            }
            "--no-mlock" => {
                cfg.lock_memory = false;
            }
            "--duration-s" => {
                let v = args.next().ok_or("missing value for --duration-s")?;
                cfg.duration_s = Some(v.parse::<u64>().map_err(|_| "invalid --duration-s")?);
            }
            "--headless" => {
                cfg.headless = true;
            }
            "--mcp-stdio" => {
                cfg.mcp_stdio = true;
            }
            "--http" => {
                let v = args
                    .next()
                    .ok_or("missing bind address for --http (e.g. 127.0.0.1:8080)")?;
                cfg.http_addr = Some(v);
            }
            "--opcua-port" => {
                let v = args
                    .next()
                    .ok_or("missing port for --opcua-port (e.g. 4840)")?;
                cfg.opcua_port = Some(v.parse::<u16>().map_err(|_| "invalid --opcua-port")?);
            }
            "--project" => {
                let v = args
                    .next()
                    .ok_or("missing directory path for --project (e.g. examples/packaging-cell)")?;
                cfg.project_dir = Some(PathBuf::from(v));
            }
            "--retain-path" => {
                let v = args.next().ok_or("missing value for --retain-path")?;
                cfg.retain_path = PathBuf::from(v);
            }
            "--fieldbus" => {
                let v = args
                    .next()
                    .ok_or("missing value for --fieldbus (sim|ethercat|modbus|auto)")?;
                cfg.fieldbus = v.to_ascii_lowercase();
            }
            "--interface" => {
                let v = args.next().ok_or("missing NIC name for --interface")?;
                cfg.interface = Some(v);
            }
            "--modbus-addr" => {
                let v = args
                    .next()
                    .ok_or("missing IP:PORT for --modbus-addr (e.g. 192.168.1.50:502)")?;
                cfg.modbus_addr = Some(v);
            }
            "--max-bus-errors" => {
                let v = args.next().ok_or("missing value for --max-bus-errors")?;
                cfg.max_bus_errors = v
                    .parse::<u32>()
                    .map_err(|_| "invalid --max-bus-errors")?
                    .max(1);
            }
            "--max-overruns" => {
                let v = args.next().ok_or("missing value for --max-overruns")?;
                cfg.max_overruns = Some(
                    v.parse::<u32>()
                        .map_err(|_| "invalid --max-overruns")?
                        .max(1),
                );
            }
            "-h" | "--help" => {
                print_usage();
                return Ok(None);
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }

    Ok(Some(cfg))
}

fn print_usage() {
    println!(
        "rust-plc runtime (Open-Source Linux PREEMPT_RT Soft-PLC)

OPTIONS:
  --period-us <N>      Scan cycle period in microseconds (default: 1000)
  --cpu <CORE>         Pin RT scan thread to logical CPU core
  --priority <1..99>   SCHED_FIFO priority for RT thread (default: 80)
  --watchdog <DEV>     Arm Linux hardware watchdog device (e.g. /dev/watchdog)
  --no-rt              Skip SCHED_FIFO and mlockall
  --no-mlock           Skip mlockall
  --http <HOST:PORT>   Serve Web HMI, 1 kHz Scope, IO Force API, Prometheus /metrics & /mcp
  --opcua-port <PORT>  Serve OPC UA (opc.tcp://127.0.0.1:<PORT>) for HMIs & SCADA (e.g. 4840)
  --project <DIR>      Load machine project directory (e.g. examples/packaging-cell)
  --mcp-stdio          Run as a Model Context Protocol (MCP) stdio JSON-RPC 2.0 server
  --duration-s <N>     Stop automatically after N seconds (benchmark/CI mode)
  --headless           Non-interactive logging mode
  --retain-path <PATH> Retentive state file path (default: plc_retain.bin)
  --fieldbus <MODE>    Fieldbus backend: sim (default), ethercat, modbus, or auto (from machine.toml)
  --interface <NIC>    Override EtherCAT network interface (e.g. enp2s0)
  --modbus-addr <ADDR> Override Modbus TCP remote I/O address (e.g. 192.168.1.50:502)
  --max-bus-errors <N> Consecutive fieldbus errors before safe-state trip (default: 3)
  --max-overruns <N>   Optional consecutive scan overruns before safe-state trip
  -h, --help           Show this help"
    );
}

fn unix_now_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn print_status(frame: &TelemetryFrame) {
    println!(
        "[cyc {:>7}] {:<12} estop={} forces={} fault=0x{:04X} | AX0: {:<17} pos={:>8} vel={:>7} err={:>4} | AX1: pos={:>6} | T={:>5.1}/{:>5.1}C ({:>5.1}%) | parts={} | jit avg/p99/max={:.1}/{}/{:.1} us ovr={}",
        frame.cycle,
        frame.machine_state.as_str(),
        if frame.estop_ok { "OK" } else { "TRIP" },
        frame.active_forces,
        frame.fault_code,
        frame.ax0_state.as_str(),
        frame.ax0_pos,
        frame.ax0_vel,
        frame.ax0_following_err,
        frame.ax1_pos,
        frame.heater_pv_c,
        frame.heater_sp_c,
        frame.heater_cv_pct,
        frame.total_parts,
        frame.jitter.avg_abs_jitter_ns as f64 / 1000.0,
        frame.jitter.p99_abs_jitter_us,
        frame.jitter.max_abs_jitter_ns as f64 / 1000.0,
        frame.jitter.overruns,
    );
}

fn print_jitter_histogram(j: &JitterSnapshot) {
    println!("\n=== Jitter Summary ===");
    println!(
        "cycles={}  overruns={}  exec avg/max={:.2}/{:.2} us",
        j.cycles,
        j.overruns,
        j.avg_exec_ns as f64 / 1000.0,
        j.max_exec_ns as f64 / 1000.0
    );
    println!(
        "abs wakeup jitter: avg={:.2} us  p50<={} us  p95<={} us  p99<={} us  p99.9<={} us  max={:.2} us",
        j.avg_abs_jitter_ns as f64 / 1000.0,
        j.p50_abs_jitter_us,
        j.p95_abs_jitter_us,
        j.p99_abs_jitter_us,
        j.p999_abs_jitter_us,
        j.max_abs_jitter_ns as f64 / 1000.0
    );
    println!("Histogram (|wakeup_jitter| <= bound_us):");
    let bounds = JitterSnapshot::bucket_bounds();
    for (i, &count) in j.buckets.iter().enumerate() {
        if count > 0 {
            let label = if bounds[i] == u64::MAX {
                ">100000 us".to_string()
            } else {
                format!("<= {:>6} us", bounds[i])
            };
            println!("  {label}: {count}");
        }
    }
}

macro_rules! log_info {
    ($mcp:expr, $($arg:tt)*) => {
        if $mcp {
            eprintln!($($arg)*);
        } else {
            println!($($arg)*);
        }
    };
}

fn main() {
    let args = match parse_args() {
        Ok(Some(c)) => c,
        Ok(None) => return,
        Err(msg) => {
            eprintln!("error: {msg}");
            std::process::exit(2);
        }
    };

    signals::install();

    if let Some(ref dir) = args.project_dir {
        set_project_dir(dir.clone());
    }
    let active_proj_dir = resolve_project_dir();
    log_info!(
        args.mcp_stdio,
        "Active PLC project directory: {}",
        active_proj_dir.display()
    );
    if let Ok(st_src) = read_project_file("main.st") {
        match compile_st(&st_src, 1) {
            Ok(out) => {
                log_info!(
                    args.mcp_stdio,
                    "Compiled {}/main.st -> Logic VM bytecode ({} ops, {} symbols, CRC 0x{:08X})",
                    active_proj_dir.display(),
                    out.program.len,
                    out.symbols.len(),
                    out.program.crc32
                );
            }
            Err(err) => {
                eprintln!("error: failed to compile main.st: {err}");
                std::process::exit(2);
            }
        }
    }

    let retain = match load_verified(&args.retain_path) {
        Some(r) => {
            log_info!(
                args.mcp_stdio,
                "Loaded retentive state from {} (parts={}, cycles={}, setpoint={:.1} C)",
                args.retain_path.display(),
                r.total_parts_produced,
                r.total_runtime_cycles,
                r.heater_setpoint_c
            );
            r
        }
        None => {
            log_info!(
                args.mcp_stdio,
                "Starting with default retentive state ({})",
                args.retain_path.display()
            );
            RetainData::default()
        }
    };

    let period = Duration::from_micros(args.period_us);
    let dt_secs = period.as_secs_f64();
    let max_cycles = args
        .duration_s
        .map(|s| ((s as f64) / dt_secs).round().max(1.0) as u64);

    let (cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let (tel_tx, tel_rx) = triple_buffer(TelemetryFrame::default());
    let (force_tx, force_rx) = triple_buffer(CellForceTable::new());
    let (trace_tx, trace_rx) = triple_buffer(TraceCapture::default());
    let trace_rearm = Arc::new(AtomicBool::new(false));

    let machine_cfg = load_machine_config();
    let effective_bus = if args.fieldbus == "auto" {
        machine_cfg.plc.fieldbus.to_ascii_lowercase()
    } else {
        args.fieldbus.clone()
    };

    let (mut fieldbus, sim_controls_opt, bus_banner) = match effective_bus.as_str() {
        "sim" | "simulation" => {
            let sc = SimControls::new();
            let fb = RuntimeFieldbus::Sim(SimulatedFieldbus::new(dt_secs, sc.clone()));
            (fb, Some(sc), "SimulatedFieldbus (Digital Twin)".to_string())
        }
        "ethercat" => {
            let ecat_cfg = build_ethercat_config(
                &machine_cfg,
                args.interface.as_deref(),
                args.cpu_core.map(|c| c.saturating_add(1)),
                args.max_bus_errors,
            );
            let banner = format!(
                "EtherCatFieldbus (nic={}, dc_sync0={}, io_slaves={}, analog_slaves={}, encoders={}, drives={}, max_wkc_err={})",
                ecat_cfg.interface,
                ecat_cfg.uses_dc_sync0(),
                ecat_cfg.io_slaves.len(),
                ecat_cfg.analog_slaves.len(),
                ecat_cfg.encoder_slaves.len(),
                ecat_cfg.drives.len(),
                ecat_cfg.max_wkc_errors
            );
            let fb = RuntimeFieldbus::EtherCat(Box::new(EtherCatAdapter::new(ecat_cfg)));
            (fb, None, banner)
        }
        "modbus" | "modbus_tcp" => {
            let mb_cfg = match build_modbus_config(
                &machine_cfg,
                args.modbus_addr.as_deref(),
                args.max_bus_errors,
            ) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("error: {e}");
                    std::process::exit(2);
                }
            };
            let banner = format!(
                "ModbusTcpFieldbus (remote={}, unit_id={}, poll={} ms, max_err={})",
                mb_cfg.remote_addr,
                mb_cfg.unit_id,
                mb_cfg.poll_interval.as_millis(),
                mb_cfg.max_comm_errors
            );
            let fb = RuntimeFieldbus::ModbusTcp(Box::new(ModbusTcpFieldbus::new(mb_cfg)));
            (fb, None, banner)
        }
        other => {
            eprintln!("error: unsupported --fieldbus '{other}' (expected sim, ethercat, modbus, or auto)");
            std::process::exit(2);
        }
    };

    let (initial_program_toml, initial_program) = match read_project_file("program.toml") {
        Ok(src) => match parse_program_toml(&src, 1) {
            Ok(compiled) => (src, compiled),
            Err(err) => {
                eprintln!("warning: invalid project/program.toml ({err}); using built-in default");
                (DEFAULT_PROGRAM_TOML.to_string(), CompiledProgram::default())
            }
        },
        Err(_) => (DEFAULT_PROGRAM_TOML.to_string(), CompiledProgram::default()),
    };
    let (prog_tx, prog_rx) = triple_buffer(initial_program);

    let mut program =
        PackagingCellProgram::with_hot_reload(cmd_rx, retain, initial_program, Some(prog_rx));

    let plane = Arc::new(SupervisoryPlane::with_hot_reload(
        args.period_us,
        tel_rx,
        cmd_tx,
        force_tx,
        trace_rx,
        Arc::clone(&trace_rearm),
        sim_controls_opt,
        initial_program,
        initial_program_toml,
        Some(prog_tx),
    ));

    let stop_flag = Arc::new(AtomicBool::new(false));
    let rt_stop = Arc::clone(&stop_flag);

    let engine_cfg = EngineConfig {
        period,
        watchdog_timeout: (period * 20).max(Duration::from_millis(20)),
        hw_watchdog_device: args.hw_watchdog.clone(),
        max_cycles,
        telemetry_divider: (Duration::from_millis(50).as_nanos() / period.as_nanos().max(1)).max(1)
            as u64,
        rt: RtConfig {
            cpu_core: args.cpu_core,
            fifo_priority: args.priority,
            lock_memory: args.lock_memory,
            prefault_stack_bytes: 128 * 1024,
        },
        overrun_policy: OverrunPolicy::SkipMissedCycles,
        max_consecutive_bus_errors: args.max_bus_errors,
        max_consecutive_overruns: args.max_overruns,
    };

    log_info!(
        args.mcp_stdio,
        "Launching rust-plc RT scan thread (bus={bus_banner}, period={} us, cpu={:?}, SCHED_FIFO={:?}, mlock={}, wdt={:?}, max_bus_err={}, max_ovr={:?})",
        args.period_us,
        args.cpu_core,
        args.priority,
        args.lock_memory,
        args.hw_watchdog,
        args.max_bus_errors,
        args.max_overruns
    );

    let commissioning = CommissioningChannels {
        force_reader: force_rx,
        trace_writer: trace_tx,
        trace_rearm_flag: trace_rearm,
    };

    let rt_handle = thread::Builder::new()
        .name("plc-rt-scan".into())
        .stack_size(4 * 1024 * 1024)
        .spawn(move || {
            let engine = CyclicEngine::new(engine_cfg);
            let report = engine.run_with_commissioning(
                &mut fieldbus,
                &mut program,
                rt_stop,
                tel_tx,
                Some(commissioning),
                |cycle, io, prog, jit, forces| prog.build_telemetry(cycle, io, jit, forces),
                |cycle, io, prog, jit_ns, exec_ns| {
                    prog.extract_trace_sample(cycle, io, jit_ns, exec_ns)
                },
            );
            (report, program.retain_snapshot(unix_now_s()))
        })
        .expect("failed to spawn RT scan thread");

    let http_handle = if let Some(ref addr) = args.http_addr {
        match spawn_http_server(addr, Arc::clone(&plane), Arc::clone(&stop_flag)) {
            Ok(h) => {
                log_info!(
                    args.mcp_stdio,
                    "Web HMI, 1 kHz Scope, Force API, Prometheus /metrics, and /mcp listening on http://{addr}"
                );
                Some(h)
            }
            Err(e) => {
                eprintln!("error: failed to bind HTTP server on {addr}: {e}");
                stop_flag.store(true, Ordering::Release);
                None
            }
        }
    } else {
        None
    };

    #[cfg(feature = "opcua")]
    let opcua_handle = if let Some(port) = args.opcua_port {
        match spawn_opcua_server(port, Arc::clone(&plane), Arc::clone(&stop_flag)) {
            Ok(h) => {
                log_info!(
                    args.mcp_stdio,
                    "OPC UA Server listening on {} (25 live symbolic PLC tags)",
                    h.endpoint_url
                );
                Some(h)
            }
            Err(e) => {
                eprintln!("error: failed to start OPC UA server on port {port}: {e}");
                stop_flag.store(true, Ordering::Release);
                None
            }
        }
    } else {
        None
    };

    if args.mcp_stdio {
        run_stdio_loop(Arc::clone(&plane), Arc::clone(&stop_flag));
    } else {
        run_cli_supervisor(&args, &plane, &stop_flag, &rt_handle);
    }

    stop_flag.store(true, Ordering::Release);
    if let Some(h) = http_handle {
        let _ = h.join();
    }
    #[cfg(feature = "opcua")]
    if let Some(h) = opcua_handle {
        h.join();
    }

    match rt_handle.join() {
        Ok((report, final_retain)) => {
            if !report.rt_report.warnings.is_empty() {
                log_info!(args.mcp_stdio, "\nRT setup notes:");
                for w in &report.rt_report.warnings {
                    log_info!(args.mcp_stdio, "  - {w}");
                }
            }
            if let Some(err) = report.exit_error {
                eprintln!("\nRT engine exited with error: {err:?}");
            }
            if let Err(e) = save_atomic(&args.retain_path, &final_retain) {
                eprintln!("warning: failed to save final retentive state: {e}");
            } else {
                log_info!(
                    args.mcp_stdio,
                    "\nSaved retentive state to {} (parts={}, cycles={})",
                    args.retain_path.display(),
                    final_retain.total_parts_produced,
                    final_retain.total_runtime_cycles
                );
            }
            if !args.mcp_stdio {
                print_jitter_histogram(&report.jitter);
            }
        }
        Err(_) => {
            eprintln!("RT scan thread panicked!");
            std::process::exit(1);
        }
    }
}

fn run_cli_supervisor<T>(
    args: &CliArgs,
    plane: &Arc<SupervisoryPlane>,
    stop_flag: &Arc<AtomicBool>,
    rt_handle: &thread::JoinHandle<T>,
) {
    let (line_tx, line_rx) = mpsc::channel::<String>();
    if !args.headless && args.duration_s.is_none() {
        println!(
            "Commands: start | stop | reset | estop | clear | fault | temp <C> | unforce | rearm | diag | status | jitter | quit"
        );
        let _ = thread::Builder::new()
            .name("plc-cli".into())
            .spawn(move || {
                let stdin = io::stdin();
                let mut reader = stdin.lock();
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if line_tx.send(line.trim().to_string()).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
    }

    let mut last_status = Instant::now();
    let mut last_retain_save = Instant::now();
    let mut prev_power_good = true;

    while !rt_handle.is_finished() && !stop_flag.load(Ordering::Acquire) {
        if GLOBAL_STOP.load(Ordering::Acquire) {
            stop_flag.store(true, Ordering::Release);
            break;
        }

        while let Ok(cmd) = line_rx.try_recv() {
            let parts: Vec<&str> = cmd.split_whitespace().collect();
            match parts.first().copied().unwrap_or("") {
                "start" | "stop" | "reset" | "estop" | "clear" | "fault" => {
                    let action = parts[0];
                    match plane.execute_command(action, None) {
                        Ok(msg) => println!("> {msg}"),
                        Err(err) => println!("> {err}"),
                    }
                }
                "unforce" => {
                    println!("> {}", plane.clear_all_forces());
                }
                "rearm" => {
                    plane.rearm_trace();
                    println!("> re-armed 1 kHz scope trigger");
                }
                "temp" => {
                    if let Some(val) = parts.get(1).and_then(|s| s.parse::<f64>().ok()) {
                        match plane.execute_command("set_heater_setpoint", Some(val)) {
                            Ok(msg) => println!("> {msg}"),
                            Err(err) => println!("> {err}"),
                        }
                    } else {
                        println!("> usage: temp <degrees_c>");
                    }
                }
                "diag" => {
                    println!("{}", plane.diagnostics_json());
                }
                "status" => {
                    print_status(&plane.latest_telemetry());
                }
                "jitter" => {
                    print_jitter_histogram(&plane.latest_telemetry().jitter);
                }
                "quit" | "exit" | "q" => {
                    stop_flag.store(true, Ordering::Release);
                    break;
                }
                "" => {}
                other => {
                    println!("> unknown command: {other}");
                }
            }
            let _ = io::stdout().flush();
        }

        let frame = plane.latest_telemetry();

        // Immediate emergency retentive flush on 24 V UPS power-good falling edge (%IX0.7).
        if prev_power_good && !frame.power_good {
            let snap = RetainData {
                total_parts_produced: frame.total_parts,
                total_runtime_cycles: frame.total_runtime_cycles,
                heater_setpoint_c: frame.heater_sp_c,
                last_saved_unix_s: unix_now_s(),
            };
            let _ = save_atomic(&args.retain_path, &snap);
        }
        prev_power_good = frame.power_good;

        if last_status.elapsed() >= Duration::from_secs(1) {
            print_status(&frame);
            last_status = Instant::now();
        }

        if last_retain_save.elapsed() >= Duration::from_secs(5) {
            let snap = RetainData {
                total_parts_produced: frame.total_parts,
                total_runtime_cycles: frame.total_runtime_cycles,
                heater_setpoint_c: frame.heater_sp_c,
                last_saved_unix_s: unix_now_s(),
            };
            if let Err(e) = save_atomic(&args.retain_path, &snap) {
                eprintln!("warning: failed to persist retentive state: {e}");
            }
            last_retain_save = Instant::now();
        }

        thread::sleep(Duration::from_millis(25));
    }
}
