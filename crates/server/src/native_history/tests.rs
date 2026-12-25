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

fn directory(name: &str) -> PathBuf {
    let path = env::temp_dir().join(format!("tendly-history-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&path).unwrap();
    dunce::canonicalize(path).unwrap()
}
fn lines(entries: &[Value]) -> String {
    entries.iter().map(|entry| format!("{entry}\n")).collect()
}
fn said(transcript: &Transcript) -> Vec<&str> {
    transcript
        .messages
        .iter()
        .map(|m| m.text.as_str())
        .collect()
}

const ID: &str = "11111111-2222-4333-8444-555555555555";

/// A Claude home holding one session of `/work/my_app`, as its lines.
fn claude_home(entries: &[Value]) -> (PathBuf, PathBuf) {
    let home = directory("claude");
    let project = home.join("projects/-work-my-app");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join(format!("{ID}.jsonl")), lines(entries)).unwrap();
    (home, PathBuf::from("/work/my_app"))
}
fn user(uuid: &str, parent: Option<&str>, text: &str) -> Value {
    json!({"type":"user","uuid":uuid,"parentUuid":parent,"cwd":"/work/my_app","message":{"role":"user","content":text}})
}
fn reply(uuid: &str, parent: &str, response: &str, block: Value) -> Value {
    json!({"type":"assistant","uuid":uuid,"parentUuid":parent,"timestamp":format!("t-{uuid}"),
        "message":{"id":response,"role":"assistant","model":"claude-fixture","content":[block]}})
}
fn text(text: &str) -> Value {
    json!({"type":"text","text":text})
}

#[test]
fn a_claude_conversation_follows_the_branch_that_was_kept() {
    let (home, cwd) = claude_home(&[
        json!({"type":"some-future-record","uuid":"z","parentUuid":"c"}),
        user("a", None, "Fix it 🦊"),
        reply("b", "a", "r1", text("Gone back on")),
        // Two calls in parallel, with the reply's words between them; the next
        // turn continues from the first call's result.
        reply("c", "a", "r2", json!({"type":"tool_use","id":"t1"})),
        reply("d", "c", "r2", text("Looking")),
        reply("e", "d", "r2", json!({"type":"tool_use","id":"t2"})),
        json!({"type":"user","uuid":"f","parentUuid":"c","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"secret output"}]}}),
        json!({"type":"user","uuid":"g","parentUuid":"f","isMeta":true,"message":{"content":"client's own note"}}),
        reply("h", "g", "r3", text("Done")),
        json!({"type":"system","uuid":"i","parentUuid":"h"}),
        json!({"type":"user","uuid":"s","parentUuid":null,"isSidechain":true,"message":{"content":"to a subagent"}}),
        json!("{\"cut"),
    ]);
    let transcript = claude::transcript(&home, &cwd, ID).unwrap();
    assert_eq!(
        said(&transcript)
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>(),
        ["Fix it 🦊", "Looking", "Done"]
    );
    assert_eq!(transcript.model.as_deref(), Some("claude-fixture"));
    let events = conversation(transcript).unwrap().events;
    assert_eq!(
        events[0],
        json!({"type":"message","id":"native-a","role":"user","text":"Fix it 🦊"})
    );
    assert_eq!(
        events.last().unwrap(),
        &json!({"type":"settings","model":"claude-fixture"})
    );
    for id in ["../../etc", "99999999-2222-4333-8444-555555555555"] {
        assert!(claude::transcript(&home, &cwd, id).is_err());
    }
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn a_claude_compaction_shows_its_summary_then_what_it_kept() {
    let kept = |metadata: Value| {
        let (home, cwd) = claude_home(&[
            user("a", None, "Long ago"),
            user("b", Some("a"), "Kept one"),
            reply("c", "b", "r1", text("Kept two")),
            json!({"type":"system","subtype":"compact_boundary","uuid":"d","parentUuid":null,"compactMetadata":metadata}),
            user("e", Some("d"), "Summary"),
            user("f", Some("e"), "Next"),
        ]);
        let transcript = claude::transcript(&home, &cwd, ID).unwrap();
        std::fs::remove_dir_all(home).unwrap();
        said(&transcript).join(", ")
    };
    let whole = "Summary, Kept one, Kept two, Next";
    let messages = |uuids: Value| json!({"preservedMessages":{"anchorUuid":"e","uuids":uuids}});
    assert_eq!(kept(messages(json!(["b", "c"]))), whole);
    let segment = json!({"preservedSegment":{"anchorUuid":"e","headUuid":"b","tailUuid":"c"}});
    assert_eq!(kept(segment), whole);
    assert_eq!(kept(messages(json!(["b", "lost"]))), "Summary, Next");
    assert_eq!(kept(json!({"trigger":"auto"})), "Summary, Next");
}

#[test]
fn claude_sessions_are_titled_by_name_then_by_what_was_typed() {
    let title = |entries: &[Value]| {
        let (home, cwd) = claude_home(entries);
        let (rows, truncated) = claude::list(&home, &cwd, LIMIT);
        assert!(!truncated);
        std::fs::remove_dir_all(home).unwrap();
        rows.into_iter().next().map(|row| row.title)
    };
    let command = user("a", None, "<command-name>/init</command-name>");
    let typed = user("c", None, "Fix\nthe login");
    let interrupted = user("b", None, "[Request interrupted by user for tool use]");
    let ai = json!({"type":"ai-title","aiTitle":"Generated"});
    let custom = json!({"type":"custom-title","customTitle":"Named \"by hand\" \\"});
    assert_eq!(title(std::slice::from_ref(&command)).unwrap(), "/init");
    assert_eq!(
        title(&[command, interrupted, typed.clone()]).unwrap(),
        "Fix the login"
    );
    assert_eq!(title(&[typed.clone(), ai.clone()]).unwrap(), "Generated");
    assert_eq!(title(&[typed, custom, ai]).unwrap(), "Named \"by hand\" \\");
    assert_eq!(title(&[json!({"type":"mode"})]), None, "nothing was said");
    let mut sidechain = user("a", None, "to a subagent");
    sidechain["isSidechain"] = json!(true);
    assert_eq!(title(&[sidechain]), None);
}

#[test]
fn a_long_claude_directory_is_found_by_its_hash_or_by_what_its_sessions_say() {
    let cwd = PathBuf::from(format!("/{}", "deep-目录/".repeat(30)));
    let (home, _) = claude_home(&[]);
    let name: String = format!("-{}", "deep----".repeat(30))[..200].to_owned();
    let session = lines(&[json!({"type":"user","cwd":cwd,"message":{"content":"Hi"}})]);
    let add = |suffix: &str, body: &str| {
        let project = home.join("projects").join(format!("{name}-{suffix}"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(format!("{ID}.jsonl")), body).unwrap();
    };
    let count = || claude::list(&home, &cwd, LIMIT).0.len();
    add("another", &session.replace("deep-目录/\"", "elsewhere\""));
    assert_eq!(count(), 0, "a shared prefix is not the same directory");
    add("otherhash", &session);
    assert_eq!(count(), 1);
    std::fs::remove_dir_all(home).unwrap();
}

#[test]
fn pi_sessions_are_the_workspaces_own_and_follow_the_active_branch() {
    let root = directory("pi");
    let (work, other) = (root.join("work"), root.join("other"));
    for (cwd, id, prompt) in [
        (&work, "pi-one", "Fix the login form"),
        (&other, "pi-two", "Somewhere else"),
    ] {
        std::fs::create_dir(cwd).unwrap();
        let sessions = root.join(format!("home/sessions/--{id}--"));
        std::fs::create_dir_all(&sessions).unwrap();
        let message = |id: &str, parent: Value, role: &str, words: &str| json!({"type":"message","id":id,"parentId":parent,"message":{"role":role,"content":[{"type":"text","text":words}]}});
        let body = lines(&[
            json!({"type":"session","id":id,"cwd":cwd}),
            message("a", Value::Null, "user", prompt),
            message("b", json!("a"), "assistant", "Abandoned"),
            message("c", json!("a"), "toolResult", "Output"),
            message("d", json!("c"), "assistant", "Fixed"),
        ]);
        std::fs::write(sessions.join(format!("2026_{id}.jsonl")), body).unwrap();
    }
    let home = root.join("home");
    let (rows, truncated) = pi::list(&home, &work, LIMIT);
    assert_eq!((rows.len(), truncated), (1, false));
    assert_eq!(rows[0].title, "Fix the login form");
    assert!(pi::list(&root.join("missing"), &work, LIMIT).0.is_empty());
    let transcript = pi::transcript(&home, &work, "pi-one").unwrap();
    assert_eq!(said(&transcript), ["Fix the login form", "Fixed"]);
    assert!(pi::transcript(&home, &work, "pi-two").is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn agy_conversations_listed_have_a_workspace_and_steps_and_are_the_persons_own() {
    let home = directory("agy");
    assert_eq!(gemini::list(&home, &home, LIMIT), Ok((vec![], false)));
    let uri = url::Url::from_file_path(&home).unwrap().to_string();
    let row = |id: &str, change: Value| {
        let mut row = json!({"ID":id,"Title":id,"WorkspaceURIs":[uri],"NumSteps":2,"UpdatedAt":"2026-11-25T00:00:00Z"});
        for (key, value) in change.as_object().unwrap() {
            row[key] = value.clone();
        }
        json!({"summary":row})
    };
    let conversations = json!({"conversations":{
        "1": row("old", json!({})),
        "2": row("new", json!({"UpdatedAt":"2026-11-26T00:00:00Z","Title":"","Preview":"First words"})),
        "3": row("empty", json!({"NumSteps":0})),
        "4": row("cloud", json!({"Cloud":true})),
        "5": row("internal", json!({"Internal":true})),
        "6": row("nowhere", json!({"WorkspaceURIs":[]})),
        "7": row("elsewhere", json!({"WorkspaceURIs":["file:///elsewhere"]})),
    }});
    std::fs::create_dir_all(home.join("antigravity-cli/cache")).unwrap();
    std::fs::write(
        home.join("antigravity-cli/cache/conversation_metadata.json"),
        conversations.to_string(),
    )
    .unwrap();
    let (rows, _) = gemini::list(&home, &home, LIMIT).unwrap();
    let titles: Vec<_> = rows.iter().map(|row| row.title.as_str()).collect();
    assert_eq!(titles, ["First words", "old"]);
    std::fs::remove_dir_all(home).unwrap();
}

#[tokio::test]
async fn codex_threads_are_scoped_paged_and_read_without_a_turn() {
    use crate::test_clients;
    let root = directory("codex");
    let row = json!({"id":"one","name":"修复 🦊 布局","cwd":root,"updatedAt":1700000000,"model":"gpt-fixture","reasoningEffort":"high"});
    let page = |cursor: Value| json!({"data":[row, {"id":"foreign","cwd":"/foreign","updatedAt":1}, {"id":"unscoped","updatedAt":1}],"nextCursor":cursor});
    let thread = json!({"thread":{"cwd":root,"model":"gpt-fixture","reasoningEffort":"high","turns":[{"items":[
        {"type":"userMessage","id":"u","content":[{"type":"text","text":"历史 🦊"}]},
        {"type":"commandExecution","id":"x","text":"private"},
        {"type":"agentMessage","id":"a","text":"Loaded reply"},
    ]}]}});
    let spec = || tendly_runtime::SpawnSpec {
        program: test_clients::find(&root, "codex").unwrap(),
        args: vec![],
        cwd: root.clone(),
        env: Default::default(),
        env_remove: vec![],
    };
    test_clients::codex(
        &root,
        &json!({"thread/list":[page(json!("next")), page(Value::Null)],"thread/read":thread}),
    );
    let (rows, truncated) = codex::list(&spec(), LIMIT).await.unwrap();
    assert_eq!((rows.len(), truncated), (1, false));
    assert_eq!(rows[0].title, "修复 🦊 布局");
    assert_eq!(rows[0].effort.as_deref(), Some("high"));
    let events = conversation(codex::transcript(&spec(), "one").await.unwrap())
        .unwrap()
        .events;
    let words: Vec<_> = events.iter().filter_map(|e| e["text"].as_str()).collect();
    assert_eq!(words, ["历史 🦊", "Loaded reply"]);
    assert_eq!(events[2]["effort"], "high");
    assert_eq!(
        test_clients::methods(&root),
        [
            "initialize",
            "initialized",
            "thread/list",
            "thread/list",
            "initialize",
            "initialized",
            "thread/read"
        ]
    );

    test_clients::codex(&root, &json!({"thread/list":page(json!("stuck"))}));
    let stuck = codex::list(&spec(), LIMIT).await.unwrap_err();
    assert!(stuck.contains("did not advance"));
    std::fs::remove_dir_all(root).unwrap();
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
