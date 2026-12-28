//! With `plc-runtime` on the simulator. That program is for Linux only.

use std::io::Write;
use std::net::TcpStream;
use std::thread;
use std::time::{Duration, Instant};

use clap::Parser;
use plc_runtime::args::Args;
use plc_runtime::Runtime;
use serde_json::json;

use crate::common::{plcctl, Folder, SOURCE};
use crate::plc::online;
use crate::{Reply, Service, DEADLINE};

/// `plc-runtime` with the built program of a project.
struct Plc {
    runtime: Option<Runtime>,
    url: String,
}

impl Plc {
    fn start(folder: &Folder) -> Plc {
        let line = "plc-runtime --fieldbus sim --no-rt --http 127.0.0.1:0 --project";
        let args = line.split(' ').chain([folder.arg()]);
        let runtime = Runtime::start(Args::parse_from(args).options()).unwrap();
        let url = format!("http://{}", runtime.http_address().unwrap());
        Plc {
            runtime: Some(runtime),
            url,
        }
    }

    /// Asks the PLC itself.
    fn get(&self, path: &str) -> Reply {
        let address = self.url.strip_prefix("http://").unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        Reply::read(stream)
    }

    fn stop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown();
        }
    }
}

impl Drop for Plc {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wait_for_run(service: &Service) {
    let start = Instant::now();
    while service.get("/api/status").json()["state"] != "RUN" {
        assert!(start.elapsed() < DEADLINE);
        thread::sleep(Duration::from_millis(10));
    }
}

// S-1.3, S-1.4, S-3.1, S-4.1, S-4.2
#[test]
fn a_change_goes_to_a_running_plc() {
    let folder = Folder::tested();
    assert_eq!(plcctl(&["build", folder.arg()]).code, 0);
    let mut plc = Plc::start(&folder);
    let service = Service::start(folder.path(), &plc.url);
    wait_for_run(&service);
    // A page can tell the two apart.
    assert_eq!(plc.get("/api/project").status, 404);
    assert_eq!(service.get("/api/project").status, 200);

    let hash = service.hash("src/main.st");
    let changed = SOURCE.replace("    Count : INT;", "    Count : INT;\n    New : DINT;");
    assert_eq!(online(&service)["state"], "same");
    let reply = service.put("src/main.st", &changed, Some(&hash));
    assert_eq!(reply.status, 200);
    assert_eq!(online(&service)["state"], "different");

    let send = |command: &str, body: &str| {
        let reply = service.send("POST", &format!("/api/project/{command}"), body);
        assert_eq!(reply.status, 200, "{}", reply.body);
        reply.json()
    };
    let run = |options: &[&str]| {
        let mut args = vec!["deploy", folder.arg(), "--json", "--url", &plc.url];
        args.extend(options);
        plcctl(&args).json()
    };
    let plan = send("plan", "");
    assert_eq!(plan["change"]["new"], json!(["Main.New"]));
    assert_eq!(plan, run(&["--plan"]));

    let deploy = send("deploy", "");
    assert_eq!(deploy["ok"], true, "{deploy}");
    assert_eq!(deploy["change"]["new"], json!(["Main.New"]));
    let after = online(&service);
    assert_eq!(
        (&after["state"], &after["crc"]),
        (&json!("same"), &deploy["crc"])
    );
    let variable = service.get("/api/variables/Main.New");
    assert_eq!(variable.json()["type"], "DINT");
    assert_eq!(variable.json(), plc.get("/api/variables/Main.New").json());
    // Once more, because then both say the same about the variables.
    assert_eq!(send("deploy", ""), run(&[]));
    let skipped = send("deploy", r#"{"skip_tests": true}"#);
    assert_eq!(skipped["skipped_tests"], true);
    assert_eq!(skipped, run(&["--skip-tests"]));

    // The project of another machine.
    folder.write(
        "machine.toml",
        "[plc]\nname = \"Other\"\nscan_period_us = 1000\n",
    );
    for command in ["plan", "deploy"] {
        let refused = send(command, "{}");
        assert_eq!(refused["ok"], false);
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains("Nothing was sent"), "{error}");
        let forced = send(command, r#"{"other_machine": true}"#);
        assert_eq!(forced["ok"], true, "{forced}");
    }
    drop(run);
    plc.stop();
    assert_eq!(online(&service)["state"], "unknown");
}
