//! Structured, bounded errors with stable codes.

use std::fmt;

/// Errors produced by the evaluation framework.
///
/// Messages never embed raw file contents, credentials or unbounded attacker
/// data; they only carry field names, limits and short validated identifiers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    /// An identifier (task id, case id, tool name, check id) is malformed.
    InvalidId {
        /// Name of the field that failed validation.
        field: &'static str,
    },
    /// A relative file path is malformed, absolute, over-long or contains `..`.
    InvalidPath {
        /// Name of the field that failed validation.
        field: &'static str,
    },
    /// A size or count bound was exceeded.
    TooLarge {
        /// Field or collection that exceeded its bound.
        field: &'static str,
        /// Configured limit.
        limit: usize,
        /// Observed size (saturated).
        actual: usize,
    },
    /// A required fixture file is missing.
    MissingFixture {
        /// Stable description of the missing item.
        what: &'static str,
    },
    /// A fixture file or JSON document is syntactically or semantically invalid.
    MalformedFixture {
        /// Short, bounded reason.
        reason: &'static str,
    },
    /// The receipt is structurally invalid or its digest does not verify.
    InvalidReceipt {
        /// Short, bounded reason.
        reason: &'static str,
    },
    /// The same case id appears more than once where uniqueness is required.
    DuplicateCase {
        /// Short, bounded reason.
        reason: &'static str,
    },
    /// The evaluated case does not match the fixture it claims to target.
    CaseMismatch {
        /// Short, bounded reason.
        reason: &'static str,
    },
    /// Underlying I/O failure, reported without embedding file contents.
    Io {
        /// Stable operation description.
        operation: &'static str,
    },
    /// JSON (de)serialization failure.
    Json {
        /// Stable operation description.
        operation: &'static str,
    },
}

impl EvalError {
    /// Stable machine-readable error code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidId { .. } => "EVAL_INVALID_ID",
            Self::InvalidPath { .. } => "EVAL_INVALID_PATH",
            Self::TooLarge { .. } => "EVAL_TOO_LARGE",
            Self::MissingFixture { .. } => "EVAL_MISSING_FIXTURE",
            Self::MalformedFixture { .. } => "EVAL_MALFORMED_FIXTURE",
            Self::InvalidReceipt { .. } => "EVAL_INVALID_RECEIPT",
            Self::DuplicateCase { .. } => "EVAL_DUPLICATE_CASE",
            Self::CaseMismatch { .. } => "EVAL_CASE_MISMATCH",
            Self::Io { .. } => "EVAL_IO",
            Self::Json { .. } => "EVAL_JSON",
        }
    }
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId { field } => {
                write!(f, "{}: invalid identifier in field '{field}'", self.code())
            }
            Self::InvalidPath { field } => {
                write!(f, "{}: invalid path in field '{field}'", self.code())
            }
            Self::TooLarge {
                field,
                limit,
                actual,
            } => write!(
                f,
                "{}: field '{field}' has size {actual}, limit is {limit}",
                self.code()
            ),
            Self::MissingFixture { what } => {
                write!(f, "{}: missing fixture item '{what}'", self.code())
            }
            Self::MalformedFixture { reason } => {
                write!(f, "{}: malformed fixture ({reason})", self.code())
            }
            Self::InvalidReceipt { reason } => {
                write!(f, "{}: invalid receipt ({reason})", self.code())
            }
            Self::DuplicateCase { reason } => {
                write!(f, "{}: duplicate case ({reason})", self.code())
            }
            Self::CaseMismatch { reason } => {
                write!(f, "{}: case mismatch ({reason})", self.code())
            }
            Self::Io { operation } => write!(f, "{}: I/O failure during {operation}", self.code()),
            Self::Json { operation } => {
                write!(f, "{}: JSON failure during {operation}", self.code())
            }
        }
    }
}

impl std::error::Error for EvalError {}
