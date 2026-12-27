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
