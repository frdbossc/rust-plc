#![forbid(unsafe_code)]
//! The PLC process: reads the command line, runs until it is told to stop.

use std::backtrace::{Backtrace, BacktraceStatus};
use std::future::Future;
use std::io;
use std::panic;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use plc_runtime::args::Args;
use plc_runtime::state::State;
use plc_runtime::{log, mcp, systemd, Runtime};

const CHECK_INTERVAL: Duration = Duration::from_millis(20);
/// For the last lines on stderr. A stderr that nobody reads takes all of it.
const LOG_LIMIT: Duration = Duration::from_millis(500);

fn main() -> ExitCode {
    let args = Args::parse();
    log::start();
    // The usual hook writes to stderr itself. When nobody reads that, a panic in the scan would
    // wait there with the outputs on.
    panic::set_hook(Box::new(|info| {
        let mut text = format!("PANIC {info}");
        let trace = Backtrace::capture(); // only with RUST_BACKTRACE
        if trace.status() == BacktraceStatus::Captured {
            text += &format!("\n{trace}");
        }
        log::line(text);
    }));
    let code = run(&args).unwrap_or_else(|e| {
        log::line(format!("error: {e}"));
        ExitCode::from(2)
    });
    log::flush(LOG_LIMIT);
    code
}

/// The error is for the user, and nothing was started then.
fn run(args: &Args) -> Result<ExitCode, String> {
    // Before the PLC starts, so there is no moment in which a signal just kills it.
    let (waiter, signal) = watch_signals().map_err(|e| format!("cannot wait for signals: {e}"))?;
    let runtime = Runtime::start(args.options())?;
    let service = Arc::clone(runtime.service());
    systemd::ready();
    let sd_watchdog = systemd::watchdog_interval();

    let stdin_closed = Arc::new(AtomicBool::new(false));
    if args.mcp_stdio {
        let service = Arc::clone(&service);
        let closed = Arc::clone(&stdin_closed);
        // Not joined: a read from stdin can't be interrupted.
        thread::spawn(move || {
            if let Err(e) = mcp::serve(&service, io::stdin().lock(), io::stdout()) {
                log::line(format!("MCP: {e}"));
            }
            closed.store(true, Ordering::Release);
        });
    }

    let end = args
        .duration_s
        .map(|s| Instant::now() + Duration::from_secs(s));
    let done = || {
        let run_is_over = end.is_some_and(|end| Instant::now() >= end);
        // A test run has no use for a PLC that waits for somebody.
        let failed_test_run = end.is_some() && service.waits_for_a_person();
        run_is_over || failed_test_run || stdin_closed.load(Ordering::Acquire)
    };
    waiter.block_on(async {
        let mut last_ping = Instant::now();
        tokio::select! {
            () = signal => {}
            () = async {
                while !done() {
                    if let Some(interval) = sd_watchdog {
                        if last_ping.elapsed() >= interval {
                            systemd::watchdog();
                            last_ping = Instant::now();
                        }
                    }
                    tokio::time::sleep(CHECK_INTERVAL).await;
                }
            } => {}
        }
    });

    systemd::stopping();
    let was_normal = runtime.shutdown();
    let test_run_failed = end.is_some() && service.frame().state == State::Fault;
    Ok(if was_normal && !test_run_failed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Catches the signals that ask a process to stop, from now on. The future ends when one has
/// come. A closed terminal sends SIGHUP, Ctrl+\ sends SIGQUIT.
fn watch_signals() -> io::Result<(tokio::runtime::Runtime, impl Future<Output = ()>)> {
    let waiter = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let guard = waiter.enter();
    #[cfg(unix)]
    let signal = {
        use tokio::signal::unix::{signal, SignalKind};
        let mut interrupt = signal(SignalKind::interrupt())?;
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        let mut quit = signal(SignalKind::quit())?;
        async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
                _ = hangup.recv() => {}
                _ = quit.recv() => {}
            }
        }
    };
    #[cfg(not(unix))]
    let signal = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    drop(guard);
    Ok((waiter, signal))
}
