//! Agent and harness evaluation for [Atto Studio](https://github.com/atto-studio).
//!
//! The crate keeps three concerns deliberately separate:
//!
//! * **Fixture isolation**: [`fixture::load_task`] splits a task directory into
//!   a [`fixture::PublicTask`] (the only value a runner receives) and hidden
//!   [`fixture::PrivateChecks`]. [`fixture::render_prompt`] cannot see private
//!   data by construction.
//! * **Outcome scoring**: [`execution::run_case`] records the candidate's claim
//!   in `claimed` but derives `passed` exclusively from executed private checks.
//!   [`score::score`] reports model quality and harness call correctness
//!   separately, and never counts claims.
//! * **Evidence receipts**: [`receipt::Receipt`] seals outcomes, seed,
//!   provider/model versions and the fixture-set digest under a SHA-256 over a
//!   canonical JSON body; [`receipt::verify_receipt`] detects tampering.
//!
//! The crate never contacts a model or executes untrusted code itself: a
//! caller-supplied runner closure produces files and a trace deterministically.
//! This is a mock-benchmark harness, not a live provider integration.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod canonical;
pub mod error;
pub mod execution;
pub mod fixture;
pub mod receipt;
pub mod redact;
pub mod score;

pub use error::EvalError;
pub use execution::{
    run_case, run_with_runner, transcript_from, CaseOutcome, EvalCase, Metrics, RawMetrics,
    RunnerOutput, ToolInvocation, Transcript,
};
pub use fixture::{
    fixture_set_sha256, load_task, render_prompt, CheckResult, ExpectedFile, PrivateChecks,
    PublicFile, PublicTask, TaskFixture,
};
pub use receipt::{verify_receipt, Receipt};
pub use redact::redact_private;
pub use score::{compare, sample_indices, score, EvalRecord, MetricDelta, Score, SplitMix64};
