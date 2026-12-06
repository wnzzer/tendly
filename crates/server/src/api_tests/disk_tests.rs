//! Disk admission and reclamation: a ticket waits for space instead of
//! starting a worker that would run out of it, and only build output Tendly
//! registered itself is ever removed.

use super::agent_roles_tests::{agent_call, running};
#[cfg(unix)]
use super::orchestrator_tests::git;
use super::*;
use tendly_domain::TicketStage;

/// A brain with one approved, queued ticket.
async fn queued_ticket(f: &Fixture) -> (Session, tendly_domain::Ticket) {
    let workspace = f
        .state
        .store
        .create_workspace("disk", f.path.join("repo").to_str().unwrap())
        .unwrap();
    let brain = f
        .state
        .store
        .create_session(workspace.id, ProviderKind::ClaudeCode, "brain")
        .unwrap();
    let (code, _) = call(
        f.app(),
        "PUT",
        &format!("/api/sessions/{}/role", brain.id),
        json!({ "role": "brain" }),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let token = running(f, &brain).await;
    let planned = agent_call(
        f,
        &token,
        "tendly_ticket",
        json!({
            "action": "plan", "title": "Disk", "tickets": [{
                "key": "A", "title": "Ticket A", "task": "Do it", "provider": "codex",
                "endpoint_id": f.endpoint("codex"), "deliverable": "conclusion", "review": false,
            }],
        }),
    )
    .await;
    assert_eq!(planned["isError"], false, "{planned}");
    let plan = tool_text(&planned);
    let requirement = plan["requirement_id"].as_str().unwrap().to_owned();
    let (code, _) = call(
        f.app(),
        "POST",
        &format!("/api/orchestrator/requirements/{requirement}/approve"),
        Value::Null,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let id: Uuid = plan["tickets"][0]["id"].as_str().unwrap().parse().unwrap();
    let ticket = f.state.store.ticket(id).unwrap().unwrap();
    (brain, ticket)
}

fn disk_notices(f: &Fixture, brain: Uuid) -> usize {
    let queued = crate::scheduler::queued_notices(&f.state, brain)
        .iter()
        .filter(|text| text.contains(crate::disk::HOLD))
        .count();
    let told = f
        .state
        .store
        .conversation(brain)
        .unwrap()
        .events
        .iter()
        .filter(|e| {
            e["role"] == "user"
                && e["text"]
                    .as_str()
                    .is_some_and(|t| t.contains(crate::disk::HOLD))
        })
        .count();
    queued + told
}

async fn set_minimum(f: &Fixture, gib: u64) -> StatusCode {
    let (_, mut settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    let settings = settings.as_object_mut().unwrap();
    for read_only in [
        "native_chats",
        "slots_in_use",
        "disk_readings",
        "endpoint_load",
    ] {
        settings.remove(read_only);
    }
    settings.insert("disk_min_free_gib".into(), json!(gib));
    let (code, _) = call(
        f.app(),
        "PUT",
        "/api/orchestrator/settings",
        Value::Object(settings.clone()),
    )
    .await;
    code
}

/// A scheduler test must not depend on how much space the host has left: the
/// fixture starts with the gate off, so a ticket starts even where a build
/// host's disk is nearly full.
#[tokio::test]
async fn fixtures_start_tickets_whatever_the_host_has_free() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    assert_eq!(crate::scheduler::settings(&f.state).disk_min_free_gib, 0);
    let (_, ticket) = queued_ticket(&f).await;
    assert!(crate::disk::admit(&f.state, &ticket, &[]).await);
    assert_eq!(crate::disk::hold(&f.state, ticket.id), None);
    // The gate itself still works once a test asks for it.
    assert_eq!(set_minimum(&f, 1_000_000).await, StatusCode::OK);
    assert!(!crate::disk::admit(&f.state, &ticket, &[]).await);
}

#[tokio::test]
async fn low_disk_holds_the_ticket_queued_and_tells_the_brain_once() {
    let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
    let (brain, ticket) = queued_ticket(&f).await;
    // More than any test machine has free.
    assert_eq!(set_minimum(&f, 1_000_000).await, StatusCode::OK);
    for _ in 0..3 {
        crate::scheduler::pass(&f.state).await;
    }
    let held = f.state.store.ticket(ticket.id).unwrap().unwrap();
    assert_eq!(held.stage, TicketStage::Queued);
    assert_eq!(held.session_id, None, "no worker was started");
    assert_eq!(
        crate::scheduler::blocked(ticket.id).as_deref(),
        Some(crate::disk::HOLD)
    );
    assert_eq!(disk_notices(&f, brain.id), 1, "the brain is woken once");

    let (code, settings) = call(f.app(), "GET", "/api/orchestrator/settings", Value::Null).await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(settings["disk_min_free_gib"], 1_000_000);
    assert!(
        settings["disk_readings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|reading| reading["low"] == true),
        "{settings}"
    );

    // The person may switch the gate off; the hold is released.
    assert_eq!(set_minimum(&f, 0).await, StatusCode::OK);
    assert!(crate::disk::admit(&f.state, &held, &[]).await);
    assert_eq!(crate::disk::hold(&f.state, ticket.id), None);
    // The default is 20 GiB, and the bound is enforced.
    assert_eq!(set_minimum(&f, 1_000_001).await, StatusCode::BAD_REQUEST);
    assert_eq!(crate::scheduler::Settings::default().disk_min_free_gib, 20);
}

#[cfg(unix)]
mod reclaim {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Checkout {
        worker: Session,
        worktree: PathBuf,
    }

    /// The ticket's worker in an isolated worktree that ignores `/target`.
    fn checkout(f: &Fixture, ticket: &tendly_domain::Ticket) -> Checkout {
        let root = dunce::canonicalize(&f.path).unwrap();
        let repo = root.join("repo");
        fs::write(repo.join(".gitignore"), "/target\n").unwrap();
        git(&repo, &["checkout", "-qb", "main"]);
        git(&repo, &["add", ".gitignore"]);
        git(&repo, &["commit", "-qm", "start"]);
        let worktree = root.join("wt");
        git(
            &repo,
            &["worktree", "add", "-qb", "work", worktree.to_str().unwrap()],
        );
        let worker = f
            .state
            .store
            .create_session(ticket.workspace_id, ProviderKind::Codex, "worker")
            .unwrap();
        assert!(
            f.state
                .store
                .set_session_checkout(
                    worker.id,
                    worktree.to_str(),
                    Some("work"),
                    Some("main"),
                    "test",
                )
                .unwrap()
        );
        let mut current = f.state.store.ticket(ticket.id).unwrap().unwrap();
        current.session_id = Some(worker.id);
        current.stage = TicketStage::Running;
        f.state.store.update_ticket(&current).unwrap();
        let worker = f.state.store.get_session(worker.id).unwrap().unwrap();
        Checkout { worker, worktree }
    }

    fn set_stage(f: &Fixture, id: Uuid, stage: TicketStage) {
        let mut ticket = f.state.store.ticket(id).unwrap().unwrap();
        ticket.stage = stage;
        f.state.store.update_ticket(&ticket).unwrap();
    }

    async fn preview(f: &Fixture) -> Vec<Value> {
        let (code, body) = call(
            f.app(),
            "GET",
            "/api/orchestrator/disk/reclaim",
            Value::Null,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body.as_array().unwrap().clone()
    }

    async fn reclaim(f: &Fixture, ids: Vec<Value>) -> Vec<Value> {
        let (code, body) = call(
            f.app(),
            "POST",
            "/api/orchestrator/disk/reclaim",
            Value::Array(ids),
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{body}");
        body.as_array().unwrap().clone()
    }

    #[tokio::test]
    async fn only_registered_idle_output_of_a_closed_ticket_is_removed() {
        let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let (_, ticket) = queued_ticket(&f).await;
        let Checkout { worker, worktree } = checkout(&f, &ticket);
        let target = worktree.join("target");
        crate::disk::register_target(&f.state, &worker, &target);
        fs::write(target.join("build.o"), vec![7u8; 64 * 1024]).unwrap();
        // The worker's own files and an unregistered build directory.
        fs::write(worktree.join("notes.txt"), "uncommitted").unwrap();
        fs::create_dir(worktree.join("dist")).unwrap();
        fs::write(worktree.join("dist/out"), "keep").unwrap();

        // Still running: nothing is reclaimable.
        assert!(preview(&f).await.is_empty());

        set_stage(&f, ticket.id, TicketStage::Delivered);
        let items = preview(&f).await;
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0]["path"], target.to_str().unwrap());
        assert!(items[0]["bytes"].as_u64().unwrap() > 0);

        // A process holding a file open keeps it.
        let open = fs::File::open(target.join("build.o")).unwrap();
        assert!(
            preview(&f).await.is_empty(),
            "an open file keeps the output"
        );
        assert!(reclaim(&f, vec![items[0]["id"].clone()]).await.is_empty());
        assert!(target.exists());
        drop(open);

        // A link inside the output is refused outright.
        let outside = f.path.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("precious"), "keep").unwrap();
        symlink(&outside, target.join("link")).unwrap();
        assert!(preview(&f).await.is_empty(), "a link is never followed");
        fs::remove_file(target.join("link")).unwrap();

        let removed = reclaim(&f, vec![items[0]["id"].clone()]).await;
        assert_eq!(removed.len(), 1, "{removed:?}");
        assert!(!target.exists());
        assert_eq!(
            fs::read_to_string(worktree.join("notes.txt")).unwrap(),
            "uncommitted"
        );
        assert!(worktree.join("dist/out").exists());
        assert!(outside.join("precious").exists());
        assert!(preview(&f).await.is_empty(), "its record is gone too");

        // A directory that predates the allocation is never registered.
        fs::create_dir(&target).unwrap();
        crate::disk::register_target(&f.state, &worker, &target);
        assert!(preview(&f).await.is_empty());
    }

    #[tokio::test]
    async fn a_scratch_directory_replaced_by_a_link_is_left_alone() {
        let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let (_, ticket) = queued_ticket(&f).await;
        let Checkout { worker, .. } = checkout(&f, &ticket);
        let reviewer = f
            .state
            .store
            .create_session(ticket.workspace_id, ProviderKind::ClaudeCode, "reviewer")
            .unwrap();
        f.state
            .store
            .set_agent_parent(reviewer.id, worker.id)
            .unwrap();

        let scratch = crate::disk::scratch(&f.state, &reviewer).unwrap().unwrap();
        assert!(scratch.is_dir());
        assert_eq!(
            crate::disk::scratch(&f.state, &reviewer).unwrap(),
            Some(scratch.clone()),
            "the same session keeps its directory"
        );
        fs::write(scratch.join("export.tar"), "temporary").unwrap();

        // Swapped for a link to somewhere else: neither listed nor removed.
        let victim = f.path.join("victim");
        fs::create_dir(&victim).unwrap();
        fs::write(victim.join("data"), "keep").unwrap();
        fs::remove_dir_all(&scratch).unwrap();
        symlink(&victim, &scratch).unwrap();
        assert!(preview(&f).await.is_empty());
        crate::disk::sweep_for_test(&f.state).await;
        assert!(victim.join("data").exists());
        assert!(fs::symlink_metadata(&scratch).unwrap().is_symlink());

        // A real scratch directory of a stopped reviewer is swept.
        fs::remove_file(&scratch).unwrap();
        let second = f
            .state
            .store
            .create_session(ticket.workspace_id, ProviderKind::ClaudeCode, "reviewer 2")
            .unwrap();
        f.state
            .store
            .set_agent_parent(second.id, worker.id)
            .unwrap();
        let scratch = crate::disk::scratch(&f.state, &second).unwrap().unwrap();
        fs::write(scratch.join("export.tar"), "temporary").unwrap();
        crate::disk::sweep_for_test(&f.state).await;
        assert!(!scratch.exists());
        assert!(victim.join("data").exists());
    }
}
