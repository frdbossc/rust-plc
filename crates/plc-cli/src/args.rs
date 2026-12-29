//! The command line.

use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand};
use plc_project::Address;
use serde::Deserialize;

const DEFAULT_URL: &str = "http://127.0.0.1:8080";

#[derive(Parser)]
#[command(
    name = "plcctl",
    version,
    about = "Build, test and operate a PLC project"
)]
pub struct Cli {
    /// Print one JSON document on stdout
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Load the project and compile it
    Check { dir: PathBuf },
    /// Check, then write build/program.plcb
    Build { dir: PathBuf },
    /// Run the .toml files under tests/ in simulated time
    Test {
        dir: PathBuf,
        /// Write test results as JUnit XML to this file
        #[arg(long)]
        junit: Option<PathBuf>,
    },
    /// Explain an error, warning or fault code, such as E0401
    Explain { code: String },
    /// Format the .st files under src/ into the canonical layout
    Fmt {
        dir: PathBuf,
        /// Check whether files are formatted without writing them
        #[arg(long)]
        check: bool,
    },
    /// Hardware discovery and diagnostics
    Hw {
        #[command(subcommand)]
        command: HwCommand,
    },
    /// Build, test, then send the program to the PLC
    Deploy {
        dir: PathBuf,
        #[command(flatten)]
        options: DeployOptions,
        /// Only show what would happen to the variables. Runs no tests, writes and sends nothing
        #[arg(long, conflicts_with_all = ["skip_tests", "crc"])]
        plan: bool,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Open the project for the Workbench, in the browser on this PC, and for agents
    Serve {
        dir: PathBuf,
        /// Port on 127.0.0.1; 0 takes a free one
        #[arg(long, default_value_t = 8090)]
        port: u16,
        #[command(flatten)]
        plc: PlcArgs,
    },
    #[command(flatten)]
    Remote(Remote),
}

/// Also the body of a deploy with `plcctl serve`.
#[derive(Args, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DeployOptions {
    /// Send the program without running the tests
    #[arg(long)]
    pub skip_tests: bool,
    /// Send it although the PLC has another name or scan period than the project
    #[arg(long)]
    pub other_machine: bool,
    /// Send nothing when the files make another program than this one, which --plan has shown
    #[arg(long)]
    pub crc: Option<u32>,
}

#[derive(Subcommand)]
pub enum HwCommand {
    /// Scan a connected EtherCAT bus and write hardware.toml with start addresses filled in
    Scan {
        /// Linux network interface for EtherCAT (e.g. eth0, enp2s0)
        #[arg(long)]
        interface: String,
        /// Write the generated TOML to this file instead of stdout
        #[arg(long, short)]
        output: Option<PathBuf>,
    },
}

#[derive(Args)]
pub struct PlcArgs {
    /// Address of the PLC
    #[arg(long, default_value = DEFAULT_URL)]
    pub url: String,
}

/// The commands that talk to a PLC.
#[derive(Subcommand)]
pub enum Remote {
    /// State, fault and timing of the PLC
    Status(PlcArgs),
    /// Variables of the running program
    Vars {
        /// Only this one and what is inside it, such as Main.Pump
        prefix: Option<String>,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Set a variable
    Set {
        /// The full path, such as Main.Pump.Speed
        name: String,
        /// true, false, 1 or 0 for BOOL; a number; T#1m30s for TIME; text for STRING; the name
        /// of the value for an enumeration
        #[arg(allow_negative_numbers = true)]
        value: String,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// The alarms that are active or that nobody has acknowledged yet
    Alarms {
        /// Every alarm of the program
        #[arg(long, conflicts_with = "history")]
        all: bool,
        /// The last changes: came, gone, acknowledged or removed
        #[arg(long)]
        history: bool,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Acknowledge an alarm, or all of them
    #[command(group(ArgGroup::new("alarm").required(true).args(["name", "all"])))]
    Ack {
        /// The full path, such as Main.Pump.Overload
        name: Option<String>,
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Process image
    Io(PlcArgs),
    /// Go to RUN
    Start(PlcArgs),
    /// Go to STOP
    Stop(PlcArgs),
    /// Leave FAULT, and start the fieldbus again when it is stopped
    Reset(PlcArgs),
    /// Force an input or output
    Force {
        /// Such as IX0.0, QW64 or ID80
        address: Address,
        /// true, false, 1 or 0 for a bit; a whole number otherwise
        #[arg(allow_negative_numbers = true)]
        value: String,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Remove a force, or all of them
    #[command(group(ArgGroup::new("what").required(true).args(["address", "all"])))]
    Unforce {
        address: Option<Address>,
        #[arg(long)]
        all: bool,
        #[command(flatten)]
        plc: PlcArgs,
    },
    /// Event log
    Events(PlcArgs),
    /// Recorded scans
    Trace {
        /// Print the trace as CSV
        #[arg(long, conflicts_with = "rearm")]
        csv: bool,
        /// Start recording again after a fault froze the trace
        #[arg(long)]
        rearm: bool,
        #[command(flatten)]
        plc: PlcArgs,
    },
}
