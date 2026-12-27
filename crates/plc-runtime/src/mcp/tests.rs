//! The protocol. That the tools reach the PLC is tested in `tests/mcp.rs`.

use std::collections::BTreeSet;

use super::*;

#[test]
fn every_tool_has_a_complete_schema() {
    let tools = tools::list();
    let mut names = BTreeSet::new();
    for tool in tools.as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert!(names.insert(name), "{name} is there twice");
        assert!(!tool["description"].as_str().unwrap().is_empty());
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        let properties = schema["properties"].as_object().unwrap();
        for property in properties.values() {
            assert!(property.get("type").is_some(), "{name}: {property}");
        }
        for required in schema["required"].as_array().unwrap() {
            assert!(
                properties.contains_key(required.as_str().unwrap()),
                "{name}"
            );
        }
    }
    assert_eq!(names.len(), 15);
}

#[test]
fn only_a_single_stop_is_a_stop() {
    let call = |command: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "plc_command", "arguments": { "command": command } } })
    };
    assert!(is_stop(call("stop").to_string().as_bytes()));
    for other in [
        call("start"),
        json!([call("stop")]),
        json!("stop"),
        json!({}),
    ] {
        assert!(!is_stop(other.to_string().as_bytes()), "{other}");
    }
    assert!(!is_stop(b"{"));
}
