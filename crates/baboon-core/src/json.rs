//! JSON written with its keys sorted, whatever the build.
//!
//! The files this app keeps (the state file, the stash's log, usage
//! snapshots) are written with sorted keys. `serde_json` sorts a map's keys only while its
//! `preserve_order` feature is off, and a feature is on for the whole build as soon as any
//! crate in it asks: the window's dependencies do. So nothing here relies on the map's own
//! order: a value is rebuilt with its keys in order before it is written.

use serde::Serialize;
use serde_json::{Map, Value};

/// The same value, every object's keys in order, all the way down.
pub fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(key, value)| (key, sorted(value))).collect::<Map<String, Value>>())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn value(of: &impl Serialize) -> Result<Value, serde_json::Error> {
    serde_json::to_value(of).map(sorted)
}

pub fn to_string(of: &impl Serialize) -> Result<String, serde_json::Error> {
    serde_json::to_string(&value(of)?)
}

pub fn to_string_pretty(of: &impl Serialize) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&value(of)?)
}

pub fn to_vec(of: &impl Serialize) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&value(of)?)
}

pub fn to_vec_pretty(of: &impl Serialize) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&value(of)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_are_written_in_order_however_they_were_put_in() {
        let mut inner = Map::new();
        inner.insert("b".into(), json!(1));
        inner.insert("a".into(), json!([{ "z": 1, "y": 2 }]));
        let mut outer = Map::new();
        outer.insert("zeta".into(), Value::Object(inner));
        outer.insert("alpha".into(), json!(true));
        assert_eq!(to_string(&Value::Object(outer)).unwrap(), r#"{"alpha":true,"zeta":{"a":[{"y":2,"z":1}],"b":1}}"#);
    }
}
