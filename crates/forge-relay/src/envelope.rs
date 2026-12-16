//! The job payload: a request's exact bytes and its allow-listed headers.
//!
//! Forge stores job payloads as JSON (a `jsonb` column), and a body or a
//! header value is arbitrary bytes, so both are carried as standard base64
//! (RFC 4648, padded). Base64 is lossless for every byte sequence and
//! decodes back to the identical bytes; it costs a third more than the raw
//! size in the row, which is only held until delivery. Header names are
//! lower case, in the order they were received. The relay never parses the
//! body.
//!
//! ```json
//! {"v": 3, "body_b64": "eyJvYmplY3QiOi…",
//!  "headers": [{"name": "content-type", "value_b64": "YXBw…"},
//!              {"name": "x-signature", "value_b64": "c2hh…"}]}
//! ```
//!
//! Version 2 (the same layout in lower-case hex: `body_hex`, `value_hex`) is
//! still read, so rows written by an earlier build are delivered after an
//! upgrade. Only version 3 is written.

use axum::http::{HeaderMap, HeaderName, HeaderValue};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::codec::{decode_base64, decode_hex, encode_base64};

/// Version tag of the payload layout this build writes.
pub const ENVELOPE_VERSION: u8 = 3;

/// The hex layout of the previous version, still read.
const ENVELOPE_VERSION_HEX: u8 = 2;

/// One request as received: its exact bytes and the headers its route keeps.
#[derive(Clone, PartialEq, Eq)]
pub struct Envelope {
    /// The request body, byte for byte.
    pub body: Vec<u8>,
    /// The allow-listed request headers, in received order; a repeated
    /// header appears once per value.
    pub headers: Vec<(HeaderName, HeaderValue)>,
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print content or header values.
        f.debug_struct("Envelope")
            .field("body_len", &self.body.len())
            .field(
                "headers",
                &self
                    .headers
                    .iter()
                    .map(|(n, _)| n.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// Either stored layout, read without copying its strings.
#[derive(Deserialize)]
struct Wire<'a> {
    v: u8,
    #[serde(borrow, default)]
    body_b64: Option<&'a str>,
    #[serde(borrow, default)]
    body_hex: Option<&'a str>,
    #[serde(borrow)]
    headers: Vec<WireHeader<'a>>,
}

#[derive(Deserialize)]
struct WireHeader<'a> {
    #[serde(borrow)]
    name: &'a str,
    #[serde(borrow, default)]
    value_b64: Option<&'a str>,
    #[serde(borrow, default)]
    value_hex: Option<&'a str>,
}

/// A stored payload that is not an [`Envelope`]. It carries no content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("job payload is not a relay envelope")]
pub struct EnvelopeError;

impl Envelope {
    /// The body plus every value of each `keep` header present in `headers`.
    #[must_use]
    pub fn capture(body: Vec<u8>, headers: &HeaderMap, keep: &[HeaderName]) -> Self {
        let headers = keep
            .iter()
            .flat_map(|name| {
                headers
                    .get_all(name)
                    .iter()
                    .map(move |v| (name.clone(), v.clone()))
            })
            .collect();
        Self { body, headers }
    }

    /// The JSON job payload for this request (version 3).
    #[must_use]
    pub fn to_payload(&self) -> Value {
        let headers = self
            .headers
            .iter()
            .map(|(n, v)| {
                let mut h = Map::with_capacity(2);
                h.insert("name".to_owned(), Value::String(n.as_str().to_owned()));
                h.insert(
                    "value_b64".to_owned(),
                    Value::String(encode_base64(v.as_bytes())),
                );
                Value::Object(h)
            })
            .collect();
        let mut wire = Map::with_capacity(3);
        wire.insert("v".to_owned(), Value::from(ENVELOPE_VERSION));
        wire.insert(
            "body_b64".to_owned(),
            Value::String(encode_base64(&self.body)),
        );
        wire.insert("headers".to_owned(), Value::Array(headers));
        Value::Object(wire)
    }

    /// Decode a job payload written by [`Self::to_payload`] (version 3) or
    /// by an earlier build (version 2). The payload's strings are read in
    /// place, not copied.
    pub fn from_payload(payload: &Value) -> Result<Self, EnvelopeError> {
        let wire = Wire::deserialize(payload).map_err(|_| EnvelopeError)?;
        let bytes: fn(&str) -> Option<Vec<u8>> = match wire.v {
            ENVELOPE_VERSION => decode_base64,
            ENVELOPE_VERSION_HEX => decode_hex,
            _ => return Err(EnvelopeError),
        };
        let v3 = wire.v == ENVELOPE_VERSION;
        let headers = wire
            .headers
            .iter()
            .map(|h| {
                let name = HeaderName::from_bytes(h.name.as_bytes()).map_err(|_| EnvelopeError)?;
                let value = if v3 { h.value_b64 } else { h.value_hex }
                    .and_then(bytes)
                    .and_then(|b| HeaderValue::from_bytes(&b).ok())
                    .ok_or(EnvelopeError)?;
                Ok((name, value))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            body: if v3 { wire.body_b64 } else { wire.body_hex }
                .and_then(bytes)
                .ok_or(EnvelopeError)?,
            headers,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use super::*;

    #[test]
    fn payload_round_trips_arbitrary_bytes_and_header_values() {
        let e = Envelope {
            body: (0..=255).chain([0, 0xff, b'{']).collect(),
            headers: vec![
                (
                    HeaderName::from_static("x-signature"),
                    HeaderValue::from_static("sha256=00ff"),
                ),
                (
                    HeaderName::from_static("x-opaque"),
                    HeaderValue::from_bytes(b"caf\xe9 \x80").unwrap(),
                ),
            ],
        };
        assert_eq!(e.to_payload()["v"], 3);
        assert_eq!(Envelope::from_payload(&e.to_payload()), Ok(e));
    }

    #[test]
    fn version_3_is_base64_and_version_2_hex_still_decodes() {
        let e = Envelope {
            body: b"{\"a\":1}\x00\xff".to_vec(),
            headers: vec![(
                HeaderName::from_static("x-signature"),
                HeaderValue::from_static("sha256=00ff"),
            )],
        };
        let v3 = e.to_payload();
        assert_eq!(
            v3,
            serde_json::json!({
                "v": 3,
                "body_b64": "eyJhIjoxfQD/",
                "headers": [{"name": "x-signature", "value_b64": "c2hhMjU2PTAwZmY="}],
            })
        );
        let v2 = serde_json::json!({
            "v": 2,
            "body_hex": "7b2261223a317d00ff",
            "headers": [{"name": "x-signature", "value_hex": "7368613235363d30306666"}],
        });
        assert_eq!(Envelope::from_payload(&v2), Ok(e));
    }

    #[test]
    fn capture_keeps_only_the_allow_list_in_order_with_repeats() {
        let mut h = HeaderMap::new();
        h.append("x-b", HeaderValue::from_static("b"));
        h.append("x-a", HeaderValue::from_static("a1"));
        h.append("x-a", HeaderValue::from_static("a2"));
        h.append("authorization", HeaderValue::from_static("Bearer t"));
        let keep = [
            HeaderName::from_static("x-a"),
            HeaderName::from_static("x-b"),
            HeaderName::from_static("x-missing"),
        ];
        let e = Envelope::capture(b"{}".to_vec(), &h, &keep);
        let got: Vec<_> = e
            .headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.to_str().unwrap()))
            .collect();
        assert_eq!(got, [("x-a", "a1"), ("x-a", "a2"), ("x-b", "b")]);
    }

    #[test]
    fn foreign_payloads_are_rejected_and_debug_hides_the_content() {
        assert_eq!(
            Envelope::from_payload(&serde_json::json!({})),
            Err(EnvelopeError)
        );
        let bad = serde_json::json!({"v": 2, "body_hex": "zz", "headers": []});
        assert_eq!(Envelope::from_payload(&bad), Err(EnvelopeError));
        let bad = serde_json::json!({"v": 3, "body_b64": "Zg", "headers": []});
        assert_eq!(Envelope::from_payload(&bad), Err(EnvelopeError));
        // The field names must match the version.
        let mixed = serde_json::json!({"v": 3, "body_hex": "00", "headers": []});
        assert_eq!(Envelope::from_payload(&mixed), Err(EnvelopeError));
        let mixed = serde_json::json!({"v": 2, "body_b64": "AA==", "headers": []});
        assert_eq!(Envelope::from_payload(&mixed), Err(EnvelopeError));
        let v4 = serde_json::json!({"v": 4, "body_b64": "", "headers": []});
        assert_eq!(Envelope::from_payload(&v4), Err(EnvelopeError));
        let v1 = serde_json::json!({"v": 1, "body_hex": "", "headers": []});
        assert_eq!(Envelope::from_payload(&v1), Err(EnvelopeError));
        let bad_name = serde_json::json!({"v": 2, "body_hex": "", "headers": [{"name": "a b", "value_hex": ""}]});
        assert_eq!(Envelope::from_payload(&bad_name), Err(EnvelopeError));
        let e = Envelope {
            body: b"+5215550001111".to_vec(),
            headers: vec![(
                HeaderName::from_static("x-secretish"),
                HeaderValue::from_static("555-value"),
            )],
        };
        let shown = format!("{e:?}");
        assert!(!shown.contains("555"), "{shown}");
        assert!(shown.contains("x-secretish"));
    }
}
