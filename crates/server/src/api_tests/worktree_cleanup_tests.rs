//! Worktree cleanup (worktree_cleanup.rs): what may go goes, and above all
//! what must stay stays. Everything here is a temporary repository.

use super::agent_roles_tests::{agent_call, names, running, tools_of};
use super::orchestrator_tests::{approved, git, stall_fixture, ticket as planned, token_of};
use super::*;
use chrono::Utc;
use std::path::Path;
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
    // Nothing set aside is left behind, and the repository is untouched.
    assert!(!rig.path_of("x").with_file_name(".tendly-trash").exists());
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
    // The place build output is moved to, turned into a link elsewhere.
    let trashed = rig.delivered("trashed", 30);
    build_output(&trashed.path);
    let trash = trashed.path.with_file_name(".tendly-trash");
    symlink(&outside, &trash).unwrap();

    rig.sweep().await;
    for (made, reason) in [
        (&linked, "ignored_files"),
        (&target, "unsafe_path"),
        (&moved, "unsafe_path"),
        (&trashed, "failed"),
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
    assert!(trashed.path.join("target/debug/big").exists());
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

fn journal(rig: &Rig) -> PathBuf {
    rig.f.state.state_dir.join("worktree-trash")
}

#[cfg(unix)]
fn identity(path: &Path) -> [u64; 2] {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path).unwrap();
    [meta.dev(), meta.ino()]
}

#[cfg(windows)]
fn identity(path: &Path) -> [u64; 2] {
    use std::os::windows::fs::MetadataExt;
    [0, fs::metadata(path).unwrap().creation_time()]
}

/// What the journal says of a worktree's `target`, now at `path`.
fn entry_of(tree: &Path, path: &Path, of: [u64; 2], settled: bool) -> String {
    json!({
        "tree": tree, "home": identity(tree), "directory": "target",
        "path": path, "identity": of, "settled": settled,
    })
    .to_string()
}

/// Its ticket goes on, so nothing cleans the worktree by itself.
fn reopen(rig: &Rig, made: &Made) {
    let mut open = rig.f.state.store.ticket(made.ticket).unwrap().unwrap();
    open.stage = TicketStage::Review;
    rig.f.state.store.update_ticket(&open).unwrap();
}

#[tokio::test]
async fn only_what_was_set_aside_is_deleted_from_the_trash() {
    let rig = Rig::new();
    let made = rig.delivered("open", 1);
    commit(&made.path, "work", "x");
    let trash = made.path.with_file_name(".tendly-trash");
    let journal = journal(&rig);
    fs::create_dir_all(&journal).unwrap();
    let entry = |name: &str| {
        let path = trash.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("data"), "x").unwrap();
        path
    };
    let note = |path: &Path, identity: [u64; 2]| {
        let file = journal.join(path.file_name().unwrap());
        fs::write(&file, entry_of(&made.path, path, identity, true)).unwrap();
        file
    };
    let unknown = entry(&Uuid::new_v4().to_string());
    let swapped = entry(&Uuid::new_v4().to_string());
    note(&swapped, [1, 1]);
    let ours = entry(&Uuid::new_v4().to_string());
    let settled = note(&ours, identity(&ours));
    rig.sweep().await;
    assert!(!ours.exists() && !settled.exists());
    assert!(unknown.join("data").exists() && swapped.join("data").exists());

    // The whole directory replaced by a link to one elsewhere, even with the
    // very same object under the same name.
    #[cfg(unix)]
    {
        let ours = entry(&Uuid::new_v4().to_string());
        note(&ours, identity(&ours));
        let parent = trash.parent().unwrap();
        let elsewhere = rig.f.path.join("elsewhere");
        fs::rename(parent, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, parent).unwrap();
        rig.sweep().await;
        let kept = elsewhere
            .join(".tendly-trash")
            .join(ours.file_name().unwrap());
        assert!(kept.join("data").exists());
    }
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

    // One that appears between the check and the move goes back.
    let late = rig.delivered("late", 1);
    commit(&late.path, "work", "x");
    build_output(&late.path);
    let inner = late.path.join("target/inner");
    let (repo, to) = (other.clone(), inner.clone());
    at(&late.path, "checked", move || {
        git(
            &repo,
            &["worktree", "add", "-q", "-b", "late", to.to_str().unwrap()],
        );
        fs::write(to.join("unsaved"), "only here").unwrap();
    });
    rig.clean(&late.path, "artifacts").await;
    assert!(inner.join("unsaved").exists());
}

#[tokio::test]
async fn a_file_written_during_the_last_check_keeps_the_worktree() {
    let rig = Rig::new();
    for old in [false, true] {
        let key = if old { "old" } else { "recorded" };
        let made = rig.made(key, TicketStage::Delivered, 30, !old);
        build_output(&made.path);
        let secret = made.path.join(".env");
        at(&made.path, "checked", move || {
            fs::write(secret, "KEY=x").unwrap()
        });
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["reason"], "ignored_files", "{kept}");
        assert_eq!(fs::read_to_string(made.path.join(".env")).unwrap(), "KEY=x");
        // Back as it was, and Git knows it there.
        assert_eq!(output(&made.path, &["status", "--porcelain"]), "");
        let row = rig.listed(&made.path).await;
        assert_eq!(row["status"], "needs_decision", "{row}");
        assert_eq!(reasons(&row).contains(&"legacy"), old);
        fs::remove_file(made.path.join(".env")).unwrap();

        // From then on nothing can be written to its path at all.
        let secret = made.path.join(".env");
        at(&made.path, "moved", move || {
            assert!(fs::write(secret, "KEY=x").is_err())
        });
        let gone = rig.clean(&made.path, "worktree").await;
        assert_eq!(gone["outcome"], "removed", "{gone}");
        assert!(!made.path.exists());
    }
}

#[tokio::test]
async fn a_removal_cut_off_halfway_is_put_back() {
    let rig = Rig::new();
    let made = rig.delivered("cut", 30);
    let next = rig.made("next", TicketStage::Queued, 0, true);
    let store = &rig.f.state.store;
    let mut open = store.ticket(next.ticket).unwrap().unwrap();
    open.depends_on = vec![made.ticket];
    store.update_ticket(&open).unwrap();
    let admin = output(&made.path, &["rev-parse", "--absolute-git-dir"]);
    let note = Path::new(&admin).join("tendly-removing");
    fs::write(&note, made.record.unwrap().to_string()).unwrap();
    let aside = format!("{}.tendly-removing", made.path.display());
    git(
        &rig.repo,
        &["worktree", "move", made.path.to_str().unwrap(), &aside],
    );
    rig.sweep().await;
    assert!(made.path.join("file").exists() && !Path::new(&aside).exists());
    assert!(!note.exists());
    assert_eq!(reasons(&rig.listed(&made.path).await), ["needed_by_ticket"]);
}

#[tokio::test]
async fn build_output_tracked_and_changed_meanwhile_stays_with_what_is_unsaved() {
    let rig = Rig::new();
    // Found just before anything moves, and only once it has moved.
    for (key, step, mode) in [
        ("a", "checked", "artifacts"),
        ("b", "moving", "artifacts"),
        ("c", "checked", "worktree"),
    ] {
        let made = rig.delivered(key, 30);
        build_output(&made.path);
        let tree = made.path.clone();
        at(&made.path, step, move || {
            fs::write(tree.join("target/x"), "staged").unwrap();
            git(&tree, &["add", "-f", "target/x"]);
            fs::write(tree.join("target/x"), "unsaved").unwrap();
        });
        let kept = rig.clean(&made.path, mode).await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        assert_eq!(kept["freed_bytes"], 0);
        let text = fs::read_to_string(made.path.join("target/x")).unwrap();
        assert_eq!(text, "unsaved", "{key}");
        // All of it is back, not only the file.
        assert!(made.path.join("target/debug/big").exists());
        assert!(made.path.join("web/node_modules/left/big").exists());
    }

    // No longer ignored, or needed by a ticket again.
    let shown = rig.delivered("shown", 30);
    let needed = rig.delivered("needed", 30);
    let next = rig.made("next", TicketStage::Queued, 0, true);
    for made in [&shown, &needed] {
        commit(&made.path, "work", "x");
        build_output(&made.path);
    }
    let tree = shown.path.clone();
    at(&shown.path, "moving", move || {
        fs::write(tree.join(".gitignore"), "").unwrap()
    });
    let kept = rig.clean(&shown.path, "artifacts").await;
    assert_eq!(kept["reason"], "changed", "{kept}");
    let store = rig.f.state.store.clone();
    let mut open = store.ticket(next.ticket).unwrap().unwrap();
    open.depends_on = vec![needed.ticket];
    at(&needed.path, "moving", move || {
        store.update_ticket(&open).unwrap()
    });
    let kept = rig.clean(&needed.path, "artifacts").await;
    assert_eq!(kept["reason"], "needed_by_ticket", "{kept}");
    for made in [&shown, &needed] {
        assert!(made.path.join("target/debug/big").exists());
    }
    assert_eq!(fs::read_dir(journal(&rig)).unwrap().count(), 0);
}

#[tokio::test]
async fn a_worktree_moved_aside_is_protected_by_that_path_too() {
    let rig = Rig::new();
    let made = rig.delivered("claimed", 30);
    let aside = format!("{}.tendly-removing", made.path.display());
    let other = rig
        .f
        .state
        .store
        .create_session(rig.workspace, ProviderKind::Terminal, "other")
        .unwrap();
    // As if something had bound a session there without asking.
    let (store, place) = (rig.f.state.store.clone(), aside.clone());
    at(&made.path, "moved", move || {
        assert!(crate::worktree_cleanup::cleaning(&place));
        store
            .set_session_checkout(other.id, Some(&place), None, None, "there")
            .unwrap();
    });
    let kept = rig.clean(&made.path, "worktree").await;
    assert_eq!(kept["outcome"], "skipped", "{kept}");
    assert!(made.path.join("file").exists() && !Path::new(&aside).exists());
    assert!(!crate::worktree_cleanup::cleaning(&aside));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_session_moves_to_or_starts_in_a_worktree_moved_aside() {
    let rig = Rig::new();
    let made = rig.delivered("aside", 30);
    let aside = format!("{}.tendly-removing", made.path.display());
    let store = &rig.f.state.store;
    let mut other = store
        .create_session(rig.workspace, ProviderKind::Terminal, "other")
        .unwrap();
    let (reached, moved) = tokio::sync::oneshot::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    at(&made.path, "moved", move || {
        reached.send(()).unwrap();
        let _ = tokio::task::block_in_place(|| wait.recv());
    });
    let watch = async {
        moved.await.unwrap();
        for choice in [json!({ "path": aside }), json!({ "branch": made.branch })] {
            let url = format!("/api/sessions/{}/checkout", other.id);
            let (code, refused) = call(rig.f.app(), "POST", &url, choice).await;
            assert_eq!(code, StatusCode::CONFLICT, "{refused}");
            assert!(refused.to_string().contains("being cleaned up"));
        }
        other.checkout_path = Some(aside.clone());
        let refused = crate::checkouts::session_cwd(&rig.f.state, &other).await;
        assert!(refused.unwrap_err().message.contains("being cleaned up"));
        drop(go);
    };
    let (done, ()) = tokio::join!(rig.clean(&made.path, "worktree"), watch);
    assert_eq!(done["outcome"], "removed", "{done}");
}

#[tokio::test]
async fn the_note_of_a_removal_never_replaces_what_is_there() {
    let rig = Rig::new();
    for recorded in [true, false] {
        let key = if recorded { "recorded" } else { "old" };
        let made = rig.made(key, TicketStage::Delivered, 30, recorded);
        let admin = output(&made.path, &["rev-parse", "--absolute-git-dir"]);
        let note = Path::new(&admin).join("tendly-removing");
        let precious = rig.f.path.join(key);
        fs::write(&precious, "precious").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&precious, &note).unwrap();
        #[cfg(not(unix))]
        fs::write(&note, "precious").unwrap();
        let records = rig.f.state.store.ticket_worktrees().unwrap().len();
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["reason"], "failed", "{kept}");
        for path in [&precious, &note] {
            assert_eq!(fs::read_to_string(path).unwrap(), "precious");
        }
        assert!(made.path.join("file").exists());
        let now = rig.f.state.store.ticket_worktrees().unwrap().len();
        assert_eq!(now, records);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_directory_put_in_place_of_build_output_while_it_is_read_is_kept() {
    let rig = Rig::new();
    let made = rig.delivered("open", 1);
    let name = Uuid::new_v4().to_string();
    let path = made.path.with_file_name(".tendly-trash").join(&name);
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("built"), "x").unwrap();
    fs::create_dir_all(journal(&rig)).unwrap();
    let text = entry_of(&made.path, &path, identity(&path), true);
    fs::write(journal(&rig).join(&name), text).unwrap();
    let (place, away) = (path.clone(), rig.f.path.join("away"));
    at(&path, "walked", move || {
        fs::rename(&place, away).unwrap();
        fs::create_dir(&place).unwrap();
        fs::write(place.join("mine"), "mine").unwrap();
    });
    rig.sweep().await;
    assert_eq!(fs::read_to_string(path.join("mine")).unwrap(), "mine");
    assert!(rig.f.path.join("away/built").exists());
}

#[tokio::test]
async fn build_output_set_aside_by_a_run_cut_off_before_its_last_check_goes_back() {
    let rig = Rig::new();
    let made = rig.delivered("cut", 1);
    let name = Uuid::new_v4().to_string();
    let trash = made.path.with_file_name(".tendly-trash");
    build_output(&made.path);
    let from = made.path.join("target");
    fs::create_dir(&trash).unwrap();
    fs::rename(&from, trash.join(&name)).unwrap();
    fs::create_dir_all(journal(&rig)).unwrap();
    // Kept from being cleaned again by this very run.
    reopen(&rig, &made);
    let path = trash.join(&name);
    let text = entry_of(&made.path, &path, identity(&path), false);
    fs::write(journal(&rig).join(&name), text).unwrap();
    rig.sweep().await;
    assert!(from.join("debug/big").exists() && !trash.exists());
}

#[tokio::test]
async fn an_empty_branch_checked_out_elsewhere_meanwhile_still_works() {
    let rig = Rig::new();
    let made = rig.delivered("empty", 0);
    let (repo, branch) = (rig.repo.clone(), made.branch.clone());
    let place = rig.path_of("elsewhere");
    let to = place.clone();
    at(&made.path, "moved", move || {
        let to = to.to_str().unwrap();
        git(&repo, &["worktree", "add", "-q", "--force", to, &branch]);
    });
    let gone = rig.clean(&made.path, "worktree").await;
    assert_eq!(gone["outcome"], "removed", "{gone}");
    assert_eq!(
        output(&place, &["rev-parse", "HEAD"]),
        output(&rig.repo, &["rev-parse", "main"])
    );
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
    let done = rig.clean(&gone.path, "worktree").await;
    assert_eq!(done["outcome"], "removed", "{done}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cleaning_holds_no_shared_lock_and_nothing_starts_there_meanwhile() {
    let rig = Rig::new();
    let made = rig.delivered("busy", 30);
    let (reached, mut steps) = tokio::sync::mpsc::unbounded_channel();
    let mut held = Vec::new();
    for step in ["claimed", "checked", "moved"] {
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let reached = reached.clone();
        at(&made.path, step, move || {
            reached.send(step).unwrap();
            let _ = tokio::task::block_in_place(|| wait.recv());
        });
        held.push(go);
    }
    let clean = rig.clean(&made.path, "worktree");
    let watch = async {
        for go in held {
            let step = steps.recv().await.unwrap();
            // The cleanup stands still here, holding neither lock.
            let operations = rig.f.state.operations.clone();
            let lock = tokio::time::timeout(Duration::from_secs(30), operations.lock()).await;
            drop(lock.expect(step));
            let refused = crate::checkouts::session_cwd(&rig.f.state, &made.session).await;
            assert!(
                refused.unwrap_err().message.contains("being cleaned up"),
                "{step}"
            );
            drop(go);
        }
    };
    let (done, ()) = tokio::join!(clean, watch);
    assert_eq!(done["outcome"], "removed", "{done}");
    assert!(!crate::worktree_cleanup::cleaning(
        made.path.to_str().unwrap()
    ));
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
async fn build_output_no_longer_ignored_as_a_whole_stays() {
    let rig = Rig::new();
    let made = rig.delivered("partly", 30);
    commit(&made.path, "work", "x");
    build_output(&made.path);
    let tree = made.path.clone();
    at(&made.path, "moving", move || {
        // Everything else in it is still ignored.
        let rules = "target/*\n!target/keep\nnode_modules\n.env\ndist/\n";
        fs::write(tree.join(".gitignore"), rules).unwrap();
        fs::write(tree.join("target/keep"), "mine").unwrap();
    });
    let kept = rig.clean(&made.path, "artifacts").await;
    assert_eq!(kept["reason"], "changed", "{kept}");
    let text = fs::read_to_string(made.path.join("target/keep")).unwrap();
    assert_eq!(text, "mine");
    assert!(made.path.join("target/debug/big").exists());
    assert!(made.path.join("web/node_modules/left/big").exists());
    assert_eq!(fs::read_dir(journal(&rig)).unwrap().count(), 0);
}

#[tokio::test]
async fn build_output_of_another_worktree_put_at_the_path_meanwhile_stays() {
    let rig = Rig::new();
    // With build output of its own, or with the very directory checked before.
    for same in [false, true] {
        let key = if same { "same" } else { "own" };
        let made = rig.delivered(key, 30);
        commit(&made.path, "work", "x");
        fs::create_dir(made.path.join("target")).unwrap();
        fs::write(made.path.join("target/built"), "x").unwrap();
        let (tree, repo) = (made.path.clone(), rig.repo.clone());
        let away = rig.f.path.join(format!("away-{key}"));
        let elsewhere = away.clone();
        at(&made.path, "moving", move || {
            fs::rename(&tree, &away).unwrap();
            let branch = format!("by-hand-{same}");
            let path = tree.to_str().unwrap();
            git(&repo, &["worktree", "add", "-q", "-f", "-b", &branch, path]);
            if same {
                fs::rename(away.join("target"), tree.join("target")).unwrap();
            } else {
                fs::create_dir(tree.join("target")).unwrap();
            }
            fs::write(tree.join("target/mine"), "mine").unwrap();
        });
        let kept = rig.clean(&made.path, "artifacts").await;
        assert_eq!(kept["outcome"], "skipped", "{kept}");
        let text = fs::read_to_string(made.path.join("target/mine")).unwrap();
        assert_eq!(text, "mine");
        assert_eq!(elsewhere.join("target/built").exists(), !same);
        assert_eq!(fs::read_dir(journal(&rig)).unwrap().count(), 0);
        rig.sweep().await;
        assert!(made.path.join("target/mine").exists());
        let row = rig.listed(&made.path).await;
        assert!(reasons(&row).contains(&"not_managed"), "{row}");
    }
}

#[tokio::test]
async fn what_cannot_go_back_yet_is_kept_until_it_can() {
    let rig = Rig::new();
    for mode in ["artifacts", "worktree"] {
        let made = rig.delivered(mode, 30);
        fs::create_dir(made.path.join("target")).unwrap();
        fs::write(made.path.join("target/x"), "built").unwrap();
        if mode == "artifacts" {
            let tree = made.path.clone();
            at(&made.path, "moving", move || {
                fs::write(tree.join("target/x"), "staged").unwrap();
                git(&tree, &["add", "-f", "target/x"]);
                fs::write(tree.join("target/x"), "unsaved").unwrap();
            });
        }
        // A build that still runs makes it again, wherever the worktree is.
        let place = if mode == "artifacts" {
            made.path.clone()
        } else {
            PathBuf::from(format!("{}.tendly-removing", made.path.display()))
        };
        at(&made.path, "aside", move || {
            fs::create_dir(place.join("target")).unwrap();
            fs::write(place.join("target/new"), "new").unwrap();
        });
        let kept = rig.clean(&made.path, mode).await;
        assert_eq!(kept["reason"], "changed", "{kept}");
        let again = made.path.join("target/new");
        assert_eq!(fs::read_to_string(&again).unwrap(), "new");
        assert!(!made.path.join("target/x").exists());

        // Neither lost nor put over the new one, and the worktree waits.
        reopen(&rig, &made);
        rig.sweep().await;
        assert_eq!(fs::read_to_string(&again).unwrap(), "new");
        assert_eq!(fs::read_dir(journal(&rig)).unwrap().count(), 1);
        let mut ended = rig.f.state.store.ticket(made.ticket).unwrap().unwrap();
        ended.stage = TicketStage::Delivered;
        rig.f.state.store.update_ticket(&ended).unwrap();
        let kept = rig.clean(&made.path, "worktree").await;
        assert_eq!(kept["reason"], "changed", "{kept}");

        reopen(&rig, &made);
        fs::remove_file(&again).unwrap();
        rig.sweep().await;
        let text = fs::read_to_string(made.path.join("target/x")).unwrap();
        let expected = if mode == "artifacts" {
            "unsaved"
        } else {
            "built"
        };
        assert_eq!(text, expected);
        assert_eq!(fs::read_dir(journal(&rig)).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn a_removal_cut_off_with_the_worktree_at_its_path_can_be_done_again() {
    let rig = Rig::new();
    let store = &rig.f.state.store;
    // Ended before or after writing in the note.
    for written in [true, false] {
        let made = rig.delivered(&format!("cut-{written}"), 30);
        let admin = output(&made.path, &["rev-parse", "--absolute-git-dir"]);
        let id = made.record.unwrap().to_string();
        let text = if written { id.as_str() } else { "" };
        fs::write(Path::new(&admin).join("tendly-removing"), text).unwrap();
        let gone = rig.clean(&made.path, "worktree").await;
        assert_eq!(gone["outcome"], "removed", "{gone}");
    }

    // One from before the record: it is listed as that again, and still only
    // goes when the person says so.
    for swept in [true, false] {
        let made = rig.made(&format!("old-{swept}"), TicketStage::Delivered, 30, false);
        let id = rig.record(&made.path, &made.branch, made.ticket);
        let admin = output(&made.path, &["rev-parse", "--absolute-git-dir"]);
        let note = Path::new(&admin).join("tendly-removing");
        fs::remove_file(Path::new(&admin).join("tendly-ticket-worktree")).unwrap();
        fs::write(&note, id.to_string()).unwrap();
        if swept {
            rig.sweep().await;
            assert!(made.path.join("file").exists() && !note.exists());
            let records = store.ticket_worktrees().unwrap();
            assert!(records.iter().all(|record| record.id != id));
            assert!(reasons(&rig.listed(&made.path).await).contains(&"legacy"));
        }
        let gone = rig.clean(&made.path, "worktree").await;
        assert_eq!(gone["outcome"], "removed", "{gone}");
    }
}
