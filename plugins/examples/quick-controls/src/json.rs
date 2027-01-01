//! The little JSON this plugin needs, without a JSON library in its wasm.

/// What follows `"key":` in `json` (keys are matched whole; a quote inside
/// a string value is escaped, so it can't look like one).
pub fn after<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = json;
    while let Some(at) = rest.find('"') {
        rest = &rest[at + 1..];
        let Some(value) = rest.strip_prefix(key).and_then(|r| r.strip_prefix('"')) else { continue };
        if let Some(value) = value.trim_start().strip_prefix(':') {
            return Some(value.trim_start());
        }
    }
    None
}

/// The number `key` holds.
pub fn number(json: &str, key: &str) -> Option<f32> {
    let value = after(json, key)?;
    let end = value.find([',', '}', ']']).unwrap_or(value.len());
    value[..end].trim().parse().ok()
}

/// Whether `key` holds `true`.
pub fn is_true(json: &str, key: &str) -> bool {
    after(json, key).is_some_and(|v| v.starts_with("true"))
}

/// `{"command": [words]}`, the payload of `run` and `subscribe`. The words
/// here are the plugin's own (names and numbers), so nothing needs escaping.
pub fn command(words: &[&str]) -> String {
    ["{\"command\": [\"", &words.join("\", \""), "\"]}"].concat()
}
