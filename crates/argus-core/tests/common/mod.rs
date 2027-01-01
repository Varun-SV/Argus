//! Reading the recorded behaviour of the Python version (`tests/golden/config`).

use std::fs;
use std::path::{Path, PathBuf};

use argus_core::yaml::{Mapping, Value};
use serde_json::{Map, Value as Json, json};

pub(crate) fn golden() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/config")
}

pub(crate) fn read_json(path: &Path) -> Json {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// A value as `scripts/golden/export_config.py` writes it.
pub(crate) fn plain(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => json!(value),
        Value::Int(number) => json!(number.as_i64().unwrap()),
        Value::Float(number) if number.is_nan() => json!({ "$float": "nan" }),
        Value::Float(number) if number.is_infinite() => {
            json!({ "$float": if *number > 0.0 { "inf" } else { "-inf" } })
        }
        Value::Float(number) => json!(number),
        Value::Str(text) => json!(&**text),
        Value::Date(date) => json!({ "$date": date.to_string() }),
        Value::Seq(items) => items.iter().map(plain).collect(),
        Value::Map(map) => plain_map(map),
        other => panic!("no golden file holds {other:?}"),
    }
}

pub(crate) fn plain_map(map: &Mapping) -> Json {
    if map.iter().all(|(key, _)| key.as_str().is_some()) {
        let entries = map
            .iter()
            .map(|(key, value)| (key.to_text(), plain(value)))
            .collect::<Map<_, _>>();
        return Json::Object(entries);
    }
    let entries: Vec<Json> = map
        .iter()
        .map(|(key, value)| json!([plain(key), plain(value)]))
        .collect();
    json!({ "$mapping": entries })
}
