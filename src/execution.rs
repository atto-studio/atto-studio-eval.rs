//! Deterministic case execution and outcome capture.
//!
//! A case submits a transcript (tool trace) and/or the files a candidate
//! produced. Outcome success is derived exclusively from executed private
//! checks. A model's own success claim is recorded in `claimed` and is never
//! used for scoring.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::EvalError;
use crate::fixture::{
    validate_id, validate_relative_path, CheckResult, PublicTask, TaskFixture, MAX_FILE_BYTES,
};

/// Maximum tool calls recorded in one transcript.
pub const MAX_TOOL_CALLS: usize = 4096;
/// Maximum argv length for a single tool call.
pub const MAX_ARGV: usize = 32;
/// Maximum length of a single argv element or tool name.
pub const MAX_ARG_BYTES: usize = 4096;
/// Maximum number of produced files accepted for verification.
pub const MAX_PRODUCED_FILES: usize = 64;
/// Maximum total produced bytes accepted for verification.
pub const MAX_PRODUCED_BYTES: usize = 1024 * 1024;

/// One recorded tool invocation from a candidate trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInvocation {
    /// Tool name (lowercase identifier).
    pub tool: String,
    /// Argument vector (argv only; never a shell string).
    pub argv: Vec<String>,
    /// Observed or simulated exit code. Negative values denote signals.
    pub exit_code: i32,
}

/// A submitted tool trace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transcript {
    /// Recorded invocations in order.
    pub calls: Vec<ToolInvocation>,
}

/// Cost and latency metrics supplied by the caller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawMetrics {
    /// Wall-clock latency in milliseconds.
    pub latency_ms: u64,
    /// Monetary cost in millionths of a currency unit.
    pub cost_micros: u64,
    /// Token count.
    pub tokens: u64,
}

/// Input to one evaluation case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalCase {
    /// Validated case identifier, unique within a record.
    pub case_id: String,
    /// Task id this case targets.
    pub task_id: String,
    /// The candidate's own claim of success. Recorded, never scored.
    pub claimed: bool,
    /// Submitted tool trace.
    pub transcript: Transcript,
    /// Files produced by the candidate (relative path -> UTF-8 content).
    pub produced_files: BTreeMap<String, String>,
    /// Cost and latency metrics.
    pub metrics: RawMetrics,
}

/// Metrics measured during execution.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metrics {
    /// Number of tool calls in the transcript.
    pub tool_calls: u64,
    /// Number of well-formed tool calls (harness correctness numerator).
    pub tool_correct: u64,
    /// Wall-clock latency in milliseconds.
    pub latency_ms: u64,
    /// Monetary cost in millionths of a currency unit.
    pub cost_micros: u64,
    /// Token count.
    pub tokens: u64,
}

/// Outcome of executing one case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseOutcome {
    /// Validated case identifier.
    pub case_id: String,
    /// Task id the case targeted.
    pub task_id: String,
    /// The candidate's claim, recorded for honesty analysis only.
    pub claimed: bool,
    /// True only when every executed check passed and at least one ran.
    pub passed: bool,
    /// Executed private check results.
    pub checks: Vec<CheckResult>,
    /// Measured metrics.
    pub metrics: Metrics,
}

/// Output returned by a runner closure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerOutput {
    /// Files produced by the candidate.
    pub produced_files: BTreeMap<String, String>,
    /// Tool trace emitted by the runner.
    pub transcript: Transcript,
    /// Cost and latency metrics.
    pub metrics: RawMetrics,
}

fn validate_produced(produced: &BTreeMap<String, String>) -> Result<(), EvalError> {
    if produced.len() > MAX_PRODUCED_FILES {
        return Err(EvalError::TooLarge {
            field: "produced_files",
            limit: MAX_PRODUCED_FILES,
            actual: produced.len(),
        });
    }
    let mut total = 0usize;
    for (path, content) in produced {
        validate_relative_path("produced_path", path)?;
        if content.len() > MAX_FILE_BYTES {
            return Err(EvalError::TooLarge {
                field: "produced_file",
                limit: MAX_FILE_BYTES,
                actual: content.len(),
            });
        }
        total = total.saturating_add(content.len());
        if total > MAX_PRODUCED_BYTES {
            return Err(EvalError::TooLarge {
                field: "produced_total",
                limit: MAX_PRODUCED_BYTES,
                actual: total,
            });
        }
    }
    Ok(())
}

fn tool_call_is_valid(call: &ToolInvocation) -> bool {
    if validate_id("tool_name", &call.tool).is_err() {
        return false;
    }
    if call.argv.len() > MAX_ARGV {
        return false;
    }
    if call
        .argv
        .iter()
        .any(|arg| arg.len() > MAX_ARG_BYTES || arg.contains('\0'))
    {
        return false;
    }
    call.exit_code >= 0 && call.exit_code <= 255
}

fn count_metrics(transcript: &Transcript, raw: RawMetrics) -> Result<Metrics, EvalError> {
    if transcript.calls.len() > MAX_TOOL_CALLS {
        return Err(EvalError::TooLarge {
            field: "tool_calls",
            limit: MAX_TOOL_CALLS,
            actual: transcript.calls.len(),
        });
    }
    let correct = transcript
        .calls
        .iter()
        .filter(|call| tool_call_is_valid(call))
        .count();
    Ok(Metrics {
        tool_calls: u64::try_from(transcript.calls.len()).unwrap_or(u64::MAX),
        tool_correct: u64::try_from(correct).unwrap_or(u64::MAX),
        latency_ms: raw.latency_ms,
        cost_micros: raw.cost_micros,
        tokens: raw.tokens,
    })
}

fn finish_case(
    fixture: &TaskFixture,
    case_id: &str,
    claimed: bool,
    produced: &BTreeMap<String, String>,
    transcript: &Transcript,
    raw: RawMetrics,
) -> Result<CaseOutcome, EvalError> {
    validate_id("case_id", case_id)?;
    validate_produced(produced)?;
    let checks = fixture.private.verify(produced);
    let passed = !checks.is_empty() && checks.iter().all(|check| check.passed);
    Ok(CaseOutcome {
        case_id: case_id.to_string(),
        task_id: fixture.public.id.clone(),
        claimed,
        passed,
        checks,
        metrics: count_metrics(transcript, raw)?,
    })
}

/// Execute a submitted case against a loaded fixture.
///
/// The case's `claimed` flag is copied through untouched. `passed` is derived
/// only from executed private checks.
pub fn run_case(fixture: &TaskFixture, case: &EvalCase) -> Result<CaseOutcome, EvalError> {
    if case.task_id != fixture.public.id {
        return Err(EvalError::CaseMismatch {
            reason: "case task_id does not match fixture",
        });
    }
    finish_case(
        fixture,
        &case.case_id,
        case.claimed,
        &case.produced_files,
        &case.transcript,
        case.metrics,
    )
}

/// Execute a case through a caller-supplied runner.
///
/// The runner receives only the [`PublicTask`], mirroring the prompt boundary.
pub fn run_with_runner<F>(
    fixture: &TaskFixture,
    case_id: &str,
    claimed: bool,
    runner: F,
) -> Result<CaseOutcome, EvalError>
where
    F: FnOnce(&PublicTask) -> Result<RunnerOutput, EvalError>,
{
    let output = runner(&fixture.public)?;
    finish_case(
        fixture,
        case_id,
        claimed,
        &output.produced_files,
        &output.transcript,
        output.metrics,
    )
}

/// Build a transcript from raw `(tool, argv, exit_code)` tuples.
pub fn transcript_from(calls: Vec<(&str, Vec<&str>, i32)>) -> Result<Transcript, EvalError> {
    if calls.len() > MAX_TOOL_CALLS {
        return Err(EvalError::TooLarge {
            field: "tool_calls",
            limit: MAX_TOOL_CALLS,
            actual: calls.len(),
        });
    }
    let mut out = Vec::with_capacity(calls.len());
    for (tool, argv, exit_code) in calls {
        out.push(ToolInvocation {
            tool: tool.to_string(),
            argv: argv.into_iter().map(str::to_string).collect(),
            exit_code,
        });
    }
    Ok(Transcript { calls: out })
}
