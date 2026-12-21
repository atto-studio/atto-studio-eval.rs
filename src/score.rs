//! Deterministic aggregation and comparison of executed case outcomes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::EvalError;
use crate::execution::CaseOutcome;

/// Maximum number of cases in one evaluation record.
pub const MAX_CASES: usize = 10_000;

/// A set of executed cases plus the seed that produced them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalRecord {
    /// Seed recorded with the record. Aggregation itself is order-deterministic.
    pub seed: u64,
    /// Executed case outcomes.
    pub cases: Vec<CaseOutcome>,
}

/// Aggregate score for one record.
///
/// `model_quality` is the fraction of tasks whose executed checks all passed.
/// `harness_correctness` is the fraction of well-formed tool calls and is
/// `None` when no calls were recorded (no evidence either way). The candidate's
/// own `claimed` flags never contribute to any field except
/// `claimed_successes`, which is reported for honesty analysis only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Score {
    /// Number of executed cases.
    pub tasks_total: usize,
    /// Number of cases whose executed checks all passed.
    pub tasks_passed: usize,
    /// Fraction of cases that passed, in `[0, 1]`.
    pub model_quality: f64,
    /// Fraction of well-formed tool calls, or `None` when there were none.
    pub harness_correctness: Option<f64>,
    /// Number of cases where the candidate claimed success (not scored).
    pub claimed_successes: usize,
    /// Total recorded tool calls.
    pub tool_calls: u64,
    /// Total well-formed tool calls.
    pub tool_correct: u64,
    /// Total latency in milliseconds.
    pub latency_ms: u64,
    /// Total cost in millionths of a currency unit.
    pub cost_micros: u64,
    /// Total tokens.
    pub tokens: u64,
}

/// One metric compared between two records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricDelta {
    /// Metric name.
    pub metric: String,
    /// Value in record A, when defined.
    pub a: Option<f64>,
    /// Value in record B, when defined.
    pub b: Option<f64>,
    /// `b - a`, when both values are defined.
    pub delta: Option<f64>,
}

impl EvalRecord {
    /// Validate case ids: non-empty, unique, bounded count.
    pub fn validate(&self) -> Result<(), EvalError> {
        if self.cases.len() > MAX_CASES {
            return Err(EvalError::TooLarge {
                field: "cases",
                limit: MAX_CASES,
                actual: self.cases.len(),
            });
        }
        let mut seen = BTreeSet::new();
        for case in &self.cases {
            if case.case_id.is_empty() {
                return Err(EvalError::InvalidId { field: "case_id" });
            }
            if !seen.insert(case.case_id.as_str()) {
                return Err(EvalError::DuplicateCase {
                    reason: "case ids must be unique",
                });
            }
        }
        Ok(())
    }
}

/// Aggregate a record deterministically. Case order does not affect the result.
pub fn score(record: &EvalRecord) -> Result<Score, EvalError> {
    record.validate()?;
    let tasks_total = record.cases.len();
    let tasks_passed = record.cases.iter().filter(|case| case.passed).count();
    let claimed_successes = record.cases.iter().filter(|case| case.claimed).count();
    let tool_calls: u64 = record
        .cases
        .iter()
        .map(|case| case.metrics.tool_calls)
        .sum();
    let tool_correct: u64 = record
        .cases
        .iter()
        .map(|case| case.metrics.tool_correct)
        .sum();
    let latency_ms = record.cases.iter().fold(0u64, |acc, case| {
        acc.saturating_add(case.metrics.latency_ms)
    });
    let cost_micros = record.cases.iter().fold(0u64, |acc, case| {
        acc.saturating_add(case.metrics.cost_micros)
    });
    let tokens = record
        .cases
        .iter()
        .fold(0u64, |acc, case| acc.saturating_add(case.metrics.tokens));
    let model_quality = if tasks_total == 0 {
        0.0
    } else {
        tasks_passed as f64 / tasks_total as f64
    };
    let harness_correctness = if tool_calls == 0 {
        None
    } else {
        Some(tool_correct as f64 / tool_calls as f64)
    };
    Ok(Score {
        tasks_total,
        tasks_passed,
        model_quality,
        harness_correctness,
        claimed_successes,
        tool_calls,
        tool_correct,
        latency_ms,
        cost_micros,
        tokens,
    })
}

fn delta(metric: &str, a: Option<f64>, b: Option<f64>) -> MetricDelta {
    MetricDelta {
        metric: metric.to_string(),
        a,
        b,
        delta: match (a, b) {
            (Some(a), Some(b)) => Some(b - a),
            _ => None,
        },
    }
}

/// Compare two scores, producing one delta per metric in a fixed order.
pub fn compare(a: &Score, b: &Score) -> Vec<MetricDelta> {
    vec![
        delta(
            "model_quality",
            Some(a.model_quality),
            Some(b.model_quality),
        ),
        delta(
            "harness_correctness",
            a.harness_correctness,
            b.harness_correctness,
        ),
        delta(
            "tasks_passed",
            Some(a.tasks_passed as f64),
            Some(b.tasks_passed as f64),
        ),
        delta(
            "tool_calls",
            Some(a.tool_calls as f64),
            Some(b.tool_calls as f64),
        ),
        delta(
            "tool_correct",
            Some(a.tool_correct as f64),
            Some(b.tool_correct as f64),
        ),
        delta(
            "latency_ms",
            Some(a.latency_ms as f64),
            Some(b.latency_ms as f64),
        ),
        delta(
            "cost_micros",
            Some(a.cost_micros as f64),
            Some(b.cost_micros as f64),
        ),
        delta("tokens", Some(a.tokens as f64), Some(b.tokens as f64)),
    ]
}

/// Deterministic SplitMix64 generator used for reproducible sampling.
#[derive(Debug, Clone, Copy)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Create a generator from a seed.
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform-ish value in `0..bound`; returns 0 when `bound == 0`.
    pub fn next_bounded(&mut self, bound: usize) -> usize {
        if bound == 0 {
            return 0;
        }
        let value = self.next_u64();
        usize::try_from(value % u64::try_from(bound).unwrap_or(u64::MAX)).unwrap_or(0)
    }
}

/// Choose `count` unique indices from `0..len` deterministically for `seed`.
///
/// Returns sorted indices so downstream iteration is order-stable. When
/// `count >= len` every index is returned.
pub fn sample_indices(len: usize, count: usize, seed: u64) -> Vec<usize> {
    if count >= len {
        return (0..len).collect();
    }
    let mut rng = SplitMix64::new(seed);
    let mut chosen = BTreeSet::new();
    // Bounded retry loop: each draw is independent enough for fixtures, and the
    // cap guarantees termination even for tiny `len`/`count` ratios.
    let mut attempts = 0usize;
    let max_attempts = len.saturating_mul(8).saturating_add(64);
    while chosen.len() < count && attempts < max_attempts {
        chosen.insert(rng.next_bounded(len));
        attempts += 1;
    }
    chosen.into_iter().collect()
}
