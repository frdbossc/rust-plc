//! Values of variables as JSON.

use plc_vm::v2::Plain;
use serde_json::{Number, Value as Json};

pub fn to_json(plain: Plain) -> Json {
    match plain {
        Plain::Bool(value) => value.into(),
        // Only numbers of up to 32 bits come as `Integer`.
        Plain::Integer(value) => Number::from_i128(value).map_or(Json::Null, Json::Number),
        Plain::Real(value) => value.into(),
        Plain::Text(value) => value.into(),
        Plain::Nothing => Json::Null,
    }
}

/// `None` for a list or an object.
pub fn from_json(json: &Json) -> Option<Plain> {
    Some(match json {
        Json::Null => Plain::Nothing,
        Json::Bool(value) => Plain::Bool(*value),
        Json::Number(number) => match number.as_i128() {
            Some(value) => Plain::Integer(value),
            None => Plain::Real(number.as_f64()?),
        },
        Json::String(value) => Plain::Text(value.clone()),
        Json::Array(_) | Json::Object(_) => return None,
    })
}
