//! Summing what the clients reported spending, per session.

use super::*;
use serde_json::json;

#[test]
fn only_reported_turn_usage_is_summed_and_unmeasured_sessions_have_no_entry() {
    let fixture = TempProfileDatabase::new();
    let store = Store::open(&fixture.path).unwrap();
    let workspace = store.create_workspace("usage", "/fixture/usage").unwrap();
    let measured = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "measured")
        .unwrap();
    let silent = store
        .create_session(workspace.id, ProviderKind::Codex, "silent")
        .unwrap();
    for event in [
        json!({"type":"message","id":"m1","role":"assistant","text":"hi","delta":false}),
        // A context meter reading is not a turn's cost.
        json!({"type":"usage","input_tokens":900,"output_tokens":30,"context_tokens":900}),
        json!({"type":"usage","turn":{"input":100,"output":20,"cached":60}}),
        json!({"type":"usage","message_id":"m1","turn":{"input":5,"output":7,"cached":0}}),
    ] {
        store.append_conversation_event(measured.id, event).unwrap();
    }
    store
        .append_conversation_event(silent.id, json!({"type":"usage","input_tokens":1}))
        .unwrap();

    let totals = store
        .session_token_usage(&[measured.id, silent.id])
        .unwrap();
    assert_eq!(totals.len(), 1, "no turn report, no entry");
    assert_eq!(
        totals[&measured.id],
        SessionTokens {
            reports: 2,
            input: 105,
            output: 27,
            cached: 60,
        }
    );
}

#[test]
fn a_turns_cost_is_dated_when_stored_and_summed_from_an_instant() {
    let fixture = TempProfileDatabase::new();
    let store = Store::open(&fixture.path).unwrap();
    let workspace = store.create_workspace("usage", "/fixture/usage").unwrap();
    let session = store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "dated")
        .unwrap();
    let silent = store
        .create_session(workspace.id, ProviderKind::Codex, "silent")
        .unwrap();
    let before = Utc::now();
    let stored = store
        .append_conversation_event(
            session.id,
            json!({"type":"usage","turn":{"input":100,"output":20,"cached":60}}),
        )
        .unwrap();
    let at = DateTime::parse_from_rfc3339(stored["at"].as_str().unwrap()).unwrap();
    assert!(at.with_timezone(&Utc) >= before - chrono::Duration::milliseconds(1));
    // A context reading is not a turn's cost, and is left as it was.
    let reading = store
        .append_conversation_event(session.id, json!({"type":"usage","context_tokens":9}))
        .unwrap();
    assert!(reading.get("at").is_none());
    for event in [
        // Yesterday's turn, and one stored before reports carried a time.
        json!({"type":"usage","at":"2000-01-01T00:00:00.000Z","turn":{"input":7,"output":7,"cached":0}}),
        json!({"type":"usage","at":null,"turn":{"input":5,"output":5,"cached":0}}),
    ] {
        store.append_conversation_event(session.id, event).unwrap();
    }

    let today = store
        .session_usage(
            &[session.id, silent.id],
            Some(before - chrono::Duration::seconds(1)),
        )
        .unwrap();
    assert_eq!(today.len(), 1, "no turn report, no entry");
    assert_eq!(
        today[&session.id].since,
        SessionTokens {
            reports: 1,
            input: 100,
            output: 20,
            cached: 60,
        }
    );
    let later = store
        .session_usage(&[session.id], Some(Utc::now() + chrono::Duration::hours(1)))
        .unwrap();
    assert_eq!(later[&session.id].since.input, 0);
    assert_eq!(later[&session.id].undated, 1);
    // The running total is unchanged by dating.
    assert_eq!(
        store.session_token_usage(&[session.id]).unwrap()[&session.id].input,
        112
    );
}
