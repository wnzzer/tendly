//! The clients' saved sessions, read from files written the way they write them.
use super::*;

#[test]
fn native_identifiers_cannot_be_paths_flags_or_unbounded_input() {
    for id in ["thread_01", "019aa-bb", "A"] {
        assert!(valid_id(id), "{id:?}");
    }
    for id in [
        "",
        "../thread",
        "/thread",
        "--all",
        "a b",
        "a\n",
        "a\0",
        "编号",
    ] {
        assert!(!valid_id(id), "{id:?}");
    }
    assert!(!valid_id(&"a".repeat(129)));
    assert!(valid_id(&"a".repeat(128)));
}

/// A listing a test wrote by hand instead of a client's files, for what is not
/// about reading them. Leaves `bridge-used` to show the source was read.
pub(super) fn fixture(config_dir: &Path) -> Option<HistoryList> {
    let raw = std::fs::read(config_dir.join("history-fixture.json")).ok()?;
    std::fs::write(config_dir.join("bridge-used"), "fixture only").unwrap();
    Some(serde_json::from_slice(&raw).unwrap())
}

/// Reads every Claude session on this machine and prints hashes of the result,
/// to compare with another reader. Never part of a normal run.
#[test]
#[ignore]
fn dump_local_claude_history() {
    use sha2::{Digest, Sha256};
    let hash = |text: &str| {
        let digest = Sha256::digest(text.as_bytes());
        digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    let config = PathBuf::from(env::var("TENDLY_COMPARE_HOME").unwrap());
    let mut out = String::new();
    for line in std::fs::read_to_string(env::var("TENDLY_COMPARE_WITH").unwrap())
        .unwrap()
        .lines()
    {
        let base: Value = serde_json::from_str(line).unwrap();
        let cwd = PathBuf::from(base["cwd"].as_str().unwrap_or_default());
        let result = if base["kind"] == "list" {
            let (rows, truncated) = claude::list(&config, &cwd, LIMIT);
            let raw: Vec<_> = rows
                .iter()
                .map(|r| json!([r.id, hash(&r.title), r.cwd, r.time_ms, r.model]))
                .collect();
            json!({"kind":"list","dir":base["dir"],"truncated":truncated,"raw":raw})
        } else if base["kind"] == "msgs" {
            let id = base["id"].as_str().unwrap();
            let read = claude::transcript(&config, &cwd, id).unwrap();
            let model = read.model.clone();
            let events: Vec<_> = read
                .messages
                .iter()
                .filter(|m| !m.text.is_empty())
                .map(|m| json!([format!("native-{}", m.id), m.role, hash(&m.text)]))
                .collect();
            json!({"kind":"msgs","id":id,"model":model,"events":events})
        } else {
            continue;
        };
        out.push_str(&format!("{result}\n"));
    }
    std::fs::write(env::var("TENDLY_COMPARE_OUT").unwrap(), out).unwrap();
}
