//! JSON of other people (`mod.json` of a mod, glTF, files of a project) is
//! parsed into `serde_json::Value`: nesting must end in an error, never in a
//! stack overflow (RUSTSEC-2026-0650, serde_json before 1.0.157, reachable
//! when any crate of the build turns `raw_value` on).

use serde_json::Value;

/// Documents nested in strings of the private key of `RawValue`, each below
/// the depth limit of the parser on its own.
fn nested_raw_values(layers: usize) -> String {
    let mut nested = "1".to_owned();
    for _ in 0..layers {
        let text = format!("{}{nested}{}", "[".repeat(120), "]".repeat(120))
            .replace('\\', "\\u005c")
            .replace('"', "\\u0022");
        nested = format!(r#"{{"$serde_json::private::RawValue":"{text}"}}"#);
    }
    nested
}

#[test]
fn deep_json_is_an_error_or_a_string_not_a_stack_overflow() {
    let plain = "[".repeat(100_000);
    assert!(serde_json::from_str::<Value>(&plain).is_err());
    // Either refused, or (without `raw_value`) an object with a string.
    if let Ok(value) = serde_json::from_str::<Value>(&nested_raw_values(400)) {
        assert!(value["$serde_json::private::RawValue"].is_string());
    }
}
