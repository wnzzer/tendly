//! Reading sessions through a filter and a page: what `tendly_list sessions`
//! answers with, and the count that tells a short page from the end.

use super::*;

#[test]
fn a_session_page_filters_counts_and_continues_where_it_stopped() {
    let fixture = TempProfileDatabase::new();
    let store = Store::open(&fixture.path).unwrap();
    let here = store.create_workspace("here", "/fixture/here").unwrap();
    let elsewhere = store
        .create_workspace("elsewhere", "/fixture/elsewhere")
        .unwrap();
    let mut ids = Vec::new();
    for title in ["Api rework", "api tests", "Docs", "Release notes"] {
        ids.push(
            store
                .create_session(here.id, ProviderKind::Codex, title)
                .unwrap()
                .id,
        );
    }
    let other = store
        .create_session(elsewhere.id, ProviderKind::Codex, "api elsewhere")
        .unwrap();
    store
        .set_session_status(ids[2], SessionStatus::Running)
        .unwrap();
    store.set_session_archived(ids[3], true).unwrap();

    // Everything, newest first, unless archived sessions are asked for.
    let all = store.query_sessions(&SessionQuery::default()).unwrap();
    assert_eq!(all.total, 4);
    assert_eq!(all.sessions.len(), 4);
    assert!(
        all.sessions
            .iter()
            .all(|session| session.archived_at.is_none())
    );

    // One workspace only: the boundary a caller filters by.
    let here_only = store
        .query_sessions(&SessionQuery {
            workspace: Some(here.id),
            include_archived: true,
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(here_only.total, 4);
    assert!(
        here_only
            .sessions
            .iter()
            .all(|session| session.id != other.id)
    );

    // A status, a title substring in any case, and a start time.
    let running = store
        .query_sessions(&SessionQuery {
            status: Some(SessionStatus::Running),
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(running.total, 1);
    assert_eq!(running.sessions[0].id, ids[2]);
    let matching = store
        .query_sessions(&SessionQuery {
            matching: Some("API".into()),
            include_archived: true,
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(matching.total, 3);
    let later = store
        .query_sessions(&SessionQuery {
            since: Some(Utc::now() + chrono::Duration::hours(1)),
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(later.total, 0);
    let earlier = store
        .query_sessions(&SessionQuery {
            since: Some(Utc::now() - chrono::Duration::hours(1)),
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(earlier.total, 4);

    // A page says how many match in all, so a caller knows it is not the end.
    let first = store
        .query_sessions(&SessionQuery {
            limit: Some(2),
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(first.total, 4);
    assert_eq!(first.sessions.len(), 2);
    let second = store
        .query_sessions(&SessionQuery {
            limit: Some(2),
            offset: 2,
            ..SessionQuery::default()
        })
        .unwrap();
    assert_eq!(second.total, 4);
    assert_eq!(second.sessions.len(), 2);
    assert!(
        first
            .sessions
            .iter()
            .all(|session| { !second.sessions.iter().any(|other| other.id == session.id) })
    );
    let past_the_end = store
        .query_sessions(&SessionQuery {
            limit: Some(2),
            offset: 9,
            ..SessionQuery::default()
        })
        .unwrap();
    assert!(past_the_end.sessions.is_empty());
    assert_eq!(past_the_end.total, 4);

    // No limit is the old list_sessions, archived sessions included.
    let every = store.list_sessions(Some(here.id)).unwrap();
    assert_eq!(every.len(), 4);
}
