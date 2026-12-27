//! Worktree cleanup (worktree_cleanup.rs): what may go goes, and above all
//! what must stay stays. Everything here is a temporary repository.

use super::agent_roles_tests::{agent_call, names, running, tools_of};
#[cfg(unix)]
use super::orchestrator_tests::token_of;
use super::orchestrator_tests::{approved, git, stall_fixture, ticket as planned};
use super::*;
use chrono::Utc;
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use tendly_domain::{Deliverable, Requirement, RequirementStatus, Ticket, TicketStage};
use tendly_persistence::TicketWorktree;

struct Rig {
    f: Fixture,
    workspace: Uuid,
    repo: PathBuf,
    brain: Session,
}

/// A worktree as a ticket leaves it.
struct Made {
    path: PathBuf,
    branch: String,
    ticket: Uuid,
    session: Session,
    record: Option<Uuid>,
}

fn output(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn commit(repo: &Path, name: &str, text: &str) {
    fs::write(repo.join(name), text).unwrap();
    git(repo, &["add", name]);
    git(repo, &["commit", "-qm", name]);
}

fn build_output(tree: &Path) {
    for directory in ["target/debug", "web/node_modules/left"] {
        fs::create_dir_all(tree.join(directory)).unwrap();
        fs::write(tree.join(directory).join("big"), vec![1u8; 64 * 1024]).unwrap();
    }
}

impl Rig {
    fn new() -> Self {
        let f = Fixture::new("127.0.0.1:8787".parse().unwrap(), None);
        let repo = dunce::canonicalize(f.path.join("repo")).unwrap();
        git(&repo, &["checkout", "-qb", "main"]);
        fs::write(
            repo.join(".gitignore"),
            "target/\nnode_modules\n.env\ndist/\n",
        )
        .unwrap();
        fs::create_dir(repo.join("web")).unwrap();
        fs::write(repo.join("web/page"), "page").unwrap();
        fs::write(repo.join("file"), "one\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-qm", "start"]);
        let store = &f.state.store;
        let workspace = store
            .create_workspace("cleanup", repo.to_str().unwrap())
            .unwrap()
            .id;
        let brain = store
            .create_session(workspace, ProviderKind::ClaudeCode, "brain")
            .unwrap();
        Self {
            f,
            workspace,
            repo,
            brain,
        }
    }

    fn path_of(&self, key: &str) -> PathBuf {
        self.repo
            .parent()
            .unwrap()
            .join("repo.worktrees")
            .join(format!("tendly-{key}"))
    }

    fn record(&self, path: &Path, branch: &str, ticket: Uuid) -> Uuid {
        let row = TicketWorktree {
            id: Uuid::new_v4(),
            path: path.to_str().unwrap().to_owned(),
            workspace_id: self.workspace,
            ticket_id: ticket,
            branch: branch.to_owned(),
            base: "main".to_owned(),
            base_commit: output(path, &["rev-parse", "HEAD"]),
            created_at: Utc::now(),
            saved_commit: None,
            saved_at: None,
        };
        let admin = output(path, &["rev-parse", "--absolute-git-dir"]);
        fs::write(
            Path::new(&admin).join("tendly-ticket-worktree"),
            row.id.to_string(),
        )
        .unwrap();
        self.f.state.store.record_ticket_worktree(&row).unwrap();
        row.id
    }

    /// One ticket that ended `days` ago in `stage`, and its worktree.
    fn made(&self, key: &str, stage: TicketStage, days: i64, recorded: bool) -> Made {
        let store = &self.f.state.store;
        let branch = format!("tendly/{key}");
        let path = self.path_of(key);
        git(
            &self.repo,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                &branch,
                path.to_str().unwrap(),
            ],
        );
        let session = store
            .create_session(self.workspace, ProviderKind::Terminal, key)
            .unwrap();
        store
            .set_session_checkout(
                session.id,
                path.to_str(),
                Some(&branch),
                Some("main"),
                "task",
            )
            .unwrap();
        let at = Utc::now() - chrono::Duration::days(days);
        let requirement = Requirement {
            id: Uuid::new_v4(),
            brain_session_id: self.brain.id,
            title: "Work".into(),
            goal: String::new(),
            priority: 0,
            status: RequirementStatus::Active,
            acceptance: Vec::new(),
            created_at: at,
            updated_at: at,
        };
        let ticket = Ticket {
            kind: None,
            follow_up_to: None,
            id: Uuid::new_v4(),
            requirement_id: requirement.id,
            key: key.to_owned(),
            title: format!("Ticket {key}"),
            task: "Do it".into(),
            deliverable: Deliverable::Code,
            stage,
            provider: ProviderKind::Codex,
            endpoint_id: None,
            machine: None,
            model: None,
            effort: None,
            codex_fast: false,
            workspace_id: self.workspace,
            isolated: true,
            base: None,
            review_base: None,
            review: None,
            integration: false,
            push_to: Vec::new(),
            scope: Vec::new(),
            depends_on: Vec::new(),
            acceptance: Vec::new(),
            session_id: Some(session.id),
            created_by: "brain".into(),
            stall: None,
            routing: Default::default(),
            restarts: Vec::new(),
            risk_record: None,
            forced: None,
            stall_recoveries: Vec::new(),
            created_at: at,
            updated_at: at,
        };
        store
            .create_plan(&requirement, std::slice::from_ref(&ticket))
            .unwrap();
        let record = recorded.then(|| self.record(&path, &branch, ticket.id));
        Made {
            path,
            branch,
            ticket: ticket.id,
            session: store.get_session(session.id).unwrap().unwrap(),
            record,
        }
    }

    fn delivered(&self, key: &str, days: i64) -> Made {
        self.made(key, TicketStage::Delivered, days, true)
    }

    fn url(&self) -> String {
        format!("/api/workspaces/{}/worktrees/cleanup", self.workspace)
    }

    async fn listed(&self, path: &Path) -> Value {
        let (code, list) = call(self.f.app(), "GET", &self.url(), Value::Null).await;
        assert_eq!(code, StatusCode::OK, "{list}");
        list["worktrees"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["path"] == path.to_str().unwrap())
            .unwrap_or_else(|| panic!("{path:?} in {list}"))
            .clone()
    }

    /// The person's request. Other tests share the process-wide ledger lock,
    /// so `busy` is asked again, as a person would.
    async fn clean(&self, path: &Path, mode: &str) -> Value {
        for _ in 0..30 {
            let (code, done) = call(
                self.f.app(),
                "POST",
                &self.url(),
                json!({ "paths": [path], "mode": mode }),
            )
            .await;
            assert_eq!(code, StatusCode::OK, "{done}");
            if done["results"][0]["reason"] != "busy" {
                return done["results"][0].clone();
            }
        }
        panic!("always busy");
    }

    /// Tendly's own run; twice, as the first may find the ledger busy.
    async fn sweep(&self) {
        for _ in 0..2 {
            crate::worktree_cleanup::sweep(&self.f.state, Utc::now())
                .await
                .unwrap();
        }
    }

    /// Its commits were found pushed or merged `days` ago.
    fn saved(&self, made: &Made, days: i64) {
        let head = output(&made.path, &["rev-parse", "HEAD"]);
        let at = Utc::now() - chrono::Duration::days(days);
        let store = &self.f.state.store;
        store
            .set_ticket_worktree_saved(made.record.unwrap(), Some(&(head, at)))
            .unwrap();
    }

    fn has_branch(&self, branch: &str) -> bool {
        !output(&self.repo, &["branch", "--list", branch]).is_empty()
    }
}

fn reasons(row: &Value) -> Vec<&str> {
    row["reasons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|reason| reason.as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_ticket_that_changed_nothing_loses_its_worktree_at_once() {
    let rig = Rig::new();
    let made = rig.delivered("read", 0);
    let cancelled = rig.made("dropped", TicketStage::Cancelled, 0, true);
    build_output(&made.path);
    let row = rig.listed(&made.path).await;
    assert_eq!(row["status"], "removable", "{row}");
    assert_eq!(row["ticket"]["key"], "read");
    assert_eq!(row["sessions"][0]["running"], false);
    rig.sweep().await;
    for made in [&made, &cancelled] {
        assert!(!made.path.exists());
        assert!(rig.has_branch(&made.branch));
    }
    // The records stay: whatever is made there next is not the ticket's.
    assert_eq!(rig.f.state.store.ticket_worktrees().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(rig.repo.join("file")).unwrap(), "one\n");
    // Its session does not fall back to the person's own checkout.
    let session = rig.f.state.store.get_session(made.session.id).unwrap();
    assert_eq!(
        session.unwrap().checkout_path.as_deref(),
        made.path.to_str()
    );
}

#[tokio::test]
async fn finished_code_loses_build_output_first_and_its_worktree_once_safe_for_three_days() {
    let rig = Rig::new();
    let fresh = rig.delivered("fresh", 1);
    let squashed = rig.delivered("squashed", 4);
    let pushed = rig.delivered("pushed", 4);
    let local = rig.delivered("local", 30);
    for made in [&fresh, &squashed, &pushed, &local] {
        commit(&made.path, "work", made.path.to_str().unwrap());
        commit(&made.path, "more", "more");
        build_output(&made.path);
    }
    for made in [&fresh, &squashed] {
        git(&rig.repo, &["merge", "-q", "--squash", &made.branch]);
        git(&rig.repo, &["commit", "-qm", "squash"]);
        // The next one makes the same files again.
        git(&rig.repo, &["rm", "-q", "work", "more"]);
        if made.path == fresh.path {
            git(&rig.repo, &["commit", "-qm", "reset"]);
        } else {
            git(&rig.repo, &["reset", "-q", "--hard"]);
        }
    }
    let origin = rig.f.path.join("origin.git");
    git(
        &rig.f.path,
        &["init", "-q", "--bare", origin.to_str().unwrap()],
    );
    git(
        &rig.repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&rig.repo, &["push", "-q", "origin", &pushed.branch]);

    for made in [&squashed, &pushed] {
        rig.saved(made, 4);
    }

    let row = rig.listed(&fresh.path).await;
    assert_eq!(row["status"], "artifacts_only", "{row}");
    assert_eq!(reasons(&row), ["waiting_period"]);
    assert!(row["auto_at"].is_string());
    let row = rig.listed(&local.path).await;
    assert_eq!(row["status"], "needs_decision");
    assert_eq!(reasons(&row), ["local_commits"]);
    assert!(row["auto_at"].is_null());
    // Asking does not shorten the wait.
    let early = rig.clean(&fresh.path, "worktree").await;
    assert_eq!(early["outcome"], "skipped");
    assert_eq!(early["reason"], "waiting_period");
    assert!(fresh.path.join("target/debug/big").exists());

    rig.sweep().await;
    for made in [&fresh, &local] {
        assert!(!made.path.join("target").exists());
        assert!(!made.path.join("web/node_modules").exists());
        assert!(made.path.join("work").exists() && made.path.join("web/page").exists());
        assert_eq!(output(&made.path, &["status", "--porcelain"]), "");
    }
    for made in [&squashed, &pushed] {
        assert!(!made.path.exists(), "{:?}", made.path);
        assert!(rig.has_branch(&made.branch));
    }
}

#[tokio::test]
async fn what_exists_nowhere_else_is_never_removed() {
    let rig = Rig::new();
    type Spoil = fn(&Path);
    let cases: [(&str, &str, Spoil); 9] = [
        ("edited", "uncommitted_changes", |tree| {
            fs::write(tree.join("file"), "two\n").unwrap()
        }),
        ("staged", "uncommitted_changes", |tree| {
            git(tree, &["mv", "file", "moved"])
        }),
        ("untracked", "untracked_files", |tree| {
            fs::write(tree.join("note"), "x").unwrap()
        }),
        ("commits", "local_commits", |tree| commit(tree, "work", "x")),
        ("env", "ignored_files", |tree| {
            fs::write(tree.join(".env"), "KEY=do-not-show").unwrap()
        }),
        ("dist", "ignored_files", |tree| {
            fs::create_dir(tree.join("dist")).unwrap();
            fs::write(tree.join("dist/report"), "x").unwrap()
        }),
        ("hidden", "hidden_changes", |tree| {
            git(tree, &["update-index", "--assume-unchanged", "file"]);
            fs::write(tree.join("file"), "two\n").unwrap()
        }),
        ("detached", "branch_changed", |tree| {
            git(tree, &["checkout", "-q", "--detach"]);
            commit(tree, "loose", "x")
        }),
        ("locked", "locked", |tree| {
            git(tree, &["worktree", "lock", tree.to_str().unwrap()])
        }),
    ];
    let mut all = Vec::new();
    for (key, reason, spoil) in cases {
        let made = rig.delivered(key, 30);
        spoil(&made.path);
        build_output(&made.path);
        all.push((made, reason));
    }
    for (made, reason) in &all {
        let row = rig.listed(&made.path).await;
        assert_eq!(row["status"], "needs_decision", "{row}");
        assert_eq!(reasons(&row), [*reason], "{row}");
        assert!(!row.to_string().contains("do-not-show"));
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        assert_eq!(kept["reason"], *reason);
        assert_eq!(kept["freed_bytes"], 0);
        assert!(made.path.join("target/debug/big").exists());
    }
    let row = rig.listed(&all[4].0.path).await;
    assert_eq!(row["ignored_files"], json!([".env"]));

    rig.sweep().await;
    for (made, _) in &all {
        assert!(made.path.exists() && rig.has_branch(&made.branch));
        assert!(!made.path.join("target").exists(), "{:?}", made.path);
    }
    let read = |index: usize, name: &str| fs::read_to_string(all[index].0.path.join(name)).unwrap();
    assert_eq!(read(0, "file"), "two\n");
    assert_eq!(read(1, "moved"), "one\n");
    assert_eq!(read(2, "note"), "x");
    assert_eq!(read(4, ".env"), "KEY=do-not-show");
    assert_eq!(read(5, "dist/report"), "x");
    assert_eq!(read(6, "file"), "two\n");
    assert_eq!(read(7, "loose"), "x");
}

#[tokio::test]
async fn build_output_goes_only_where_git_ignores_it_and_tracks_nothing_in_it() {
    let rig = Rig::new();
    let made = rig.delivered("kept", 1);
    let tree = &made.path;
    commit(tree, "work", "x");
    build_output(tree);
    // Tracked although ignored; and one that is not ignored at all.
    fs::create_dir_all(tree.join("sub/target")).unwrap();
    fs::write(tree.join("sub/target/tracked"), "x").unwrap();
    fs::write(tree.join("sub/target/other"), "x").unwrap();
    git(tree, &["add", "-f", "sub/target/tracked"]);
    git(tree, &["commit", "-qm", "tracked"]);
    fs::create_dir(tree.join("__pycache__")).unwrap();
    fs::write(tree.join("__pycache__/mine"), "x").unwrap();
    let done = rig.clean(tree, "artifacts").await;
    assert_eq!(done["outcome"], "artifacts_removed", "{done}");
    assert!(done["freed_bytes"].as_u64().unwrap() >= 128 * 1024);
    assert!(!tree.join("target").exists() && !tree.join("web/node_modules").exists());
    for kept in ["sub/target/tracked", "sub/target/other", "__pycache__/mine"] {
        assert!(tree.join(kept).exists(), "{kept}");
    }
    let again = rig.clean(tree, "artifacts").await;
    assert_eq!(again["reason"], "no_artifacts");
}

#[tokio::test]
async fn a_worktree_still_in_use_is_left_alone() {
    let rig = Rig::new();
    let mut all = Vec::new();
    for (key, stage) in [
        ("running", TicketStage::Running),
        ("review", TicketStage::Review),
        ("queued", TicketStage::Queued),
    ] {
        all.push((rig.made(key, stage, 30, true), "ticket_active"));
    }
    let live = rig.delivered("live", 30);
    running(&rig.f, &live.session).await;
    all.push((live, "session_running"));

    // One open ticket depends on it, another starts from its branch.
    let store = &rig.f.state.store;
    let needed = rig.delivered("needed", 30);
    let based = rig.delivered("based", 30);
    let next = rig.made("next", TicketStage::Queued, 0, true);
    let mut open = store.ticket(next.ticket).unwrap().unwrap();
    open.depends_on = vec![needed.ticket];
    open.base = Some(based.branch.clone());
    store.update_ticket(&open).unwrap();
    all.push((needed, "needed_by_ticket"));
    all.push((based, "needed_by_ticket"));

    let nesting = rig.delivered("nesting", 30);
    let inner = nesting.path.join("target/inner");
    git(
        &rig.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "mine",
            inner.to_str().unwrap(),
        ],
    );
    all.push((nesting, "nested_worktree"));

    for (made, _) in &all {
        build_output(&made.path);
    }
    rig.sweep().await;
    for (made, reason) in &all {
        let row = rig.listed(&made.path).await;
        assert_eq!(row["status"], "in_use", "{row}");
        assert!(reasons(&row).contains(reason), "{reason} in {row}");
        for mode in ["artifacts", "worktree"] {
            let kept = rig.clean(&made.path, mode).await;
            assert_eq!(kept["outcome"], "skipped", "{kept}");
        }
        assert!(made.path.join("target/debug/big").exists());
    }
    // Once nothing needs them any more they go.
    open.stage = TicketStage::Cancelled;
    store.update_ticket(&open).unwrap();
    rig.sweep().await;
    assert!(!all[4].0.path.exists() && !all[5].0.path.exists());
}

#[tokio::test]
async fn only_recorded_worktrees_are_cleaned_by_tendly() {
    let rig = Rig::new();
    let old = rig.made("old", TicketStage::Delivered, 30, false);
    let dirty = rig.made("old-dirty", TicketStage::Delivered, 30, false);
    fs::write(dirty.path.join("note"), "x").unwrap();
    let mine = rig.path_of("mine");
    git(
        &rig.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "mine",
            mine.to_str().unwrap(),
        ],
    );
    for tree in [&old.path, &mine] {
        build_output(tree);
    }
    rig.sweep().await;
    for tree in [&old.path, &mine] {
        assert!(tree.join("target/debug/big").exists());
    }
    let row = rig.listed(&old.path).await;
    assert_eq!(reasons(&row), ["legacy"], "{row}");
    assert!(row["auto_at"].is_null());
    assert_eq!(reasons(&rig.listed(&mine).await), ["not_managed"]);

    let main = rig.clean(&rig.repo, "worktree").await;
    assert_eq!(main["reason"], "main_checkout");
    for mode in ["artifacts", "worktree"] {
        assert_eq!(rig.clean(&mine, mode).await["reason"], "not_managed");
    }
    let elsewhere = rig.f.path.join("elsewhere");
    fs::create_dir_all(elsewhere.join("target")).unwrap();
    assert_eq!(
        rig.clean(&elsewhere, "artifacts").await["reason"],
        "not_a_worktree"
    );
    assert!(elsewhere.join("target").exists() && mine.join("target/debug/big").exists());
    // The person may clean an old one, by the same rules.
    assert_eq!(
        rig.clean(&dirty.path, "worktree").await["reason"],
        "untracked_files"
    );
    let gone = rig.clean(&old.path, "worktree").await;
    assert_eq!(gone["outcome"], "removed", "{gone}");
    assert!(!old.path.exists() && dirty.path.join("note").exists());
}

#[tokio::test]
async fn a_worktree_made_again_at_a_recorded_path_is_not_taken_for_it() {
    let rig = Rig::new();
    let made = rig.delivered("again", 30);
    let path = made.path.to_str().unwrap();
    git(&rig.repo, &["worktree", "remove", path]);
    git(&rig.repo, &["worktree", "add", "-q", path, &made.branch]);
    build_output(&made.path);
    rig.sweep().await;
    assert!(made.path.join("target/debug/big").exists());
    assert_eq!(reasons(&rig.listed(&made.path).await), ["not_managed"]);
    // Tendly making one there replaces the record, and that one counts.
    let new = rig.record(&made.path, &made.branch, made.ticket);
    let rows = rig.f.state.store.ticket_worktrees().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, new);
    rig.sweep().await;
    assert!(!made.path.exists());
}

#[tokio::test]
async fn a_change_after_the_listing_is_seen_before_removing() {
    let rig = Rig::new();
    let edited = rig.delivered("edited", 30);
    let started = rig.delivered("started", 30);
    for made in [&edited, &started] {
        assert_eq!(rig.listed(&made.path).await["status"], "removable");
    }
    fs::write(edited.path.join("note"), "x").unwrap();
    running(&rig.f, &started.session).await;
    assert_eq!(
        rig.clean(&edited.path, "worktree").await["reason"],
        "untracked_files"
    );
    assert_eq!(
        rig.clean(&started.path, "worktree").await["reason"],
        "session_running"
    );
    assert!(edited.path.join("note").exists() && started.path.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn symbolic_links_are_never_followed() {
    use std::os::unix::fs::symlink;
    let rig = Rig::new();
    let outside = rig.f.path.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("precious"), "x").unwrap();

    let linked = rig.delivered("linked", 30);
    symlink(&outside, linked.path.join("node_modules")).unwrap();
    let target = rig.delivered("target", 30);
    symlink(&outside, target.path.join("target")).unwrap();
    let moved = rig.delivered("moved", 30);
    let aside = rig.f.path.join("aside");
    fs::rename(&moved.path, &aside).unwrap();
    symlink(&aside, &moved.path).unwrap();

    rig.sweep().await;
    for (made, reason) in [
        (&linked, "ignored_files"),
        (&target, "unsafe_path"),
        (&moved, "unsafe_path"),
    ] {
        for mode in ["artifacts", "worktree"] {
            let kept = rig.clean(&made.path, mode).await;
            assert_eq!(kept["outcome"], "skipped", "{kept}");
            if mode == "worktree" {
                assert_eq!(kept["reason"], reason, "{kept}");
            }
        }
        assert!(made.path.exists());
    }
    assert!(aside.join("file").exists());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
}

#[tokio::test]
async fn sizes_are_measured_in_the_background() {
    let rig = Rig::new();
    let made = rig.delivered("sized", 1);
    commit(&made.path, "work", "x");
    build_output(&made.path);
    let (_, first) = call(rig.f.app(), "GET", &rig.url(), Value::Null).await;
    assert_eq!(first["measuring"], true);
    assert!(first["reclaimable_bytes"].is_null());
    assert!(first["worktrees"][0]["size_bytes"].is_null());
    let list = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let (_, list) = call(rig.f.app(), "GET", &rig.url(), Value::Null).await;
            if list["measuring"] == false {
                return list;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let row = &list["worktrees"][0];
    let freed = row["reclaimable_bytes"].as_u64().unwrap();
    assert!(freed >= 128 * 1024 && row["size_bytes"].as_u64().unwrap() > freed);
    assert_eq!(list["reclaimable_bytes"], freed);
}

#[tokio::test]
async fn the_tool_is_the_brains_alone_and_takes_only_ids_it_listed() {
    let rig = Rig::new();
    let first = rig.delivered("a", 30);
    let dirty = rig.delivered("b", 30);
    fs::write(dirty.path.join("note"), "x").unwrap();
    let old = rig.made("c", TicketStage::Delivered, 30, false);
    let list = json!({ "action": "list", "workspace_id": rig.workspace, "limit": 2 });
    let clean = json!({ "action": "clean", "ids": [first.record], "mode": "worktree" });
    let store = &rig.f.state.store;

    for role in [None, Some("worker"), Some("reviewer"), Some("verifier")] {
        let session = store
            .create_session(rig.workspace, ProviderKind::Pi, "other")
            .unwrap();
        if let Some(role) = role {
            let role = serde_json::from_value(json!(role)).unwrap();
            store.set_session_role(session.id, Some(role)).unwrap();
        }
        let token = running(&rig.f, &session).await;
        let listed = names(&tools_of(&rig.f, &token).await);
        assert!(!listed.contains(&"tendly_worktree".to_owned()), "{role:?}");
        for arguments in [&list, &clean] {
            let refused = agent_call(&rig.f, &token, "tendly_worktree", arguments.clone()).await;
            assert_eq!(refused["isError"], true, "{role:?}: {refused}");
        }
        assert!(first.path.exists());
    }

    let brain = serde_json::from_value(json!("brain")).unwrap();
    store.set_session_role(rig.brain.id, Some(brain)).unwrap();
    let token = running(&rig.f, &rig.brain).await;
    assert!(names(&tools_of(&rig.f, &token).await).contains(&"tendly_worktree".to_owned()));
    let page = tool_text(&agent_call(&rig.f, &token, "tendly_worktree", list).await);
    assert_eq!(page["total"], 3, "{page}");
    assert_eq!(page["worktrees"][0]["id"], json!(first.record));
    assert_eq!(page["worktrees"][0]["status"], "removable");
    assert!(page["worktrees"][0].get("path").is_none());
    let next = page["next"].clone();
    let page = tool_text(&agent_call(&rig.f, &token, "tendly_worktree", next).await);
    assert!(page["next"].is_null());
    assert_eq!(page["worktrees"][0]["reasons"], json!(["legacy"]));
    assert!(page["worktrees"][0].get("id").is_none());

    // No path, no force.
    for extra in [json!({"paths": [old.path]}), json!({"force": true})] {
        let mut arguments = clean.clone();
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let refused = agent_call(&rig.f, &token, "tendly_worktree", arguments).await;
        assert_eq!(refused["isError"], true, "{refused}");
    }
    let unknown = Uuid::new_v4();
    let mut results = Value::Null;
    for _ in 0..30 {
        let arguments = json!({ "action": "clean", "mode": "worktree", "ids": [first.record, dirty.record, unknown] });
        results =
            tool_text(&agent_call(&rig.f, &token, "tendly_worktree", arguments).await)["results"]
                .clone();
        if !results.to_string().contains("busy") {
            break;
        }
    }
    assert_eq!(results[1]["reason"], "untracked_files", "{results}");
    assert_eq!(results[2]["reason"], "unknown_id");
    assert!(!first.path.exists());
    assert!(dirty.path.join("note").exists() && old.path.exists());
}

/// Do something at one point of a worktree's cleanup, as another program may.
fn at(path: &Path, step: &'static str, act: impl FnOnce() + Send + 'static) {
    crate::worktree_cleanup::STEPS
        .lock()
        .unwrap()
        .insert((path.to_str().unwrap().to_owned(), step), Box::new(act));
}

/// A step is found however the test and the server write the place: this is
/// what `git rev-parse` and the server's own paths differ in on Windows.
#[test]
fn a_step_is_found_by_any_name_of_its_place() {
    let base = std::env::temp_dir().join(format!("tendly-steps-{}", Uuid::new_v4()));
    let tree = base.join("Real").join("tree");
    fs::create_dir_all(&tree).unwrap();
    // The temporary directory may be written short (RUNNER~1), or be a link.
    let server = dunce::canonicalize(&tree).unwrap();
    let mut names = vec![tree.clone(), server.clone()];
    if cfg!(windows) {
        let plain = server.to_str().unwrap();
        let (drive, rest) = plain.split_at(1);
        names.extend(
            [
                plain.replace('\\', "/"),
                format!("{}{rest}", drive.to_lowercase()),
                plain.to_uppercase(),
                format!(r"\\?\{plain}"),
            ]
            .map(PathBuf::from),
        );
    }
    let ran = Arc::new(AtomicUsize::new(0));
    for (count, name) in names.iter().enumerate() {
        let ran_here = ran.clone();
        at(name, "named", move || {
            ran_here.fetch_add(1, Ordering::SeqCst);
        });
        crate::worktree_cleanup::reached("named", server.to_str().unwrap());
        assert_eq!(ran.load(Ordering::SeqCst), count + 1, "{}", name.display());
    }
    // Also once the place is gone, and never for another one.
    let ran_here = ran.clone();
    at(&tree, "named", move || {
        ran_here.fetch_add(1, Ordering::SeqCst);
    });
    fs::remove_dir(&tree).unwrap();
    let other = server.with_file_name("other");
    crate::worktree_cleanup::reached("named", other.to_str().unwrap());
    assert_eq!(ran.load(Ordering::SeqCst), names.len());
    crate::worktree_cleanup::reached("named", server.to_str().unwrap());
    assert_eq!(ran.load(Ordering::SeqCst), names.len() + 1);
    fs::remove_dir_all(&base).unwrap();
}

#[tokio::test]
async fn a_worktree_made_by_hand_where_one_was_cleaned_up_is_never_the_tickets() {
    let rig = Rig::new();
    let recorded = rig.delivered("recorded", 30);
    let old = rig.made("old", TicketStage::Delivered, 30, false);
    for made in [&recorded, &old] {
        assert_eq!(
            rig.clean(&made.path, "worktree").await["outcome"],
            "removed"
        );
        // The same path; the same branch name, then another one.
        for branch in [made.branch.as_str(), "tendly/other"] {
            let path = made.path.to_str().unwrap();
            git(&rig.repo, &["worktree", "add", "-q", "-B", branch, path]);
            build_output(&made.path);
            assert_eq!(reasons(&rig.listed(&made.path).await), ["not_managed"]);
            for mode in ["artifacts", "worktree"] {
                let kept = rig.clean(&made.path, mode).await;
                assert_eq!(kept["reason"], "not_managed", "{kept}");
            }
            rig.sweep().await;
            assert!(made.path.join("target/debug/big").exists());
            git(&rig.repo, &["worktree", "remove", path]);
        }
    }
}

#[tokio::test]
async fn build_output_holding_another_repositorys_checkout_stays() {
    let rig = Rig::new();
    let other = rig.f.path.join("other");
    fs::create_dir(&other).unwrap();
    git(&other, &["init", "-q"]);
    git(&other, &["config", "user.name", "Tendly test"]);
    git(&other, &["config", "user.email", "test@tendly.invalid"]);
    commit(&other, "file", "x");
    let mut all = Vec::new();
    for key in ["read", "code"] {
        let made = rig.delivered(key, 30);
        if key == "code" {
            commit(&made.path, "work", "x");
        }
        build_output(&made.path);
        let inner = made.path.join("target/deep/inner");
        git(
            &other,
            &["worktree", "add", "-q", "-b", key, inner.to_str().unwrap()],
        );
        fs::write(inner.join("unsaved"), "only here").unwrap();
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        all.push((made, inner));
    }
    rig.sweep().await;
    for (made, inner) in &all {
        assert_eq!(
            fs::read_to_string(inner.join("unsaved")).unwrap(),
            "only here"
        );
        assert!(!made.path.join("web/node_modules").exists());
        let kept = rig.clean(&made.path, "artifacts").await;
        assert_eq!(kept["reason"], "nested_worktree", "{kept}");
    }

    // One that appears after the last look for them.
    let late = rig.delivered("late", 1);
    commit(&late.path, "work", "x");
    build_output(&late.path);
    let inner = late.path.join("target/inner");
    let (repo, to) = (other.clone(), inner.clone());
    at(&late.path, "measured", move || {
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "late", to.to_str().unwrap()],
        );
        fs::write(to.join("unsaved"), "only here").unwrap();
    });
    let kept = rig.clean(&late.path, "artifacts").await;
    assert_eq!(kept["reason"], "nested_worktree", "{kept}");
    assert_eq!(kept["outcome"], "artifacts_removed");
    assert!(inner.join("unsaved").exists());
    assert!(!late.path.join("web/node_modules").exists());
}

#[tokio::test]
async fn work_merged_somewhere_other_than_its_base_is_not_saved() {
    let rig = Rig::new();
    git(&rig.repo, &["branch", "release"]);
    let store = &rig.f.state.store;
    let based = |key: &str| {
        let made = rig.delivered(key, 30);
        commit(&made.path, key, "x");
        let mut row = store
            .ticket_worktrees()
            .unwrap()
            .into_iter()
            .find(|row| Some(row.id) == made.record)
            .unwrap();
        row.base = "release".into();
        store.record_ticket_worktree(&row).unwrap();
        git(&rig.repo, &["merge", "-q", "--no-edit", &made.branch]);
        made
    };
    let made = based("elsewhere");
    assert_eq!(reasons(&rig.listed(&made.path).await), ["local_commits"]);
    rig.sweep().await;
    assert!(made.path.exists());
    // A base that is gone decides nothing either.
    let gone = based("baseless");
    git(&rig.repo, &["branch", "-q", "-D", "release"]);
    let kept = rig.clean(&gone.path, "worktree").await;
    assert_eq!(kept["reason"], "local_commits", "{kept}");
    git(&rig.repo, &["branch", "release", "main"]);
    rig.saved(&gone, 4);
    let done = rig.clean(&gone.path, "worktree").await;
    assert_eq!(done["outcome"], "removed", "{done}");
}

/// Start one isolated ticket the way the scheduler does; its worker.
async fn started(f: &Fixture, token: &str) -> Session {
    let mut work = planned(f, "A", &[], "code");
    work["isolated"] = json!(true);
    let (_, ids) = approved(f, token, json!([work])).await;
    crate::scheduler::pass(&f.state).await;
    let ticket = f
        .state
        .store
        .ticket(ids["A"].parse().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(ticket.stage, TicketStage::Running, "{:?}", ticket.stall);
    let worker = ticket.session_id.unwrap();
    f.state.store.get_session(worker).unwrap().unwrap()
}

#[tokio::test]
async fn starting_a_ticket_records_its_worktree() {
    let (f, _, token, _, _) = stall_fixture().await;
    let worker = started(&f, &token).await;
    let rows = f.state.store.ticket_worktrees().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(Some(&rows[0].path), worker.checkout_path.as_ref());
    assert_eq!(Some(&rows[0].branch), worker.checkout_branch.as_ref());
    let admin = output(
        Path::new(&rows[0].path),
        &["rev-parse", "--absolute-git-dir"],
    );
    let marker = fs::read_to_string(Path::new(&admin).join("tendly-ticket-worktree")).unwrap();
    assert_eq!(marker, rows[0].id.to_string());
    f.state.chats.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn a_worktree_that_cannot_be_recorded_still_starts_its_ticket_and_is_never_cleaned() {
    use std::os::unix::fs::PermissionsExt;
    let (f, _, token, _, _) = stall_fixture().await;
    // A directory where the record's id belongs makes writing it fail.
    let hook = f.path.join("repo/.git/hooks/post-checkout");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    fs::write(
        &hook,
        "#!/bin/sh\nmkdir \"$(git rev-parse --absolute-git-dir)/tendly-ticket-worktree\"\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let worker = started(&f, &token).await;
    assert!(token_of(&f, worker.id).len() > 8);
    let path = PathBuf::from(worker.checkout_path.unwrap());
    assert!(path.is_dir());
    assert_eq!(f.state.store.ticket_worktrees().unwrap(), []);
    f.state.chats.shutdown().await;
    let mut ticket = f.state.store.ticket_of_session(worker.id).unwrap().unwrap();
    ticket.stage = TicketStage::Cancelled;
    f.state.store.update_ticket(&ticket).unwrap();
    crate::worktree_cleanup::sweep(&f.state, Utc::now() + chrono::Duration::days(30))
        .await
        .unwrap();
    assert!(path.is_dir());
}

#[tokio::test]
async fn what_changes_before_the_last_check_is_kept() {
    let rig = Rig::new();
    type Change = fn(&Path);
    let cases: [(&str, &str, &str, Change); 6] = [
        ("env", "worktree", "ignored_files", |tree| {
            fs::write(tree.join(".env"), "KEY=x").unwrap()
        }),
        ("edited", "worktree", "uncommitted_changes", |tree| {
            fs::write(tree.join("file"), "two\n").unwrap()
        }),
        ("staged", "artifacts", "changed", |tree| {
            git(tree, &["add", "-f", "target/debug/big"])
        }),
        ("shown", "artifacts", "changed", |tree| {
            fs::write(tree.join(".gitignore"), "").unwrap()
        }),
        // Everything else in it is still ignored, but not all of it.
        ("partly", "artifacts", "changed", |tree| {
            let rules = "target/*\n!target/keep\nnode_modules\n";
            fs::write(tree.join(".gitignore"), rules).unwrap();
            fs::write(tree.join("target/keep"), "mine").unwrap()
        }),
        ("another", "artifacts", "not_managed", |tree| {
            let admin = output(tree, &["rev-parse", "--absolute-git-dir"]);
            fs::remove_file(Path::new(&admin).join("tendly-ticket-worktree")).unwrap()
        }),
    ];
    for (key, mode, reason, change) in cases {
        let made = rig.delivered(key, 30);
        build_output(&made.path);
        let tree = made.path.clone();
        at(&made.path, "measured", move || change(&tree));
        let kept = rig.clean(&made.path, mode).await;
        assert_eq!(kept["outcome"], "skipped", "{key}: {kept}");
        assert_eq!(kept["reason"], reason, "{key}: {kept}");
        assert_eq!(kept["freed_bytes"], 0);
        assert!(made.path.join("target/debug/big").exists(), "{key}");
        assert!(made.path.join("web/node_modules/left/big").exists());
    }

    // An open ticket that needs it now.
    let needed = rig.delivered("needed", 30);
    build_output(&needed.path);
    let next = rig.made("next", TicketStage::Queued, 0, true);
    let store = rig.f.state.store.clone();
    let mut open = store.ticket(next.ticket).unwrap().unwrap();
    open.depends_on = vec![needed.ticket];
    at(&needed.path, "measured", move || {
        store.update_ticket(&open).unwrap()
    });
    let kept = rig.clean(&needed.path, "worktree").await;
    assert_eq!(kept["reason"], "needed_by_ticket", "{kept}");
    assert!(needed.path.join("target/debug/big").exists());
}

#[tokio::test]
async fn git_itself_refuses_what_appears_after_the_last_check() {
    let rig = Rig::new();
    for built in [false, true] {
        let made = rig.delivered(&format!("late-{built}"), 30);
        if built {
            build_output(&made.path);
        }
        let note = made.path.join("note");
        let to = note.clone();
        at(&made.path, "checked", move || {
            fs::write(to, "mine").unwrap()
        });
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["reason"], "failed", "{kept}");
        let outcome = if built {
            "artifacts_removed"
        } else {
            "skipped"
        };
        assert_eq!(kept["outcome"], outcome, "{kept}");
        assert_eq!(kept["freed_bytes"].as_u64().unwrap() > 0, built);
        assert_eq!(fs::read_to_string(&note).unwrap(), "mine");
        assert!(made.path.join("file").exists());
        // Next time, once nothing is in the way.
        fs::remove_file(&note).unwrap();
        let gone = rig.clean(&made.path, "worktree").await;
        assert_eq!(gone["outcome"], "removed", "{gone}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_deletion_that_fails_halfway_is_done_again_later() {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new();
    let allow = |directory: &Path, mode: u32| {
        fs::set_permissions(directory, fs::Permissions::from_mode(mode)).unwrap()
    };
    for mode in ["artifacts", "worktree"] {
        let made = rig.delivered(mode, 30);
        build_output(&made.path);
        let stuck = made.path.join("target/debug");
        allow(&stuck, 0o555);
        let kept = rig.clean(&made.path, mode).await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        assert_eq!(kept["reason"], "failed", "{kept}");
        // Still a worktree, with all its files.
        assert_eq!(output(&made.path, &["status", "--porcelain"]), "");
        assert!(made.path.join("file").exists());
        allow(&stuck, 0o755);
        let gone = rig.clean(&made.path, mode).await;
        assert_ne!(gone["outcome"], "skipped", "{gone}");
        assert!(!made.path.join("target").exists());
    }

    // One from before the record is like any other once the person chose it.
    let old = rig.made("old", TicketStage::Delivered, 30, false);
    build_output(&old.path);
    let stuck = old.path.join("target/debug");
    allow(&stuck, 0o555);
    let kept = rig.clean(&old.path, "worktree").await;
    assert_eq!(kept["reason"], "failed", "{kept}");
    let row = rig.listed(&old.path).await;
    assert_eq!(row["status"], "removable", "{row}");
    assert!(reasons(&row).is_empty() && row["auto_at"].is_string());
    allow(&stuck, 0o755);
    rig.sweep().await;
    assert!(!old.path.exists());

    // By itself too, an hour later.
    let made = rig.delivered("swept", 30);
    build_output(&made.path);
    let stuck = made.path.join("target/debug");
    allow(&stuck, 0o555);
    rig.sweep().await;
    assert!(stuck.join("big").exists());
    allow(&stuck, 0o755);
    let later = Utc::now() + chrono::Duration::hours(2);
    crate::worktree_cleanup::sweep(&rig.f.state, later)
        .await
        .unwrap();
    assert!(!made.path.exists());
}

#[tokio::test]
async fn cleaning_one_worktree_leaves_the_others_as_they_are() {
    let rig = Rig::new();
    let [mine, other, open] = ["a", "ab", "b"].map(|key| rig.delivered(key, 30));
    for made in [&mine, &other, &open] {
        build_output(&made.path);
    }
    commit(&open.path, "work", "x");
    fs::write(open.path.join("note"), "x").unwrap();
    let files = |tree: &Path| {
        ["target/debug/big", "web/node_modules/left/big", "file"].map(|name| {
            let meta = fs::metadata(tree.join(name)).unwrap();
            (meta.len(), meta.modified().unwrap())
        })
    };
    let before = [files(&other.path), files(&open.path)];
    for mode in ["artifacts", "worktree"] {
        assert_ne!(rig.clean(&mine.path, mode).await["outcome"], "skipped");
        assert_eq!([files(&other.path), files(&open.path)], before);
    }
    assert!(!mine.path.exists());
    for made in [&mine, &other, &open] {
        assert!(rig.has_branch(&made.branch));
    }
    // Nothing is left beside them either.
    let beside = fs::read_dir(other.path.parent().unwrap()).unwrap().count();
    assert_eq!(beside, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleaning_holds_no_shared_lock_and_tendly_does_nothing_there_meanwhile() {
    let rig = Rig::new();
    let made = rig.delivered("busy", 30);
    let other = rig
        .f
        .state
        .store
        .create_session(rig.workspace, ProviderKind::Terminal, "other")
        .unwrap();
    let (reached, mut steps) = tokio::sync::mpsc::unbounded_channel();
    let mut held = Vec::new();
    for step in ["claimed", "measured", "checked"] {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let reached = reached.clone();
        at(&made.path, step, move || {
            reached.send(step).unwrap();
            let _ = tokio::task::block_in_place(|| wait.recv());
        });
        held.push(go);
    }
    let path = made.path.to_str().unwrap();
    let workspace = format!("/api/workspaces/{}", rig.workspace);
    let stage = format!("{workspace}/git/stage?checkout={path}");
    let remove = format!("{workspace}/git/worktrees/remove");
    let requests = [
        (
            format!("/api/sessions/{}/checkout", other.id),
            json!({ "path": path }),
        ),
        (
            format!("/api/sessions/{}/checkout", other.id),
            json!({ "branch": made.branch }),
        ),
        (
            format!("/api/sessions/{}/task/close", made.session.id),
            json!({}),
        ),
        (
            format!("{workspace}/attachments?checkout={path}&name=x"),
            json!({}),
        ),
        (
            format!("/api/sessions/{}/attachments?name=x", made.session.id),
            json!({}),
        ),
        (
            format!("/api/sessions/{}/uploads?name=x", made.session.id),
            json!({}),
        ),
        (stage, json!({ "paths": ["file"] })),
        (remove, json!({ "path": path, "force": true })),
    ];
    let clean = rig.clean(&made.path, "worktree");
    let watch = async {
        for go in held {
            let step = steps.recv().await.unwrap();
            // The cleanup stands still here, holding neither lock.
            let operations = rig.f.state.operations.clone();
            let lock = tokio::time::timeout(Duration::from_secs(30), operations.lock()).await;
            drop(lock.expect(step));
            let refused = crate::checkouts::session_cwd(&rig.f.state, &made.session).await;
            assert!(refused.unwrap_err().message.contains("being cleaned up"));
            for (url, input) in &requests {
                let (code, refused) = call(rig.f.app(), "POST", url, input.clone()).await;
                assert_eq!(code, StatusCode::CONFLICT, "{step} {url}: {refused}");
                assert!(refused.to_string().contains("being cleaned up"));
            }
            drop(go);
        }
    };
    let (done, ()) = tokio::join!(clean, watch);
    assert_eq!(done["outcome"], "removed", "{done}");
    assert!(crate::worktree_cleanup::unclaimed(path).is_ok());
}

#[tokio::test]
async fn each_directory_is_checked_again_before_it_goes() {
    let rig = Rig::new();
    type Change = fn(&Path);
    let cases: [(&str, Change); 3] = [
        ("partly", |tree| {
            let rules = "/target/\nweb/target/*\n!web/target/keep\n";
            fs::write(tree.join(".gitignore"), rules).unwrap();
            fs::write(tree.join("web/target/keep"), "mine").unwrap()
        }),
        ("tracked", |tree| {
            fs::write(tree.join("web/target/keep"), "mine").unwrap();
            git(tree, &["add", "-f", "web/target/keep"])
        }),
        ("another", |tree| {
            fs::write(tree.join("web/target/keep"), "mine").unwrap();
            let admin = output(tree, &["rev-parse", "--absolute-git-dir"]);
            fs::remove_file(Path::new(&admin).join("tendly-ticket-worktree")).unwrap()
        }),
    ];
    for (key, change) in cases {
        for mode in ["artifacts", "worktree"] {
            let made = rig.delivered(&format!("{key}-{mode}"), 30);
            for directory in ["target", "web/target"] {
                fs::create_dir(made.path.join(directory)).unwrap();
                fs::write(made.path.join(directory).join("built"), "x").unwrap();
            }
            let tree = made.path.clone();
            at(&made.path, "deleted", move || change(&tree));
            let kept = rig.clean(&made.path, mode).await;
            assert_eq!(kept["outcome"], "artifacts_removed", "{key}: {kept}");
            assert_eq!(kept["reason"], "changed", "{key}: {kept}");
            assert!(!made.path.join("target").exists());
            let text = fs::read_to_string(made.path.join("web/target/keep")).unwrap();
            assert_eq!(text, "mine");
            assert!(made.path.join("web/target/built").exists());
        }
    }
}

#[tokio::test]
async fn an_old_worktree_that_cannot_be_recorded_is_not_removed() {
    let rig = Rig::new();
    let made = rig.made("old", TicketStage::Delivered, 30, false);
    build_output(&made.path);
    let admin = output(&made.path, &["rev-parse", "--absolute-git-dir"]);
    let marker = Path::new(&admin).join("tendly-ticket-worktree");
    fs::create_dir(&marker).unwrap();
    let kept = rig.clean(&made.path, "worktree").await;
    assert_eq!(kept["reason"], "failed", "{kept}");
    assert_eq!(kept["outcome"], "skipped");
    assert!(made.path.join("target/debug/big").exists());
    assert_eq!(rig.f.state.store.ticket_worktrees().unwrap(), []);
    fs::remove_dir(&marker).unwrap();

    // Nothing there is written over or through, nor another one's id taken.
    let other = rig.delivered("other", 1);
    let other_id = other.record.unwrap().to_string();
    #[cfg(unix)]
    let sentinel = rig.f.path.join("sentinel");
    let half = Uuid::new_v4().to_string();
    #[cfg(unix)]
    for text in ["precious", half.as_str()] {
        fs::write(&sentinel, text).unwrap();
        std::os::unix::fs::symlink(&sentinel, &marker).unwrap();
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        assert_eq!(fs::read_to_string(&sentinel).unwrap(), text);
        assert_eq!(fs::read_link(&marker).unwrap(), sentinel);
        fs::remove_file(&marker).unwrap();
    }
    for text in ["", "precious", &other_id] {
        fs::write(&marker, text).unwrap();
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        assert_eq!(fs::read_to_string(&marker).unwrap(), text);
    }
    assert!(made.path.join("target/debug/big").exists());
    let rows = rig.f.state.store.ticket_worktrees().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, other.path.to_str().unwrap());

    // Only half of it written: still an old one, which only the person cleans.
    fs::write(&marker, &half).unwrap();
    rig.sweep().await;
    assert!(made.path.join("target/debug/big").exists());
    assert_eq!(reasons(&rig.listed(&made.path).await), ["legacy"]);
    let gone = rig.clean(&made.path, "worktree").await;
    assert_eq!(gone["outcome"], "removed", "{gone}");
    // With the id that was there.
    let rows = rig.f.state.store.ticket_worktrees().unwrap();
    let row = rows.iter().find(|row| row.id.to_string() == half).unwrap();
    assert_eq!(row.path, made.path.to_str().unwrap());
}

#[tokio::test]
async fn uploads_wait_for_the_lock_only_once_they_have_arrived() {
    let rig = Rig::new();
    let made = rig.delivered("upload", 1);
    let path = made.path.to_str().unwrap();
    let urls = [
        format!(
            "/api/workspaces/{}/attachments?checkout={path}&name=x",
            rig.workspace
        ),
        format!("/api/sessions/{}/attachments?name=x", made.session.id),
        format!("/api/sessions/{}/uploads?name=x", made.session.id),
    ];
    let short = Duration::from_millis(300);
    for url in &urls {
        let held = rig.f.state.operations.lock().await;
        let upload = call(rig.f.app(), "POST", url, json!({}));
        tokio::pin!(upload);
        let early = tokio::time::timeout(short, &mut upload).await;
        assert!(early.is_err(), "{url} did not wait: {early:?}");
        assert_eq!(output(&made.path, &["status", "--porcelain"]), "");
        drop(held);
        let (code, stored) = upload.await;
        assert_eq!(code, StatusCode::OK, "{url}: {stored}");

        // One that never arrives in full holds nothing up.
        let body = futures_util::stream::pending::<std::io::Result<Vec<u8>>>();
        let request = Request::builder()
            .method("POST")
            .uri(url)
            .header("host", "127.0.0.1:8787")
            .header("x-tendly-client", "web")
            .body(Body::from_stream(body))
            .unwrap();
        let slow = rig.f.app().oneshot(request);
        tokio::pin!(slow);
        assert!(tokio::time::timeout(short, &mut slow).await.is_err());
        assert!(rig.f.state.operations.try_lock().is_ok(), "{url}");
    }
}

// ---------------------------------------------------------------------------
// Deleting one by hand.

/// `relative` under `root` with this system's separators, as a refusal names it.
fn native(root: &Path, relative: &str) -> PathBuf {
    root.join(relative).components().collect()
}

impl Rig {
    fn added(&self, name: &str, branch: &str) -> PathBuf {
        let path = self.path_of(name);
        let to = path.to_str().unwrap();
        git(&self.repo, &["worktree", "add", "-q", "-b", branch, to]);
        path
    }

    /// A branch that is merged into main, in no worktree.
    fn merged(&self, name: &str) {
        git(&self.repo, &["checkout", "-qb", name]);
        commit(&self.repo, name, "x");
        git(&self.repo, &["checkout", "-q", "main"]);
        git(&self.repo, &["merge", "-q", "--no-edit", name]);
    }

    /// Check an existing branch out in a new, clean worktree.
    fn hold(&self, branch: &str) -> PathBuf {
        let path = self.path_of(branch);
        let to = path.to_str().unwrap();
        git(&self.repo, &["worktree", "add", "-q", to, branch]);
        path
    }

    async fn clean_up(&self, input: Value) -> (StatusCode, Value) {
        let url = format!("/api/workspaces/{}/git/branches/cleanup", self.workspace);
        call(self.f.app(), "POST", &url, input).await
    }

    /// What the page sends for `names`, having just read the list.
    async fn confirmed(&self, names: &[&str]) -> Value {
        let url = format!("/api/workspaces/{}/git/branches/cleanup", self.workspace);
        let (code, list) = call(self.f.app(), "GET", &url, Value::Null).await;
        assert_eq!(code, StatusCode::OK, "{list}");
        let rows = list["branches"].as_array().unwrap();
        let trees: serde_json::Map<String, Value> = names
            .iter()
            .map(|name| {
                let row = rows.iter().find(|row| row["name"] == *name);
                let tree = row.unwrap_or_else(|| panic!("{name} in {list}"))["worktree"].clone();
                (name.to_string(), tree)
            })
            .collect();
        json!({ "branches": names, "confirmed": { "base": list["base"], "worktrees": trees } })
    }

    /// What a page holds of a worktree: its row in the list.
    async fn shown(&self, path: &Path) -> Value {
        crate::worktree_cleanup::forget_facts();
        self.listed(path).await
    }

    /// Delete it by hand, on what `row` showed.
    async fn delete(&self, row: &Value, force: bool) -> (StatusCode, String) {
        let mut input = json!({ "path": row["path"], "force": force });
        if row["confirm"].is_string() {
            input["confirm"] = row["confirm"].clone();
        }
        let url = format!("/api/workspaces/{}/git/worktrees/remove", self.workspace);
        let (code, answer) = call(self.f.app(), "POST", &url, input).await;
        (
            code,
            answer["error"].as_str().unwrap_or_default().to_owned(),
        )
    }
}

#[tokio::test]
async fn deleting_by_hand_never_takes_a_checkout_inside_along() {
    let rig = Rig::new();
    let other = rig.f.path.join("other");
    fs::create_dir(&other).unwrap();
    for (key, inside) in [
        ("ignored", "dist/child"),
        ("built", "target/deep/child"),
        ("untracked", "child"),
    ] {
        for kind in ["worktree", "clone", "bare", "foreign"] {
            let outer = rig.added(key, key);
            let inner = native(&outer, inside);
            fs::create_dir_all(inner.parent().unwrap()).unwrap();
            let to = inner.to_str().unwrap();
            match kind {
                "worktree" => git(&rig.repo, &["worktree", "add", "-q", "-b", "inner", to]),
                "clone" => git(&other, &["init", "-q", to]),
                "bare" => git(&other, &["init", "-q", "--bare", to]),
                _ => {
                    git(
                        &rig.repo,
                        &["clone", "-q", ".", other.join("src").to_str().unwrap()],
                    );
                    git(
                        &other.join("src"),
                        &["worktree", "add", "-q", "-b", "inner", to],
                    );
                }
            }
            fs::write(inner.join("unsaved"), "only here").unwrap();
            for force in [false, true] {
                let row = rig.shown(&outer).await;
                let (code, error) = rig.delete(&row, force).await;
                let case = format!("{key} {kind} {force}: {error}");
                assert!(inner.join("unsaved").exists(), "{case}");
                assert_eq!(code, StatusCode::CONFLICT, "{case}");
                assert!(error.contains(to), "{case}");
            }
            fs::remove_dir_all(&outer).unwrap();
            let _ = fs::remove_dir_all(other.join("src"));
            git(&rig.repo, &["worktree", "prune"]);
            git(&rig.repo, &["branch", "-D", key]);
            if kind == "worktree" {
                git(&rig.repo, &["branch", "-D", "inner"]);
            }
        }
    }
}

#[tokio::test]
async fn a_confirmation_is_good_only_for_the_worktree_it_was_given_for() {
    let rig = Rig::new();
    let path = rig.added("place", "first");
    fs::write(path.join("draft"), "first").unwrap();
    let row = rig.shown(&path).await;
    let (code, error) = rig.delete(&row, false).await;
    assert_eq!(code, StatusCode::CONFLICT, "{error}");
    // Meanwhile it is moved away, and another one made there.
    let away = rig.f.path.join("away");
    let (from, to) = (path.to_str().unwrap(), away.to_str().unwrap());
    git(&rig.repo, &["worktree", "move", from, to]);
    git(&rig.repo, &["worktree", "add", "-q", "-b", "second", from]);
    fs::write(path.join("draft"), "second").unwrap();
    for force in [true, false] {
        let (code, error) = rig.delete(&row, force).await;
        assert_eq!(fs::read_to_string(path.join("draft")).unwrap(), "second");
        assert_eq!(code, StatusCode::CONFLICT, "{error}");
        assert!(error.contains("changed since it was shown"), "{error}");
    }
    // What changes while the disk is searched is seen as well.
    let row = rig.shown(&path).await;
    let late = path.join(".env");
    let to = late.clone();
    at(&path, "searched", move || fs::write(to, "KEY=x").unwrap());
    let (code, error) = rig.delete(&row, true).await;
    assert!(code == StatusCode::CONFLICT && late.exists(), "{error}");
    // Asked again on what is there now, it goes, and only it.
    let (code, error) = rig.delete(&rig.shown(&path).await, true).await;
    assert_eq!(code, StatusCode::OK, "{error}");
    assert!(!path.exists() && away.join("draft").exists() && rig.has_branch("second"));
}

#[tokio::test]
async fn what_came_after_the_list_was_shown_asks_again() {
    let rig = Rig::new();
    type Change = fn(&Path);
    let changes: [(&str, Change); 6] = [
        ("env", |tree| fs::write(tree.join(".env"), "KEY=x").unwrap()),
        ("deep", |tree| {
            fs::write(tree.join("dist/kept/notes"), "mine").unwrap()
        }),
        ("edited", |tree| {
            fs::write(tree.join("file"), "two!\n").unwrap()
        }),
        ("new", |tree| fs::write(tree.join("draft"), "x").unwrap()),
        ("ignored", |tree| {
            fs::write(tree.join("dist/kept/old"), "changed").unwrap()
        }),
        ("commit", |tree| {
            git(tree, &["commit", "-q", "--allow-empty", "-m", "more"])
        }),
    ];
    for (key, change) in changes {
        let path = rig.added(key, key);
        fs::create_dir_all(path.join("dist/kept")).unwrap();
        fs::write(path.join("dist/kept/old"), "x").unwrap();
        for force in [false, true] {
            let row = rig.shown(&path).await;
            change(&path);
            let (code, error) = rig.delete(&row, force).await;
            assert!(path.exists(), "{key} {force}");
            assert_eq!(code, StatusCode::CONFLICT, "{key} {force}: {error}");
            assert!(error.contains("changed since it was shown"), "{error}");
        }
    }
}

#[tokio::test]
async fn ordinary_content_does_not_stop_a_deletion_nor_does_building() {
    let rig = Rig::new();
    let path = rig.added("plain", "plain");
    // Files that only look like a repository's.
    for name in ["node_modules/pkg/.git", "dist/.git"] {
        fs::create_dir_all(path.join(name).parent().unwrap()).unwrap();
        fs::write(path.join(name), "no such thing").unwrap();
    }
    fs::write(path.join("node_modules/pkg/HEAD"), "x").unwrap();
    build_output(&path);
    fs::write(path.join(".env"), "KEY=x").unwrap();
    let row = rig.shown(&path).await;
    assert_eq!(row["ignored_files"], json!([".env", "dist/"]), "{row}");
    fs::write(path.join("target/debug/more"), "x").unwrap();
    fs::remove_dir_all(path.join("web/node_modules")).unwrap();
    // Without the confirmation, forced or not, nothing goes.
    for force in [false, true] {
        let bare = json!({ "path": row["path"] });
        let (code, error) = rig.delete(&bare, force).await;
        assert_eq!(code, StatusCode::CONFLICT, "{error}");
    }
    let (code, error) = rig.delete(&row, false).await;
    assert_eq!(code, StatusCode::OK, "{error}");
    assert!(!path.exists() && rig.has_branch("plain"));

    // One whose directory is gone already leaves the list.
    let gone = rig.added("gone", "gone");
    fs::remove_dir_all(&gone).unwrap();
    let (code, error) = rig.delete(&rig.shown(&gone).await, false).await;
    assert_eq!(code, StatusCode::OK, "{error}");
    assert!(!output(&rig.repo, &["worktree", "list"]).contains("gone"));
}

#[tokio::test]
async fn a_workspace_or_a_submodule_inside_stops_a_deletion() {
    let rig = Rig::new();
    let path = rig.added("holds", "holds");
    let library = rig.f.path.join("library");
    git(&rig.repo, &["clone", "-q", ".", library.to_str().unwrap()]);
    let from = library.to_str().unwrap();
    git(
        &path,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            from,
            "sub",
        ],
    );
    git(&path, &["commit", "-qm", "sub"]);
    for force in [false, true] {
        let (code, error) = rig.delete(&rig.shown(&path).await, force).await;
        assert_eq!(code, StatusCode::CONFLICT, "{error}");
        assert!(
            error.contains(path.join("sub").to_str().unwrap()),
            "{error}"
        );
    }

    // The workspace is asked about before the disk is searched.
    let web = path.join("web");
    rig.f
        .state
        .store
        .create_workspace("inside", web.to_str().unwrap())
        .unwrap();
    for force in [false, true] {
        let (code, error) = rig.delete(&rig.shown(&path).await, force).await;
        assert_eq!(code, StatusCode::CONFLICT, "{error}");
        assert!(
            error.contains("directory of a workspace") && error.contains(web.to_str().unwrap())
        );
    }
    assert!(path.join("sub/file").exists());
}

#[tokio::test]
async fn cleaning_up_merged_branches_keeps_what_is_only_in_their_worktrees() {
    let rig = Rig::new();
    let trees = ["plain", "env", "nested", "moving"].map(|name| {
        let path = rig.added(name, name);
        commit(&path, name, "x");
        git(&rig.repo, &["merge", "-q", "--no-edit", name]);
        path
    });
    build_output(&trees[0]);
    fs::write(trees[1].join(".env"), "KEY=x").unwrap();
    let inner = native(&trees[2], "target/inner");
    git(&rig.repo, &["init", "-q", inner.to_str().unwrap()]);
    // An agent commits there while the disk is searched.
    let tree = trees[3].clone();
    at(&trees[3], "searched", move || commit(&tree, "late", "x"));
    let input = rig.confirmed(&["plain", "env", "nested", "moving"]).await;
    let (code, done) = rig.clean_up(input).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(!trees[0].exists() && !rig.has_branch("plain"), "{done}");
    assert!(trees[1].join(".env").exists() && rig.has_branch("env"));
    assert!(inner.join(".git").exists() && rig.has_branch("nested"));
    assert!(trees[3].join("late").exists() && rig.has_branch("moving"));
    // The reasons as written: in the JSON text a Windows path is escaped.
    let said = done["results"].as_array().unwrap().iter();
    let said: String = said.filter_map(|row| row["reason"].as_str()).collect();
    assert!(said.contains("files Git ignores: .env"), "{said}");
    assert!(said.contains(inner.to_str().unwrap()), "{said}");
}

#[tokio::test]
async fn finishing_a_task_is_bound_to_its_worktree_too() {
    let rig = Rig::new();
    let made = rig.delivered("task", 1);
    let url = format!("/api/sessions/{}/task", made.session.id);
    let state = async || call(rig.f.app(), "GET", &url, Value::Null).await.1;
    let close = async |confirm: &Value| {
        let input = json!({ "discard": true, "confirm": confirm });
        call(rig.f.app(), "POST", &format!("{url}/close"), input).await
    };
    let shown = state().await;
    fs::write(made.path.join(".env"), "KEY=x").unwrap();
    let (code, refused) = close(&shown["confirm"]).await;
    assert_eq!(code, StatusCode::CONFLICT, "{refused}");
    let inner = native(&made.path, "dist/inner");
    git(&rig.repo, &["init", "-q", inner.to_str().unwrap()]);
    for action in ["close", "merge"] {
        let input = json!({ "confirm": state().await["confirm"] });
        let (code, refused) = call(rig.f.app(), "POST", &format!("{url}/{action}"), input).await;
        assert_eq!(code, StatusCode::CONFLICT, "{refused}");
        let error = refused["error"].as_str().unwrap();
        assert!(error.contains(inner.to_str().unwrap()), "{error}");
    }
    fs::remove_dir_all(&inner).unwrap();
    // Unchanged since it was shown, it goes.
    let other = rig.delivered("other-task", 1);
    let task = format!("/api/sessions/{}/task", other.session.id);
    let (_, shown) = call(rig.f.app(), "GET", &task, Value::Null).await;
    let input = json!({ "confirm": shown["confirm"] });
    let (code, done) = call(rig.f.app(), "POST", &format!("{task}/close"), input).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(shown["confirm"].is_string() && !other.path.exists());
    // Another worktree in its place, and a page that says nothing of what it showed.
    let path = made.path.to_str().unwrap();
    let away = rig.f.path.join("away");
    git(
        &rig.repo,
        &["worktree", "move", path, away.to_str().unwrap()],
    );
    git(&rig.repo, &["worktree", "add", "-q", "-b", "other", path]);
    let (code, refused) = close(&Value::Null).await;
    assert_eq!(code, StatusCode::CONFLICT, "{refused}");
    assert!(made.path.join("file").exists() && rig.has_branch(&made.branch));
}

#[tokio::test]
async fn work_saved_late_is_kept_as_long_from_then_on() {
    let rig = Rig::new();
    let made = rig.delivered("late", 30);
    commit(&made.path, "work", "x");
    rig.sweep().await;
    let origin = rig.f.path.join("origin.git");
    let to = origin.to_str().unwrap();
    git(&rig.repo, &["init", "-q", "--bare", to]);
    git(&rig.repo, &["remote", "add", "origin", to]);
    let push = || git(&rig.repo, &["push", "-q", "origin", &made.branch]);
    push();
    let look = async |days: i64| {
        crate::worktree_cleanup::forget_facts();
        let at = Utc::now() + chrono::Duration::days(days);
        crate::worktree_cleanup::sweep(&rig.f.state, at)
            .await
            .unwrap();
        made.path.exists()
    };
    assert!(look(1).await, "it goes three days after the push was seen");
    assert_eq!(reasons(&rig.shown(&made.path).await), ["waiting_period"]);
    assert!(look(3).await);
    // More work, not pushed for a while.
    commit(&made.path, "more", "x");
    assert!(look(5).await);
    push();
    assert!(look(6).await, "the time starts over");
    assert!(look(8).await);
    assert!(!look(10).await);
    assert!(rig.has_branch(&made.branch));
}

// What a second review found.

#[tokio::test]
async fn finishing_a_task_needs_the_confirmation_until_the_very_deletion() {
    let rig = Rig::new();
    for action in ["close", "merge"] {
        let made = rig.delivered(action, 1);
        commit(&made.path, action, "x");
        let url = format!("/api/sessions/{}/task", made.session.id);
        let finish = async |confirm: Option<&Value>| {
            let mut input = json!({});
            if action == "close" {
                input["discard"] = json!(true);
            }
            if let Some(confirm) = confirm {
                input["confirm"] = confirm.clone();
            }
            call(rig.f.app(), "POST", &format!("{url}/{action}"), input).await
        };
        let env = made.path.join(".env");
        fs::write(&env, "KEY=x").unwrap();
        // Its own branch in its own place, but nobody said what they saw.
        let (code, refused) = finish(None).await;
        assert!(env.exists(), "{action}: {refused}");
        assert_eq!(code, StatusCode::CONFLICT, "{action}: {refused}");
        // Written while the agent there is being stopped.
        fs::remove_file(&env).unwrap();
        let (_, shown) = call(rig.f.app(), "GET", &url, Value::Null).await;
        let to = env.clone();
        at(&made.path, "settled", move || {
            fs::write(to, "KEY=y").unwrap()
        });
        let (code, refused) = finish(Some(&shown["confirm"])).await;
        assert!(env.exists(), "{action}: {refused}");
        assert_eq!(code, StatusCode::CONFLICT, "{action}: {refused}");
        assert!(rig.has_branch(&made.branch));
        assert!(!rig.repo.join(action).exists(), "merged all the same");
        // On what it holds now, it goes.
        let (_, shown) = call(rig.f.app(), "GET", &url, Value::Null).await;
        let (code, done) = finish(Some(&shown["confirm"])).await;
        assert_eq!(code, StatusCode::OK, "{action}: {done}");
        assert!(!made.path.exists());
    }
}

impl Rig {
    /// Archive a session and delete it.
    async fn delete_session(&self, session: &Session) {
        let store = &self.f.state.store;
        store.set_session_archived(session.id, true).unwrap();
        let url = format!("/api/sessions/{}", session.id);
        let (code, done) = call(self.f.app(), "DELETE", &url, Value::Null).await;
        assert_eq!(code, StatusCode::OK, "{done}");
    }
}

#[tokio::test]
async fn deleting_a_session_takes_only_its_own_empty_worktree() {
    let rig = Rig::new();
    // Another branch where its worktree was.
    let moved = rig.delivered("moved", 1);
    let path = moved.path.to_str().unwrap();
    let away = rig.f.path.join("away");
    let to = away.to_str().unwrap();
    git(&rig.repo, &["worktree", "move", path, to]);
    git(&rig.repo, &["worktree", "add", "-q", "-b", "second", path]);
    commit(&moved.path, "work", "x");
    rig.delete_session(&moved.session).await;
    assert!(moved.path.join("work").exists() && away.exists());
    assert!(rig.has_branch("second") && rig.has_branch(&moved.branch));
    // Switched to another branch in place.
    let switched = rig.delivered("switched", 1);
    git(&switched.path, &["checkout", "-q", "-b", "third"]);
    rig.delete_session(&switched.session).await;
    assert!(switched.path.exists() && rig.has_branch(&switched.branch));
    // Files Git says nothing of.
    let env = rig.delivered("env", 1);
    fs::write(env.path.join(".env"), "KEY=x").unwrap();
    rig.delete_session(&env.session).await;
    assert!(env.path.join(".env").exists() && rig.has_branch(&env.branch));
    let hidden = rig.delivered("hidden", 1);
    hide_a_change(&hidden.path);
    rig.delete_session(&hidden.session).await;
    assert!(hidden.path.join("file").exists() && rig.has_branch(&hidden.branch));
    // An empty one goes, build output or not.
    let empty = rig.delivered("empty", 1);
    build_output(&empty.path);
    rig.delete_session(&empty.session).await;
    assert!(!empty.path.exists() && !rig.has_branch(&empty.branch));
}

fn hide_a_change(tree: &Path) {
    git(tree, &["update-index", "--assume-unchanged", "file"]);
    fs::write(tree.join("file"), "only here\n").unwrap();
    assert_eq!(output(tree, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn deleting_a_session_searches_its_worktree_without_the_shared_lock() {
    let rig = Rig::new();
    let made = rig.delivered("slow", 1);
    let operations = rig.f.state.operations.clone();
    let path = made.path.to_str().unwrap().to_owned();
    let (tell, told) = std::sync::mpsc::channel();
    at(&made.path, "forgetting", move || {
        let free = operations.try_lock().is_ok();
        let kept = crate::worktree_cleanup::unclaimed(&path).is_err();
        tell.send((free, kept)).unwrap();
    });
    rig.delete_session(&made.session).await;
    assert_eq!(told.try_recv(), Ok((true, true)), "(lock free, path kept)");
    assert!(!made.path.exists());
    assert!(crate::worktree_cleanup::unclaimed(made.path.to_str().unwrap()).is_ok());
}

#[tokio::test]
async fn only_a_build_directory_is_left_out_of_a_confirmation() {
    let rig = Rig::new();
    let path = rig.added("names", "names");
    fs::create_dir_all(path.join("dist/sub/node_modules")).unwrap();
    for name in ["dist/target", "dist/sub/.turbo"] {
        fs::write(path.join(name), "old").unwrap();
        for force in [false, true] {
            let row = rig.shown(&path).await;
            fs::write(path.join(name), format!("mine {force}")).unwrap();
            let (code, error) = rig.delete(&row, force).await;
            assert!(path.exists(), "{name}: {error}");
            assert_eq!(code, StatusCode::CONFLICT, "{name}: {error}");
        }
    }
    let row = rig.shown(&path).await;
    fs::write(path.join("dist/sub/node_modules/built"), "x").unwrap();
    let (code, error) = rig.delete(&row, false).await;
    assert_eq!(code, StatusCode::OK, "{error}");
}

#[tokio::test]
async fn staging_something_else_asks_again() {
    let rig = Rig::new();
    let path = rig.added("staged", "staged");
    let stage = |text: &str, mode: &str| {
        let source = rig.f.path.join("staged-text");
        fs::write(&source, text).unwrap();
        let id = output(&path, &["hash-object", "-w", source.to_str().unwrap()]);
        let entry = format!("{mode},{id},file");
        git(&path, &["update-index", "--cacheinfo", &entry]);
        assert!(output(&path, &["status", "--porcelain"]).starts_with("MM"));
    };
    fs::write(path.join("file"), "one\ntwo\nthree\n").unwrap();
    for (text, mode) in [("one\nthree\n", "100644"), ("one\nthree\n", "100755")] {
        stage("one\ntwo\n", "100644");
        let row = rig.shown(&path).await;
        stage(text, mode);
        let (code, error) = rig.delete(&row, true).await;
        assert!(path.exists(), "{error}");
        assert_eq!(code, StatusCode::CONFLICT, "{error}");
    }
    let (code, error) = rig.delete(&rig.shown(&path).await, true).await;
    assert_eq!(code, StatusCode::OK, "{error}");
}

#[tokio::test]
async fn cleaning_up_merged_branches_keeps_changes_git_was_told_to_hide() {
    let rig = Rig::new();
    let path = rig.added("hidden", "hidden");
    commit(&path, "work", "x");
    git(&rig.repo, &["merge", "-q", "--no-edit", "hidden"]);
    hide_a_change(&path);
    let input = rig.confirmed(&["hidden"]).await;
    let (code, done) = rig.clean_up(input).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(path.exists() && rig.has_branch("hidden"), "{done}");
    assert_eq!(
        fs::read_to_string(path.join("file")).unwrap(),
        "only here\n"
    );
    assert!(done.to_string().contains("told to hide"), "{done}");
}

#[tokio::test]
async fn a_session_moved_away_during_a_deletion_stays_where_it_went() {
    let rig = Rig::new();
    let there = rig.added("there", "there");
    for way in ["remove", "cleanup"] {
        let path = rig.added(way, way);
        commit(&path, way, "x");
        git(&rig.repo, &["merge", "-q", "--no-edit", way]);
        let store = rig.f.state.store.clone();
        let [moves, stays] = ["moves", "stays"].map(|title| {
            let made = store.create_session(rig.workspace, ProviderKind::Terminal, title);
            let id = made.unwrap().id;
            store
                .set_session_checkout(id, path.to_str(), Some(way), None, way)
                .unwrap();
            id
        });
        let (to, other) = (there.clone(), store.clone());
        at(&path, "searched", move || {
            other
                .set_session_checkout(moves, to.to_str(), Some("there"), None, "there")
                .unwrap();
        });
        if way == "remove" {
            let (code, error) = rig.delete(&rig.shown(&path).await, false).await;
            assert_eq!(code, StatusCode::OK, "{error}");
        } else {
            let input = rig.confirmed(&[way]).await;
            let (code, done) = rig.clean_up(input).await;
            assert_eq!(code, StatusCode::OK, "{done}");
        }
        assert!(!path.exists(), "{way}");
        let bound = |id| store.get_session(id).unwrap().unwrap().checkout_path;
        assert_eq!(bound(moves).as_deref(), there.to_str(), "{way}");
        assert_eq!(bound(stays), None, "{way}");
    }
}

#[tokio::test]
async fn a_merged_branch_that_moves_right_before_its_deletion_is_kept() {
    let rig = Rig::new();
    let clean = async |branch: &str| {
        let (code, done) = rig.clean_up(rig.confirmed(&[branch]).await).await;
        assert_eq!(code, StatusCode::OK, "{done}");
        done["results"][0].clone()
    };
    git(&rig.repo, &["branch", "topic"]);
    // Work that is on no branch yet, as a merge makes it before moving its base.
    git(&rig.repo, &["checkout", "-q", "--detach"]);
    commit(&rig.repo, "late", "x");
    let late = output(&rig.repo, &["rev-parse", "HEAD"]);
    git(&rig.repo, &["checkout", "-q", "main"]);
    let (repo, to) = (rig.repo.clone(), late.trim().to_owned());
    let operations = rig.f.state.operations.clone();
    let (tell, told) = std::sync::mpsc::channel();
    at(&rig.repo, "deleting branch", move || {
        tell.send(operations.try_lock().is_err()).unwrap();
        git(&repo, &["update-ref", "refs/heads/topic", &to]);
    });
    let row = clean("topic").await;
    assert_eq!(told.try_recv(), Ok(true), "the shared lock is held");
    assert_eq!(row["removed"], false, "{row}");
    assert_eq!(row["reason"], "It has new commits.");
    assert_eq!(output(&rig.repo, &["rev-parse", "topic"]), late);

    // Left alone, a merged one goes, and its configuration with it.
    git(&rig.repo, &["branch", "still.here"]);
    git(&rig.repo, &["config", "branch.still.here.note", "x"]);
    git(&rig.repo, &["config", "branch.topic.note", "x"]);
    let row = clean("still.here").await;
    assert_eq!(row["removed"], true, "{row}");
    assert!(!rig.has_branch("still.here"));
    let config = fs::read_to_string(rig.repo.join(".git/config")).unwrap();
    assert!(!config.contains("still.here"), "{config}");
    assert!(config.contains("[branch \"topic\"]"), "{config}");
    assert!(rig.f.state.operations.try_lock().is_ok());
}

#[tokio::test]
async fn a_deleted_sessions_branch_that_moves_right_before_its_deletion_is_kept() {
    let rig = Rig::new();
    let made = rig.delivered("target", 1);
    git(&rig.repo, &["checkout", "-q", "--detach"]);
    commit(&rig.repo, "late", "x");
    let late = output(&rig.repo, &["rev-parse", "HEAD"]);
    git(&rig.repo, &["checkout", "-q", "main"]);
    let full = format!("refs/heads/{}", made.branch);
    let (repo, name, to) = (rig.repo.clone(), full.clone(), late.trim().to_owned());
    at(&rig.repo, "deleting branch", move || {
        git(&repo, &["update-ref", &name, &to]);
    });
    rig.delete_session(&made.session).await;
    assert!(!made.path.exists());
    assert_eq!(output(&rig.repo, &["rev-parse", &full]), late);
}

#[tokio::test]
async fn a_cleanup_that_is_not_what_was_confirmed_deletes_nothing() {
    let rig = Rig::new();
    let refused = async |input: &Value, why: &str| {
        let (code, error) = rig.clean_up(input.clone()).await;
        assert_eq!(code, StatusCode::PRECONDITION_FAILED, "{why}: {error}");
        assert!(rig.has_branch("one") && rig.has_branch("two"), "{why}");
    };
    rig.merged("one");
    rig.merged("two");
    let both = ["one", "two"];

    // A worktree where there was none.
    let input = rig.confirmed(&both).await;
    let tree = rig.hold("two");
    refused(&input, "new worktree").await;
    assert!(tree.join("two").exists());

    // Another path than the one confirmed.
    let input = rig.confirmed(&both).await;
    let moved = rig.path_of("moved");
    let (from, to) = (tree.to_str().unwrap(), moved.to_str().unwrap());
    git(&rig.repo, &["worktree", "move", from, to]);
    refused(&input, "moved worktree").await;
    assert!(moved.join("two").exists());

    // Another base, with the same branches merged into it.
    let input = rig.confirmed(&both).await;
    git(&rig.repo, &["branch", "-m", "main", "master"]);
    refused(&input, "another base").await;
    assert!(moved.join("two").exists());

    // Asked again about what is there now, it goes.
    let (code, done) = rig.clean_up(rig.confirmed(&both).await).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(!moved.exists() && !rig.has_branch("one") && !rig.has_branch("two"));
}

#[tokio::test]
async fn a_worktree_made_after_the_scope_was_checked_is_kept_with_its_branch() {
    let rig = Rig::new();
    rig.merged("free");
    rig.merged("held");
    let elsewhere = rig.path_of("elsewhere");
    let tree = rig.added("tree", "tree");
    commit(&tree, "tree", "x");
    git(&rig.repo, &["merge", "-q", "--no-edit", "tree"]);
    let input = rig.confirmed(&["free", "held", "tree"]).await;
    let (repo, new, from) = (rig.repo.clone(), rig.path_of("held"), tree.clone());
    let to = elsewhere.clone();
    at(&rig.repo, "scope checked", move || {
        git(
            &repo,
            &["worktree", "add", "-q", new.to_str().unwrap(), "held"],
        );
        let (from, to) = (from.to_str().unwrap(), to.to_str().unwrap());
        git(&repo, &["worktree", "move", from, to]);
    });
    let (code, done) = rig.clean_up(input).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(!rig.has_branch("free"), "{done}");
    assert!(rig.path_of("held").join("held").exists() && rig.has_branch("held"));
    assert!(elsewhere.join("tree").exists() && rig.has_branch("tree"));
    for row in &done["results"].as_array().unwrap()[1..] {
        assert_eq!(row["removed"], false);
        assert!(row["reason"].as_str().unwrap().contains("did not confirm"));
    }
}

#[tokio::test]
async fn a_cleanup_without_what_was_confirmed_deletes_no_worktree() {
    let rig = Rig::new();
    rig.merged("free");
    rig.merged("held");
    let tree = rig.hold("held");
    let (code, done) = rig.clean_up(json!({ "branches": ["free", "held"] })).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert!(!rig.has_branch("free"), "{done}");
    assert!(tree.join("held").exists() && rig.has_branch("held"));

    // Half an answer is none: a branch has to be there, if only with null.
    let input = json!({ "branches": ["held"], "confirmed": { "base": "main", "worktrees": {} } });
    let (code, error) = rig.clean_up(input).await;
    assert_eq!(code, StatusCode::BAD_REQUEST, "{error}");
    assert!(tree.join("held").exists() && rig.has_branch("held"));
}

#[tokio::test]
async fn a_confirmed_worktree_that_is_gone_already_does_not_keep_its_branch() {
    let rig = Rig::new();
    rig.merged("held");
    let tree = rig.hold("held");
    let input = rig.confirmed(&["held"]).await;
    git(&rig.repo, &["worktree", "remove", tree.to_str().unwrap()]);
    let (code, done) = rig.clean_up(input).await;
    assert_eq!(code, StatusCode::OK, "{done}");
    assert_eq!(done["results"][0]["removed"], true, "{done}");
    assert!(!rig.has_branch("held"));
}
