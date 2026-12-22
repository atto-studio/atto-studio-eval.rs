# Additive notes — eval

Branch: `additive-tests-docs-2026-12-20` (from `main`).

## What was added

- `tests/additive_contracts.rs` — 7 new public-API-only tests (9 → 16 total
  passing under `cargo test --all-targets --all-features`):
  - `identifier_and_path_boundaries` — id/path length caps at and beyond the
    limit, leading-digit ids, backslash/dot/NUL rejection.
  - `produced_file_and_tool_call_limits` — `MAX_PRODUCED_FILES` / single-file
    / total-bytes limits, tool-call validity boundaries (exit 255, `MAX_ARGV`,
    arg size, NUL), `MAX_TOOL_CALLS + 1` rejection, runner error propagation.
  - `private_checks_verify_directly_and_empty_checks_fail` — direct
    `PrivateChecks::verify` details (exact match / present / missing-or-empty /
    content mismatch), no content leakage in details, empty-checks fixture
    never passes.
  - `scoring_saturates_compares_undefined_and_rejects_bounds` — saturating
    metric sums, `compare` 8-metric order with `None` delta for undefined
    harness correctness, empty-id and `MAX_CASES + 1` rejection.
  - `sampling_and_rng_edges` — `sample_indices` empty/full/singleton cases,
    determinism, `SplitMix64` bounded draws.
  - `fixture_name_fallback_dotfiles_and_render_prompt_edges` — name fallback
    to id, dotfile skipping, required-files sort/dedup, malformed names,
    traversal in `required_files`, `render_prompt` without files / trailing
    newline handling.
  - `receipt_version_bounds_and_redaction_structure` — receipt version length
    and control-character bounds, uppercase digest rejection, duplicate case
    ids, JSON error code, redaction of private keys (including non-strings
    and nested values), `MetricDelta` serde shape.
- `fixtures/additive/double.atto` — standalone additive fixture following
  the existing syntax (`use namespace double; pub fnc twice(value: int):
  int { return value * 2; }`), alongside the `fix-adder` task fixtures.

No existing file was modified; only the new test file and fixture were
added. No dependencies were added and no Python was used.

## Remaining gaps

- **Windows: NOT_EXECUTED.** Fixture loading, scoring and receipts are
  platform-independent Rust, but no Windows host was available to execute
  the suite there; path handling is tested with POSIX-style separators only.
- **Licensing pending.** Fixtures carry no license metadata and the harness
  does not check task/fixture licensing.
- **`publish = false`.** The crate is not published to crates.io.

## Future work

1. Add a second task fixture under `fixtures/tasks/` (with `prompt.md`,
   `name.txt`, public/private sources and `checks.json`) exercising a
   multi-file expected-content check, and use `fixtures/additive/double.atto`
   as its public input.
2. Execute the suite on a Windows host to close the NOT_EXECUTED gap,
   especially for path-separator and fixture-loading behaviour.
3. Add receipt verification coverage for tampered `fixture_sha256` and
   reordered cases, and decide whether `compare` should surface
   `claimed_successes` as a ninth metric.
