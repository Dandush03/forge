//! How a route authenticates its requests, and its optional `GET`
//! handshake.
//!
//! The kinds are generic mechanisms; a provider's header names, prefixes,
//! encodings and handshake parameters are all configuration. Nothing in the
//! relay knows about a particular provider.
//!
//! | kind | accepts a request when |
//! |------|------------------------|
//! | [`Verifier::HmacSha256`] | `header` is `prefix` + the HMAC-SHA256 of the exact body under the secret, in `hex` or `base64` (e.g. `X-Signature: sha256=<hex>`) |
//! | [`Verifier::Bearer`] | `Authorization: Bearer <token>` equals the configured token |
//! | [`Verifier::None`] | always — only with `allow_unauthenticated = true` |
//!
//! Every comparison is constant time.

use axum::http::{HeaderMap, HeaderName, header};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::codec::{decode_hex, encode_base64, encode_hex};
use crate::config::Secret;

type HmacSha256 = Hmac<Sha256>;

/// How an HMAC signature header spells the MAC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureEncoding {
    /// Hex digits, either case.
    Hex,
    /// Standard base64; trailing `=` padding is optional.
    Base64,
}

/// A route's request authentication. `Debug` never shows a secret.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Verifier {
    /// HMAC-SHA256 of the exact body, in one request header.
    HmacSha256 {
        /// The signature header (exactly one value must be present).
        header: HeaderName,
        /// Text before the MAC, e.g. `sha256=`; may be empty.
        prefix: String,
        /// How the MAC is spelled.
        encoding: SignatureEncoding,
        /// The HMAC key.
        secret: Secret,
    },
    /// A shared token in `Authorization: Bearer <token>`.
    Bearer {
        /// The expected token.
        token: Secret,
    },
    /// No authentication. Only valid with `allow_unauthenticated = true`.
    None,
}

impl Verifier {
    /// The configuration name of this kind.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::HmacSha256 { .. } => "hmac_sha256",
            Self::Bearer { .. } => "bearer",
            Self::None => "none",
        }
    }

    /// Whether a request with these headers and exact body is authentic.
    #[must_use]
    pub fn verify(&self, headers: &HeaderMap, body: &[u8]) -> bool {
        match self {
            Self::HmacSha256 {
                header,
                prefix,
                encoding,
                secret,
            } => single_value(headers, header)
                .and_then(|v| v.strip_prefix(prefix.as_str()))
                .is_some_and(|given| hmac_matches(secret, *encoding, given, body)),
            Self::Bearer { token } => single_value(headers, &header::AUTHORIZATION)
                .and_then(|v| {
                    v.strip_prefix("Bearer ")
                        .or_else(|| v.strip_prefix("bearer "))
                })
                .is_some_and(|given| tokens_match(given.as_bytes(), token.expose().as_bytes())),
            Self::None => true,
        }
    }

    /// The header value an HMAC sender would attach to `body`, or `None` for
    /// other kinds. Used by the tests and the rehearsal tooling.
    #[must_use]
    pub fn sign(&self, body: &[u8]) -> Option<String> {
        let Self::HmacSha256 {
            prefix,
            encoding,
            secret,
            ..
        } = self
        else {
            return None;
        };
        let mac = hmac_sha256(secret.expose().as_bytes(), body);
        Some(match encoding {
            SignatureEncoding::Hex => format!("{prefix}{}", encode_hex(&mac)),
            SignatureEncoding::Base64 => format!("{prefix}{}", encode_base64(&mac)),
        })
    }
}

/// A route's `GET` handshake: a provider proves it controls the endpoint by
/// asking the relay to echo a value back.
///
/// Every parameter name and value is configuration; the relay knows no
/// provider's spelling.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Challenge {
    /// Echo one query parameter as `text/plain` when the required
    /// parameters hold their configured values and the token parameter
    /// equals the configured token (constant time). Each parameter it reads
    /// must appear exactly once.
    QueryEcho {
        /// Parameters that must be present, each with this exact value.
        require: Vec<(String, String)>,
        /// The parameter carrying the token.
        token_param: String,
        /// The expected token.
        token: Secret,
        /// The parameter whose value is answered.
        echo_param: String,
    },
}

impl Challenge {
    /// The configuration name of this kind.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::QueryEcho { .. } => "query_echo",
        }
    }

    /// The body to answer `query` with (its decoded `name=value` pairs, in
    /// order), or `None` to refuse (`403`).
    #[must_use]
    pub fn answer(&self, query: &[(String, String)]) -> Option<String> {
        match self {
            Self::QueryEcho {
                require,
                token_param,
                token,
                echo_param,
            } => {
                let required_ok = require
                    .iter()
                    .all(|(name, value)| only_param(query, name) == Some(value.as_str()));
                let token_ok = only_param(query, token_param)
                    .is_some_and(|t| tokens_match(t.as_bytes(), token.expose().as_bytes()));
                only_param(query, echo_param)
                    .filter(|echo| required_ok && token_ok && !echo.is_empty())
                    .map(str::to_owned)
            }
        }
    }
}

/// The one value of query parameter `name`. Absent or repeated is `None`.
fn only_param<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut values = query.iter().filter(|(k, _)| k == name);
    let (_, first) = values.next()?;
    if values.next().is_some() {
        return None;
    }
    Some(first.as_str())
}

/// The one value of `name`, as text. Absent, repeated or non-text is `None`.
fn single_value<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?;
    if values.next().is_some() {
        return None;
    }
    first.to_str().ok()
}

fn hmac_matches(secret: &Secret, encoding: SignatureEncoding, given: &str, body: &[u8]) -> bool {
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.expose().as_bytes()) else {
        return false;
    };
    mac.update(body);
    match encoding {
        SignatureEncoding::Hex => decode_hex(given).is_some_and(|g| mac.verify_slice(&g).is_ok()),
        SignatureEncoding::Base64 => {
            let expected = encode_base64(&mac.finalize().into_bytes());
            let expected = expected.trim_end_matches('=');
            let given = given.trim_end_matches('=');
            expected.len() == given.len() && bool::from(expected.as_bytes().ct_eq(given.as_bytes()))
        }
    }
}

/// HMAC-SHA256 of `body` under `key`.
#[must_use]
pub fn hmac_sha256(key: &[u8], body: &[u8]) -> Vec<u8> {
    // HMAC takes keys of any length; the error arm is unreachable in practice
    // and yields a MAC that verifies against nothing.
    HmacSha256::new_from_slice(key).map_or_else(
        |_| Vec::new(),
        |mut mac| {
            mac.update(body);
            mac.finalize().into_bytes().to_vec()
        },
    )
}

/// Constant-time equality of two secrets of possibly different lengths.
///
/// Both sides are hashed first, so neither the content nor the length of
/// the configured value leaks through timing.
#[must_use]
pub fn tokens_match(given: &[u8], configured: &[u8]) -> bool {
    Sha256::digest(given)
        .as_slice()
        .ct_eq(Sha256::digest(configured).as_slice())
        .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test assertions")]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const SIG: &str = "x-signature";

    fn signed() -> Verifier {
        Verifier::HmacSha256 {
            header: HeaderName::from_static(SIG),
            prefix: "sha256=".to_owned(),
            encoding: SignatureEncoding::Hex,
            secret: Secret::new("s3cret"),
        }
    }

    fn with(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn a_prefixed_hex_signature_made_with_the_secret_verifies() {
        let body = br#"{"event":"created","items":[]}"#;
        let v = signed();
        let sig = v.sign(body).unwrap();
        assert!(sig.starts_with("sha256="));
        assert!(v.verify(&with(&[(SIG, &sig)]), body));
        let upper = sig.to_uppercase().replace("SHA256=", "sha256=");
        assert!(v.verify(&with(&[(SIG, &upper)]), body));
    }

    #[test]
    fn wrong_secret_body_shape_or_repeated_header_is_rejected() {
        let body = b"{}";
        let v = signed();
        let sig = v.sign(body).unwrap();
        let other = Verifier::HmacSha256 {
            header: HeaderName::from_static(SIG),
            prefix: "sha256=".to_owned(),
            encoding: SignatureEncoding::Hex,
            secret: Secret::new("other"),
        };
        assert!(!other.verify(&with(&[(SIG, &sig)]), body));
        assert!(!v.verify(&with(&[(SIG, &sig)]), b"{} "));
        assert!(!v.verify(&HeaderMap::new(), body));
        for bad in [
            "sha256=zz",
            "sha256=abcd",
            sig.trim_start_matches("sha256="),
            &sig.replace("sha256=", "sha1="),
        ] {
            assert!(!v.verify(&with(&[(SIG, bad)]), body), "{bad}");
        }
        let twice = with(&[(SIG, &sig), (SIG, &sig)]);
        assert!(!v.verify(&twice, body));
    }

    #[test]
    fn base64_signatures_verify_with_or_without_padding() {
        let v = Verifier::HmacSha256 {
            header: HeaderName::from_static("x-mac"),
            prefix: String::new(),
            encoding: SignatureEncoding::Base64,
            secret: Secret::new("k"),
        };
        let body = b"payload";
        let sig = v.sign(body).unwrap();
        assert!(sig.ends_with('='), "a 32-byte MAC pads once: {sig}");
        assert!(v.verify(&with(&[("x-mac", &sig)]), body));
        assert!(v.verify(&with(&[("x-mac", sig.trim_end_matches('='))]), body));
        assert!(!v.verify(&with(&[("x-mac", &sig)]), b"other"));
        assert!(!v.verify(&with(&[("x-mac", "")]), body));
    }

    #[test]
    fn bearer_compares_the_token() {
        let v = Verifier::Bearer {
            token: Secret::new("route-token"),
        };
        assert!(v.verify(&with(&[("authorization", "Bearer route-token")]), b""));
        assert!(!v.verify(&with(&[("authorization", "Bearer route-tokeN")]), b""));
        assert!(!v.verify(&with(&[("authorization", "route-token")]), b""));
        assert!(!v.verify(&HeaderMap::new(), b""));
        assert_eq!(v.sign(b""), None);
        assert!(!format!("{v:?}").contains("route-token"));
    }

    /// A dotted-parameter subscribe handshake, as some providers spell it,
    /// expressed purely as configuration.
    fn dotted_handshake() -> Challenge {
        Challenge::QueryEcho {
            require: vec![("handshake.mode".to_owned(), "subscribe".to_owned())],
            token_param: "handshake.verify_token".to_owned(),
            token: Secret::new("vt"),
            echo_param: "handshake.challenge".to_owned(),
        }
    }

    fn query(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn query_echo_answers_the_echo_param_when_required_params_and_token_match() {
        let c = dotted_handshake();
        assert_eq!(c.kind(), "query_echo");
        let ok = [
            ("handshake.mode", "subscribe"),
            ("handshake.verify_token", "vt"),
            ("handshake.challenge", "42"),
        ];
        assert_eq!(c.answer(&query(&ok)), Some("42".into()));
        let mut extra = query(&ok);
        extra.push(("unrelated".to_owned(), "x".to_owned()));
        assert_eq!(
            c.answer(&extra),
            Some("42".into()),
            "other params are ignored"
        );
        for bad in [
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.verify_token", "no"),
                ("handshake.challenge", "42"),
            ][..],
            &[
                ("handshake.mode", "unsubscribe"),
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", "42"),
            ],
            &[
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", "42"),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.challenge", "42"),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.verify_token", "vt"),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", ""),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", "1"),
                ("handshake.challenge", "2"),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.verify_token", "vt"),
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", "1"),
            ],
            &[
                ("handshake.mode", "subscribe"),
                ("handshake.mode", "x"),
                ("handshake.verify_token", "vt"),
                ("handshake.challenge", "1"),
            ],
        ] {
            assert_eq!(c.answer(&query(bad)), None, "{bad:?}");
        }
        assert!(!format!("{c:?}").contains("\"vt\""));
    }

    #[test]
    fn query_echo_without_required_params_needs_only_the_token() {
        let c = Challenge::QueryEcho {
            require: Vec::new(),
            token_param: "token".to_owned(),
            token: Secret::new("t0ken"),
            echo_param: "echo".to_owned(),
        };
        assert_eq!(
            c.answer(&query(&[("token", "t0ken"), ("echo", "abc")])),
            Some("abc".into())
        );
        assert_eq!(
            c.answer(&query(&[("token", "t0ke"), ("echo", "abc")])),
            None
        );
    }

    #[test]
    fn tokens_compare_by_value() {
        assert!(tokens_match(b"abc", b"abc"));
        assert!(!tokens_match(b"abc", b"abd"));
        assert!(!tokens_match(b"abc", b"abcd"));
        assert!(!tokens_match(b"", b"abc"));
    }
}
