//! Risk tiers: how much acceptance a ticket needs before it counts as
//! delivered (docs/super-agent.md, "风险档位").
//!
//! The brain names a tier when it plans; Tendly's rules may only raise it
//! (a release branch to push to, an external deliverable, a sensitive path
//! the worker changed); only the person may lower it, and must say why. The
//! tier then decides the gate: R0/R1 deliver themselves once every automated
//! condition passes, R2/R3 wait for the person, and R3 cannot be forced from
//! a ticket row at all.

use crate::Deliverable;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// How risky a ticket's change is, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RiskTier {
    /// A read-only conclusion.
    #[serde(alias = "r0")]
    R0,
    /// Ordinary code.
    #[serde(alias = "r1")]
    R1,
    /// Sensitive code: public interfaces or protocols, database migrations,
    /// permissions, approvals or security, persisted formats, several
    /// repositories.
    #[serde(alias = "r2")]
    R2,
    /// A release or production.
    #[serde(alias = "r3")]
    R3,
}

impl RiskTier {
    pub const ALL: [RiskTier; 4] = [RiskTier::R0, RiskTier::R1, RiskTier::R2, RiskTier::R3];

    pub fn as_str(self) -> &'static str {
        match self {
            RiskTier::R0 => "R0",
            RiskTier::R1 => "R1",
            RiskTier::R2 => "R2",
            RiskTier::R3 => "R3",
        }
    }

    pub fn parse(text: &str) -> Option<RiskTier> {
        RiskTier::ALL
            .into_iter()
            .find(|tier| tier.as_str().eq_ignore_ascii_case(text.trim()))
    }

    /// Low enough to deliver once every automated condition passes, without
    /// the person's default confirmation.
    pub fn delivers_itself(self) -> bool {
        self <= RiskTier::R1
    }

    /// A code ticket's cross-review cannot be turned off.
    pub fn requires_review(self) -> bool {
        self >= RiskTier::R2
    }

    /// The reviewer must run on another client than the worker.
    pub fn requires_other_client(self) -> bool {
        self >= RiskTier::R2
    }

    /// The least reasoning effort a reviewer is started with, if any.
    pub fn least_review_effort(self) -> Option<&'static str> {
        (self >= RiskTier::R2).then_some("high")
    }

    /// Respect the person's limit within the tier's maximum.
    pub fn repair_limit(self) -> u8 {
        if self.requires_review() { 3 } else { 2 }
    }

    /// What "accept anyway" needs at this tier.
    pub fn force(self) -> ForcePolicy {
        match self {
            RiskTier::R0 | RiskTier::R1 => ForcePolicy::Allowed,
            RiskTier::R2 => ForcePolicy::NeedsReason,
            RiskTier::R3 => ForcePolicy::EmergencyOnly,
        }
    }
}

/// How the person may override a ticket's unmet conditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForcePolicy {
    Allowed,
    /// Allowed with a reason; the requirement then reads as partly accepted.
    NeedsReason,
    /// Only the requirement page's emergency release, with a reason and a
    /// second confirmation.
    EmergencyOnly,
}

/// Who set a ticket's current tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskSource {
    /// Inferred from the deliverable and push targets when nobody named one.
    Default,
    Brain,
    /// One of Tendly's rules raised it.
    Rule,
    Person,
}

/// One change of a ticket's tier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<RiskTier>,
    pub to: RiskTier,
    pub by: RiskSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The sensitive paths that raised it, for a path rule.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    pub at: DateTime<Utc>,
}

/// A ticket's tier, where it came from, and every change to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Risk {
    pub tier: RiskTier,
    pub source: RiskSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Sensitive paths the worker's change touched, when a path rule raised
    /// the tier: what the ticket row hints at.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<RiskChange>,
}

/// The longest reason kept for a tier or an override, in characters.
pub const RISK_REASON_LIMIT: usize = 500;

/// A push target that publishes: the default or a release branch.
pub fn release_branch(name: &str) -> bool {
    let name = name.trim().to_ascii_lowercase();
    matches!(name.as_str(), "main" | "master" | "production" | "prod")
        || ["release", "prod/", "production/"]
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// The tag name when a `push_to` entry authorizes creating one new tag:
/// `refs/tags/<name>`. Branch entries are short names without `refs/`.
pub fn push_tag(target: &str) -> Option<&str> {
    target.strip_prefix("refs/tags/")
}

/// The least tier Tendly's rules allow for what a ticket hands over and
/// where it may push, with why. `None` when no rule applies.
pub fn rule_floor(deliverable: Deliverable, push_to: &[String]) -> Option<(RiskTier, String)> {
    if deliverable == Deliverable::Release {
        return Some((
            RiskTier::R3,
            "a release or production deliverable".to_owned(),
        ));
    }
    if let Some(branch) = push_to
        .iter()
        .find(|branch| push_tag(branch).is_none() && release_branch(branch))
    {
        return Some((
            RiskTier::R3,
            format!("push_to includes the release branch {branch}"),
        ));
    }
    if let Some(tag) = push_to.iter().find(|target| push_tag(target).is_some()) {
        return Some((
            RiskTier::R3,
            format!("push_to includes the new tag {tag}, which publishes"),
        ));
    }
    (deliverable == Deliverable::External).then(|| {
        (
            RiskTier::R2,
            "an external deliverable acts outside Tendly".to_owned(),
        )
    })
}

/// The tier a ticket gets when nobody names one: a conclusion with nothing
/// to push is read-only, anything else is ordinary code, and the rules may
/// raise either.
fn base_tier(deliverable: Deliverable, push_to: &[String]) -> RiskTier {
    if deliverable == Deliverable::Conclusion && push_to.is_empty() {
        RiskTier::R0
    } else {
        RiskTier::R1
    }
}

pub fn default_tier(deliverable: Deliverable, push_to: &[String]) -> RiskTier {
    rule_floor(deliverable, push_to)
        .map_or_else(|| base_tier(deliverable, push_to), |(floor, _)| floor)
}

impl Risk {
    /// A new ticket's tier: what the brain named (or the default), raised by
    /// the rules.
    pub fn assign(
        named: Option<RiskTier>,
        reason: Option<String>,
        deliverable: Deliverable,
        push_to: &[String],
        at: DateTime<Utc>,
    ) -> Risk {
        let (tier, source) = match named {
            Some(tier) => (tier, RiskSource::Brain),
            None => (base_tier(deliverable, push_to), RiskSource::Default),
        };
        let mut risk = Risk {
            tier,
            source,
            reason: reason.clone(),
            paths: Vec::new(),
            history: vec![RiskChange {
                from: None,
                to: tier,
                by: source,
                reason,
                paths: Vec::new(),
                at,
            }],
        };
        risk.apply_rules(deliverable, push_to, at);
        risk
    }

    /// What an older ticket without a recorded tier counts as.
    pub fn legacy(deliverable: Deliverable, push_to: &[String]) -> Risk {
        Risk {
            tier: default_tier(deliverable, push_to),
            source: RiskSource::Default,
            reason: None,
            paths: Vec::new(),
            history: Vec::new(),
        }
    }

    /// Raise to `to`, never lower. Whether it changed.
    pub fn raise(
        &mut self,
        to: RiskTier,
        by: RiskSource,
        reason: String,
        paths: Vec<String>,
        at: DateTime<Utc>,
    ) -> bool {
        if to <= self.tier {
            return false;
        }
        self.history.push(RiskChange {
            from: Some(self.tier),
            to,
            by,
            reason: Some(reason.clone()),
            paths: paths.clone(),
            at,
        });
        self.tier = to;
        self.source = by;
        self.reason = Some(reason);
        if !paths.is_empty() {
            self.paths = paths;
        }
        true
    }

    /// Raise by the deliverable and push-target rules.
    pub fn apply_rules(&mut self, deliverable: Deliverable, push_to: &[String], at: DateTime<Utc>) {
        if let Some((floor, reason)) = rule_floor(deliverable, push_to) {
            self.raise(floor, RiskSource::Rule, reason, Vec::new(), at);
        }
    }

    /// The person sets the tier, up or down. Lowering needs a reason.
    pub fn set_by_person(
        &mut self,
        to: RiskTier,
        reason: Option<String>,
        at: DateTime<Utc>,
    ) -> Result<bool, String> {
        let reason = reason
            .map(|reason| reason.trim().to_owned())
            .filter(|reason| !reason.is_empty());
        if to < self.tier && reason.is_none() {
            return Err(format!(
                "Lowering {} to {} needs a reason",
                self.tier.as_str(),
                to.as_str()
            ));
        }
        if reason
            .as_ref()
            .is_some_and(|reason| reason.chars().count() > RISK_REASON_LIMIT)
        {
            return Err(format!(
                "The reason is longer than {RISK_REASON_LIMIT} characters"
            ));
        }
        if to == self.tier {
            return Ok(false);
        }
        self.history.push(RiskChange {
            from: Some(self.tier),
            to,
            by: RiskSource::Person,
            reason: reason.clone(),
            paths: Vec::new(),
            at,
        });
        self.tier = to;
        self.source = RiskSource::Person;
        self.reason = reason;
        self.paths.clear();
        Ok(true)
    }
}

/// The person accepted a ticket with conditions still unmet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForcedAcceptance {
    /// The ticket's tier when it was forced.
    pub tier: RiskTier,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Released from the requirement page in an emergency (R3).
    #[serde(default)]
    pub emergency: bool,
    /// The conditions that were still unmet, by label.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unmet: Vec<String>,
    /// Settled as done (the "Settle" action) rather than accepted anyway:
    /// who did it. Absent on overrides from the acceptance view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_by: Option<Settler>,
    pub at: DateTime<Utc>,
}

/// Who settled a ticket or ended its review by hand: the person, or the
/// brain at R0/R1 (R2/R3 need the person's confirmation in the window,
/// and then count as the person's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Settler {
    Person,
    Brain,
}

impl RiskTier {
    /// Settling at this tier asks the person to confirm, with a reason; the
    /// brain may not do it alone.
    pub fn settle_needs_confirmation(self) -> bool {
        self >= RiskTier::R2
    }
}

/// Whether a changed path falls under one sensitive-path entry. An entry
/// with `*` or `?` is a glob (`*` stays within a directory, `**` crosses
/// them); any other entry names a file or a directory and everything in it.
pub fn path_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim().trim_start_matches("./");
    let path = path.trim().trim_start_matches("./");
    if pattern.is_empty() || path.is_empty() {
        return false;
    }
    if pattern.contains(['*', '?']) {
        let pattern = pattern.trim_end_matches('/');
        // A bare name glob ("*.sql") matches at any depth.
        if !pattern.contains('/') {
            return path
                .rsplit('/')
                .next()
                .is_some_and(|name| glob(pattern.as_bytes(), name.as_bytes()))
                || glob(pattern.as_bytes(), path.as_bytes());
        }
        return glob(pattern.as_bytes(), path.as_bytes())
            || glob(format!("{pattern}/**").as_bytes(), path.as_bytes());
    }
    let pattern = pattern.trim_end_matches('/');
    path == pattern
        || path
            .strip_prefix(pattern)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// `*` within a segment, `**` across segments, `?` one character.
fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some(b'*') if pattern.get(1) == Some(&b'*') => {
            let mut rest = &pattern[2..];
            // "**/" also matches no directory at all.
            if rest.first() == Some(&b'/') {
                if glob(&rest[1..], text) {
                    return true;
                }
                rest = &pattern[2..];
            }
            (0..=text.len()).any(|skip| glob(rest, &text[skip..]))
        }
        Some(b'*') => {
            let rest = &pattern[1..];
            let mut skip = 0;
            loop {
                if glob(rest, &text[skip..]) {
                    return true;
                }
                if skip == text.len() || text[skip] == b'/' {
                    return false;
                }
                skip += 1;
            }
        }
        Some(b'?') => !text.is_empty() && text[0] != b'/' && glob(&pattern[1..], &text[1..]),
        Some(&c) => text.first() == Some(&c) && glob(&pattern[1..], &text[1..]),
    }
}

/// The changed paths that fall under any sensitive-path entry, in order.
pub fn sensitive_hits<'a>(patterns: &[String], changed: &'a [String]) -> Vec<&'a str> {
    changed
        .iter()
        .filter(|path| patterns.iter().any(|pattern| path_matches(pattern, path)))
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-06T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn tiers_parse_and_order() {
        assert_eq!(RiskTier::parse("r2"), Some(RiskTier::R2));
        assert_eq!(RiskTier::parse(" R3 "), Some(RiskTier::R3));
        assert_eq!(RiskTier::parse("R4"), None);
        assert!(RiskTier::R0 < RiskTier::R1 && RiskTier::R2 < RiskTier::R3);
        assert_eq!(
            serde_json::from_str::<RiskTier>("\"r1\"").unwrap(),
            RiskTier::R1
        );
        assert_eq!(serde_json::to_string(&RiskTier::R2).unwrap(), "\"R2\"");
    }

    #[test]
    fn a_new_tag_target_publishes_and_raises_the_tier() {
        assert_eq!(push_tag("refs/tags/v1"), Some("v1"));
        assert_eq!(push_tag("v1"), None);
        assert_eq!(
            default_tier(Deliverable::Code, &["refs/tags/v1".into()]),
            RiskTier::R3
        );
        assert_eq!(
            default_tier(Deliverable::Code, &["test".into(), "refs/tags/v1".into()]),
            RiskTier::R3
        );
        assert_eq!(
            default_tier(Deliverable::Code, &["test".into()]),
            RiskTier::R1
        );
    }

    #[test]
    fn defaults_follow_the_deliverable_and_the_push_targets() {
        assert_eq!(default_tier(Deliverable::Conclusion, &[]), RiskTier::R0);
        assert_eq!(
            default_tier(Deliverable::Conclusion, &["test".into()]),
            RiskTier::R1
        );
        assert_eq!(default_tier(Deliverable::Code, &[]), RiskTier::R1);
        assert_eq!(default_tier(Deliverable::File, &[]), RiskTier::R1);
        assert_eq!(default_tier(Deliverable::External, &[]), RiskTier::R2);
        let release = Risk::assign(None, None, Deliverable::Release, &[], at());
        assert_eq!(
            (release.tier, release.source),
            (RiskTier::R3, RiskSource::Rule)
        );
        assert_eq!(
            default_tier(Deliverable::Code, &["main".into()]),
            RiskTier::R3
        );
        assert_eq!(
            default_tier(Deliverable::Code, &["release/1.2".into()]),
            RiskTier::R3
        );
        assert_eq!(
            default_tier(Deliverable::Code, &["test".into()]),
            RiskTier::R1
        );
    }

    #[test]
    fn the_rules_only_raise_what_the_brain_named() {
        let risk = Risk::assign(
            Some(RiskTier::R0),
            Some("read only".into()),
            Deliverable::Code,
            &["master".into()],
            at(),
        );
        assert_eq!(risk.tier, RiskTier::R3);
        assert_eq!(risk.source, RiskSource::Rule);
        assert_eq!(risk.history.len(), 2);
        assert_eq!(risk.history[0].by, RiskSource::Brain);

        let risk = Risk::assign(Some(RiskTier::R3), None, Deliverable::External, &[], at());
        assert_eq!(risk.tier, RiskTier::R3);
        assert_eq!(risk.source, RiskSource::Brain);
        assert_eq!(risk.history.len(), 1);

        let mut risk = Risk::assign(None, None, Deliverable::Conclusion, &[], at());
        assert_eq!(
            (risk.tier, risk.source),
            (RiskTier::R0, RiskSource::Default)
        );
        assert!(!risk.raise(RiskTier::R0, RiskSource::Rule, "x".into(), vec![], at()));
        assert!(risk.raise(
            RiskTier::R2,
            RiskSource::Rule,
            "sensitive".into(),
            vec!["migrations/1.sql".into()],
            at()
        ));
        assert!(!risk.raise(
            RiskTier::R1,
            RiskSource::Brain,
            "lower".into(),
            vec![],
            at()
        ));
        assert_eq!(risk.tier, RiskTier::R2);
        assert_eq!(risk.paths, vec!["migrations/1.sql".to_owned()]);
    }

    #[test]
    fn only_the_person_lowers_and_must_say_why() {
        let mut risk = Risk::assign(Some(RiskTier::R2), None, Deliverable::Code, &[], at());
        assert!(risk.set_by_person(RiskTier::R1, None, at()).is_err());
        assert!(
            risk.set_by_person(RiskTier::R1, Some("  ".into()), at())
                .is_err()
        );
        assert_eq!(
            risk.set_by_person(RiskTier::R1, Some("docs only".into()), at()),
            Ok(true)
        );
        assert_eq!(risk.tier, RiskTier::R1);
        assert_eq!(risk.source, RiskSource::Person);
        let last = risk.history.last().unwrap();
        assert_eq!(
            (last.from, last.to, last.reason.as_deref()),
            (Some(RiskTier::R2), RiskTier::R1, Some("docs only"))
        );
        // Raising needs no reason.
        assert_eq!(risk.set_by_person(RiskTier::R3, None, at()), Ok(true));
        assert_eq!(risk.set_by_person(RiskTier::R3, None, at()), Ok(false));
    }

    #[test]
    fn gates_follow_the_tier() {
        assert!(RiskTier::R1.delivers_itself() && !RiskTier::R2.delivers_itself());
        assert!(RiskTier::R2.requires_review() && !RiskTier::R1.requires_review());
        assert_eq!(RiskTier::R1.repair_limit(), 2);
        assert_eq!(RiskTier::R2.repair_limit(), 3);
        assert_eq!(RiskTier::R3.repair_limit(), 3);
        assert_eq!(RiskTier::R1.force(), ForcePolicy::Allowed);
        assert_eq!(RiskTier::R2.force(), ForcePolicy::NeedsReason);
        assert_eq!(RiskTier::R3.force(), ForcePolicy::EmergencyOnly);
        assert_eq!(RiskTier::R2.least_review_effort(), Some("high"));
        assert_eq!(RiskTier::R1.least_review_effort(), None);
    }

    #[test]
    fn sensitive_paths_match_directories_files_and_globs() {
        assert!(path_matches("migrations/", "migrations/0042_risk.sql"));
        assert!(path_matches("migrations", "migrations/0042_risk.sql"));
        assert!(!path_matches("migrations", "migrations_old/x.sql"));
        assert!(path_matches(
            "crates/server/src/security.rs",
            "crates/server/src/security.rs"
        ));
        assert!(path_matches("*.sql", "db/schema/a.sql"));
        assert!(!path_matches("*.sql", "db/schema/a.sqlx"));
        assert!(path_matches(
            "crates/*/src/auth.rs",
            "crates/server/src/auth.rs"
        ));
        assert!(!path_matches(
            "crates/*/auth.rs",
            "crates/server/src/auth.rs"
        ));
        assert!(path_matches(
            "crates/**/auth.rs",
            "crates/server/src/auth.rs"
        ));
        assert!(path_matches("crates/**/auth.rs", "crates/auth.rs"));
        assert!(path_matches(
            "packages/protocol/**",
            "packages/protocol/src/a.ts"
        ));
        assert!(path_matches("./docs/api.md", "docs/api.md"));
        assert!(!path_matches("", "docs/api.md"));
        let changed: Vec<String> = vec![
            "src/a.rs".into(),
            "migrations/1.sql".into(),
            "api/v1/user.proto".into(),
        ];
        let hits = sensitive_hits(&["migrations/".into(), "*.proto".into()], &changed);
        assert_eq!(hits, vec!["migrations/1.sql", "api/v1/user.proto"]);
    }
}
