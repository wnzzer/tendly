//! What Tendly remembers: notes, one line each, global or for one
//! workspace, and the paths of a workspace whose change makes a ticket
//! sensitive (docs/super-agent.md, "Remembered notes").
//!
//! Notes are kept short on purpose: they are injected into every worker's
//! first message and into the brain's instructions.

/// The most sensitive-path entries a workspace keeps, and the longest one.
pub const MAX_SENSITIVE_PATHS: usize = 40;
pub const MAX_SENSITIVE_PATH_BYTES: usize = 200;

/// A workspace's sensitive paths as the person gave them: trimmed, without
/// duplicates, relative to the repository root and free of secrets. The
/// error is what the person is told.
pub fn checked_sensitive_paths(given: Vec<String>) -> Result<Vec<String>, String> {
    let mut paths: Vec<String> = Vec::new();
    for path in given {
        let path = path.trim().trim_start_matches("./").to_owned();
        if path.is_empty() || paths.contains(&path) {
            continue;
        }
        if path.len() > MAX_SENSITIVE_PATH_BYTES {
            return Err(format!(
                "A sensitive path is longer than {MAX_SENSITIVE_PATH_BYTES} bytes"
            ));
        }
        if path.starts_with('/') || path.split('/').any(|part| part == "..") {
            return Err(format!(
                "Sensitive path {path} must be relative to the repository root"
            ));
        }
        if contains_secret(&path) {
            return Err("A sensitive path looks like it carries a secret".to_owned());
        }
        paths.push(path);
    }
    if paths.len() > MAX_SENSITIVE_PATHS {
        return Err(format!("At most {MAX_SENSITIVE_PATHS} sensitive paths"));
    }
    Ok(paths)
}

/// Cut `text` to at most `max` bytes without splitting a character.
pub fn truncate_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Whether text looks like it carries a credential. Tendly never stores one
/// in a note or a brief: the person keeps keys in the account store, and an
/// agent is told where they live instead.
pub fn contains_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("-----begin") && lower.contains("private key") {
        return true;
    }
    let mut after_bearer = false;
    let mut after_assignment = false;
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '=' && c != ':'
        });
        if token.is_empty() {
            after_bearer = false;
            after_assignment = false;
            continue;
        }
        if (after_bearer || after_assignment) && value_like(token) {
            return true;
        }
        let token_lower = token.to_ascii_lowercase();
        after_bearer = token_lower == "bearer";
        if has_secret_prefix(&token_lower) {
            return true;
        }
        let mut opens_on_next = false;
        if let Some((name, value)) = token.split_once(['=', ':']) {
            let name = name
                .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .to_ascii_lowercase();
            let value = value.trim_matches(|c: char| c == '"' || c == '\'' || c == ',');
            let named = SECRET_NAMES.contains(&name.as_str());
            if named && value_like(value) {
                return true;
            }
            opens_on_next = named && value.is_empty();
        }
        after_assignment = opens_on_next;
    }
    false
}

/// A value long and literal enough to be a credential, as opposed to a
/// placeholder, a variable or a redaction.
fn value_like(value: &str) -> bool {
    value.len() >= 8
        && !value.starts_with('<')
        && !value.starts_with('$')
        && !value.starts_with("{{")
        && !value
            .chars()
            .all(|c| matches!(c, 'x' | 'X' | '*' | '.' | '-' | '_'))
}

const SECRET_NAMES: [&str; 12] = [
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "api-key",
    "apikey",
    "access_key",
    "secret_key",
    "private_key",
    "authorization",
    "credential",
];

fn has_secret_prefix(lower: &str) -> bool {
    const PREFIXES: [&str; 12] = [
        "sk-",
        "ghp_",
        "gho_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "glpat-",
        "xoxb-",
        "xoxp-",
        "akia",
        "aiza",
        "npm_",
    ];
    PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
        && lower.chars().filter(|c| c.is_ascii_alphanumeric()).count() >= 18
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_paths_are_trimmed_deduplicated_and_kept_relative() {
        let paths = checked_sensitive_paths(vec![
            " ./migrations/ ".into(),
            "migrations/".into(),
            "".into(),
            "crates/**/auth.rs".into(),
        ])
        .unwrap();
        assert_eq!(paths, ["migrations/", "crates/**/auth.rs"]);
        assert!(checked_sensitive_paths(vec!["/etc".into()]).is_err());
        assert!(checked_sensitive_paths(vec!["../up".into()]).is_err());
        assert!(checked_sensitive_paths(vec!["x".repeat(MAX_SENSITIVE_PATH_BYTES + 1)]).is_err());
    }

    #[test]
    fn secrets_are_recognised_and_placeholders_are_not() {
        assert!(contains_secret("use sk-ant-api03-abcdefghijklmnop"));
        assert!(contains_secret("token=ghp_abcdefghijklmnopqrst"));
        assert!(contains_secret("password: hunter2hunter2"));
        assert!(contains_secret("Authorization: Bearer abcdefghijklmnop"));
        assert!(contains_secret("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(contains_secret("key is AKIAIOSFODNN7EXAMPLE"));
        assert!(!contains_secret("pnpm needs `corepack enable` first"));
        assert!(!contains_secret("password=unset"));
        assert!(!contains_secret("Set the token in Tendly, not here"));
        assert!(!contains_secret("sk-learn is a python package"));
    }
}
