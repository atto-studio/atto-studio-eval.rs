//! Redaction of private source and free-form content from log views.
//!
//! Receipts are designed not to embed produced file contents, but callers may
//! serialize other values through this helper. It redacts values under known
//! content-bearing keys structurally (rather than by brittle regex) so that
//! private source never reaches logs.

use serde_json::Value;

/// Keys whose string values are treated as private content.
const PRIVATE_KEYS: &[&str] = &["content", "source", "prompt", "produced", "text"];

/// Render a JSON document with content-bearing fields replaced by
/// `"[redacted]"`.
///
/// Invalid JSON is returned as a fixed placeholder rather than echoed, so
/// redaction fails closed.
#[must_use]
pub fn redact_private(input: &str) -> String {
    match serde_json::from_str::<Value>(input) {
        Ok(mut value) => {
            redact_value(&mut value);
            serde_json::to_string(&value).unwrap_or_else(|_| "\"[redacted]\"".to_string())
        }
        Err(_) => "\"[redacted]\"".to_string(),
    }
}

fn redact_value(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                if PRIVATE_KEYS.contains(&key.as_str()) {
                    *item = Value::String("[redacted]".to_string());
                } else {
                    redact_value(item);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_value(item);
            }
        }
        _ => {}
    }
}
