#![forbid(unsafe_code)]
//! The PLC process: reads the command line, runs until it is told to stop.

use std::future::Future;
use std::io;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use plc_runtime::args::Args;
use plc_runtime::mcp;
use plc_runtime::Runtime;

const CHECK_INTERVAL: Duration = Duration::from_millis(20);

fn main() -> ExitCode {
    let args = Args::parse();
    let fail = |e: String| {
        eprintln!("error: {e}");
        ExitCode::from(2)
    };
    // Before the PLC starts, so there is no moment in which a signal just kills it.
    let (waiter, signal) = match watch_signals() {
        Ok(ready) => ready,
        Err(e) => return fail(format!("cannot wait for signals: {e}")),
    };
    let runtime = match Runtime::start(args.options()) {
        Ok(runtime) => runtime,
        Err(e) => return fail(e),
    };

    let stdin_closed = Arc::new(AtomicBool::new(false));
    if args.mcp_stdio {
        let service = Arc::clone(runtime.service());
        let closed = Arc::clone(&stdin_closed);
        // Not joined: a read from stdin can't be interrupted.
        thread::spawn(move || {
            if let Err(e) = mcp::serve(&service, io::stdin().lock(), io::stdout()) {
                eprintln!("MCP: {e}");
            }
            closed.store(true, Ordering::Release);
        });
    }

    let end = args
        .duration_s
        .map(|s| Instant::now() + Duration::from_secs(s));
    let done = || {
        let run_is_over = end.is_some_and(|end| Instant::now() >= end);
        // A test run has no use for a PLC that waits in FAULT.
        let failed_test_run = end.is_some() && runtime.service().has_ended();
        run_is_over || failed_test_run || stdin_closed.load(Ordering::Acquire)
    };
    waiter.block_on(async {
        tokio::select! {
            () = signal => {}
            () = async {
                while !done() {
                    tokio::time::sleep(CHECK_INTERVAL).await;
                }
            } => {}
        }
    });

    if runtime.shutdown() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Catches SIGINT and SIGTERM from now on. The future ends when one has come.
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
        async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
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
