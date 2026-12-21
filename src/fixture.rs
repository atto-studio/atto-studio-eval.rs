//! Deterministic task fixtures split into public inputs and private checks.
//!
//! A fixture is a directory:
//!
//! ```text
//! <task>/
//!   public/
//!     prompt.md        (required, the task prompt)
//!     name.txt         (optional, human readable task name)
//!     ...              (visible input files)
//!   private/
//!     checks.json      (optional, `{ "required_files": ["..."] }`)
//!     ...              (hidden expected output files)
//! ```
//!
//! The loader returns [`PublicTask`] and [`PrivateChecks`] as separate values.
//! [`render_prompt`] accepts only a [`PublicTask`], so private content is
//! structurally unable to reach a model prompt.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::EvalError;

/// Maximum prompt size in bytes.
pub const MAX_PROMPT_BYTES: usize = 64 * 1024;
/// Maximum size of a single public or private file in bytes.
pub const MAX_FILE_BYTES: usize = 256 * 1024;
/// Maximum number of files per public or private tree.
pub const MAX_FILES: usize = 64;
/// Maximum total bytes read from one fixture.
pub const MAX_TOTAL_BYTES: usize = 1024 * 1024;
/// Maximum identifier length.
pub const MAX_ID_LEN: usize = 64;
/// Maximum relative path length.
pub const MAX_PATH_LEN: usize = 160;
/// Maximum directory recursion depth inside a fixture.
pub const MAX_WALK_DEPTH: usize = 4;

/// One visible input file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicFile {
    /// Validated relative path.
    pub path: String,
    /// UTF-8 file content.
    pub content: String,
}

/// Everything a model is allowed to see for one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicTask {
    /// Validated task identifier.
    pub id: String,
    /// Human readable name (derived from `public/name.txt` or the id).
    pub name: String,
    /// Bounded prompt text.
    pub prompt: String,
    /// Visible input files (excluding `prompt.md` and `name.txt`).
    pub files: Vec<PublicFile>,
}

/// One hidden expected output file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedFile {
    /// Validated relative path the produced file must have.
    pub path: String,
    /// Exact expected UTF-8 content.
    pub content: String,
}

/// Hidden verification material. Never rendered into a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateChecks {
    /// Expected output files, exact content match.
    pub expected_files: Vec<ExpectedFile>,
    /// Files that must exist in the produced output.
    pub required_files: Vec<String>,
}

/// Result of one executed verification check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// Stable check identifier.
    pub id: String,
    /// Whether the check passed.
    pub passed: bool,
    /// Bounded, non-sensitive detail (never includes expected content).
    pub detail: String,
}

/// A fully loaded fixture with public and private parts kept apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskFixture {
    /// Public, model-visible task.
    pub public: PublicTask,
    /// Private verification material.
    pub private: PrivateChecks,
    /// SHA-256 over the normalized fixture content.
    pub fixture_sha256: String,
}

#[derive(Debug, Deserialize)]
struct ChecksFile {
    #[serde(default)]
    required_files: Vec<String>,
}

/// Validate an identifier: lowercase alphanumerics, `-` and `_`, starting with
/// an alphanumeric, 1..=[`MAX_ID_LEN`] bytes.
pub fn validate_id(field: &'static str, id: &str) -> Result<(), EvalError> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return Err(EvalError::InvalidId { field });
    }
    let mut chars = id.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit() => {}
        _ => return Err(EvalError::InvalidId { field }),
    }
    if !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') {
        return Err(EvalError::InvalidId { field });
    }
    Ok(())
}

/// Validate a relative fixture path: no absolute prefix, no `..` component, no
/// NUL, bounded length and a conservative charset.
pub fn validate_relative_path(field: &'static str, path: &str) -> Result<(), EvalError> {
    if path.is_empty() || path.len() > MAX_PATH_LEN || path.starts_with('/') || path.contains('\0')
    {
        return Err(EvalError::InvalidPath { field });
    }
    for component in path.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err(EvalError::InvalidPath { field });
        }
        let ok = component
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
        if !ok {
            return Err(EvalError::InvalidPath { field });
        }
    }
    Ok(())
}

fn read_bounded(path: &Path, limit: usize, field: &'static str) -> Result<Vec<u8>, EvalError> {
    let metadata = fs::metadata(path).map_err(|_| EvalError::Io {
        operation: "read fixture metadata",
    })?;
    let declared = usize::try_from(metadata.len()).unwrap_or(usize::MAX);
    if declared > limit {
        return Err(EvalError::TooLarge {
            field,
            limit,
            actual: declared,
        });
    }
    let file = fs::File::open(path).map_err(|_| EvalError::Io {
        operation: "open fixture file",
    })?;
    let mut buffer = Vec::new();
    file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut buffer)
        .map_err(|_| EvalError::Io {
            operation: "read fixture file",
        })?;
    if buffer.len() > limit {
        return Err(EvalError::TooLarge {
            field,
            limit,
            actual: buffer.len(),
        });
    }
    Ok(buffer)
}

fn walk(
    root: &Path,
    prefix: &str,
    depth: usize,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), EvalError> {
    if depth > MAX_WALK_DEPTH {
        return Err(EvalError::MalformedFixture {
            reason: "directory nesting too deep",
        });
    }
    let entries = fs::read_dir(root).map_err(|_| EvalError::Io {
        operation: "list fixture directory",
    })?;
    let mut items: Vec<(String, PathBuf, bool)> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|_| EvalError::Io {
            operation: "read fixture directory entry",
        })?;
        let file_type = entry.file_type().map_err(|_| EvalError::Io {
            operation: "read fixture entry type",
        })?;
        if file_type.is_symlink() {
            return Err(EvalError::MalformedFixture {
                reason: "symbolic links are not allowed in fixtures",
            });
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| EvalError::MalformedFixture {
                reason: "non-UTF-8 file name",
            })?;
        if name.is_empty() || name.starts_with('.') {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        validate_relative_path("fixture_path", &rel)?;
        items.push((name, entry.path(), file_type.is_dir()));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, path, is_dir) in items {
        if is_dir {
            let name =
                path.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(EvalError::MalformedFixture {
                        reason: "non-UTF-8 directory name",
                    })?;
            let next_prefix = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            walk(&path, &next_prefix, depth + 1, out)?;
        } else {
            let name =
                path.file_name()
                    .and_then(|n| n.to_str())
                    .ok_or(EvalError::MalformedFixture {
                        reason: "non-UTF-8 file name",
                    })?;
            let rel = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            out.push((rel, path));
        }
        if out.len() > MAX_FILES {
            return Err(EvalError::TooLarge {
                field: "fixture_files",
                limit: MAX_FILES,
                actual: out.len(),
            });
        }
    }
    Ok(())
}

fn hash_fixture(public: &PublicTask, private: &PrivateChecks) -> String {
    let mut hasher = Sha256::new();
    let mut feed = |tag: &str, value: &str| {
        hasher.update((tag.len() as u64).to_be_bytes());
        hasher.update(tag.as_bytes());
        hasher.update((value.len() as u64).to_be_bytes());
        hasher.update(value.as_bytes());
    };
    feed("id", &public.id);
    feed("name", &public.name);
    feed("prompt", &public.prompt);
    for file in &public.files {
        feed("public-path", &file.path);
        feed("public-content", &file.content);
    }
    for file in &private.expected_files {
        feed("private-path", &file.path);
        feed("private-content", &file.content);
    }
    for required in &private.required_files {
        feed("required", required);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Load one task fixture from `dir`.
///
/// Fails closed on missing prompt/private directory, symlinks, non-UTF-8
/// content, path traversal, oversized files and invalid identifiers.
pub fn load_task(dir: &Path) -> Result<TaskFixture, EvalError> {
    let id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(EvalError::MalformedFixture {
            reason: "task directory has no UTF-8 name",
        })?;
    validate_id("task_id", id)?;

    let public_dir = dir.join("public");
    let private_dir = dir.join("private");
    if !public_dir.is_dir() {
        return Err(EvalError::MissingFixture {
            what: "public directory",
        });
    }
    if !private_dir.is_dir() {
        return Err(EvalError::MissingFixture {
            what: "private directory",
        });
    }

    let prompt_path = public_dir.join("prompt.md");
    let prompt_bytes =
        read_bounded(&prompt_path, MAX_PROMPT_BYTES, "prompt").map_err(|err| match err {
            EvalError::Io { .. } => EvalError::MissingFixture {
                what: "public/prompt.md",
            },
            other => other,
        })?;
    let prompt = String::from_utf8(prompt_bytes).map_err(|_| EvalError::MalformedFixture {
        reason: "prompt is not UTF-8",
    })?;

    let name_path = public_dir.join("name.txt");
    let name = if name_path.is_file() {
        let bytes = read_bounded(&name_path, 256, "name")?;
        let text = String::from_utf8(bytes).map_err(|_| EvalError::MalformedFixture {
            reason: "name is not UTF-8",
        })?;
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
            return Err(EvalError::MalformedFixture {
                reason: "invalid task name",
            });
        }
        trimmed.to_string()
    } else {
        id.to_string()
    };

    let mut public_paths = Vec::new();
    walk(&public_dir, "", 0, &mut public_paths)?;
    let mut files = Vec::new();
    let mut total = prompt.len();
    for (rel, path) in public_paths {
        if rel == "prompt.md" || rel == "name.txt" {
            continue;
        }
        let bytes = read_bounded(&path, MAX_FILE_BYTES, "public_file")?;
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_BYTES {
            return Err(EvalError::TooLarge {
                field: "fixture_total",
                limit: MAX_TOTAL_BYTES,
                actual: total,
            });
        }
        let content = String::from_utf8(bytes).map_err(|_| EvalError::MalformedFixture {
            reason: "public file is not UTF-8",
        })?;
        files.push(PublicFile { path: rel, content });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));

    let mut private_paths = Vec::new();
    walk(&private_dir, "", 0, &mut private_paths)?;
    let mut expected_files = Vec::new();
    let mut required_files: Vec<String> = Vec::new();
    for (rel, path) in private_paths {
        if rel == "checks.json" {
            let bytes = read_bounded(&path, 32 * 1024, "checks_json")?;
            let parsed: ChecksFile =
                serde_json::from_slice(&bytes).map_err(|_| EvalError::MalformedFixture {
                    reason: "checks.json is not valid JSON",
                })?;
            if parsed.required_files.len() > MAX_FILES {
                return Err(EvalError::TooLarge {
                    field: "required_files",
                    limit: MAX_FILES,
                    actual: parsed.required_files.len(),
                });
            }
            for required in parsed.required_files {
                validate_relative_path("required_file", &required)?;
                required_files.push(required);
            }
            continue;
        }
        let bytes = read_bounded(&path, MAX_FILE_BYTES, "private_file")?;
        total = total.saturating_add(bytes.len());
        if total > MAX_TOTAL_BYTES {
            return Err(EvalError::TooLarge {
                field: "fixture_total",
                limit: MAX_TOTAL_BYTES,
                actual: total,
            });
        }
        let content = String::from_utf8(bytes).map_err(|_| EvalError::MalformedFixture {
            reason: "private file is not UTF-8",
        })?;
        expected_files.push(ExpectedFile { path: rel, content });
    }
    expected_files.sort_by(|a, b| a.path.cmp(&b.path));
    required_files.sort();
    required_files.dedup();

    let public = PublicTask {
        id: id.to_string(),
        name,
        prompt,
        files,
    };
    let private = PrivateChecks {
        expected_files,
        required_files,
    };
    let fixture_sha256 = hash_fixture(&public, &private);
    Ok(TaskFixture {
        public,
        private,
        fixture_sha256,
    })
}

/// Render the model prompt using only public data.
///
/// The function signature makes fixture leakage structurally impossible: no
/// [`PrivateChecks`] value is in scope.
pub fn render_prompt(task: &PublicTask) -> String {
    let mut out = String::new();
    out.push_str("# Task: ");
    out.push_str(&task.name);
    out.push_str("\n\n");
    out.push_str(&task.prompt);
    if !task.prompt.ends_with('\n') {
        out.push('\n');
    }
    if !task.files.is_empty() {
        out.push_str("\n## Files\n");
        for file in &task.files {
            out.push_str("\n--- ");
            out.push_str(&file.path);
            out.push_str(" ---\n");
            out.push_str(&file.content);
            if !file.content.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    out
}

impl PrivateChecks {
    /// Execute all private checks against produced files.
    ///
    /// Returns deterministic, bounded results. Details never contain expected
    /// or produced content.
    pub fn verify(&self, produced: &BTreeMap<String, String>) -> Vec<CheckResult> {
        let mut results = Vec::new();
        for expected in &self.expected_files {
            let id = format!("expected:{}", expected.path);
            let passed = produced
                .get(&expected.path)
                .is_some_and(|actual| actual == &expected.content);
            results.push(CheckResult {
                id,
                passed,
                detail: if passed {
                    "exact content match".to_string()
                } else if produced.contains_key(&expected.path) {
                    "content mismatch".to_string()
                } else {
                    "missing file".to_string()
                },
            });
        }
        for required in &self.required_files {
            let id = format!("required:{}", required);
            let passed = produced
                .get(required)
                .is_some_and(|content| !content.is_empty());
            results.push(CheckResult {
                id,
                passed,
                detail: if passed {
                    "present".to_string()
                } else {
                    "missing or empty file".to_string()
                },
            });
        }
        results
    }
}

/// SHA-256 over a deterministic, order-independent fixture set.
///
/// Fixtures are sorted by task id; content is length-prefixed so concatenation
/// cannot collide across field boundaries.
pub fn fixture_set_sha256(fixtures: &[TaskFixture]) -> String {
    let mut sorted: Vec<&TaskFixture> = fixtures.iter().collect();
    sorted.sort_by(|a, b| a.public.id.cmp(&b.public.id));
    let mut hasher = Sha256::new();
    for fixture in sorted {
        hasher.update((fixture.public.id.len() as u64).to_be_bytes());
        hasher.update(fixture.public.id.as_bytes());
        hasher.update(fixture.fixture_sha256.as_bytes());
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}
