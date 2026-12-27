//! PLC values as JSON.

use plc_vm::{Value, VarType};
use serde_json::Value as Json;

/// NaN and infinity become `null`.
pub fn to_json(value: Value) -> Json {
    match value {
        Value::Bool(v) => v.into(),
        Value::Int(v) => v.into(),
        Value::Real(v) => v.into(),
    }
}

/// `None` when `json` is not a value of this type. A whole number is also a REAL.
pub fn from_json(ty: VarType, json: &Json) -> Option<Value> {
    match ty {
        VarType::Bool => json.as_bool().map(Value::Bool),
        VarType::Int => json
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .map(Value::Int),
        VarType::Real => json.as_f64().filter(|v| v.is_finite()).map(Value::Real),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn types_must_match() {
        use VarType::{Bool, Int, Real};
        let good = [
            (Bool, json!(true), Value::Bool(true)),
            (Int, json!(-2147483648i64), Value::Int(i32::MIN)),
            (Real, json!(1.5), Value::Real(1.5)),
            (Real, json!(3), Value::Real(3.0)),
        ];
        for (ty, json, value) in good {
            assert_eq!(from_json(ty, &json), Some(value));
        }
        let bad = [
            (Bool, json!(1)),
            (Bool, json!("true")),
            (Int, json!(1.5)),
            (Int, json!(2147483648i64)),
            (Int, json!(true)),
            (Real, json!("1.5")),
            (Real, json!(null)),
        ];
        for (ty, json) in bad {
            assert_eq!(from_json(ty, &json), None, "{ty} {json}");
        }
    }

    #[test]
    fn a_real_that_json_cannot_carry_is_null() {
        assert_eq!(to_json(Value::Real(f64::NAN)), Json::Null);
        assert_eq!(to_json(Value::Real(f64::INFINITY)), Json::Null);
        assert_eq!(to_json(Value::Real(0.5)), json!(0.5));
    }
}
