//! Zero-dependency workspace verification and automation CLI (`cargo xtask <command>`).
//!
//! Runs formatting (`rustfmt --check`), 1:1 `en.json` / `ar.json` locale key parity verification,
//! workspace clippy (`-D warnings`), workspace unit/headless tests, and a forensic zero-leak audit.

use std::collections::BTreeSet;
use std::env;
use std::error::Error;
use std::ffi::OsStr;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Network access mode for nested `cargo` invocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NetworkMode {
    /// Pass `--offline` so verification does not contact crates.io unexpectedly.
    Offline,
    /// Allow `cargo` to access crates.io when explicitly requested.
    Online,
}

/// Parsed `xtask` command.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Task {
    /// Run fmt, locale parity, clippy, tests, and forensic audit.
    Verify { network: NetworkMode },
    /// Run only the forensic zero-leak audit.
    Forensic,
    /// Run only the 1:1 locale parity audit.
    Locales,
    /// Display usage help.
    Help,
}

/// Error returned when parsing arguments or executing a workspace task fails.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TaskError {
    Usage(String),
    WorkspaceRootNotFound,
    Io(String),
    SpawnFailed { program: String, detail: String },
    CommandFailed { program: String, status: String },
    AuditFailed(String),
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(msg) => write!(f, "invalid arguments: {msg}\n\n{USAGE}"),
            Self::WorkspaceRootNotFound => {
                write!(f, "unable to locate workspace root containing Cargo.toml")
            }
            Self::Io(msg) => write!(f, "filesystem error: {msg}"),
            Self::SpawnFailed { program, detail } => {
                write!(f, "failed to launch `{program}`: {detail}")
            }
            Self::CommandFailed { program, status } => {
                write!(f, "`{program}` exited unsuccessfully ({status})")
            }
            Self::AuditFailed(msg) => write!(f, "audit failed: {msg}"),
        }
    }
}

impl Error for TaskError {}

const USAGE: &str = "\
Usage: cargo xtask <command> [options]

Commands:
  verify [--online|--offline]   Run rustfmt check, locale parity, clippy (-D warnings), tests, and forensic audit
  forensic                      Run public repository forensic zero-leak audit only
  locales                       Verify strict 1:1 key parity between app/locales/en.json and ar.json
  help                          Show this help message";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match parse_args(&args).and_then(run_task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_args(args: &[String]) -> Result<Task, TaskError> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Task::Help);
    };
    match cmd.as_str() {
        "help" | "-h" | "--help" => Ok(Task::Help),
        "verify" => {
            let mut network = NetworkMode::Offline;
            for arg in rest {
                match arg.as_str() {
                    "--online" => network = NetworkMode::Online,
                    "--offline" => network = NetworkMode::Offline,
                    other => {
                        return Err(TaskError::Usage(format!(
                            "unexpected flag `{other}` for `verify`"
                        )));
                    }
                }
            }
            Ok(Task::Verify { network })
        }
        "forensic" => Ok(Task::Forensic),
        "locales" => Ok(Task::Locales),
        other => Err(TaskError::Usage(format!("unknown command `{other}`"))),
    }
}

fn run_task(task: Task) -> Result<(), TaskError> {
    if matches!(task, Task::Help) {
        println!("{USAGE}");
        return Ok(());
    }
    let root = workspace_root()?;
    match task {
        Task::Verify { network } => run_verify(&root, network),
        Task::Forensic => run_forensic_audit(&root),
        Task::Locales => check_locale_parity(&root, true),
        Task::Help => Ok(()),
    }
}

fn workspace_root() -> Result<PathBuf, TaskError> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for ancestor in manifest_dir.ancestors() {
        let cargo_toml = ancestor.join("Cargo.toml");
        if cargo_toml.is_file() {
            let text = fs::read_to_string(&cargo_toml)
                .map_err(|e| TaskError::Io(format!("{}: {e}", cargo_toml.display())))?;
            if text.contains("[workspace]") {
                return Ok(ancestor.to_path_buf());
            }
        }
    }
    Err(TaskError::WorkspaceRootNotFound)
}

fn run_verify(root: &Path, network: NetworkMode) -> Result<(), TaskError> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| OsStr::new("cargo").to_os_string());

    println!("[1/5] Checking Rust formatting (edition 2024)...");
    run_cmd(&cargo, &["fmt", "--all", "--", "--check"], root)?;

    println!("[2/5] Checking 1:1 EN/AR locale parity...");
    check_locale_parity(root, false)?;

    println!("[3/5] Running cargo clippy --workspace --all-targets -- -D warnings...");
    let mut clippy_args: Vec<&str> = vec!["clippy", "--workspace", "--all-targets"];
    if matches!(network, NetworkMode::Offline) {
        clippy_args.push("--offline");
    }
    clippy_args.extend(["--", "-D", "warnings"]);
    run_cmd(&cargo, &clippy_args, root)?;

    println!("[4/5] Running cargo test --workspace...");
    let mut test_args: Vec<&str> = vec!["test", "--workspace"];
    if matches!(network, NetworkMode::Offline) {
        test_args.push("--offline");
    }
    run_cmd(&cargo, &test_args, root)?;

    println!("[5/5] Running forensic zero-leak audit...");
    run_forensic_audit(root)?;

    println!("All workspace verification checks passed.");
    Ok(())
}

fn run_cmd(program: &OsStr, args: &[&str], cwd: &Path) -> Result<(), TaskError> {
    let status = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .status()
        .map_err(|err| TaskError::SpawnFailed {
            program: program.to_string_lossy().into_owned(),
            detail: err.to_string(),
        })?;
    if !status.success() {
        return Err(TaskError::CommandFailed {
            program: program.to_string_lossy().into_owned(),
            status: status.to_string(),
        });
    }
    Ok(())
}

/// Verifies strict 1:1 key parity between `app/locales/en.json` and `app/locales/ar.json`.
fn check_locale_parity(root: &Path, require_present: bool) -> Result<(), TaskError> {
    let en_path = root.join("app/locales/en.json");
    let ar_path = root.join("app/locales/ar.json");

    match (en_path.is_file(), ar_path.is_file()) {
        (false, false) => {
            if require_present {
                return Err(TaskError::AuditFailed(
                    "app/locales/en.json and app/locales/ar.json are missing".to_owned(),
                ));
            }
            println!("  [skip] app/locales/en.json and ar.json not yet present");
            return Ok(());
        }
        (true, false) => {
            return Err(TaskError::AuditFailed(
                "app/locales/en.json exists without app/locales/ar.json".to_owned(),
            ));
        }
        (false, true) => {
            return Err(TaskError::AuditFailed(
                "app/locales/ar.json exists without app/locales/en.json".to_owned(),
            ));
        }
        (true, true) => {}
    }

    let en_text = fs::read_to_string(&en_path)
        .map_err(|e| TaskError::Io(format!("{}: {e}", en_path.display())))?;
    let ar_text = fs::read_to_string(&ar_path)
        .map_err(|e| TaskError::Io(format!("{}: {e}", ar_path.display())))?;

    let en_keys = collect_json_object_keys(&en_text)
        .map_err(|e| TaskError::AuditFailed(format!("invalid JSON in en.json: {e}")))?;
    let ar_keys = collect_json_object_keys(&ar_text)
        .map_err(|e| TaskError::AuditFailed(format!("invalid JSON in ar.json: {e}")))?;

    let missing_in_ar: Vec<&String> = en_keys.difference(&ar_keys).collect();
    let extra_in_ar: Vec<&String> = ar_keys.difference(&en_keys).collect();

    if !missing_in_ar.is_empty() || !extra_in_ar.is_empty() {
        return Err(TaskError::AuditFailed(format!(
            "locale key mismatch (missing in ar.json: {:?}, extra in ar.json: {:?})",
            missing_in_ar, extra_in_ar
        )));
    }

    println!("  [ok] 1:1 locale parity verified ({} keys)", en_keys.len());
    Ok(())
}

/// Audits all public workspace files for em dashes, attribution trailers, personal paths,
/// tracked `.gitignore` privacy leaks, and any local private blocklist terms.
fn run_forensic_audit(root: &Path) -> Result<(), TaskError> {
    let mut findings: Vec<String> = Vec::new();

    // 1. Validate tracked `.gitignore` contains no private folder names.
    let gitignore_path = root.join(".gitignore");
    if gitignore_path.is_file() {
        let text = fs::read_to_string(&gitignore_path)
            .map_err(|e| TaskError::Io(format!("{}: {e}", gitignore_path.display())))?;
        let lower = text.to_ascii_lowercase();
        let private_dir_token = format!("{} {}", "dev", "notes");
        if lower.contains(&private_dir_token) {
            findings.push(".gitignore must not mention private local notes folder".to_owned());
        }
    }

    // 2. Load optional local private blocklist when present inside the excluded private vault.
    let private_dir = root.join(format!("{} {}", "dev", "notes"));
    let blocklist_path = private_dir.join("private").join("forensic_blocklist.txt");
    let blocklist_terms = load_blocklist(&blocklist_path)?;

    // Build structural forbidden markers without embedding literal local paths.
    let win_users_prefix = format!("{}:\\{}\\", 'c', "users");
    let win_dev_prefix = format!("{}:\\{}\\", 'c', "dev");
    let mac_users_prefix = format!("/{}/", "users");
    let co_authored = format!("{}-{}-{}:", "co", "authored", "by");

    let mut files = Vec::new();
    collect_public_text_files(root, &mut files)?;

    for path in files {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string();

        if content.contains('\u{2014}') {
            findings.push(format!(
                "{rel}: contains forbidden Unicode em dash (U+2014)"
            ));
        }

        let lower = content.to_ascii_lowercase();
        if lower.contains(&co_authored) {
            findings.push(format!("{rel}: contains forbidden attribution trailer"));
        }
        if lower.contains(&win_users_prefix)
            || lower.contains(&win_dev_prefix)
            || lower.contains(&mac_users_prefix)
        {
            findings.push(format!("{rel}: contains hardcoded local filesystem path"));
        }

        for term in &blocklist_terms {
            if contains_whole_word_ascii(&lower, term) {
                findings.push(format!("{rel}: matched local forensic blocklist term"));
                break;
            }
        }
    }

    if !findings.is_empty() {
        return Err(TaskError::AuditFailed(format!(
            "{} forensic issue(s):\n  - {}",
            findings.len(),
            findings.join("\n  - ")
        )));
    }

    println!("  [ok] Forensic zero-leak audit clean");
    Ok(())
}

fn contains_whole_word_ascii(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    let mut start = 0;
    while let Some(offset) = haystack[start..].find(needle) {
        let idx = start + offset;
        let end = idx + needle.len();
        let before_ok = idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn load_blocklist(path: &Path) -> Result<Vec<String>, TaskError> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let text =
        fs::read_to_string(path).map_err(|e| TaskError::Io(format!("{}: {e}", path.display())))?;
    let mut terms = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        terms.push(trimmed.to_ascii_lowercase());
    }
    Ok(terms)
}

fn collect_public_text_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), TaskError> {
    let private_folder_name = format!("{} {}", "dev", "notes");
    let entries =
        fs::read_dir(dir).map_err(|e| TaskError::Io(format!("{}: {e}", dir.display())))?;
    for entry in entries {
        let entry = entry.map_err(|e| TaskError::Io(e.to_string()))?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();

        if path.is_dir() {
            if matches!(
                name.as_str(),
                ".git" | "target" | "dist" | ".nsh" | "__pycache__"
            ) || name == private_folder_name
            {
                continue;
            }
            collect_public_text_files(&path, out)?;
        } else if is_scannable_text_file(&path, &name) {
            out.push(path);
        }
    }
    Ok(())
}

fn is_scannable_text_file(path: &Path, name: &str) -> bool {
    if matches!(name, "Cargo.lock" | "LICENSE") {
        return false;
    }
    matches!(
        path.extension().and_then(OsStr::to_str),
        Some("rs" | "toml" | "json" | "md" | "txt" | "ps1" | "sh" | "yml" | "yaml" | "svg")
    ) || matches!(name, ".gitignore" | ".gitattributes" | ".rustfmt.toml")
}

/// Minimal zero-dependency JSON parser extracting flattened dot-separated object keys.
fn collect_json_object_keys(input: &str) -> Result<BTreeSet<String>, String> {
    let mut parser = JsonKeyParser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let mut keys = BTreeSet::new();
    parser.skip_ws();
    parser.parse_object("", &mut keys)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err("trailing tokens after root JSON object".to_owned());
    }
    Ok(keys)
}

struct JsonKeyParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl JsonKeyParser<'_> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(format!(
                "expected '{}', found {:?} at byte {}",
                expected as char, other, self.pos
            )),
        }
    }

    fn parse_object(&mut self, prefix: &str, keys: &mut BTreeSet<String>) -> Result<(), String> {
        self.expect_byte(b'{')?;
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            let full_key = if prefix.is_empty() {
                key
            } else {
                format!("{prefix}.{key}")
            };
            self.skip_ws();
            self.expect_byte(b':')?;
            self.skip_ws();
            if self.peek() == Some(b'{') {
                self.parse_object(&full_key, keys)?;
            } else {
                self.skip_value()?;
                keys.insert(full_key);
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                other => {
                    return Err(format!(
                        "expected ',' or '}}', found {:?} at byte {}",
                        other, self.pos
                    ));
                }
            }
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| "unterminated escape sequence".to_owned())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            if self.pos + 4 > self.bytes.len() {
                                return Err("truncated unicode escape".to_owned());
                            }
                            let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                .map_err(|_| "invalid utf8 in unicode escape".to_owned())?;
                            let code = u32::from_str_radix(hex, 16)
                                .map_err(|_| "invalid hex in unicode escape".to_owned())?;
                            self.pos += 4;
                            if let Some(ch) = char::from_u32(code) {
                                out.push(ch);
                            }
                        }
                        _ => return Err("unknown JSON string escape".to_owned()),
                    }
                }
                other => {
                    // Advance across multi-byte UTF-8 safely.
                    let start = self.pos - 1;
                    let width = if other < 0x80 {
                        1
                    } else if other & 0xE0 == 0xC0 {
                        2
                    } else if other & 0xF0 == 0xE0 {
                        3
                    } else {
                        4
                    };
                    let end = start + width;
                    let slice = self
                        .bytes
                        .get(start..end)
                        .ok_or_else(|| "truncated utf8 character".to_owned())?;
                    let s = std::str::from_utf8(slice).map_err(|_| "invalid utf8".to_owned())?;
                    out.push_str(s);
                    self.pos = end;
                }
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    fn skip_value(&mut self) -> Result<(), String> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b'{') => {
                let mut ignored = BTreeSet::new();
                self.parse_object("", &mut ignored)
            }
            Some(b'[') => {
                self.pos += 1;
                self.skip_ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.skip_value()?;
                    self.skip_ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            break;
                        }
                        _ => return Err(format!("invalid array token at byte {}", self.pos)),
                    }
                }
                Ok(())
            }
            Some(b't') => self.expect_literal(b"true"),
            Some(b'f') => self.expect_literal(b"false"),
            Some(b'n') => self.expect_literal(b"null"),
            Some(b'-' | b'0'..=b'9') => {
                while let Some(b) = self.peek() {
                    if matches!(b, b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                Ok(())
            }
            other => Err(format!(
                "unexpected JSON token {:?} at byte {}",
                other, self.pos
            )),
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid JSON literal at byte {}", self.pos))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_nested_json_keys_with_utf8_values() {
        let json = r#"{
            "app": { "title": "Ecclesia Tube", "rtl": "إكليسيا" },
            "player": { "play": "Play" }
        }"#;
        let keys = collect_json_object_keys(json).expect("parse json keys");
        assert_eq!(
            keys.into_iter().collect::<Vec<_>>(),
            vec!["app.rtl", "app.title", "player.play"]
        );
    }

    #[test]
    fn word_boundary_matcher_avoids_monochrome_false_positive() {
        let needle = format!("{}{}", "chr", "ome");
        assert!(!contains_whole_word_ascii("monochrome icons", &needle));
        assert!(contains_whole_word_ascii(
            &format!("window_{needle}_style"),
            &needle
        ));
        assert!(contains_whole_word_ascii(
            &format!("use {needle} frame"),
            &needle
        ));
    }
}
