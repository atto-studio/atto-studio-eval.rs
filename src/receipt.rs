//! Tamper-evident evidence receipts.
//!
//! A receipt covers all executed case outcomes plus provenance (seed, clock,
//! provider/model versions and the fixture set digest). The digest is computed
//! over a canonical JSON encoding with sorted object keys, so any field change
//! invalidates verification.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::canonical::canonical_json;
use crate::error::EvalError;
use crate::execution::CaseOutcome;
use crate::redact::redact_private;
use crate::score::{EvalRecord, MAX_CASES};

/// Receipt schema version understood by this build.
pub const SCHEMA_VERSION: &str = "atto-studio-eval/receipt/1";
/// Maximum length of provider/model version strings.
pub const MAX_VERSION_BYTES: usize = 128;

/// Evidence receipt for one evaluation run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    /// Schema version.
    pub schema_version: String,
    /// Seed recorded for reproducibility.
    pub seed: u64,
    /// Generation time in Unix milliseconds. Injected by the caller so tests are
    /// fixed.
    pub generated_at_ms: u64,
    /// Provider version string (bounded).
    pub provider_version: String,
    /// Model version string (bounded).
    pub model_version: String,
    /// SHA-256 of the fixture set.
    pub fixture_set_sha256: String,
    /// Executed case results.
    pub cases: Vec<CaseOutcome>,
    /// SHA-256 over the canonical receipt body (all fields above).
    pub receipt_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn is_lower_hex_64(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_version(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_VERSION_BYTES && !value.chars().any(char::is_control)
}

/// Constant-time equality for hex digests. Length differences are not secret.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

impl Receipt {
    /// Build and seal a receipt.
    ///
    /// `generated_at_ms` is supplied by the caller (never read from the system
    /// clock here) so tests and reproducibility checks are deterministic.
    pub fn build(
        seed: u64,
        generated_at_ms: u64,
        provider_version: &str,
        model_version: &str,
        fixture_set_sha256: &str,
        cases: Vec<CaseOutcome>,
    ) -> Result<Self, EvalError> {
        if !valid_version(provider_version) {
            return Err(EvalError::MalformedFixture {
                reason: "invalid provider version",
            });
        }
        if !valid_version(model_version) {
            return Err(EvalError::MalformedFixture {
                reason: "invalid model version",
            });
        }
        if !is_lower_hex_64(fixture_set_sha256) {
            return Err(EvalError::MalformedFixture {
                reason: "fixture set digest must be 64 lowercase hex characters",
            });
        }
        let record = EvalRecord {
            seed,
            cases: cases.clone(),
        };
        record.validate()?;
        let mut receipt = Self {
            schema_version: SCHEMA_VERSION.to_string(),
            seed,
            generated_at_ms,
            provider_version: provider_version.to_string(),
            model_version: model_version.to_string(),
            fixture_set_sha256: fixture_set_sha256.to_string(),
            cases,
            receipt_sha256: String::new(),
        };
        receipt.receipt_sha256 = sha256_hex(&receipt.canonical_body_bytes());
        Ok(receipt)
    }

    /// Canonical receipt body (everything except `receipt_sha256`).
    pub fn canonical_body_bytes(&self) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.remove("receipt_sha256");
        }
        canonical_json(&value).into_bytes()
    }

    /// Canonical body with the timestamp removed, for determinism comparisons.
    pub fn canonical_body_bytes_excluding_timestamp(&self) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Value::Object(map) = &mut value {
            map.remove("receipt_sha256");
            map.remove("generated_at_ms");
        }
        canonical_json(&value).into_bytes()
    }

    /// Recompute the expected digest from the current body.
    pub fn recompute_sha256(&self) -> String {
        sha256_hex(&self.canonical_body_bytes())
    }

    /// Serialize the sealed receipt.
    pub fn to_json(&self) -> Result<String, EvalError> {
        serde_json::to_string(self).map_err(|_| EvalError::Json {
            operation: "serialize receipt",
        })
    }

    /// Parse a receipt from JSON and validate its structure.
    pub fn from_json(text: &str) -> Result<Self, EvalError> {
        let receipt: Self = serde_json::from_str(text).map_err(|_| EvalError::Json {
            operation: "parse receipt",
        })?;
        receipt.validate()?;
        Ok(receipt)
    }

    /// Validate structure without verifying the digest.
    pub fn validate(&self) -> Result<(), EvalError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(EvalError::InvalidReceipt {
                reason: "unsupported schema version",
            });
        }
        if !valid_version(&self.provider_version) || !valid_version(&self.model_version) {
            return Err(EvalError::InvalidReceipt {
                reason: "invalid version field",
            });
        }
        if !is_lower_hex_64(&self.fixture_set_sha256) || !is_lower_hex_64(&self.receipt_sha256) {
            return Err(EvalError::InvalidReceipt {
                reason: "invalid digest field",
            });
        }
        if self.cases.len() > MAX_CASES {
            return Err(EvalError::InvalidReceipt {
                reason: "too many cases",
            });
        }
        EvalRecord {
            seed: self.seed,
            cases: self.cases.clone(),
        }
        .validate()
    }

    /// Redacted JSON view for logs. Not verifiable: the digest covers the
    /// unredacted body.
    pub fn to_redacted_json(&self) -> Result<String, EvalError> {
        let json = self.to_json()?;
        Ok(redact_private(&json))
    }
}

/// Verify a receipt's digest in constant time.
///
/// Returns [`EvalError::InvalidReceipt`] when the schema is unknown, a field is
/// out of bounds, or the digest does not match the body.
pub fn verify_receipt(receipt: &Receipt) -> Result<(), EvalError> {
    receipt.validate()?;
    let expected = receipt.recompute_sha256();
    if constant_time_eq(&expected, &receipt.receipt_sha256) {
        Ok(())
    } else {
        Err(EvalError::InvalidReceipt {
            reason: "digest mismatch",
        })
    }
}
