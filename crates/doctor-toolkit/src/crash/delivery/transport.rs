use std::time::Duration;

use doctor_crash_protocol::MAX_BYTES;
use ureq::http::Uri;

use super::{CrashEvent, Receipt};

/// Runtime override, otherwise the address configured at build time. An
/// unconfigured build has no destination and cannot submit even by mistake.
pub fn endpoint() -> Option<String> {
    let raw = match std::env::var("DOCTOR_CRASH_ENDPOINT") {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => option_env!("DOCTOR_CRASH_ENDPOINT")?.to_owned(),
        Err(_) => return None,
    };
    normalize(&raw)
}

pub(super) fn normalize(raw: &str) -> Option<String> {
    if raw.contains(['#', '@', '?', '\\']) || raw.len() > 320 {
        return None;
    }
    let uri = raw.parse::<Uri>().ok()?;
    let host = uri.host()?;
    if host.is_empty() || !matches!(uri.path(), "/" | "/v1/crashes") {
        return None;
    }
    match uri.scheme_str()? {
        "https" => {}
        "http" if host == "127.0.0.1" && uri.port_u16().is_some() => {}
        _ => return None,
    }
    Some(format!(
        "{}://{}/v1/crashes",
        uri.scheme()?,
        uri.authority()?
    ))
}

pub(super) enum Outcome {
    Accepted(Receipt),
    Retry,
    Rejected,
}

pub(super) fn send(endpoint: &str, event: &CrashEvent) -> Outcome {
    if normalize(endpoint).as_deref() != Some(endpoint) || event.validate().is_err() {
        return Outcome::Rejected;
    }
    let Ok(data) = serde_json::to_vec(event) else {
        return Outcome::Rejected;
    };
    if data.len() > MAX_BYTES {
        return Outcome::Rejected;
    }
    // Never redirect a player's report to another host or send a local
    // test request through a system proxy. No HTTP client until delivery.
    let agent = ureq::Agent::config_builder()
        .https_only(!endpoint.starts_with("http://127.0.0.1:"))
        .max_redirects(0)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(8)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let Ok(mut response) = agent
        .post(endpoint)
        .header("content-type", "application/json")
        .send(data)
    else {
        return Outcome::Retry;
    };
    match response.status().as_u16() {
        200..=299 => {
            // A lost or truncated receipt is safe to retry with the same id.
            let Ok(body) = response.body_mut().with_config().limit(2048).read_to_vec() else {
                return Outcome::Retry;
            };
            match serde_json::from_slice::<Receipt>(&body) {
                Ok(receipt) if receipt.event_id == event.event_id && receipt.group_id > 0 => {
                    Outcome::Accepted(receipt)
                }
                _ => Outcome::Retry,
            }
        }
        408 | 425 | 429 | 500..=599 => Outcome::Retry,
        _ => Outcome::Rejected,
    }
}
