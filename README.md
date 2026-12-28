# atto-studio-eval.rs

Agent and harness evaluation for [Atto Studio](https://github.com/atto-studio), a native Rust IDE and model-independent AI coding harness.

## Status

> Status: local hardened mock-benchmark and evaluation harness with public/private fixture isolation and sealed receipts. Nothing is published; Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.

## Implementation status

- Fixture loader splits tasks into `PublicTask` (the only value a runner sees) and hidden `PrivateChecks`; prompt rendering cannot access private data.
- Caller-supplied deterministic runner closure produces candidate files and trace; the crate does not contact a model or execute untrusted code itself.
- Scoring computes model quality and harness call correctness separately from executed private checks; candidate claims never count as passes.
- SHA-256 sealed receipts over canonical JSON detect tampering; fixture-set digest covers private content.
- `fixtures/tasks/fix-adder/{public,private}` fixtures exercised by tests.

## Build and test

Use a current stable Rust toolchain (verified with rustc/cargo 1.98.0):

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

## Verification record

- Date: 2026-12-20
- Platform: macOS 26.6.2 arm64 (Apple Silicon)
- Toolchain: rustc 1.98.0 (88d9e12ae 2026-08-18), cargo 1.98.0 (797e8a9bc 2026-08-05)
- Implementation revision: `b4b120ba1246bb0ab6cd82fdd0722490057c9b6e` (this README status update is the following documentation-only commit)
- Source audit: no `LICENSE` file added (licensing pending); `#![forbid(unsafe_code)]`; crate lints deny `clippy::all` and `missing_docs`; shell-interpolation greps clean; `src` has no `unwrap`/`expect` (test code uses `expect` only in tests).
- Evidence labels: `VERIFIED` = command executed locally with the stated outcome; `FAILED` = executed and failed (none at final verification); `NOT_EXECUTED` = not run or not available.

| Check | Outcome |
| --- | --- |
| Formatting: `cargo fmt --all -- --check` | VERIFIED (pass) |
| Lints: `cargo clippy --all-targets --all-features -- -D warnings` | VERIFIED (pass) |
| Tests: `cargo test --all-targets --all-features` | VERIFIED (9 passed, 0 failed) |
| `attoc --check` on `fixtures/tasks/fix-adder/public/src/input.atto` | NOT_EXECUTED standalone: module file has no `main()` entrypoint |
| `attoc --check` on `fixtures/tasks/fix-adder/private/src/main.atto` | NOT_EXECUTED standalone: references `math.atto`, which is produced by the candidate at evaluation time |
| GitHub Actions CI on `ubuntu-latest` | VERIFIED (run 50699879218 passed for revision `deb7a782386129b06c5eaeb8313f7773eb1e305e`) |
| Windows builds/tests | NOT_EXECUTED (no Windows runner configured) |

## Known limitations and non-claims

- Mock-benchmark harness only: no live provider integration, no model API calls and no CLI are implemented.
- Eval fixtures are not standalone compilable Atto programs; standalone compiler verification is NOT_EXECUTED.
- Linux CI passed on GitHub Actions; Windows and other non-host platforms are NOT_EXECUTED.


## Scope and ownership

Measures task outcomes separately from model claims.

## Planned capabilities

- Deterministic fixtures and model/provider comparisons
- Tool correctness, cost and latency metrics
- Reproducible scoring and evidence receipts

## Security and correctness requirements

Separate model quality from harness correctness; prevent fixture leakage, record seeds and provider versions, and redact private source.

## Qualification criteria

Run known positive and negative fixtures; verify scoring reproducibility and report uncertainty. Record exact revisions, commands, platform and actual outcomes. Unexecuted checks remain NOT_EXECUTED.

## First implementation milestone

Run a mock benchmark with known pass/fail outcomes and reproducible scoring.

## Ecosystem

- [Desktop IDE](https://github.com/atto-studio/atto-studio.rs): first-class source, agent chat and terminal tabs.
- [Harness](https://github.com/atto-studio/atto-harness.rs) and [agent runtime](https://github.com/atto-studio/atto-agent.rs): reusable headless execution.
- [Protocol](https://github.com/atto-studio/atto-studio-protocol.rs): versioned internal contracts.
- [Atto language and tooling](https://github.com/atto-lang): canonical syntax, compiler, indexing and developer services.

## Engineering principles

Local-first, model-independent, explicit permissions, bounded resources, recoverable state and reproducible evidence. Keep desktop components in one Rust workspace. Target macOS, Linux and Windows where applicable; platform support must be demonstrated by tests.

## Development roadmap

1. Establish repository documentation (this pass).
2. Define interfaces, architecture, fixtures and minimal buildable scaffolding.
3. Implement and qualify the first milestone with executable positive and negative tests.

## Contributing

Use focused pull requests with tests and documented limitations. Do not claim support without execution evidence. Licensing and contribution policies will be established separately. Public visibility is not a license grant. Report suspected vulnerabilities privately to maintainers; a dedicated disclosure channel is pending. Never commit credentials or private source.
