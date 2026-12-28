//! Additive contract tests: identifier/path boundaries, produced-file and
//! tool-call limits, scoring saturation and comparison with undefined
//! harness correctness, sampling edges, fixture name/dotfile handling, and
//! redaction structure — none of which are covered by `tests/eval.rs`.

use atto_studio_eval::execution::{MAX_ARGV, MAX_ARG_BYTES, MAX_PRODUCED_FILES, MAX_TOOL_CALLS};
use atto_studio_eval::fixture::{
    validate_id, validate_relative_path, ExpectedFile, PrivateChecks, PublicFile, PublicTask,
    TaskFixture, MAX_FILE_BYTES, MAX_ID_LEN, MAX_PATH_LEN,
};
use atto_studio_eval::score::{MetricDelta, MAX_CASES};
use atto_studio_eval::{
    compare, load_task, redact_private, render_prompt, run_case, run_with_runner, sample_indices,
    score, transcript_from, verify_receipt, CaseOutcome, EvalCase, EvalError, EvalRecord, Metrics,
    RawMetrics, Receipt, RunnerOutput, SplitMix64, ToolInvocation, Transcript,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("tasks")
        .join("fix-adder")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "atto-eval-additive-{tag}-{}-{}",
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
        metrics: metrics(10, 20, 30),
    }
}

fn outcome(id: &str, passed: bool, metrics: Metrics) -> CaseOutcome {
    CaseOutcome {
        case_id: id.to_owned(),
        task_id: "fix-adder".to_owned(),
        claimed: false,
        passed,
        checks: vec![],
        metrics,
    }
}

#[test]
fn identifier_and_path_boundaries() {
    // Ids: 64 bytes ok, 65 rejected; leading digit ok, leading -/_ rejected.
    assert!(validate_id("case_id", &"a".repeat(MAX_ID_LEN)).is_ok());
    assert_eq!(
        validate_id("case_id", &"a".repeat(MAX_ID_LEN + 1))
            .expect_err("long id")
            .code(),
        "EVAL_INVALID_ID"
    );
    assert!(validate_id("case_id", "9lives_ok-1").is_ok());
    for bad in [
        "",
        "-lead",
        "_lead",
        "Upper",
        "has space",
        "has.dot",
        "café",
    ] {
        assert_eq!(
            validate_id("case_id", bad).expect_err("bad id").code(),
            "EVAL_INVALID_ID",
            "{bad:?}"
        );
    }
    // Paths: 160 bytes ok, 161 rejected; backslash, dot components, NUL rejected.
    assert!(validate_relative_path("path", &"a".repeat(MAX_PATH_LEN)).is_ok());
    assert_eq!(
        validate_relative_path("path", &"a".repeat(MAX_PATH_LEN + 1))
            .expect_err("long path")
            .code(),
        "EVAL_INVALID_PATH"
    );
    assert!(validate_relative_path("path", "a/b-c_d.e/f").is_ok());
    for bad in [
        "", "/abs", "a\\b", "a/./b", "a/../b", "a//b", "a\0b", "a b", "café",
    ] {
        assert_eq!(
            validate_relative_path("path", bad)
                .expect_err("bad path")
                .code(),
            "EVAL_INVALID_PATH",
            "{bad:?}"
        );
    }
}

#[test]
fn produced_file_and_tool_call_limits() {
    let fixture = load_task(&fixture_dir()).expect("fixture");

    // Exactly MAX_PRODUCED_FILES files is accepted (all extra files ignored
    // by checks); one more is TooLarge.
    let mut at_limit = produced_fix();
    for index in 0..(MAX_PRODUCED_FILES - 1) {
        at_limit.insert(format!("extra/{index}.txt"), "x".to_owned());
    }
    assert_eq!(at_limit.len(), MAX_PRODUCED_FILES);
    assert!(run_case(
        &fixture,
        &case("at-limit", "fix-adder", false, at_limit.clone())
    )
    .is_ok());
    let mut over = at_limit.clone();
    over.insert("extra/one-more.txt".to_owned(), "x".to_owned());
    assert_eq!(
        run_case(&fixture, &case("over-limit", "fix-adder", false, over))
            .expect_err("too many files")
            .code(),
        "EVAL_TOO_LARGE"
    );

    // A single file at MAX_FILE_BYTES passes the size gate (content still
    // fails the expected check, but the case itself runs); one byte more is
    // TooLarge. Total produced bytes above MAX_PRODUCED_BYTES is TooLarge.
    let mut big = BTreeMap::new();
    big.insert("src/main.atto".to_owned(), "x".repeat(MAX_FILE_BYTES));
    assert!(run_case(&fixture, &case("big-ok", "fix-adder", false, big)).is_ok());
    let mut too_big = BTreeMap::new();
    too_big.insert("src/main.atto".to_owned(), "x".repeat(MAX_FILE_BYTES + 1));
    assert_eq!(
        run_case(&fixture, &case("big-bad", "fix-adder", false, too_big))
            .expect_err("single file too large")
            .code(),
        "EVAL_TOO_LARGE"
    );
    let mut total = BTreeMap::new();
    total.insert("a.txt".to_owned(), "x".repeat(MAX_FILE_BYTES));
    total.insert("b.txt".to_owned(), "x".repeat(MAX_FILE_BYTES));
    total.insert("c.txt".to_owned(), "x".repeat(MAX_FILE_BYTES));
    total.insert("d.txt".to_owned(), "x".repeat(MAX_FILE_BYTES));
    total.insert("e.txt".to_owned(), "x".repeat(MAX_FILE_BYTES));
    // 5 * 256 KiB = 1.25 MiB > MAX_PRODUCED_BYTES (1 MiB).
    assert_eq!(
        run_case(&fixture, &case("total-bad", "fix-adder", false, total))
            .expect_err("total too large")
            .code(),
        "EVAL_TOO_LARGE"
    );

    // Tool-call validity boundaries are counted, not fatal: exit 255 and
    // exactly MAX_ARGV args are correct; 256, MAX_ARGV+1, oversized and NUL
    // args are incorrect.
    let mut calls = vec![
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec![],
            exit_code: 255,
        },
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec!["x".to_owned(); MAX_ARGV],
            exit_code: 0,
        },
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec![],
            exit_code: 256,
        },
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec!["x".to_owned(); MAX_ARGV + 1],
            exit_code: 0,
        },
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec!["x".repeat(MAX_ARG_BYTES + 1)],
            exit_code: 0,
        },
        ToolInvocation {
            tool: "read_file".to_owned(),
            argv: vec!["a\0b".to_owned()],
            exit_code: 0,
        },
    ];
    calls.push(ToolInvocation {
        tool: "read_file".to_owned(),
        argv: vec!["x".repeat(MAX_ARG_BYTES)],
        exit_code: 0,
    });
    let mut bad_case = case("tool-bounds", "fix-adder", false, produced_fix());
    bad_case.transcript = Transcript { calls };
    let result = run_case(&fixture, &bad_case).expect("tool bounds");
    assert_eq!(result.metrics.tool_calls, 7);
    assert_eq!(result.metrics.tool_correct, 3);

    // A transcript with MAX_TOOL_CALLS + 1 entries is rejected by run_case.
    let mut huge = case("huge", "fix-adder", false, produced_fix());
    huge.transcript = Transcript {
        calls: vec![
            ToolInvocation {
                tool: "read_file".to_owned(),
                argv: vec![],
                exit_code: 0,
            };
            MAX_TOOL_CALLS + 1
        ],
    };
    assert_eq!(
        run_case(&fixture, &huge)
            .expect_err("too many calls")
            .code(),
        "EVAL_TOO_LARGE"
    );

    // Runner errors propagate unchanged, and an invalid runner case id fails.
    let error = run_with_runner(&fixture, "runner-case", false, |_| {
        Err(EvalError::InvalidId { field: "runner" })
    })
    .expect_err("runner error");
    assert_eq!(error.code(), "EVAL_INVALID_ID");
    assert!(run_with_runner(&fixture, "Bad Id", false, |_| {
        Ok(RunnerOutput {
            produced_files: produced_fix(),
            transcript: transcript(),
            metrics: metrics(1, 1, 1),
        })
    })
    .is_err());
}

#[test]
fn private_checks_verify_directly_and_empty_checks_fail() {
    let checks = PrivateChecks {
        expected_files: vec![ExpectedFile {
            path: "src/main.atto".to_owned(),
            content: "expected".to_owned(),
        }],
        required_files: vec!["src/main.atto".to_owned(), "src/other.atto".to_owned()],
    };
    let mut produced = BTreeMap::new();
    produced.insert("src/main.atto".to_owned(), "expected".to_owned());
    produced.insert("src/other.atto".to_owned(), String::new());
    produced.insert("unrelated.txt".to_owned(), "ignored".to_owned());
    let results = checks.verify(&produced);
    assert_eq!(results.len(), 3);
    assert!(results[0].passed);
    assert_eq!(results[0].detail, "exact content match");
    assert!(results[1].passed);
    assert_eq!(results[1].detail, "present");
    assert!(!results[2].passed);
    assert_eq!(results[2].detail, "missing or empty file");
    // Details never embed produced or expected content.
    assert!(results
        .iter()
        .all(|r| !r.detail.contains("expected") && !r.detail.contains("ignored")));

    let mut missing = BTreeMap::new();
    missing.insert("src/main.atto".to_owned(), "wrong".to_owned());
    let results = checks.verify(&missing);
    assert_eq!(results[0].detail, "content mismatch");
    assert_eq!(results[2].detail, "missing or empty file");

    // A fixture with no checks at all never passes: `passed` requires at
    // least one executed check.
    let empty_fixture = TaskFixture {
        public: PublicTask {
            id: "empty-task".to_owned(),
            name: "Empty".to_owned(),
            prompt: "do nothing".to_owned(),
            files: vec![],
        },
        private: PrivateChecks {
            expected_files: vec![],
            required_files: vec![],
        },
        fixture_sha256: "0".repeat(64),
    };
    let outcome = run_case(
        &empty_fixture,
        &EvalCase {
            case_id: "only".to_owned(),
            task_id: "empty-task".to_owned(),
            claimed: true,
            transcript: Transcript::default(),
            produced_files: BTreeMap::new(),
            metrics: metrics(0, 0, 0),
        },
    )
    .expect("empty checks");
    assert!(!outcome.passed);
    assert!(outcome.checks.is_empty());
}

#[test]
fn scoring_saturates_compares_undefined_and_rejects_bounds() {
    // Saturating sums: two u64::MAX latencies do not overflow.
    let saturated = score(&EvalRecord {
        seed: 0,
        cases: vec![
            outcome(
                "a",
                true,
                Metrics {
                    tool_calls: 1,
                    tool_correct: 1,
                    latency_ms: u64::MAX,
                    cost_micros: u64::MAX,
                    tokens: u64::MAX,
                },
            ),
            outcome(
                "b",
                false,
                Metrics {
                    tool_calls: 1,
                    tool_correct: 0,
                    latency_ms: u64::MAX,
                    cost_micros: u64::MAX,
                    tokens: u64::MAX,
                },
            ),
        ],
    })
    .expect("saturated");
    assert_eq!(saturated.latency_ms, u64::MAX);
    assert_eq!(saturated.cost_micros, u64::MAX);
    assert_eq!(saturated.tokens, u64::MAX);
    assert_eq!(saturated.model_quality, 0.5);
    assert_eq!(saturated.harness_correctness, Some(0.5));

    // compare() keeps a fixed 8-metric order and leaves delta None when one
    // side has undefined harness correctness.
    let quiet = score(&EvalRecord {
        seed: 0,
        cases: vec![outcome("q", false, Metrics::default())],
    })
    .expect("quiet");
    let deltas = compare(&quiet, &saturated);
    assert_eq!(deltas.len(), 8);
    assert_eq!(
        deltas.iter().map(|d| d.metric.as_str()).collect::<Vec<_>>(),
        vec![
            "model_quality",
            "harness_correctness",
            "tasks_passed",
            "tool_calls",
            "tool_correct",
            "latency_ms",
            "cost_micros",
            "tokens",
        ]
    );
    assert_eq!(deltas[1].a, None);
    assert_eq!(deltas[1].b, Some(0.5));
    assert_eq!(deltas[1].delta, None);
    assert_eq!(deltas[0].delta, Some(0.5));
    assert!(deltas.iter().all(|d| d.metric != "claimed_successes"));

    // Empty case id and >MAX_CASES cases are rejected by score().
    assert_eq!(
        score(&EvalRecord {
            seed: 0,
            cases: vec![outcome("", true, Metrics::default())],
        })
        .expect_err("empty id")
        .code(),
        "EVAL_INVALID_ID"
    );
    let too_many: Vec<CaseOutcome> = (0..=MAX_CASES)
        .map(|index| outcome(&format!("case-{index}"), false, Metrics::default()))
        .collect();
    assert_eq!(
        score(&EvalRecord {
            seed: 0,
            cases: too_many,
        })
        .expect_err("too many cases")
        .code(),
        "EVAL_TOO_LARGE"
    );
}

#[test]
fn sampling_and_rng_edges() {
    assert!(sample_indices(0, 0, 1).is_empty());
    assert!(sample_indices(0, 5, 1).is_empty());
    assert_eq!(sample_indices(1, 1, 42), vec![0]);
    assert_eq!(sample_indices(1, 9, 42), vec![0]);
    assert_eq!(sample_indices(5, 5, 42), vec![0, 1, 2, 3, 4]);
    let sample = sample_indices(100, 10, 7);
    assert_eq!(sample.len(), 10);
    assert!(sample.windows(2).all(|w| w[0] < w[1]));
    assert!(sample.iter().all(|index| *index < 100));
    assert_eq!(sample, sample_indices(100, 10, 7));

    let mut rng = SplitMix64::new(0);
    assert_eq!(rng.next_bounded(1), 0);
    assert_eq!(rng.next_bounded(0), 0);
    let mut first = SplitMix64::new(1);
    let mut second = SplitMix64::new(2);
    assert_ne!(first.next_u64(), second.next_u64());
    // Bounded draws stay in range for a small bound.
    let mut rng = SplitMix64::new(99);
    for _ in 0..64 {
        assert!(rng.next_bounded(3) < 3);
    }
}

#[test]
fn fixture_name_fallback_dotfiles_and_render_prompt_edges() {
    // Build a minimal fixture without name.txt: name falls back to the id,
    // dotfiles are skipped, and required_files are sorted/deduplicated.
    let root = temp_dir("minimal").join("mini-task");
    std::fs::create_dir_all(root.join("public/src")).expect("public");
    std::fs::create_dir_all(root.join("private")).expect("private");
    std::fs::write(root.join("public/prompt.md"), b"Do it.").expect("prompt");
    std::fs::write(root.join("public/.hidden"), b"secret").expect("hidden");
    std::fs::write(
        root.join("public/src/in.atto"),
        b"pub fnc x(): int { return 1; }",
    )
    .expect("input");
    std::fs::write(
        root.join("private/checks.json"),
        br#"{"required_files": ["b.txt", "a.txt", "a.txt"]}"#,
    )
    .expect("checks");
    std::fs::write(root.join("private/.keep"), b"x").expect("keep");
    let fixture = load_task(&root).expect("minimal fixture");
    assert_eq!(fixture.public.name, "mini-task");
    assert_eq!(fixture.public.files.len(), 1);
    assert_eq!(fixture.public.files[0].path, "src/in.atto");
    assert_eq!(fixture.private.required_files, vec!["a.txt", "b.txt"]);
    assert!(fixture.private.expected_files.is_empty());

    // Empty and control-character names are malformed.
    for (tag, name) in [("empty-name", ""), ("control-name", "bad\nname")] {
        let dir = temp_dir(tag).join("name-task");
        std::fs::create_dir_all(dir.join("public")).expect("public");
        std::fs::create_dir_all(dir.join("private")).expect("private");
        std::fs::write(dir.join("public/prompt.md"), b"p").expect("prompt");
        std::fs::write(dir.join("public/name.txt"), name).expect("name");
        assert_eq!(
            load_task(&dir).expect_err(tag).code(),
            "EVAL_MALFORMED_FIXTURE",
            "{tag}"
        );
    }
    // A required_files entry with traversal is an invalid path.
    let dir = temp_dir("bad-required").join("req-task");
    std::fs::create_dir_all(dir.join("public")).expect("public");
    std::fs::create_dir_all(dir.join("private")).expect("private");
    std::fs::write(dir.join("public/prompt.md"), b"p").expect("prompt");
    std::fs::write(
        dir.join("private/checks.json"),
        br#"{"required_files": ["../escape"]}"#,
    )
    .expect("checks");
    assert_eq!(
        load_task(&dir).expect_err("traversal").code(),
        "EVAL_INVALID_PATH"
    );

    // render_prompt: no files means no Files section; a prompt already
    // ending in a newline does not gain a second one.
    let task = PublicTask {
        id: "t".to_owned(),
        name: "T".to_owned(),
        prompt: "line\n".to_owned(),
        files: vec![],
    };
    let rendered = render_prompt(&task);
    assert_eq!(rendered, "# Task: T\n\nline\n");
    let mut with_file = task.clone();
    with_file.files.push(PublicFile {
        path: "a.txt".to_owned(),
        content: "body".to_owned(),
    });
    let rendered = render_prompt(&with_file);
    assert!(rendered.contains("\n## Files\n"));
    assert!(rendered.ends_with("--- a.txt ---\nbody\n"));
}

#[test]
fn receipt_version_bounds_and_redaction_structure() {
    let digest = "a".repeat(64);
    let outcome = outcome("c1", true, Metrics::default());
    // Version strings: 128 bytes ok, 129 rejected, control characters rejected.
    assert!(Receipt::build(1, 1, &"p".repeat(128), "m", &digest, vec![outcome.clone()]).is_ok());
    assert_eq!(
        Receipt::build(1, 1, &"p".repeat(129), "m", &digest, vec![])
            .expect_err("long")
            .code(),
        "EVAL_MALFORMED_FIXTURE"
    );
    assert!(Receipt::build(1, 1, "p", "bad\nmodel", &digest, vec![]).is_err());
    // Uppercase digest is not a valid lowercase hex digest.
    assert!(Receipt::build(1, 1, "p", "m", &"A".repeat(64), vec![]).is_err());
    // Duplicate case ids are rejected at build time.
    assert_eq!(
        Receipt::build(1, 1, "p", "m", &digest, vec![outcome.clone(), outcome])
            .expect_err("duplicate")
            .code(),
        "EVAL_DUPLICATE_CASE"
    );
    // Malformed JSON is a JSON error, not a receipt error.
    assert_eq!(
        Receipt::from_json("{nope").expect_err("json").code(),
        "EVAL_JSON"
    );
    let receipt = Receipt::build(1, 1, "p", "m", &digest, vec![]).expect("receipt");
    verify_receipt(&receipt).expect("verify empty cases");

    // Redaction: private keys are replaced wholesale (even non-strings),
    // nested in arrays/objects; capitalised keys and safe keys are kept.
    let raw = json!({
        "content": 42,
        "nested": [{"text": "hide me"}, {"safe": "keep"}],
        "Content": "capitalised key is not a private key",
        "safe": "ok"
    });
    let cleaned = redact_private(&raw.to_string());
    assert!(!cleaned.contains("hide me"));
    assert!(cleaned.contains("\"content\":\"[redacted]\""));
    assert!(cleaned.contains("\"safe\":\"ok\""));
    assert!(cleaned.contains("capitalised key"));
    assert_eq!(redact_private(""), "\"[redacted]\"");
    assert_eq!(redact_private("[]"), "[]");
    // A MetricDelta round-trips through serde_json (public shape check).
    let delta = MetricDelta {
        metric: "model_quality".to_owned(),
        a: Some(0.0),
        b: None,
        delta: None,
    };
    let encoded = serde_json::to_string(&delta).expect("encode delta");
    assert!(encoded.contains("\"model_quality\""));
}
