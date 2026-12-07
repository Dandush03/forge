//! The job payload: a request's exact bytes and its allow-listed headers.
//!
//! Forge stores job payloads as JSON, and a body or a header value is
//! arbitrary bytes, so both are carried as lower-case hex. Hex is lossless
//! for every byte sequence and decodes back to the identical bytes; it costs
//! twice the size in the row, which is only held until delivery. Header
//! names are lower case, in the order they were received. The relay never
//! parses the body.
//!
//! ```json
//! {"v": 2, "body_hex": "7b226f626a656374223a…",
//!  "headers": [{"name": "content-type", "value_hex": "6170…"},
//!              {"name": "x-signature", "value_hex": "7368…"}]}
//! ```

use axum::http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};

use crate::codec::{decode_hex, encode_hex};

/// Version tag of the payload layout.
pub const ENVELOPE_VERSION: u8 = 2;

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

#[derive(Serialize, Deserialize)]
struct Wire {
    v: u8,
    body_hex: String,
    headers: Vec<WireHeader>,
}

#[derive(Serialize, Deserialize)]
struct WireHeader {
    name: String,
    value_hex: String,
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

    /// The JSON job payload for this request.
    #[must_use]
    pub fn to_payload(&self) -> serde_json::Value {
        let wire = Wire {
            v: ENVELOPE_VERSION,
            body_hex: encode_hex(&self.body),
            headers: self
                .headers
                .iter()
                .map(|(n, v)| WireHeader {
                    name: n.as_str().to_owned(),
                    value_hex: encode_hex(v.as_bytes()),
                })
                .collect(),
        };
        serde_json::to_value(wire).unwrap_or(serde_json::Value::Null)
    }

    /// Decode a job payload written by [`Self::to_payload`].
    pub fn from_payload(payload: serde_json::Value) -> Result<Self, EnvelopeError> {
        let wire: Wire = serde_json::from_value(payload).map_err(|_| EnvelopeError)?;
        if wire.v != ENVELOPE_VERSION {
            return Err(EnvelopeError);
        }
        let headers = wire
            .headers
            .into_iter()
            .map(|h| {
                let name = HeaderName::from_bytes(h.name.as_bytes()).map_err(|_| EnvelopeError)?;
                let value = decode_hex(&h.value_hex)
                    .and_then(|b| HeaderValue::from_bytes(&b).ok())
                    .ok_or(EnvelopeError)?;
                Ok((name, value))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            body: decode_hex(&wire.body_hex).ok_or(EnvelopeError)?,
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
        assert_eq!(e.to_payload()["v"], 2);
        assert_eq!(Envelope::from_payload(e.to_payload()), Ok(e));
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
            Envelope::from_payload(serde_json::json!({})),
            Err(EnvelopeError)
        );
        let bad = serde_json::json!({"v": 2, "body_hex": "zz", "headers": []});
        assert_eq!(Envelope::from_payload(bad), Err(EnvelopeError));
        let v1 = serde_json::json!({"v": 1, "body_hex": "", "headers": []});
        assert_eq!(Envelope::from_payload(v1), Err(EnvelopeError));
        let bad_name = serde_json::json!({"v": 2, "body_hex": "", "headers": [{"name": "a b", "value_hex": ""}]});
        assert_eq!(Envelope::from_payload(bad_name), Err(EnvelopeError));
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
