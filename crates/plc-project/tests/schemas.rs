//! Verifies the published JSON Schemas in `schemas/` stay valid and match every example project.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn load_schema(name: &str) -> Value {
    let path = root().join("schemas").join(name);
    let text =
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let value: Value =
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("invalid JSON in {name}: {e}"));
    assert_eq!(
        value["$schema"], "https://json-schema.org/draft/2020-12/schema",
        "{name}"
    );
    assert!(value["$id"].as_str().unwrap().ends_with(name), "{name}");
    assert_eq!(value["type"], "object", "{name}");
    assert_eq!(value["additionalProperties"], false, "{name}");
    value
}

fn toml_as_json(path: &Path) -> Value {
    let text =
        fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let value: toml::Value =
        toml::from_str(&text).unwrap_or_else(|e| panic!("invalid TOML in {}: {e}", path.display()));
    serde_json::to_value(value).unwrap()
}

/// Validates a JSON value against the subset of JSON Schema 2020-12 used in `schemas/*.json`.
fn validate(schema: &Value, instance: &Value, path: &str) -> Result<(), String> {
    if let Some(expected) = schema.get("const") {
        if instance != expected {
            return Err(format!(
                "{path}: expected constant {expected}, got {instance}"
            ));
        }
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        if !allowed.contains(instance) {
            return Err(format!("{path}: {instance} is not in enum {allowed:?}"));
        }
    }
    if let Some(ty) = schema.get("type") {
        let matches = |kind: &str| match kind {
            "object" => instance.is_object(),
            "array" => instance.is_array(),
            "string" => instance.is_string(),
            "boolean" => instance.is_boolean(),
            "integer" => instance.as_i64().is_some() || instance.as_u64().is_some(),
            "number" => instance.is_number(),
            other => panic!("unsupported schema type {other}"),
        };
        let ok = match ty {
            Value::String(s) => matches(s),
            Value::Array(list) => list.iter().filter_map(Value::as_str).any(matches),
            _ => false,
        };
        if !ok {
            return Err(format!("{path}: expected type {ty}, got {instance}"));
        }
    }
    if let Some(min) = schema.get("minimum").and_then(Value::as_f64) {
        if let Some(n) = instance.as_f64() {
            if n < min {
                return Err(format!("{path}: {n} < minimum {min}"));
            }
        }
    }
    if let Some(max) = schema.get("maximum").and_then(Value::as_f64) {
        if let Some(n) = instance.as_f64() {
            if n > max {
                return Err(format!("{path}: {n} > maximum {max}"));
            }
        }
    }
    if let Some(min_len) = schema.get("minLength").and_then(Value::as_u64) {
        if let Some(s) = instance.as_str() {
            if (s.chars().count() as u64) < min_len {
                return Err(format!("{path}: string shorter than {min_len}"));
            }
        }
    }
    if let Some(any_of) = schema.get("anyOf").and_then(Value::as_array) {
        if !any_of
            .iter()
            .any(|sub| validate(sub, instance, path).is_ok())
        {
            return Err(format!("{path}: failed anyOf constraint"));
        }
    }
    if let Some(obj) = instance.as_object() {
        if let Some(min_props) = schema.get("minProperties").and_then(Value::as_u64) {
            if (obj.len() as u64) < min_props {
                return Err(format!("{path}: fewer than {min_props} properties"));
            }
        }
        if let Some(req) = schema.get("required").and_then(Value::as_array) {
            for key in req.iter().filter_map(Value::as_str) {
                if !obj.contains_key(key) {
                    return Err(format!("{path}: missing required key {key:?}"));
                }
            }
        }
        let props = schema.get("properties").and_then(Value::as_object);
        let addl = schema.get("additionalProperties");
        for (k, v) in obj {
            let child_path = format!("{path}.{k}");
            if let Some(sub) = props.and_then(|p| p.get(k)) {
                validate(sub, v, &child_path)?;
            } else if let Some(Value::Bool(false)) = addl {
                if schema.get("patternProperties").is_none() {
                    return Err(format!("{child_path}: unknown property"));
                }
            } else if let Some(sub @ Value::Object(_)) = addl {
                validate(sub, v, &child_path)?;
            }
        }
    }
    if let Some(arr) = instance.as_array() {
        if let Some(min_items) = schema.get("minItems").and_then(Value::as_u64) {
            if (arr.len() as u64) < min_items {
                return Err(format!("{path}: fewer than {min_items} items"));
            }
        }
        if let Some(max_items) = schema.get("maxItems").and_then(Value::as_u64) {
            if (arr.len() as u64) > max_items {
                return Err(format!("{path}: more than {max_items} items"));
            }
        }
        if let Some(item_schema) = schema.get("items") {
            for (i, item) in arr.iter().enumerate() {
                validate(item_schema, item, &format!("{path}[{i}]"))?;
            }
        }
    }
    Ok(())
}

#[test]
fn schemas_are_valid_and_match_all_example_projects() {
    let machine_schema = load_schema("machine.schema.json");
    let tags_schema = load_schema("tags.schema.json");
    let scenario_schema = load_schema("scenario.schema.json");

    let examples_dir = root().join("examples");
    let mut projects = 0;
    let mut scenarios = 0;
    for entry in fs::read_dir(&examples_dir).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("machine.toml").is_file() {
            continue;
        }
        projects += 1;
        let machine = toml_as_json(&dir.join("machine.toml"));
        validate(&machine_schema, &machine, "machine.toml")
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()));

        let tags_path = dir.join("tags.toml");
        if tags_path.is_file() {
            let tags = toml_as_json(&tags_path);
            validate(&tags_schema, &tags, "tags.toml")
                .unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        }

        let tests_dir = dir.join("tests");
        if tests_dir.is_dir() {
            for file in fs::read_dir(&tests_dir).unwrap() {
                let path = file.unwrap().path();
                if path.extension().is_some_and(|e| e == "toml") {
                    scenarios += 1;
                    let doc = toml_as_json(&path);
                    validate(&scenario_schema, &doc, &path.display().to_string())
                        .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                }
            }
        }
    }
    assert!(projects >= 2, "expected example projects, found {projects}");
    assert!(
        scenarios >= 2,
        "expected example scenarios, found {scenarios}"
    );
}

#[test]
fn schemas_reject_invalid_documents() {
    let machine_schema = load_schema("machine.schema.json");
    let tags_schema = load_schema("tags.schema.json");
    let scenario_schema = load_schema("scenario.schema.json");

    // Unknown top-level field & out-of-range scan_period_us.
    assert!(validate(
        &machine_schema,
        &serde_json::json!({ "plc": { "name": "A" }, "extra": 1 }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({ "plc": { "name": "A", "scan_period_us": 10 } }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({ "plc": { "name": "A", "fieldbus": "canopen" } }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({ "format_version": 2, "plc": { "name": "A" } }),
        "$"
    )
    .is_err());

    // Valid tasks, steps_per_slice, and call_memory_kib pass; invalid ones fail.
    assert!(validate(
        &machine_schema,
        &serde_json::json!({
            "plc": { "name": "A", "scan_period_us": 1000 },
            "limits": { "steps_per_slice": 50000, "call_memory_kib": 64 },
            "tasks": [
                { "name": "fast", "every_ms": 1, "programs": ["Main"] },
                { "name": "slow", "every_ms": 20.0, "programs": ["Quality", "Recipes"] }
            ]
        }),
        "$"
    )
    .is_ok());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({
            "plc": { "name": "A" },
            "limits": { "steps_per_slice": 500 }
        }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({
            "plc": { "name": "A" },
            "limits": { "call_memory_kib": 8 }
        }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({
            "plc": { "name": "A" },
            "tasks": [{ "name": "empty", "every_ms": 1, "programs": [] }]
        }),
        "$"
    )
    .is_err());
    assert!(validate(
        &machine_schema,
        &serde_json::json!({
            "plc": { "name": "A" },
            "tasks": [{ "name": "bad", "every_ms": 1, "programs": ["Main"], "priority": 1 }]
        }),
        "$"
    )
    .is_err());

    // Invalid tag type or unsupported format_version.
    assert!(validate(
        &tags_schema,
        &serde_json::json!({ "tags": [{ "name": "X", "type": "FLOAT64" }] }),
        "$"
    )
    .is_err());
    assert!(validate(
        &tags_schema,
        &serde_json::json!({ "format_version": 2, "tags": [] }),
        "$"
    )
    .is_err());

    // Scenario missing step or invalid restart mode.
    assert!(validate(
        &scenario_schema,
        &serde_json::json!({ "name": "empty" }),
        "$"
    )
    .is_err());
    assert!(validate(
        &scenario_schema,
        &serde_json::json!({ "name": "bad", "step": [{ "restart": "reboot" }] }),
        "$"
    )
    .is_err());
}
