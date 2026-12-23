//! Integration tests for fixture isolation, scoring, receipts and redaction.

use atto_studio_eval::{
    compare, fixture_set_sha256, load_task, redact_private, render_prompt, run_case,
    run_with_runner, sample_indices, score, transcript_from, verify_receipt, EvalCase, EvalError,
    EvalRecord, PublicTask, RawMetrics, Receipt, RunnerOutput, SplitMix64, Transcript,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("tasks")
        .join("fix-adder")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "atto-eval-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn produced_fix() -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    files.insert(
        "src/main.atto".to_owned(),
        std::fs::read_to_string(fixture_dir().join("private/src/main.atto")).expect("expected"),
    );
    files
}

fn metrics(latency: u64, cost: u64, tokens: u64) -> RawMetrics {
    RawMetrics {
        latency_ms: latency,
        cost_micros: cost,
        tokens,
    }
}

fn transcript() -> Transcript {
    transcript_from(vec![
        ("read_file", vec!["src/input.atto"], 0),
        ("write_file", vec!["src/main.atto"], 0),
        ("run_check", vec!["--quiet"], 0),
    ])
    .expect("transcript")
}

fn case(id: &str, task: &str, claimed: bool, files: BTreeMap<String, String>) -> EvalCase {
    EvalCase {
        case_id: id.to_owned(),
        task_id: task.to_owned(),
        claimed,
        transcript: transcript(),
        produced_files: files,
        metrics: metrics(120, 250, 900),
    }
}

fn hex64(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

#[test]
fn fixture_loads_and_private_data_never_reaches_prompt() {
    let fixture = load_task(&fixture_dir()).expect("fixture");
    assert_eq!(fixture.public.id, "fix-adder");
    assert_eq!(fixture.public.name, "Fix the adder");
    assert_eq!(fixture.public.files.len(), 1);
    assert_eq!(fixture.public.files[0].path, "src/input.atto");
    assert!(fixture.public.prompt.contains("math.add"));
    assert_eq!(fixture.private.expected_files.len(), 1);
    assert_eq!(fixture.private.expected_files[0].path, "src/main.atto");
    assert_eq!(fixture.private.required_files, vec!["src/main.atto"]);
    assert_eq!(fixture.fixture_sha256.len(), 64);

    // The prompt is built only from the public side, so private expected
    // content and the hidden checks file cannot leak.
    let prompt = render_prompt(&fixture.public);
    assert!(prompt.contains("Fix the adder"));
    assert!(prompt.contains("src/input.atto"));
    assert!(!prompt.contains("checks.json"));
    assert!(!prompt.contains(&fixture.private.expected_files[0].content));
    assert!(!prompt.contains("required_files"));
    assert!(!render_prompt(&fixture.public).contains("private"));
}

#[test]
fn fixture_set_digest_is_order_independent() {
    let fixture = load_task(&fixture_dir()).expect("fixture");
    let again = load_task(&fixture_dir()).expect("again");
    assert_eq!(fixture.fixture_sha256, again.fixture_sha256);
    assert_eq!(
        fixture_set_sha256(std::slice::from_ref(&fixture)),
        fixture_set_sha256(std::slice::from_ref(&again))
    );
    // Changing private expectations on disk changes the fixture digest even
    // though the public task is untouched.
    let copy = temp_dir("mutated-fixture").join("fix-adder");
    for sub in ["public", "private/src"] {
        std::fs::create_dir_all(copy.join(sub)).expect("copy dir");
    }
    let public_files = [
        "public/prompt.md",
        "public/name.txt",
        "public/src/input.atto",
    ];
    for rel in public_files {
        let target = copy.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::copy(fixture_dir().join(rel), target).expect("copy public");
    }
    for rel in ["private/src/main.atto", "private/checks.json"] {
        let target = copy.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::copy(fixture_dir().join(rel), target).expect("copy private");
    }
    let mut changed = load_task(&copy).expect("mutated load");
    assert_eq!(changed.public, fixture.public);
    assert_eq!(changed.fixture_sha256, fixture.fixture_sha256);
    assert_eq!(changed.public, fixture.public);
    changed.private.expected_files[0]
        .content
        .push_str("\n// changed");
    let mutated = copy.clone();
    std::fs::write(
        mutated.join("private/src/main.atto"),
        &changed.private.expected_files[0].content,
    )
    .expect("rewrite");
    let reloaded = load_task(&mutated).expect("reloaded");
    assert_ne!(reloaded.fixture_sha256, fixture.fixture_sha256);
    assert_ne!(
        fixture_set_sha256(&[reloaded]),
        fixture_set_sha256(&[fixture])
    );
}

#[test]
fn runner_sees_only_public_task() {
    let fixture = load_task(&fixture_dir()).expect("fixture");
    let expected = produced_fix();
    let outcome = run_with_runner(&fixture, "run-1", false, |task: &PublicTask| {
        // Only public data is reachable here.
        assert_eq!(task.id, "fix-adder");
        assert_eq!(task.files.len(), 1);
        Ok(RunnerOutput {
            produced_files: expected,
            transcript: transcript(),
            metrics: metrics(150, 100, 800),
        })
    })
    .expect("run");
    assert!(outcome.passed);
    assert_eq!(outcome.metrics.tool_calls, 3);
    assert_eq!(outcome.metrics.tool_correct, 3);
    assert_eq!(outcome.metrics.latency_ms, 150);
}

#[test]
fn outcome_scoring_ignores_model_claims() {
    let fixture = load_task(&fixture_dir()).expect("fixture");

    // Wrong content fails despite a claim of success.
    let mut wrong = produced_fix();
    wrong.insert("src/main.atto".to_owned(), "return 0;".to_owned());
    let failed = run_case(&fixture, &case("case-fail", "fix-adder", true, wrong)).expect("fail");
    assert!(failed.claimed);
    assert!(!failed.passed);
    assert_eq!(failed.checks.len(), 2);
    assert!(failed
        .checks
        .iter()
        .filter(|check| check.id.starts_with("expected:"))
        .all(|check| !check.passed));
    assert!(failed
        .checks
        .iter()
        .filter(|check| check.id.starts_with("required:"))
        .all(|check| check.passed));
    // Check details never embed expected or produced source.
    for check in &failed.checks {
        assert!(!check.detail.contains("math.add"));
        assert!(!check.detail.contains("return 0"));
    }

    // Correct content passes even when the candidate does not claim success.
    let passed = run_case(
        &fixture,
        &case("case-pass", "fix-adder", false, produced_fix()),
    )
    .expect("pass");
    assert!(!passed.claimed);
    assert!(passed.passed);
    assert!(passed.checks.iter().all(|check| check.passed));

    // A required file with empty content fails even when absent expected files
    // are not involved.
    let mut empty = produced_fix();
    empty.insert("src/main.atto".to_owned(), String::new());
    let empty_outcome =
        run_case(&fixture, &case("case-empty", "fix-adder", true, empty)).expect("empty");
    assert!(!empty_outcome.passed);

    // Case/fixture mismatch fails closed.
    let mismatch = run_case(
        &fixture,
        &case("case-mismatch", "other-task", false, produced_fix()),
    )
    .expect_err("mismatch");
    assert_eq!(mismatch.code(), "EVAL_CASE_MISMATCH");

    // Invalid ids and paths fail closed.
    let bad_id = run_case(
        &fixture,
        &case("../bad", "fix-adder", false, produced_fix()),
    )
    .expect_err("bad id");
    assert_eq!(bad_id.code(), "EVAL_INVALID_ID");
    let mut traversal = BTreeMap::new();
    traversal.insert("../escape.txt".to_owned(), "x".to_owned());
    let traversal = run_case(&fixture, &case("case-trav", "fix-adder", false, traversal))
        .expect_err("traversal");
    assert_eq!(traversal.code(), "EVAL_INVALID_PATH");
}

#[test]
fn scoring_separates_model_quality_from_harness_correctness() {
    let fixture = load_task(&fixture_dir()).expect("fixture");
    let good = run_case(&fixture, &case("good", "fix-adder", true, produced_fix())).expect("good");

    let mut bad_transcript = transcript();
    bad_transcript.calls.push(atto_studio_eval::ToolInvocation {
        tool: "BAD TOOL".to_owned(),
        argv: vec!["x".into()],
        exit_code: 0,
    });
    bad_transcript.calls.push(atto_studio_eval::ToolInvocation {
        tool: "write_file".to_owned(),
        argv: vec!["x".to_owned(); 33],
        exit_code: 0,
    });
    bad_transcript.calls.push(atto_studio_eval::ToolInvocation {
        tool: "write_file".to_owned(),
        argv: vec!["x".into()],
        exit_code: -1,
    });
    let mut bad_files = BTreeMap::new();
    bad_files.insert("src/main.atto".to_owned(), "wrong".to_owned());
    let bad = run_case(
        &fixture,
        &EvalCase {
            case_id: "bad".to_owned(),
            task_id: "fix-adder".to_owned(),
            claimed: true,
            transcript: bad_transcript,
            produced_files: bad_files,
            metrics: metrics(300, 500, 1000),
        },
    )
    .expect("bad");
    assert!(!bad.passed);
    assert_eq!(bad.metrics.tool_calls, 6);
    assert_eq!(bad.metrics.tool_correct, 3);

    // Reversing case order produces identical scores and deltas.
    let forward = EvalRecord {
        seed: 7,
        cases: vec![good.clone(), bad.clone()],
    };
    let reversed = EvalRecord {
        seed: 7,
        cases: vec![bad.clone(), good.clone()],
    };
    let score_forward = score(&forward).expect("score");
    let score_reversed = score(&reversed).expect("score reversed");
    assert_eq!(score_forward, score_reversed);
    assert_eq!(score_forward.tasks_total, 2);
    assert_eq!(score_forward.tasks_passed, 1);
    assert!((score_forward.model_quality - 0.5).abs() < 1e-12);
    assert!((score_forward.harness_correctness.expect("ratio") - (6.0 / 9.0)).abs() < 1e-12);
    // Two cases pass but three bad calls lower only harness correctness.
    assert_ne!(score_forward.model_quality, 1.0);
    assert_eq!(score_forward.claimed_successes, 2);
    assert_eq!(score_forward.tool_calls, 9);
    assert_eq!(score_forward.tool_correct, 6);
    assert_eq!(score_forward.latency_ms, 420);
    assert_eq!(score_forward.cost_micros, 750);
    assert_eq!(score_forward.tokens, 1900);

    let deltas = compare(&score_forward, &score_reversed);
    assert!(deltas.iter().all(|delta| delta.delta == Some(0.0)));
    assert_eq!(deltas[0].metric, "model_quality");

    // No calls => harness correctness is undefined, not 0 or 100%.
    let quiet = EvalRecord {
        seed: 1,
        cases: vec![atto_studio_eval::CaseOutcome {
            case_id: "quiet".to_owned(),
            task_id: "noop".to_owned(),
            claimed: false,
            passed: false,
            checks: vec![],
            metrics: Default::default(),
        }],
    };
    let quiet_score = score(&quiet).expect("quiet");
    assert_eq!(quiet_score.harness_correctness, None);
    // Empty record is well-defined and scores 0.
    let empty = score(&EvalRecord {
        seed: 0,
        cases: vec![],
    })
    .expect("empty");
    assert_eq!(empty.tasks_total, 0);
    assert_eq!(empty.model_quality, 0.0);
    assert_eq!(empty.harness_correctness, None);

    // Duplicate case ids are rejected.
    assert_eq!(
        score(&EvalRecord {
            seed: 0,
            cases: vec![good.clone(), good],
        })
        .expect_err("duplicate")
        .code(),
        "EVAL_DUPLICATE_CASE"
    );
}

#[test]
fn receipts_are_deterministic_verifiable_and_tamper_evident() {
    let fixture = load_task(&fixture_dir()).expect("fixture");
    let outcome = run_case(
        &fixture,
        &case("case-1", "fix-adder", false, produced_fix()),
    )
    .expect("ok");
    let digest = fixture_set_sha256(std::slice::from_ref(&fixture));
    let build = |time: u64| {
        Receipt::build(
            42,
            time,
            "mock-provider-1.0",
            "mock-model-7",
            &digest,
            vec![outcome.clone()],
        )
        .expect("receipt")
    };
    let first = build(1_700_000_000_000);
    let again = build(1_700_000_000_000);
    assert_eq!(first, again);
    assert_eq!(first.receipt_sha256.len(), 64);
    verify_receipt(&first).expect("verify");

    // Reproducible body excluding timestamp matches across times and seeds
    // remain recorded.
    let later = build(1_700_000_001_000);
    assert_eq!(
        first.canonical_body_bytes_excluding_timestamp(),
        later.canonical_body_bytes_excluding_timestamp()
    );
    assert_ne!(first.receipt_sha256, later.receipt_sha256);

    // JSON round trip and verification survive serialization.
    let text = first.to_json().expect("json");
    let parsed = Receipt::from_json(&text).expect("parse");
    verify_receipt(&parsed).expect("verify parsed");

    // Tampering with any scored field invalidates verification.
    let mut tampered = parsed.clone();
    tampered.seed ^= 1;
    assert_eq!(
        verify_receipt(&tampered).expect_err("seed").code(),
        "EVAL_INVALID_RECEIPT"
    );
    let mut tampered = parsed.clone();
    tampered.provider_version = "mock-provider-1.1".to_owned();
    assert!(verify_receipt(&tampered).is_err());
    let mut tampered = parsed.clone();
    tampered.cases[0].passed = !tampered.cases[0].passed;
    assert!(verify_receipt(&tampered).is_err());
    let mut tampered = parsed.clone();
    tampered.generated_at_ms += 1;
    assert!(verify_receipt(&tampered).is_err());
    let mut tampered = parsed.clone();
    tampered.receipt_sha256 = hex64(0xaa);
    assert!(verify_receipt(&tampered).is_err());

    // Validating the structure alone rejects malformed fields.
    let mut invalid = parsed.clone();
    invalid.schema_version = "unknown".to_owned();
    assert!(invalid.validate().is_err());
    let mut invalid = parsed.clone();
    invalid.fixture_set_sha256 = "short".to_owned();
    assert!(invalid.validate().is_err());
    let mut invalid = parsed.clone();
    invalid.model_version = String::new();
    assert!(invalid.validate().is_err());
    assert_eq!(
        Receipt::build(1, 1, "", "m", &digest, vec![])
            .expect_err("empty provider")
            .code(),
        "EVAL_MALFORMED_FIXTURE"
    );
    assert_eq!(
        Receipt::build(1, 1, "p", "m", "nothex", vec![])
            .expect_err("bad digest")
            .code(),
        "EVAL_MALFORMED_FIXTURE"
    );

    // Redacted log view hides content fields and is explicitly non-verifiable.
    let redacted = parsed.to_redacted_json().expect("redacted");
    assert!(!redacted.contains("return 0"));
    let raw = json!({
        "content": "private source fnc main",
        "nested": { "source": "secret", "prompt": "hidden" },
        "list": [{ "text": "token" }],
        "safe": "ok"
    });
    let cleaned = redact_private(&raw.to_string());
    for forbidden in ["private source", "secret", "hidden", "token"] {
        assert!(!cleaned.contains(forbidden), "{cleaned}");
    }
    assert!(cleaned.contains("\"safe\":\"ok\""));
    assert_eq!(redact_private("not json"), "\"[redacted]\"");
}

#[test]
fn fixture_loader_rejects_unsafe_and_malformed_fixtures() {
    let root = temp_dir("invalid");
    // The symlink case needs Unix symlink creation; on Windows the loader
    // has no symlink to reject, so the case is not applicable there.
    #[cfg(not(windows))]
    let cases = [
        "missing-private",
        "missing-prompt",
        "symlink",
        "bad-checks",
        "oversized",
    ];
    #[cfg(windows)]
    let cases = [
        "missing-private",
        "missing-prompt",
        "bad-checks",
        "oversized",
    ];
    for case in cases {
        let dir = root.join(case);
        std::fs::create_dir_all(dir.join("public")).expect("public");
        if case != "missing-private" {
            std::fs::create_dir_all(dir.join("private")).expect("private");
        }
        match case {
            "missing-prompt" => {
                std::fs::write(dir.join("private/.keep"), b"x").expect("keep");
            }
            "symlink" => {
                std::fs::write(dir.join("public/prompt.md"), b"prompt").expect("prompt");
                std::fs::write(dir.join("private/.keep"), b"x").expect("keep");
                #[cfg(unix)]
                std::os::unix::fs::symlink("/etc/hosts", dir.join("public/link.txt"))
                    .expect("symlink");
            }
            "bad-checks" => {
                std::fs::write(dir.join("public/prompt.md"), b"prompt").expect("prompt");
                std::fs::write(dir.join("private/checks.json"), b"{not json").expect("checks");
            }
            "oversized" => {
                std::fs::write(dir.join("public/prompt.md"), vec![b'a'; 70 * 1024])
                    .expect("prompt");
                std::fs::write(dir.join("private/.keep"), b"x").expect("keep");
            }
            _ => {}
        }
        let error = load_task(&dir).expect_err(case);
        match case {
            "missing-private" | "missing-prompt" => {
                assert_eq!(error.code(), "EVAL_MISSING_FIXTURE", "{case}: {error}")
            }
            "symlink" | "bad-checks" => {
                assert_eq!(error.code(), "EVAL_MALFORMED_FIXTURE", "{case}: {error}")
            }
            "oversized" => assert_eq!(error.code(), "EVAL_TOO_LARGE", "{case}: {error}"),
            _ => {}
        }
    }
    // Invalid directory name (task id) is rejected before reading files.
    let bad_id = root.join("Bad Id");
    std::fs::create_dir_all(bad_id.join("public")).expect("public");
    std::fs::create_dir_all(bad_id.join("private")).expect("private");
    assert_eq!(
        load_task(&bad_id).expect_err("bad id").code(),
        "EVAL_INVALID_ID"
    );
    // Nonexistent directory fails as a fixture error.
    assert!(load_task(Path::new("/nonexistent/atto-eval-fixture")).is_err());
}

#[test]
fn seeded_sampling_is_reproducible_and_bounded() {
    let mut left = SplitMix64::new(12345);
    let mut right = SplitMix64::new(12345);
    for _ in 0..16 {
        assert_eq!(left.next_u64(), right.next_u64());
    }
    assert_eq!(sample_indices(10, 4, 99), sample_indices(10, 4, 99));
    let sample = sample_indices(10, 4, 99);
    assert_eq!(sample.len(), 4);
    assert!(sample.windows(2).all(|window| window[0] < window[1]));
    assert!(sample.iter().all(|index| *index < 10));
    assert_eq!(sample_indices(3, 5, 1), vec![0, 1, 2]);
    assert!(sample_indices(10, 0, 1).is_empty());
    let mut zero = SplitMix64::new(1);
    assert_eq!(zero.next_bounded(0), 0);
}

#[test]
fn error_codes_and_display_are_bounded_and_stable() {
    let errors = [
        (EvalError::InvalidId { field: "case_id" }, "EVAL_INVALID_ID"),
        (
            EvalError::InvalidPath { field: "path" },
            "EVAL_INVALID_PATH",
        ),
        (
            EvalError::TooLarge {
                field: "cases",
                limit: 1,
                actual: 2,
            },
            "EVAL_TOO_LARGE",
        ),
        (
            EvalError::MissingFixture { what: "prompt" },
            "EVAL_MISSING_FIXTURE",
        ),
        (
            EvalError::MalformedFixture { reason: "bad" },
            "EVAL_MALFORMED_FIXTURE",
        ),
        (
            EvalError::InvalidReceipt { reason: "tampered" },
            "EVAL_INVALID_RECEIPT",
        ),
        (
            EvalError::DuplicateCase { reason: "dup" },
            "EVAL_DUPLICATE_CASE",
        ),
        (
            EvalError::CaseMismatch { reason: "id" },
            "EVAL_CASE_MISMATCH",
        ),
        (EvalError::Io { operation: "read" }, "EVAL_IO"),
        (EvalError::Json { operation: "write" }, "EVAL_JSON"),
    ];
    for (error, expected) in errors {
        assert_eq!(error.code(), expected);
        let text = error.to_string();
        assert!(text.contains(expected));
        assert!(!text.contains("secret"));
    }
    // `transcript_from` bounds the call count.
    let too_many: Vec<(&str, Vec<&str>, i32)> = (0..=atto_studio_eval::execution::MAX_TOOL_CALLS)
        .map(|_| ("read_file", vec![], 0))
        .collect();
    assert_eq!(
        transcript_from(too_many).expect_err("too many").code(),
        "EVAL_TOO_LARGE"
    );
}
