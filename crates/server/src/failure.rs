//! What a client's error says about the endpoint: out of quota, rate
//! limited, or refusing the account, and when it comes back if it says. One
//! set of rules, read by the stall check (stall.rs), the official accounts'
//! allowance (accounts/refresh.rs), a session's quota flag and endpoint
//! health (endpoint_health.rs).

use chrono::{DateTime, Utc};
use tendly_domain::StallKind;

/// A rule: words that, said by the client, mean `kind`. A `strong` rule is
/// specific enough to trust in a reply; the others only in an error.
struct Rule {
    words: &'static str,
    kind: StallKind,
    strong: bool,
}

const fn rule(words: &'static str, kind: StallKind, strong: bool) -> Rule {
    Rule {
        words,
        kind,
        strong,
    }
}

/// Matched lowercased, in this order: quota before rate limit before auth,
/// since a quota message often also says 429.
const RULES: &[Rule] = &[
    // Gemini / Antigravity: "⚠ Individual quota reached. Please upgrade your
    // subscription to increase your limits. Resets in 3h51m26s."
    rule("individual quota reached", StallKind::Quota, true),
    rule(
        "upgrade your subscription to increase your limits",
        StallKind::Quota,
        true,
    ),
    rule("resource_exhausted", StallKind::Quota, true),
    rule("resource has been exhausted", StallKind::Quota, true),
    rule("resourceexhausted", StallKind::Quota, true),
    rule("quota exceeded", StallKind::Quota, true),
    rule("exceeded your current quota", StallKind::Quota, true),
    rule("insufficient_quota", StallKind::Quota, true),
    // Claude Code: "Claude AI usage limit reached|1733000000", "5-hour limit
    // reached ∙ resets 3pm", "You've reached your usage limit".
    rule("usage limit reached", StallKind::Quota, true),
    rule("reached your usage limit", StallKind::Quota, true),
    rule("limit reached ∙ resets", StallKind::Quota, true),
    rule("limit reached · resets", StallKind::Quota, true),
    rule("credit balance is too low", StallKind::Quota, true),
    // Codex: "You've hit your usage limit. … try again in 2 hours 5 minutes."
    rule("hit your usage limit", StallKind::Quota, true),
    rule("usage_limit_reached", StallKind::Quota, true),
    rule("usage limit has been reached", StallKind::Quota, true),
    // Pi and API keys of any provider.
    rule("out of credits", StallKind::Quota, false),
    rule("insufficient credits", StallKind::Quota, false),
    rule("insufficient balance", StallKind::Quota, false),
    rule("billing hard limit", StallKind::Quota, false),
    rule("out of balance", StallKind::Quota, false),
    rule("hit your limit", StallKind::Quota, false),
    rule("usage limit", StallKind::Quota, false),
    rule("limit reached", StallKind::Quota, false),
    rule("额度用尽", StallKind::Quota, false),
    rule("额度不足", StallKind::Quota, false),
    rule("额度耗尽", StallKind::Quota, false),
    rule("余额不足", StallKind::Quota, false),
    rule("quota", StallKind::Quota, false),
    rule("rate_limit_error", StallKind::RateLimit, true),
    rule("rate limit exceeded", StallKind::RateLimit, false),
    rule("rate_limit_exceeded", StallKind::RateLimit, false),
    rule("too many requests", StallKind::RateLimit, false),
    rule("rate limit", StallKind::RateLimit, false),
    rule("429", StallKind::RateLimit, false),
    rule("authentication_error", StallKind::Auth, true),
    rule("authentication failed", StallKind::Auth, false),
    rule("expired credentials", StallKind::Auth, false),
    rule("invalid api key", StallKind::Auth, true),
    rule("invalid x-api-key", StallKind::Auth, true),
    rule("api key not valid", StallKind::Auth, true),
    rule("please run /login", StallKind::Auth, true),
    rule("oauth token has expired", StallKind::Auth, true),
    rule("invalid_api_key", StallKind::Auth, false),
    rule("permission_error", StallKind::Auth, false),
    rule("missing api key", StallKind::Auth, false),
    rule("api key is invalid", StallKind::Auth, false),
    rule("invalid access token", StallKind::Auth, false),
    rule("invalid bearer token", StallKind::Auth, false),
    rule("expired token", StallKind::Auth, false),
    rule("invalid credentials", StallKind::Auth, false),
    rule("failed to authenticate", StallKind::Auth, false),
    rule("authentication required", StallKind::Auth, false),
    rule("not authenticated", StallKind::Auth, false),
    rule("disabled organization", StallKind::Auth, false),
    rule("organization has been disabled", StallKind::Auth, false),
    rule("organization is disabled", StallKind::Auth, false),
    rule("account has been disabled", StallKind::Auth, false),
    rule("account is disabled", StallKind::Auth, false),
    rule("incorrect api key", StallKind::Auth, false),
    rule("invalid_grant", StallKind::Auth, false),
    rule("not logged in", StallKind::Auth, false),
    rule("token has expired", StallKind::Auth, false),
    rule("unauthorized", StallKind::Auth, false),
    rule("401", StallKind::Auth, false),
];

/// A reply is read as the client's complaint only when it is short and the
/// words come right at its start: a worker that writes about quotas is not
/// out of one.
const REPLY_LIMIT: usize = 600;
const REPLY_LEAD: usize = 80;

/// What a client's error says, by every rule; with when it resets, if it says.
pub fn classify(text: &str) -> Option<(StallKind, Option<chrono::Duration>)> {
    let lower = text.to_lowercase();
    RULES
        .iter()
        .find(|rule| lower.contains(rule.words))
        .map(|rule| (rule.kind, resets_in(&lower)))
}

/// What the last reply of a turn says, by the strong rules only, found near
/// its start in a short reply.
pub fn classify_reply(text: &str) -> Option<(StallKind, Option<chrono::Duration>)> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > REPLY_LIMIT {
        return None;
    }
    let lower = trimmed.to_lowercase();
    RULES
        .iter()
        .filter(|rule| rule.strong)
        .find(|rule| {
            lower
                .find(rule.words)
                .is_some_and(|at| lower[..at].chars().count() <= REPLY_LEAD)
        })
        .map(|rule| (rule.kind, resets_in(&lower)))
}

/// How long until the endpoint comes back, if the error says.
pub fn resets_in(lower: &str) -> Option<chrono::Duration> {
    let now = Utc::now();
    resets_at(lower, now).map(|at| at - now)
}

/// When the endpoint comes back, if the error says: "resets in 3h51m26s",
/// "try again in 2 hours 5 minutes", "retry after 30 seconds", or Claude
/// Code's "limit reached|1733000000" (a Unix time).
pub fn resets_at(text: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let lower = text.to_lowercase();
    for lead in [
        "resets in",
        "reset in",
        "try again in",
        "retry in",
        "retry after",
        "available again in",
    ] {
        if let Some(at) = lower.find(lead)
            && let Some(duration) = duration(&lower[at + lead.len()..])
        {
            return Some(now + duration);
        }
    }
    let (_, after) = lower.split_once("limit reached|")?;
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    let at = DateTime::from_timestamp(digits.parse().ok()?, 0)?;
    (at > now).then_some(at)
}

/// "3h51m26s", "2 hours 5 minutes", "45s", "1 day, 2 hours and 3 minutes".
fn duration(text: &str) -> Option<chrono::Duration> {
    let mut rest = text;
    let mut seconds: i64 = 0;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if let Some(after) = rest.strip_prefix("and ") {
            rest = after.trim_start();
        }
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            break;
        }
        let number: i64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let unit_len = rest.chars().take_while(char::is_ascii_alphabetic).count();
        let unit = &rest[..unit_len];
        let scale = match unit {
            "d" | "day" | "days" => 86_400,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            _ => break,
        };
        seconds = seconds.saturating_add(number.saturating_mul(scale));
        rest = &rest[unit_len..];
    }
    // A month is as far as any allowance resets; more is a misreading.
    (seconds > 0 && seconds <= 30 * 86_400).then(|| chrono::Duration::seconds(seconds))
}

/// Whether the error is an endpoint refusing the account or its key.
pub fn is_auth(text: &str) -> bool {
    matches!(classify(text), Some((StallKind::Auth, _)))
}

/// Whether the error is the allowance used up (not a brief rate limit).
pub fn is_quota(text: &str) -> bool {
    matches!(classify(text), Some((StallKind::Quota, _)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gemini_quota_reply_is_read_with_its_reset() {
        let reply = "⚠ Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 3h51m26s.";
        let (kind, resets) = classify_reply(reply).unwrap();
        assert_eq!(kind, StallKind::Quota);
        assert_eq!(
            resets,
            Some(chrono::Duration::seconds(3 * 3600 + 51 * 60 + 26))
        );
    }

    #[test]
    fn each_clients_limit_words_are_known() {
        for (text, kind) in [
            ("Claude AI usage limit reached|4102444800", StallKind::Quota),
            ("5-hour limit reached ∙ resets 3pm", StallKind::Quota),
            (
                "You've hit your usage limit. Upgrade to Pro or try again in 2 hours 5 minutes.",
                StallKind::Quota,
            ),
            (
                "Your credit balance is too low to access the Anthropic API.",
                StallKind::Quota,
            ),
            ("429 RESOURCE_EXHAUSTED", StallKind::Quota),
            (
                "API Error: 429 {\"type\":\"rate_limit_error\"}",
                StallKind::RateLimit,
            ),
            ("Invalid API key · Please run /login", StallKind::Auth),
            ("OAuth token has expired", StallKind::Auth),
        ] {
            assert_eq!(classify(text).map(|found| found.0), Some(kind), "{text}");
        }
        assert!(
            classify("try again in 2 hours 5 minutes, please").is_none(),
            "no rule, no stall"
        );
        assert_eq!(
            resets_in("you've hit your usage limit. try again in 2 hours 5 minutes."),
            Some(chrono::Duration::minutes(125))
        );
        assert!(resets_in("claude ai usage limit reached|4102444800").is_some());
        assert_eq!(
            resets_in("retry after 30 seconds"),
            Some(chrono::Duration::seconds(30))
        );
        assert_eq!(
            resets_in("resets in 1 day, 2 hours and 3 minutes"),
            Some(chrono::Duration::minutes(1563))
        );
    }

    #[test]
    fn a_reply_about_quotas_is_not_a_stall() {
        // Weak words, or strong ones deep in a long reply, are the worker's own.
        assert!(classify_reply("I added a check for HTTP 429 and quota errors.").is_none());
        let long = format!("{} individual quota reached", "Done. ".repeat(30));
        assert!(classify_reply(&long).is_none());
        // Generic auth/rate-limit phrases can come from git or third-party APIs;
        // only structured client errors classify them, not free-form replies.
        for text in [
            "Authentication failed pushing to git remote",
            "Expired credentials for external package registry",
            "GitHub API rate limit exceeded",
            "rate_limit_exceeded from upstream webhook",
        ] {
            assert!(classify_reply(text).is_none(), "{text}");
            assert!(classify(text).is_some(), "{text}");
        }
    }

    #[test]
    fn each_copy_s_words_are_read_the_same() {
        for text in [
            "Quota exceeded",
            "余额不足",
            "You've hit your limit",
            "ResourceExhausted",
        ] {
            assert!(is_quota(text), "{text}");
        }
        for text in [
            "permission_error: organization has been disabled",
            "Invalid credentials",
        ] {
            assert!(is_auth(text), "{text}");
        }
        assert!(!is_quota("429 Too Many Requests"));
        assert!(classify("The native client is not ready.").is_none());
    }
}
