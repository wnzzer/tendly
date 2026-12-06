//! What Tendly remembers for a workspace, and for the person: a brief of the
//! stable ground rules, and notes that record decisions, facts and pitfalls
//! (docs/super-agent.md, "Remembered preferences and decisions").
//!
//! Both are kept short on purpose. They are injected into every worker's
//! first message and into the brain's instructions, so the caps here are the
//! ones that keep one workspace's memory from crowding out the work.

use serde::{Deserialize, Serialize};

/// What a note records, which says who may have said it and when it is
/// injected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    /// A preference the person stated.
    #[default]
    Preference,
    /// A product decision the person confirmed.
    Decision,
    /// A fact about the workspace.
    Fact,
    /// Something that went wrong here and how to get around it.
    Pitfall,
}

impl NoteKind {
    pub const ALL: [Self; 4] = [Self::Preference, Self::Decision, Self::Fact, Self::Pitfall];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::Decision => "decision",
            Self::Fact => "fact",
            Self::Pitfall => "pitfall",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    /// A preference or a decision is the person's, not an inference of ours:
    /// only `source: person` may record one.
    pub fn needs_the_person(self) -> bool {
        matches!(self, Self::Preference | Self::Decision)
    }
}

/// The stable ground rules of one workspace, as the person (or the brain)
/// keeps them. Each part is free text; empty parts are left out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceBrief {
    /// Where things are: the checkout, the packages that matter, generated
    /// directories that are not worth reading.
    #[serde(default)]
    pub directories: String,
    /// The commands that count as verifying a change here.
    #[serde(default)]
    pub verify: String,
    /// How branches, merges and deployment are done, and what never to do.
    #[serde(default)]
    pub constraints: String,
    /// The network, credential and tooling traps that have cost time here.
    #[serde(default)]
    pub pitfalls: String,
    /// Paths whose change makes a ticket sensitive (R2): a directory, a file
    /// or a glob, relative to the repository root. The person keeps them.
    #[serde(default)]
    pub sensitive_paths: Vec<String>,
}

impl WorkspaceBrief {
    /// The longest one section may be, in UTF-8 bytes.
    pub const MAX_SECTION_BYTES: usize = 1_200;
    /// The longest the whole brief may be, in UTF-8 bytes.
    pub const MAX_BYTES: usize = 4_000;
    /// The most sensitive-path entries, and the longest one in bytes.
    pub const MAX_SENSITIVE_PATHS: usize = 40;
    pub const MAX_SENSITIVE_PATH_BYTES: usize = 200;

    /// Trimmed, with every cap and the secret check applied. The error is
    /// what the person or the brain is told.
    pub fn checked(mut self) -> Result<Self, String> {
        for section in [
            &mut self.directories,
            &mut self.verify,
            &mut self.constraints,
            &mut self.pitfalls,
        ] {
            *section = section.trim().to_owned();
        }
        let mut paths: Vec<String> = Vec::new();
        for path in std::mem::take(&mut self.sensitive_paths) {
            let path = path.trim().trim_start_matches("./").to_owned();
            if path.is_empty() || paths.contains(&path) {
                continue;
            }
            if path.len() > Self::MAX_SENSITIVE_PATH_BYTES {
                return Err(format!(
                    "A sensitive path is longer than {} bytes",
                    Self::MAX_SENSITIVE_PATH_BYTES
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
        if paths.len() > Self::MAX_SENSITIVE_PATHS {
            return Err(format!(
                "At most {} sensitive paths",
                Self::MAX_SENSITIVE_PATHS
            ));
        }
        self.sensitive_paths = paths;
        for (name, section) in self.sections() {
            if section.len() > Self::MAX_SECTION_BYTES {
                return Err(format!(
                    "{name} is longer than {} bytes",
                    Self::MAX_SECTION_BYTES
                ));
            }
            if contains_secret(section) {
                return Err(format!(
                    "{name} looks like it carries a secret; record where the credential lives instead"
                ));
            }
        }
        if self.len() > Self::MAX_BYTES {
            return Err(format!(
                "The brief is longer than {} bytes",
                Self::MAX_BYTES
            ));
        }
        Ok(self)
    }

    pub fn sections(&self) -> [(&'static str, &str); 4] {
        [
            ("directories", &self.directories),
            ("verify", &self.verify),
            ("constraints", &self.constraints),
            ("pitfalls", &self.pitfalls),
        ]
    }

    pub fn len(&self) -> usize {
        self.sections().iter().map(|(_, text)| text.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0 && self.sensitive_paths.is_empty()
    }

    /// The brief as the lines handed to a worker or the brain, cut to `budget`
    /// bytes at a character boundary. `None` when there is nothing to say.
    pub fn render(&self, budget: usize) -> Option<String> {
        let mut text = String::new();
        for (name, section) in self.sections() {
            if section.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(name);
            text.push_str(": ");
            text.push_str(section);
        }
        if !self.sensitive_paths.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str("sensitive paths (a change here makes a ticket R2): ");
            text.push_str(&self.sensitive_paths.join(", "));
        }
        if text.is_empty() {
            return None;
        }
        Some(truncate_bytes(&text, budget).to_owned())
    }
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
    fn a_brief_is_trimmed_and_its_sections_are_capped() {
        let brief = WorkspaceBrief {
            directories: "  src/, crates/  ".to_owned(),
            verify: "pnpm check".to_owned(),
            ..WorkspaceBrief::default()
        }
        .checked()
        .unwrap();
        assert_eq!(brief.directories, "src/, crates/");
        assert_eq!(brief.len(), "src/, crates/pnpm check".len());

        let too_long = WorkspaceBrief {
            verify: "x".repeat(WorkspaceBrief::MAX_SECTION_BYTES + 1),
            ..WorkspaceBrief::default()
        };
        assert!(too_long.checked().is_err());
    }

    #[test]
    fn a_brief_drops_empty_sections_and_stays_within_its_budget() {
        let brief = WorkspaceBrief {
            directories: "src".to_owned(),
            pitfalls: "跳板机只在公司网络可登录".to_owned(),
            ..WorkspaceBrief::default()
        };
        let rendered = brief.render(200).unwrap();
        assert_eq!(
            rendered,
            "directories: src\npitfalls: 跳板机只在公司网络可登录"
        );
        assert!(!rendered.contains("verify"));
        assert!(WorkspaceBrief::default().render(200).is_none());
        assert!(brief.render(10).unwrap().len() <= 10);
        assert!(
            brief
                .render(31)
                .unwrap()
                .is_char_boundary(brief.render(31).unwrap().len())
        );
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
