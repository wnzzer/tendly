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
