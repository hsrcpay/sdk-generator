{{ header }}
//! Webhook signature verification.
//!
//! ```ignore
//! let event: WebhookEvent = construct_event(&body, signature_header, &[secret], None)?;
//! ```

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::Error;
{% if webhooks_resource_module %}

/// The webhook endpoint resource types (`Webhook`, `CreateWebhookParams`, ...), re-exported here because this module
/// takes the `webhooks` name at the crate root.
pub use crate::resources::webhooks::*;
{% endif %}

/// Headers that carry the signature of a delivery, in the order they are read.
pub const SIGNATURE_HEADERS: &[&str] = &[{% for h in webhooks.headers %}{{ h | tojson }}{% if not loop.last %}, {% endif %}{% endfor %}];
/// Largest accepted age of a timestamped signature.
pub const DEFAULT_TOLERANCE: Duration = Duration::from_secs({{ webhooks.tolerance_seconds }});

/// A webhook delivery. `data` holds the event payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WebhookEvent<T = serde_json::Value> {
    /// Event id. Stable across retries: use it to ignore duplicates.
    pub id: String,
    /// Event payload.
    pub data: T,
    /// The other fields of the delivery.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

fn verify_mac(secret: &str, parts: &[&[u8]], expected_hex: &str) -> bool {
    let Ok(expected) = decode_hex(expected_hex) else { return false };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else { return false };
    for part in parts {
        mac.update(part);
    }
    mac.verify_slice(&expected).is_ok()
}

fn decode_hex(text: &str) -> Result<Vec<u8>, ()> {
    if text.len() % 2 != 0 {
        return Err(());
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2).ok_or(())?, 16).map_err(|_| ())).collect()
}

/// Checks the signature header of a delivery against its raw body. Several secrets are accepted while you rotate
/// one. Accepted formats, in order:{% for s in webhooks.schemes %}{% if s == "timestamped" %} `t=<unix>,v1=<hex>`
/// (HMAC-SHA256 of `<t>.<body>`, at most `tolerance` old){% elif s == "hex" %}; `sha256=<hex>` (HMAC-SHA256 of the body){% endif %}{% endfor %}.
///
/// The comparison runs in constant time. Fails with [`Error::WebhookSignature`].
pub fn verify_signature(body: &[u8], header: Option<&str>, secrets: &[&str], tolerance: Option<Duration>) -> Result<(), Error> {
    let header = header.map(str::trim).filter(|h| !h.is_empty()).ok_or_else(|| Error::WebhookSignature("missing signature header".into()))?;
    if secrets.is_empty() || secrets.iter().any(|s| s.is_empty()) {
        return Err(Error::WebhookSignature("a signing secret is required".into()));
    }
{% if "timestamped" in webhooks.schemes %}
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", value)) => timestamp = Some(value),
            Some(("v1", value)) => signatures.push(value),
            _ => {}
        }
    }
    if let (Some(timestamp), false) = (timestamp, signatures.is_empty()) {
        let t: u64 = timestamp.parse().map_err(|_| Error::WebhookSignature("malformed timestamp".into()))?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default();
        let tolerance = tolerance.unwrap_or(DEFAULT_TOLERANCE).as_secs();
        if now.abs_diff(t) > tolerance {
            return Err(Error::WebhookSignature("timestamp is outside the tolerance".into()));
        }
        let prefix = format!("{timestamp}.");
        let valid = secrets.iter().any(|secret| signatures.iter().any(|sig| verify_mac(secret, &[prefix.as_bytes(), body], sig)));
        return if valid { Ok(()) } else { Err(Error::WebhookSignature("signature does not match the payload".into())) };
    }
{% endif %}
{% if "hex" in webhooks.schemes %}
    if let Some(hex) = header.strip_prefix("sha256=") {
        let valid = secrets.iter().any(|secret| verify_mac(secret, &[body], hex));
        return if valid { Ok(()) } else { Err(Error::WebhookSignature("signature does not match the payload".into())) };
    }
{% endif %}
    let _ = (tolerance, SystemTime::now, UNIX_EPOCH);
    Err(Error::WebhookSignature("unrecognized signature format".into()))
}

/// Verifies the signature, then parses the body.
pub fn construct_event<T: DeserializeOwned>(
    body: &[u8],
    header: Option<&str>,
    secrets: &[&str],
    tolerance: Option<Duration>,
) -> Result<WebhookEvent<T>, Error> {
    verify_signature(body, header, secrets, tolerance)?;
    serde_json::from_slice(body).map_err(Error::decode)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign(secret: &str, parts: &[&[u8]]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        for part in parts {
            mac.update(part);
        }
        mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn verifies_signatures() {
        let body = br#"{"id":"evt_1","data":{"x":1}}"#;
{% if "timestamped" in webhooks.schemes %}
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let header = format!("t={now},v1={}", sign("whsec_new", &[format!("{now}.").as_bytes(), body]));
        assert!(verify_signature(body, Some(&header), &["whsec_old", "whsec_new"], None).is_ok());
        let event: WebhookEvent = construct_event(body, Some(&header), &["whsec_new"], None).unwrap();
        assert_eq!(event.id, "evt_1");
        let old = now - 1000;
        let stale = format!("t={old},v1={}", sign("whsec_new", &[format!("{old}.").as_bytes(), body]));
        assert!(verify_signature(body, Some(&stale), &["whsec_new"], None).is_err());
        assert!(verify_signature(b"{}", Some(&header), &["whsec_new"], None).is_err());
{% endif %}
{% if "hex" in webhooks.schemes %}
        let legacy = format!("sha256={}", sign("whsec", &[body]));
        assert!(verify_signature(body, Some(&legacy), &["whsec"], None).is_ok());
        assert!(verify_signature(body, Some(&legacy), &["other"], None).is_err());
{% endif %}
        assert!(verify_signature(body, None, &["whsec"], None).is_err());
    }
}
