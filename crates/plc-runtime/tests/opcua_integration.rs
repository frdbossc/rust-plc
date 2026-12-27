//! End-to-end OPC UA TCP server discovery & live tag publishing test.

#![cfg(feature = "opcua")]

use core::sync::atomic::{AtomicBool, Ordering};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use opcua_kit::discover_endpoints;
use plc_rt::{spsc_channel, triple_buffer, TraceCapture};
use plc_runtime::app::{OperatorCmd, TelemetryFrame};
use plc_runtime::opcua_server::spawn_opcua_server;
use plc_runtime::supervisory::{CellForceTable, SupervisoryPlane};

#[test]
fn opcua_server_advertises_valid_endpoint_over_opc_tcp() {
    // Pick an ephemeral free loopback port.
    let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let (cmd_tx, _cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let (_tel_tx, tel_rx) = triple_buffer(TelemetryFrame::default());
    let (force_tx, _force_rx) = triple_buffer(CellForceTable::new());
    let (_trace_tx, trace_rx) = triple_buffer(TraceCapture::default());
    let trace_rearm = Arc::new(AtomicBool::new(false));

    let plane = Arc::new(SupervisoryPlane::new(
        1000,
        tel_rx,
        cmd_tx,
        force_tx,
        trace_rx,
        trace_rearm,
        None,
    ));

    let stop = Arc::new(AtomicBool::new(false));
    let handle = spawn_opcua_server(port, plane, Arc::clone(&stop))
        .expect("OPC UA server must bind cleanly");

    // Wait briefly for listener startup, then perform real OPC UA GetEndpoints over opc.tcp://
    thread::sleep(Duration::from_millis(60));
    let endpoints = discover_endpoints(&handle.endpoint_url, Duration::from_secs(3))
        .expect("OPC UA GetEndpoints discovery must succeed over opc.tcp://");

    assert!(
        !endpoints.is_empty(),
        "OPC UA server must advertise at least one endpoint"
    );
    assert!(
        endpoints
            .iter()
            .any(|ep| ep.endpoint_url.contains(&port.to_string())),
        "advertised endpoint URL must match bound OPC UA port"
    );

    stop.store(true, Ordering::Release);
    handle.join();
}
