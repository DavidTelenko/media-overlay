use std::sync::OnceLock;

use zbus::blocking::Connection;
use zbus::zvariant::Value;

pub fn dbus_conn() -> Option<&'static Connection> {
    static CONN: OnceLock<Option<Connection>> = OnceLock::new();
    CONN.get_or_init(|| Connection::session().ok()).as_ref()
}

pub fn extract_str(val: &Value<'_>) -> Option<String> {
    match val {
        Value::Str(s) => Some(s.to_string()),
        Value::ObjectPath(p) => Some(p.to_string()),
        Value::Value(inner) => extract_str(inner),
        _ => None,
    }
}

pub fn extract_bool(val: &Value<'_>) -> Option<bool> {
    match val {
        Value::Bool(b) => Some(*b),
        Value::Value(inner) => extract_bool(inner),
        _ => None,
    }
}

pub fn extract_f64(val: &Value<'_>) -> Option<f64> {
    match val {
        Value::F64(f) => Some(*f),
        Value::Value(inner) => extract_f64(inner),
        _ => None,
    }
}

pub fn extract_i64(val: &Value<'_>) -> Option<i64> {
    match val {
        Value::I64(n) => Some(*n),
        Value::U64(n) => i64::try_from(*n).ok(),
        Value::I32(n) => Some(*n as i64),
        Value::U32(n) => Some(*n as i64),
        Value::Value(inner) => extract_i64(inner),
        _ => None,
    }
}

pub fn extract_string_array(val: &Value<'_>) -> Vec<String> {
    match val {
        Value::Array(arr) => arr.iter().filter_map(extract_str).collect(),
        Value::Str(s) => vec![s.to_string()],
        Value::Value(inner) => extract_string_array(inner),
        _ => Vec::new(),
    }
}
