//! `plcctl`: check, build, test, deploy and serve a PLC project, and talk to a running PLC.

#![forbid(unsafe_code)]

mod args;
mod client;
mod diagnostic;
mod disk;
mod explain;
mod fmt;
mod hw;
mod output;
mod project;
mod remote;
mod serve;
mod tags;
mod testing;
mod watch;

use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::Parser;

use args::{Cli, Command};
use output::Outcome;

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => return usage(&e),
    };
    let outcome = match cli.command {
        Command::Check { dir } => project::check_command(&dir),
        Command::Build { dir } => project::build_command(&dir),
        Command::Test { dir, junit } => testing::test_command(&dir, junit.as_deref()),
        Command::Explain { code } => explain::explain_command(&code),
        Command::Fmt { dir, check } => fmt::fmt_command(&dir, check),
        Command::Hw { command } => hw::run(command),
        Command::Deploy {
            dir,
            options,
            plan: true,
            plc,
        } => testing::plan_command(&dir, options.other_machine, &plc.url),
        Command::Deploy {
            dir, options, plc, ..
        } => testing::deploy_command(&dir, &options, &plc.url),
        Command::Serve { dir, port, plc } => return serve::run(&dir, port, &plc.url, cli.json),
        Command::Remote(command) => remote::run(command),
    };
    outcome.emit(cli.json)
}

/// Wrong arguments, `--help` and `--version`. With `--json` stdout still gets one document.
fn usage(error: &clap::Error) -> ExitCode {
    let help = matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    );
    let json = std::env::args_os()
        .skip(1)
        .take_while(|a| a != "--")
        .any(|a| a == "--json");
    let text = error.render().to_string();
    let outcome = match (help, json) {
        (true, _) => Outcome::ok().field("help", &text).text(&text),
        (false, true) => Outcome::usage(text.trim_end()),
        // clap's own text is complete; don't prefix it again.
        (false, false) => Outcome::usage_printed(text),
    };
    outcome.emit(json)
}
