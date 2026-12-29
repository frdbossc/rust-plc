//! Terminal status propagation into ST programs and `/api/tags` quality reporting.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::{Plc, Project};
use plc_core::{ChannelStatus, Fieldbus, PlcError};
use plc_runtime::{Image, Runtime};
use plc_sim::{SimInputs, SimulatedFieldbus};
use serde_json::Value as Json;

const PROGRAM_SCOPED_SOURCE: &str = "
PROGRAM Main
VAR
    IO_AI_ERROR : ARRAY[0..7] OF BOOL;
    IO_AI_OVERRANGE : ARRAY[0..7] OF BOOL;
    IO_AI_UNDERRANGE : ARRAY[0..7] OF BOOL;
    IO_ENC_ERROR : ARRAY[0..3] OF BOOL;
    AiWireBreakOut AT %QX0.0 : BOOL;
    AiOverrangeOut AT %QX0.1 : BOOL;
    AiUnderrangeOut AT %QX0.2 : BOOL;
    EncErrorOut AT %QX0.3 : BOOL;
    HealthyVar : INT := 42;
END_VAR
    AiWireBreakOut := IO_AI_ERROR[0];
    AiOverrangeOut := IO_AI_OVERRANGE[1];
    AiUnderrangeOut := IO_AI_UNDERRANGE[2];
    EncErrorOut := IO_ENC_ERROR[0];
END_PROGRAM
";

const GLOBAL_SCOPED_SOURCE: &str = "
VAR_GLOBAL
    IO_AI_ERROR : ARRAY[0..7] OF BOOL;
    IO_AI_OVERRANGE : ARRAY[0..7] OF BOOL;
    IO_AI_UNDERRANGE : ARRAY[0..7] OF BOOL;
    IO_ENC_ERROR : ARRAY[0..3] OF BOOL;
END_VAR
PROGRAM Main
VAR_EXTERNAL
    IO_AI_ERROR : ARRAY[0..7] OF BOOL;
    IO_AI_OVERRANGE : ARRAY[0..7] OF BOOL;
    IO_AI_UNDERRANGE : ARRAY[0..7] OF BOOL;
    IO_ENC_ERROR : ARRAY[0..3] OF BOOL;
END_VAR
VAR
    AiWireBreakOut AT %QX0.0 : BOOL;
    AiOverrangeOut AT %QX0.1 : BOOL;
    EncErrorOut AT %QX0.3 : BOOL;
END_VAR
    AiWireBreakOut := IO_AI_ERROR[0];
    AiOverrangeOut := IO_AI_OVERRANGE[1];
    EncErrorOut := IO_ENC_ERROR[0];
END_PROGRAM
";

const STATUS_TAGS: &str = r#"
[[tags]]
name = "Sensor.WireBreak"
address = "%IW64"
type = "INT"

[[tags]]
name = "Sensor.Overrange"
address = "%IW66"
type = "INT"

[[tags]]
name = "Sensor.Underrange"
address = "%IW68"
type = "INT"

[[tags]]
name = "Sensor.Healthy"
address = "%IW70"
type = "INT"

[[tags]]
name = "Encoder.Primary"
address = "%ID80"
type = "DINT"

[[tags]]
name = "Encoder.Backup"
address = "%ID84"
type = "DINT"

[[tags]]
name = "Output.Alarm"
address = "%QX0.0"
type = "BOOL"

[[tags]]
name = "Main.HealthyVar"
type = "INT"

[[tags]]
name = "Missing.Var"
type = "INT"
"#;

fn start_with_sim(project: &Project) -> (Plc, SimInputs) {
    let bus = SimulatedFieldbus::new(Duration::from_millis(5));
    let sim = bus.inputs();
    let runtime = Runtime::start_with(project.options(), |_| Box::new(bus)).unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    (plc, sim)
}

fn tag_quality<'a>(tags: &'a Json, name: &str) -> &'a str {
    tags.as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("tag {name} not found in {tags}"))["quality"]
        .as_str()
        .unwrap()
}

#[test]
fn terminal_status_drives_program_and_tag_quality() {
    let project = Project::new(PROGRAM_SCOPED_SOURCE);
    project.write("tags.toml", STATUS_TAGS.as_bytes());
    let (plc, sim) = start_with_sim(&project);

    // Initially all channels are healthy and all outputs are off.
    let io = plc.get("/api/io");
    assert_eq!(io["dq"][0], 0);
    let tags = plc.get("/api/tags");
    assert_eq!(tag_quality(&tags, "Sensor.WireBreak"), "good");
    assert_eq!(tag_quality(&tags, "Sensor.Overrange"), "good");
    assert_eq!(tag_quality(&tags, "Sensor.Underrange"), "good");
    assert_eq!(tag_quality(&tags, "Sensor.Healthy"), "good");
    assert_eq!(tag_quality(&tags, "Encoder.Primary"), "good");
    assert_eq!(tag_quality(&tags, "Encoder.Backup"), "good");
    assert_eq!(tag_quality(&tags, "Output.Alarm"), "good");
    assert_eq!(tag_quality(&tags, "Main.HealthyVar"), "good");
    assert_eq!(tag_quality(&tags, "Missing.Var"), "bad");

    // Inject wire break on AI[0], over-range on AI[1], under-range on AI[2], and encoder error on ENC[0].
    sim.update(|inputs| {
        inputs.ai_status[0] = ChannelStatus {
            raw: 0x0040,
            underrange: false,
            overrange: false,
            error: true,
        };
        inputs.ai_status[1] = ChannelStatus {
            raw: 0x0002,
            underrange: false,
            overrange: true,
            error: false,
        };
        inputs.ai_status[2] = ChannelStatus {
            raw: 0x0001,
            underrange: true,
            overrange: false,
            error: false,
        };
        inputs.encoder_errors[0] = true;
    });

    // All four diagnostic outputs (%QX0.0..%QX0.3 = 0b1111 = 15) must turn on.
    plc.wait_for("/api/io", |io| io["dq"][0] == 0b0000_1111);
    assert_eq!(plc.variable("Main.IO_AI_ERROR[0]"), true);
    assert_eq!(plc.variable("Main.IO_AI_OVERRANGE[1]"), true);
    assert_eq!(plc.variable("Main.IO_AI_UNDERRANGE[2]"), true);
    assert_eq!(plc.variable("Main.IO_ENC_ERROR[0]"), true);
    assert_eq!(plc.variable("Main.IO_AI_ERROR[3]"), false);

    // /api/tags reports bad / uncertain / good per channel status.
    let tags = plc.get("/api/tags");
    assert_eq!(tag_quality(&tags, "Sensor.WireBreak"), "bad");
    assert_eq!(tag_quality(&tags, "Sensor.Overrange"), "uncertain");
    assert_eq!(tag_quality(&tags, "Sensor.Underrange"), "uncertain");
    assert_eq!(tag_quality(&tags, "Sensor.Healthy"), "good");
    assert_eq!(tag_quality(&tags, "Encoder.Primary"), "bad");
    assert_eq!(tag_quality(&tags, "Encoder.Backup"), "good");
    assert_eq!(tag_quality(&tags, "Output.Alarm"), "good");
    assert_eq!(tag_quality(&tags, "Main.HealthyVar"), "good");
    assert_eq!(tag_quality(&tags, "Missing.Var"), "bad");

    // Clearing the faults restores healthy status and turns outputs back off.
    sim.update(|inputs| {
        inputs.ai_status = [ChannelStatus::default(); 8];
        inputs.encoder_errors = [false; 4];
    });
    plc.wait_for("/api/io", |io| io["dq"][0] == 0);
    let tags = plc.get("/api/tags");
    assert_eq!(tag_quality(&tags, "Sensor.WireBreak"), "good");
    assert_eq!(tag_quality(&tags, "Sensor.Overrange"), "good");
    assert_eq!(tag_quality(&tags, "Sensor.Underrange"), "good");
    assert_eq!(tag_quality(&tags, "Encoder.Primary"), "good");

    assert!(plc.runtime.shutdown());
}

#[test]
fn global_status_arrays_are_bound_as_well() {
    let project = Project::new(GLOBAL_SCOPED_SOURCE);
    let (plc, sim) = start_with_sim(&project);

    sim.set_ai_status(
        0,
        ChannelStatus {
            raw: 0x0040,
            underrange: false,
            overrange: false,
            error: true,
        },
    );
    sim.set_ai_status(
        1,
        ChannelStatus {
            raw: 0x0002,
            underrange: false,
            overrange: true,
            error: false,
        },
    );
    sim.set_encoder_error(0, true);

    plc.wait_for("/api/io", |io| io["dq"][0] == 0b0000_1011);
    assert_eq!(plc.variable("IO_AI_ERROR[0]"), true);
    assert_eq!(plc.variable("IO_AI_OVERRANGE[1]"), true);
    assert_eq!(plc.variable("IO_ENC_ERROR[0]"), true);

    assert!(plc.runtime.shutdown());
}

#[test]
fn non_bool_status_arrays_are_not_bound() {
    let source = "
PROGRAM Main
VAR
    IO_AI_ERROR : ARRAY[0..7] OF INT;
END_VAR
END_PROGRAM
";
    let project = Project::new(source);
    let (plc, sim) = start_with_sim(&project);

    sim.set_ai_status(
        0,
        ChannelStatus {
            raw: 0x0040,
            underrange: false,
            overrange: false,
            error: true,
        },
    );
    // Wait a couple of scans by observing cycle advance.
    let before = plc.get("/api/status")["cycle"].as_u64().unwrap();
    plc.wait_for("/api/status", |s| {
        s["cycle"].as_u64().unwrap() >= before + 3
    });
    assert_eq!(plc.variable("Main.IO_AI_ERROR[0]"), 0);

    assert!(plc.runtime.shutdown());
}

struct FailingBus {
    inner: plc_runtime::bus::Bus,
    fail: Arc<AtomicBool>,
}

impl Fieldbus<8, 8, 8, 8, 2> for FailingBus {
    fn init(&mut self) -> Result<(), PlcError> {
        self.inner.init()
    }

    fn read_inputs(&mut self, image: &mut Image) -> Result<(), PlcError> {
        if self.fail.load(Ordering::Acquire) {
            return Err(PlcError::CommunicationLost);
        }
        self.inner.read_inputs(image)
    }

    fn write_outputs(&mut self, image: &Image) -> Result<(), PlcError> {
        self.inner.write_outputs(image)
    }

    fn safe_stop(&mut self) {
        self.inner.safe_stop();
    }

    fn is_operational(&self) -> bool {
        self.inner.is_operational()
    }

    fn name(&self) -> &str {
        self.inner.name()
    }
}

#[test]
fn fieldbus_fault_marks_io_tags_bad() {
    let project = Project::new(PROGRAM_SCOPED_SOURCE);
    project.write("tags.toml", STATUS_TAGS.as_bytes());
    let fail = Arc::new(AtomicBool::new(false));
    let fail_bus = Arc::clone(&fail);
    let mut options = project.options();
    options.bus.max_bus_errors = 1;
    let runtime = Runtime::start_with(options, |inner| {
        Box::new(FailingBus {
            inner,
            fail: fail_bus,
        })
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");

    let tags = plc.get("/api/tags");
    assert_eq!(tag_quality(&tags, "Sensor.Healthy"), "good");
    assert_eq!(tag_quality(&tags, "Output.Alarm"), "good");
    assert_eq!(tag_quality(&tags, "Main.HealthyVar"), "good");

    fail.store(true, Ordering::Release);
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");

    let tags = plc.get("/api/tags");
    assert_eq!(tag_quality(&tags, "Sensor.Healthy"), "bad");
    assert_eq!(tag_quality(&tags, "Encoder.Backup"), "bad");
    assert_eq!(tag_quality(&tags, "Output.Alarm"), "bad");
    assert_eq!(tag_quality(&tags, "Main.HealthyVar"), "good");
    assert_eq!(tag_quality(&tags, "Missing.Var"), "bad");

    let _ = plc.runtime.shutdown();
}
