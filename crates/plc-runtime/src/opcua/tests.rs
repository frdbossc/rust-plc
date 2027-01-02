use std::net::TcpListener;
use std::time::Instant;

use plc_project::Tag;

use super::*;
use crate::service::testing::{change as exchange, compile, scanning, setup};

const FIRST: &str = "
TYPE Step : (Idle, Busy := 5); END_TYPE
PROGRAM Main
VAR
    Level : REAL := 1.5;
    Count : INT := -3;
    On : BOOL := TRUE;
    Small : SINT := -1;
    Flags : BYTE := 16#FF;
    Port : UINT := 65535;
    Word_ : WORD := 16#FFFF;
    Long : DINT := -70000;
    Total : UDINT := 4000000000;
    Lowest : LINT := -9223372036854775808;
    Largest : ULINT := 18446744073709551615;
    Exact : LREAL := 0.1;
    Pause : TIME := T#1500ms;
    Name : STRING[5] := 'é';
    Mode : Step := Step#Busy;
    Rows : ARRAY[1..2] OF TON;
END_VAR
END_PROGRAM";

fn tag(name: &str, address: &str) -> Tag {
    Tag {
        name: name.to_string(),
        address: address.to_string(),
        data_type: "INT".to_string(),
        safety: false,
        comment: String::new(),
    }
}

#[test]
fn variables_tags_and_io_are_there_by_name() {
    let mut setup = setup(compile(FIRST));
    setup.tags = vec![
        tag("main.level", ""),
        tag("Tank.Raw", "%IW68"),
        tag("Unused", ""),
    ];
    scanning(setup, |service| {
        let values = read(service).unwrap().values;
        let port = NonZeroU16::new(4840).unwrap();
        let (server, _runner) = Server::loopback(port, NAMESPACE).unwrap();
        for (name, value) in &values {
            let node = Node::add(&server, name, value.clone()).unwrap();
            node.set(value.clone());
        }

        let get = |name: &str| {
            values
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        for (name, value) in [
            ("Level", Scalar::Real(1.5)),
            ("Count", Scalar::Int16(-3)),
            ("On", Scalar::Bool(true)),
            ("Small", Scalar::Int8(-1)),
            ("Flags", Scalar::Uint8(255)),
            ("Port", Scalar::Uint16(65_535)),
            ("Word_", Scalar::Uint16(65_535)),
            ("Long", Scalar::Int32(-70_000)),
            ("Total", Scalar::Uint32(4_000_000_000)),
            ("Lowest", Scalar::Int64(i64::MIN)),
            ("Largest", Scalar::Uint64(u64::MAX)),
            ("Exact", Scalar::Lreal(0.1)),
            ("Pause", Scalar::Lreal(1500.0)),
            ("Name", Scalar::Text("é".to_string())),
            ("Mode", Scalar::Int32(5)),
            ("Rows[2].Q", Scalar::Bool(false)),
        ] {
            assert_eq!(get(&format!("Var.Main.{name}")), Some(value), "{name}");
        }
        assert_eq!(get("Tag.main.level"), Some(Scalar::Real(1.5)));
        assert_eq!(get("Tag.Tank.Raw"), Some(Scalar::Int16(0)));
        assert_eq!(get("Tag.Unused"), None);
        for name in ["IO.DI7", "IO.DQ0", "IO.AI7", "IO.AQ0", "IO.ENC3"] {
            assert_eq!(get(name), Some(Scalar::Int32(0)), "{name}");
        }
    });
}

/// The nodes of a server that isn't running.
fn nodes(now: Now) -> Vec<(String, Node)> {
    let port = NonZeroU16::new(4840).unwrap();
    let (server, _runner) = Server::loopback(port, NAMESPACE).unwrap();
    let node = |(name, value): (String, Scalar)| {
        let node = Node::add(&server, &name, value).unwrap();
        (name, node)
    };
    now.values.into_iter().map(node).collect()
}

#[test]
fn other_variables_need_another_server() {
    let source = |variables: &str| compile(&format!("VAR {variables} END_VAR"));
    scanning(setup(source("a : INT := 1; b : DINT := 2;")), |service| {
        let nodes = nodes(read(service).unwrap());
        let change = |variables: &str| {
            exchange(service, &source(variables)).unwrap();
            update(&nodes, read(service).unwrap().values)
        };
        // Another start value changes nothing.
        assert!(change("a : INT := 5; b : DINT := 2;"));
        for other in [
            "b : DINT; a : INT;",
            "a : INT; b : INT;",
            "a : INT; b : DINT; c : INT;",
            "a : INT;",
            "a : INT; B : DINT;",
        ] {
            assert!(!change(other), "{other}");
        }
        assert!(change("a : INT := 1; b : DINT := 2;"));
    });
}

/// The names and types of the variables are the same, but not those of the tags.
#[test]
fn a_tag_never_shows_the_value_of_another_one() {
    let program = |rest: &str| compile(&format!("VAR a : ARRAY[1..10000] OF INT; {rest} END_VAR"));
    let mut setup = setup(program("Pressure : INT := 11; Speed : INT := 22;"));
    setup.tags = vec![
        tag("Main.Pressure", ""),
        tag("Main.Speed", ""),
        tag("Raw", "%IW64"),
    ];
    scanning(setup, |service| {
        let first = read(service).unwrap();
        assert_eq!(first.left_out, 2);
        let nodes = nodes(first);
        exchange(service, &program("Speed : INT := 22;")).unwrap();
        assert!(!update(&nodes, read(service).unwrap().values));
        // Also when the number of names is the same.
        exchange(service, &program("Speed : INT; Pressure : INT;")).unwrap();
        assert!(update(&nodes, read(service).unwrap().values));
    });
}

/// The same names and types, at other addresses.
#[test]
fn values_come_from_the_places_of_the_program_that_runs() {
    let source = |at: &str, value: &str| {
        compile(&format!(
            "VAR a : INT; Lamp AT %QX0.{at} : BOOL; b : INT; END_VAR
             %QX0.0 := {value}; %QX0.1 := NOT %QX0.0; b := 2;"
        ))
    };
    scanning(setup(source("0", "TRUE")), |service| {
        let lamp = || {
            let now = read(service).unwrap().values;
            let get = |name: &str| now.iter().find(|(n, _)| n == name).unwrap().1.clone();
            assert_eq!(get("Var.Main.b"), Scalar::Int16(2));
            get("Var.Main.Lamp")
        };
        assert_eq!(lamp(), Scalar::Bool(true));
        for (at, value, shown) in [("1", "TRUE", false), ("1", "FALSE", true)] {
            exchange(service, &source(at, value)).unwrap();
            assert_eq!(lamp(), Scalar::Bool(shown), "{at} {value}");
        }
    });
}

#[test]
fn a_server_ends_with_its_program() {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let port = NonZeroU16::new(port).unwrap();
    scanning(setup(compile("VAR a : INT; END_VAR")), |service| {
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            let server = scope.spawn(|| serve(port, service, &stop, &mut false, || ()));
            thread::sleep(UPDATE_INTERVAL * 4);
            assert!(!server.is_finished());
            let other = compile("VAR a : INT; b : INT; END_VAR");
            exchange(service, &other).unwrap();
            let start = Instant::now();
            while !server.is_finished() && start.elapsed() < Duration::from_secs(30) {
                thread::sleep(UPDATE_INTERVAL);
            }
            let has_ended = server.is_finished();
            stop.store(true, Ordering::Release); // or this test would never end
            assert!(server.join().unwrap().is_ok() && has_ended);
            stop.store(false, Ordering::Release);
            // The next one gets the same port.
            let server = scope.spawn(|| serve(port, service, &stop, &mut false, || ()));
            thread::sleep(UPDATE_INTERVAL * 4);
            assert!(!server.is_finished());
            stop.store(true, Ordering::Release);
            assert!(server.join().unwrap().is_ok());
        });
    });
}

/// A reference is a String from the first value on, also when it is `NULL`.
// R-19.3.2
#[test]
fn a_reference_is_a_string() {
    let ty = TypeDef::Interface {
        name: "Device".to_string(),
    };
    let text = |path: Option<&str>| scalar(&ty, Value::Path(path.map(str::to_string)));
    assert_eq!(text(None), Scalar::Text(String::new()));
    let path = "Main.Pumps[1]";
    assert_eq!(text(Some(path)), Scalar::Text(path.to_string()));
}
