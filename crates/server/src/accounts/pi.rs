//! Pi signs in inside Pi itself, with /login, and keeps what it stored in
//! auth.json under its home. Reading whether that file names any provider is
//! all an account check does: the credentials themselves are never read out.

use super::*;

pub(super) fn run(operation: &Operation, job: Job) -> std::result::Result<Report, Failure> {
    if !matches!(job, Job::Read { .. } | Job::Usage) {
        return Err(Failure::Unsupported);
    }
    let home = operation
        .reference
        .config_env
        .as_deref()
        .map_or(operation.config_dir(), Path::new);
    let stored: Value = fs::read(home.join("auth.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let providers: Vec<&str> = stored
        .as_object()
        .into_iter()
        .flat_map(|stored| stored.keys())
        .map(String::as_str)
        .filter(|name| {
            (1..=64).contains(&name.len())
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        })
        .collect();
    Ok(Report {
        status: if providers.is_empty() {
            "signed_out"
        } else {
            "signed_in"
        },
        plan: (!providers.is_empty()).then(|| providers[..providers.len().min(6)].join(", ")),
        ..Report::default()
    })
}
