//! Real Git in temporary repositories: the ticket's machine (`origin`) and the
//! one that runs it (`peer`).

use std::{
    io::Write,
    os::unix::fs::PermissionsExt,
    process::{Command, Output, Stdio},
};

use super::*;

const MAX: u64 = MAX_BUNDLE_BYTES;

fn command(directory: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    for (key, _) in std::env::vars().filter(|(key, _)| key.starts_with("GIT_")) {
        command.env_remove(key);
    }
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .args(args)
        .current_dir(directory);
    command
}

fn try_git(directory: &Path, args: &[&str]) -> Output {
    command(directory, args).output().unwrap()
}

fn git(directory: &Path, args: &[&str]) -> String {
    let output = try_git(directory, args);
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn fed(directory: &Path, args: &[&str], input: &[u8]) -> String {
    let mut child = command(directory, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn configure(repo: &Path) {
    for (key, value) in [
        ("user.name", "Bundle Test"),
        ("user.email", "bundle@test.invalid"),
        ("core.autocrlf", "false"),
        ("commit.gpgsign", "false"),
    ] {
        git(repo, &["config", key, value]);
    }
}

fn write(repo: &Path, path: &str, content: &[u8]) {
    let path = repo.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn commit(repo: &Path, message: &str) -> String {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "--quiet", "-m", message]);
    git(repo, &["rev-parse", "HEAD"])
}

fn commit_file(repo: &Path, path: &str, content: &[u8]) -> String {
    write(repo, path, content);
    commit(repo, path)
}

fn blob(repo: &Path, content: &[u8]) -> String {
    fed(repo, &["hash-object", "-w", "--stdin"], content)
}

/// A commit of exactly these entries, which the disk here might not be able to
/// hold: `(mode, type, object, name)`.
fn tree_commit(repo: &Path, parent: &str, entries: &[(&str, &str, &str, &str)]) -> String {
    let listing: String = entries
        .iter()
        .map(|(mode, kind, oid, name)| format!("{mode} {kind} {oid}\t{name}\0"))
        .collect();
    let tree = fed(repo, &["mktree", "-z", "--missing"], listing.as_bytes());
    git(repo, &["commit-tree", &tree, "-p", parent, "-m", "tree"])
}

fn tendly_refs(repo: &Path) -> String {
    git(repo, &["for-each-ref", "refs/tendly"])
}

fn has_object(repo: &Path, oid: &str) -> bool {
    try_git(repo, &["cat-file", "-e", oid]).status.success()
}

struct Pair {
    dir: Scratch,
    origin: PathBuf,
    peer: PathBuf,
    /// The commit both machines have.
    base: String,
    /// The ticket branch's commit, which only `origin` has.
    tip: String,
}

impl Pair {
    fn new() -> Self {
        let dir = Scratch::new().unwrap();
        let origin = dir.0.join("origin");
        std::fs::create_dir(&origin).unwrap();
        git(&origin, &["init", "--quiet", "--initial-branch=main"]);
        configure(&origin);
        let base = commit_file(&origin, "readme", b"shared\n");
        git(&dir.0, &["clone", "--quiet", "origin", "peer"]);
        let peer = dir.0.join("peer");
        configure(&peer);
        git(&origin, &["switch", "--quiet", "-c", "ticket"]);
        let tip = commit_file(&origin, "ticket.txt", b"to do\n");
        git(&origin, &["switch", "--quiet", "main"]);
        Self {
            dir,
            origin,
            peer,
            base,
            tip,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.0.join(name)
    }

    /// Check the ticket branch out, as the ticket's own worktree does.
    fn ticket_worktree(&self) -> PathBuf {
        let path = self.path("ticket-worktree");
        git(
            &self.origin,
            &[
                "worktree",
                "add",
                "--quiet",
                path.to_str().unwrap(),
                "ticket",
            ],
        );
        path
    }

    async fn outbound(&self, commit: &str) -> BundleFile {
        let reported = reported_commits(&self.peer).await.unwrap();
        let have = common_commits(&self.origin, &reported).await.unwrap();
        match pack_for_peer(&self.origin, commit, &have, MAX)
            .await
            .unwrap()
        {
            Outbound::Bundle(bundle) => send(&bundle).await,
            Outbound::NotNeeded => panic!("expected a bundle"),
        }
    }

    /// Hand the ticket to the peer and check out a worktree for it there.
    async fn start_run(&self) -> (Uuid, PathBuf) {
        let run = Uuid::new_v4();
        let bundle = self.outbound(&self.tip).await;
        let name = import_for_run(&self.peer, run, &self.tip, Some(&bundle))
            .await
            .unwrap();
        let worktree = self.path("run-worktree");
        git(
            &self.peer,
            &[
                "worktree",
                "add",
                "--quiet",
                "-b",
                "work",
                worktree.to_str().unwrap(),
                &name,
            ],
        );
        (run, worktree)
    }

    async fn result(&self, worktree: &Path) -> (String, BundleFile) {
        match pack_result(worktree, &self.tip, MAX).await.unwrap() {
            Returned::Bundle { head, bundle } => (head, send(&bundle).await),
            Returned::NoChanges => panic!("expected a bundle"),
        }
    }
}

/// As the other machine would get it.
async fn send(bundle: &BundleFile) -> BundleFile {
    let file = tokio::fs::File::open(bundle.path()).await.unwrap();
    let received = BundleFile::receive(file, MAX).await.unwrap();
    assert_eq!(received.size(), bundle.size());
    received
}

async fn received(content: &[u8]) -> BundleFile {
    BundleFile::receive(content, MAX).await.unwrap()
}

fn forget_scratches() {
    SCRATCHES.with(|all| all.borrow_mut().clear());
}

/// Every temporary directory made since [`forget_scratches`] is gone again.
fn assert_no_scratch_left() {
    let made = SCRATCHES.with(|all| all.borrow().clone());
    assert!(!made.is_empty());
    for path in made {
        assert!(!path.exists(), "left behind: {}", path.display());
    }
}

#[tokio::test]
async fn round_trip_keeps_the_base_commit_and_every_file_as_it_was() {
    let pair = Pair::new();
    let ticket = pair.ticket_worktree();
    let branches = git(&pair.peer, &["for-each-ref", "refs/heads"]);
    forget_scratches();
    let run = Uuid::new_v4();
    let bundle = pair.outbound(&pair.tip).await;
    let name = import_for_run(&pair.peer, run, &pair.tip, Some(&bundle))
        .await
        .unwrap();
    assert_eq!(name, format!("refs/tendly/run/{run}"));
    assert_eq!(git(&pair.peer, &["rev-parse", &name]), pair.tip);
    assert_eq!(git(&pair.peer, &["for-each-ref", "refs/heads"]), branches);
    drop(bundle);
    assert_no_scratch_left();

    let work = pair.path("run-worktree");
    git(
        &pair.peer,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "work",
            work.to_str().unwrap(),
            &name,
        ],
    );
    write(&work, "script.sh", b"#!/bin/sh\necho hi\n");
    std::fs::set_permissions(
        work.join("script.sh"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    write(&work, "windows.txt", b"one\r\ntwo\r\n");
    write(&work, "说明/中文 文件.txt", "内容\n".as_bytes());
    std::os::unix::fs::symlink("说明/中文 文件.txt", work.join("link")).unwrap();
    commit(&work, "work");
    let head = commit_file(&work, "ticket.txt", b"done\n");

    forget_scratches();
    let (packed, bundle) = pair.result(&work).await;
    assert_eq!(packed, head);
    let kept = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
        .await
        .unwrap();
    assert_eq!(kept, format!("refs/tendly/in/{run}"));
    assert_eq!(git(&pair.origin, &["rev-parse", &kept]), head);
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), head);
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket~2"]), pair.tip);
    assert_eq!(git(&pair.origin, &["rev-parse", "main"]), pair.base);
    let files = ["ls-tree", "-r", "--full-tree", head.as_str()];
    assert_eq!(git(&pair.origin, &files), git(&work, &files));
    assert_eq!(git(&ticket, &["status", "--porcelain"]), "");
    let mode = std::fs::metadata(ticket.join("script.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0);
    assert_eq!(
        std::fs::read(ticket.join("windows.txt")).unwrap(),
        b"one\r\ntwo\r\n"
    );
    assert_eq!(
        std::fs::read_link(ticket.join("link")).unwrap(),
        Path::new("说明/中文 文件.txt")
    );
    assert_eq!(
        std::fs::read_to_string(ticket.join("link")).unwrap(),
        "内容\n"
    );

    // Asked again, after an answer was lost, it says the same.
    let again = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
        .await
        .unwrap();
    assert_eq!(again, kept);
    drop(bundle);
    assert_no_scratch_left();
}

#[tokio::test]
async fn nothing_is_sent_for_a_commit_the_peer_has() {
    let pair = Pair::new();
    let unknown = "1".repeat(40);
    for (commit, have) in [
        (&pair.base, vec![unknown.clone(), pair.base.clone()]),
        // Behind a commit it has, so it has this one too.
        (&pair.base, vec![pair.tip.clone()]),
    ] {
        let outbound = pack_for_peer(&pair.origin, commit, &have, MAX)
            .await
            .unwrap();
        assert!(matches!(outbound, Outbound::NotNeeded), "{outbound:?}");
    }
    let run = Uuid::new_v4();
    let name = import_for_run(&pair.peer, run, &pair.base, None)
        .await
        .unwrap();
    assert_eq!(git(&pair.peer, &["rev-parse", &name]), pair.base);
    // Repeated it is the same; a run's ref is never moved.
    import_for_run(&pair.peer, run, &pair.base, None)
        .await
        .unwrap();
    let other = commit_file(&pair.peer, "other", b"other\n");
    let error = import_for_run(&pair.peer, run, &other, None)
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::RefTaken(_)), "{error}");
    let error = import_for_run(&pair.peer, Uuid::new_v4(), &pair.tip, None)
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::MissingCommits(_)), "{error}");
}

#[tokio::test]
async fn a_run_with_no_new_commit_is_not_an_error() {
    let pair = Pair::new();
    let (_, work) = pair.start_run().await;
    write(&work, "uncommitted", b"not sent\n");
    let returned = pack_result(&work, &pair.tip, MAX).await.unwrap();
    assert!(matches!(returned, Returned::NoChanges), "{returned:?}");
}

#[tokio::test]
async fn a_branch_that_went_elsewhere_is_not_moved() {
    for checked_out in [true, false] {
        let pair = Pair::new();
        let (run, work) = pair.start_run().await;
        commit_file(&work, "result", b"result\n");
        let (head, bundle) = pair.result(&work).await;

        git(&pair.origin, &["switch", "--quiet", "ticket"]);
        let elsewhere = commit_file(&pair.origin, "local", b"local\n");
        if !checked_out {
            git(&pair.origin, &["switch", "--quiet", "main"]);
        }
        let error = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
            .await
            .unwrap_err();
        assert!(
            matches!(&error, BundleError::NotFastForward { tip, .. } if *tip == elsewhere),
            "{error}"
        );
        assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), elsewhere);
        assert_eq!(git(&pair.origin, &["status", "--porcelain"]), "");
        // The work is not lost: it can still be merged by hand.
        let kept = format!("refs/tendly/in/{run}");
        assert_eq!(git(&pair.origin, &["rev-parse", &kept]), head);
    }
}

#[tokio::test]
async fn a_branch_that_is_not_checked_out_is_fast_forwarded() {
    let pair = Pair::new();
    let (run, work) = pair.start_run().await;
    commit_file(&work, "result", b"result\n");
    let (head, bundle) = pair.result(&work).await;
    import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
        .await
        .unwrap();
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), head);
    assert_eq!(git(&pair.origin, &["rev-parse", "HEAD"]), pair.base);
    assert!(!pair.origin.join("result").exists());
}

#[tokio::test]
async fn local_files_are_never_written_over() {
    for (path, ignored) in [("ticket.txt", false), ("secret.env", true)] {
        let pair = Pair::new();
        let ticket = pair.ticket_worktree();
        let (run, work) = pair.start_run().await;
        write(&work, path, b"from the peer\n");
        git(&work, &["add", "--force", path]);
        git(&work, &["commit", "--quiet", "-m", "result"]);
        let (head, bundle) = pair.result(&work).await;

        if ignored {
            write(&pair.origin, ".git/info/exclude", b"secret.env\n");
        }
        write(&ticket, path, b"mine\n");
        let error = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
            .await
            .unwrap_err();
        assert!(
            matches!(error, BundleError::BranchBlocked { .. }),
            "{path}: {error}"
        );
        assert_eq!(std::fs::read(ticket.join(path)).unwrap(), b"mine\n");
        assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), pair.tip);
    }
}

#[tokio::test]
async fn no_hook_of_either_repository_runs() {
    let pair = Pair::new();
    pair.ticket_worktree();
    let marker = pair.path("hook-ran");
    let install = |repo: &Path| {
        for hook in ["reference-transaction", "post-merge", "post-checkout"] {
            let path = repo.join(".git/hooks").join(hook);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("#!/bin/sh\n: > '{}'\n", marker.display())).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    let run = Uuid::new_v4();
    let bundle = pair.outbound(&pair.tip).await;
    install(&pair.peer);
    import_for_run(&pair.peer, run, &pair.tip, Some(&bundle))
        .await
        .unwrap();
    assert!(!marker.exists());

    std::fs::remove_dir_all(pair.peer.join(".git/hooks")).unwrap();
    git(&pair.peer, &["switch", "--quiet", "--detach", &pair.tip]);
    commit_file(&pair.peer, "result", b"result\n");
    let (head, bundle) = pair.result(&pair.peer).await;
    install(&pair.origin);
    import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
        .await
        .unwrap();
    assert!(!marker.exists());
}

/// Sent either way, `commit` (which `repo` holds) is refused.
async fn refused_for_run(pair: &Pair, commit: &str) -> BundleError {
    let bundle = pair.outbound(commit).await;
    forget_scratches();
    let error = import_for_run(&pair.peer, Uuid::new_v4(), commit, Some(&bundle))
        .await
        .unwrap_err();
    assert_no_scratch_left();
    assert_eq!(tendly_refs(&pair.peer), "");
    assert!(!has_object(&pair.peer, commit));
    error
}

#[tokio::test]
async fn names_that_differ_only_in_case_are_refused() {
    let pair = Pair::new();
    let one = blob(&pair.origin, b"one\n");
    let two = blob(&pair.origin, b"two\n");
    let files = tree_commit(
        &pair.origin,
        &pair.tip,
        &[
            ("100644", "blob", &one, "Case.txt"),
            ("100644", "blob", &two, "case.txt"),
        ],
    );
    let error = refused_for_run(&pair, &files).await;
    assert!(
        matches!(&error, BundleError::CaseCollision(pairs)
            if *pairs == [("Case.txt".to_owned(), "case.txt".to_owned())]),
        "{error}"
    );
    assert!(error.to_string().contains("\"case.txt\""), "{error}");

    // Directories too, and on the way back.
    let inner = fed(
        &pair.origin,
        &["mktree"],
        format!("100644 blob {one}\tfile\n").as_bytes(),
    );
    let directories = tree_commit(
        &pair.origin,
        &pair.tip,
        &[
            ("040000", "tree", &inner, "Docs"),
            ("040000", "tree", &inner, "docs"),
        ],
    );
    let error = refused_for_run(&pair, &directories).await;
    assert!(
        matches!(&error, BundleError::CaseCollision(pairs)
            if *pairs == [("Docs".to_owned(), "docs".to_owned())]),
        "{error}"
    );

    let (run, work) = pair.start_run().await;
    let one = blob(&work, b"one\n");
    let head = tree_commit(
        &work,
        &pair.tip,
        &[
            ("100644", "blob", &one, "README"),
            ("100644", "blob", &one, "readme"),
        ],
    );
    git(&work, &["update-ref", "HEAD", &head]);
    let (head, bundle) = pair.result(&work).await;
    let error = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::CaseCollision(_)), "{error}");
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), pair.tip);
    assert_eq!(tendly_refs(&pair.origin), "");
}

#[tokio::test]
async fn names_that_differ_only_in_unicode_normalization_are_refused() {
    let pair = Pair::new();
    let one = blob(&pair.origin, b"one\n");
    for (first, second) in [
        ("caf\u{e9}.txt", "cafe\u{301}.txt"),
        // A compatibility ideograph is canonically the unified one.
        ("\u{8c48}.txt", "\u{f900}.txt"),
    ] {
        let head = tree_commit(
            &pair.origin,
            &pair.tip,
            &[
                ("100644", "blob", &one, first),
                ("100644", "blob", &one, second),
            ],
        );
        let error = refused_for_run(&pair, &head).await;
        assert!(matches!(error, BundleError::CaseCollision(_)), "{error}");
        assert!(error.to_string().contains("two Unicode normalizations"));
    }
    assert!(collisions(["中.txt", "文.txt", "a/b", "a/c", "ab"].into_iter()).is_empty());
}

#[tokio::test]
async fn submodules_are_refused() {
    let pair = Pair::new();
    let head = tree_commit(
        &pair.origin,
        &pair.tip,
        &[("160000", "commit", &pair.base, "vendored")],
    );
    let error = refused_for_run(&pair, &head).await;
    assert!(
        matches!(&error, BundleError::Submodules(paths) if *paths == ["vendored"]),
        "{error}"
    );
}

#[tokio::test]
async fn lfs_pointers_are_refused_but_files_that_mention_them_are_not() {
    let pair = Pair::new();
    let version = "version https://git-lfs.github.com/spec/v1\n";
    git(&pair.origin, &["switch", "--quiet", "ticket"]);
    write(
        &pair.origin,
        "docs/lfs.md",
        format!("A pointer begins:\n\n{version}").as_bytes(),
    );
    let mentions = commit_file(
        &pair.origin,
        "docs/start.txt",
        format!("{version}is the first line.\n").as_bytes(),
    );
    let bundle = pair.outbound(&mentions).await;
    import_for_run(&pair.peer, Uuid::new_v4(), &mentions, Some(&bundle))
        .await
        .unwrap();

    let pointer = format!("{version}oid sha256:{}\nsize 12345\n", "a".repeat(64));
    let head = commit_file(&pair.origin, "资源/big.bin", pointer.as_bytes());
    let bundle = pair.outbound(&head).await;
    let run = Uuid::new_v4();
    let error = import_for_run(&pair.peer, run, &head, Some(&bundle))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, BundleError::LfsPointers(paths) if *paths == ["资源/big.bin"]),
        "{error}"
    );
    assert!(!tendly_refs(&pair.peer).contains(&run.to_string()));
    // Nor is one taken that needed no bundle.
    let error = import_for_run(&pair.origin, run, &head, None)
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::LfsPointers(_)), "{error}");
}

#[tokio::test]
async fn a_bundle_over_the_limit_is_refused_with_its_size() {
    let pair = Pair::new();
    forget_scratches();
    let have = [pair.base.clone()];
    let error = pack_for_peer(&pair.origin, &pair.tip, &have, 100)
        .await
        .unwrap_err();
    let BundleError::TooLarge {
        size,
        limit: 100,
        whole: true,
    } = error
    else {
        panic!("{error}");
    };
    assert!(size > 100);
    assert!(error.to_string().contains(&format!("({size} bytes)")));
    assert_no_scratch_left();

    let bundle = pair.outbound(&pair.tip).await;
    forget_scratches();
    let file = tokio::fs::File::open(bundle.path()).await.unwrap();
    let error = BundleFile::receive(file, bundle.size() - 1)
        .await
        .unwrap_err();
    assert!(
        matches!(error, BundleError::TooLarge { whole: false, .. }),
        "{error}"
    );
    assert_no_scratch_left();
    let file = tokio::fs::File::open(bundle.path()).await.unwrap();
    BundleFile::receive(file, bundle.size()).await.unwrap();

    let (_, work) = pair.start_run().await;
    commit_file(&work, "result", b"result\n");
    let error = pack_result(&work, &pair.tip, 100).await.unwrap_err();
    assert!(matches!(error, BundleError::TooLarge { .. }), "{error}");
}

#[tokio::test]
async fn a_damaged_or_cut_off_bundle_leaves_nothing_behind() {
    let pair = Pair::new();
    let bundle = pair.outbound(&pair.tip).await;
    let whole = std::fs::read(bundle.path()).unwrap();
    let pack = whole.windows(4).position(|w| w == b"PACK").unwrap();
    let mut flipped = whole.clone();
    let middle = pack + (flipped.len() - pack) / 2;
    flipped[middle] ^= 0xff;
    for damaged in [
        &whole[..0],
        &whole[..20],
        &whole[..pack],
        &whole[..pack + 16],
        &whole[..whole.len() - 1],
        &flipped[..],
        b"not a bundle\n\n".as_slice(),
    ] {
        forget_scratches();
        let bundle = received(damaged).await;
        let error = import_for_run(&pair.peer, Uuid::new_v4(), &pair.tip, Some(&bundle))
            .await
            .unwrap_err();
        assert!(
            matches!(error, BundleError::Corrupt(_)),
            "{} bytes: {error}",
            damaged.len()
        );
        assert_eq!(tendly_refs(&pair.peer), "");
        assert!(!has_object(&pair.peer, &pair.tip));
        // The bundle's own directory and the one it was unpacked in.
        drop(bundle);
        assert_no_scratch_left();
    }
}

#[tokio::test]
async fn a_commit_other_than_the_declared_one_is_refused() {
    let pair = Pair::new();
    let bundle = pair.outbound(&pair.tip).await;
    let run = Uuid::new_v4();
    let error = import_for_run(&pair.peer, run, &pair.base, Some(&bundle))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, BundleError::CommitMismatch { found, .. } if *found == pair.tip),
        "{error}"
    );
    for declared in ["HEAD", "--all", "abc123", &pair.tip.to_uppercase()] {
        let error = import_for_run(&pair.peer, run, declared, Some(&bundle))
            .await
            .unwrap_err();
        assert!(matches!(error, BundleError::Invalid(_)), "{error}");
    }
    assert_eq!(tendly_refs(&pair.peer), "");
}

#[tokio::test]
async fn hostile_names_in_a_bundle_or_from_a_caller_are_refused() {
    let pair = Pair::new();
    let bundle = pair.outbound(&pair.tip).await;
    let whole = std::fs::read(bundle.path()).unwrap();
    let pack = &whole[whole.windows(4).position(|w| w == b"PACK").unwrap()..];
    let tip = &pair.tip;
    let good = format!("{tip} {BUNDLE_REF}");
    let v2 = "# v2 git bundle";
    for header in [
        format!("{v2}\n{tip} refs/heads/main"),
        format!("{v2}\n{tip} --upload-pack=touch owned"),
        format!("{v2}\n{tip} refs/tendly/../../heads/main"),
        format!("{v2}\n{tip} +refs/heads/main:refs/heads/main"),
        format!("{v2}\n{tip} HEAD"),
        format!("{v2}\n{good}\n{tip} refs/heads/main"),
        format!("{v2}\n-HEAD\n{good}"),
        format!("{v2}\n--all {BUNDLE_REF}"),
        format!("# v3 git bundle\n@filter=blob:none\n{good}"),
        v2.to_owned(),
    ] {
        let mut content = format!("{header}\n\n").into_bytes();
        content.extend_from_slice(pack);
        let bundle = received(&content).await;
        let error = import_for_run(&pair.peer, Uuid::new_v4(), tip, Some(&bundle))
            .await
            .unwrap_err();
        assert!(
            matches!(error, BundleError::Invalid(_)),
            "{header:?}: {error}"
        );
    }
    assert_eq!(tendly_refs(&pair.peer), "");

    for branch in ["--force", "@{-1}", "a b", "x:refs/heads/main", "missing"] {
        let error = import_result(&pair.origin, Uuid::new_v4(), tip, tip, &bundle, branch)
            .await
            .unwrap_err();
        assert!(
            matches!(error, BundleError::Invalid(_)),
            "{branch:?}: {error}"
        );
    }
}

#[tokio::test]
async fn objects_git_would_refuse_are_refused() {
    let pair = Pair::new();
    let one = blob(&pair.origin, b"one\n");
    let head = tree_commit(&pair.origin, &pair.tip, &[("100644", "blob", &one, ".git")]);
    let error = refused_for_run(&pair, &head).await;
    assert!(matches!(error, BundleError::Integrity(_)), "{error}");
}

#[tokio::test]
async fn a_result_must_build_on_the_commit_it_started_from() {
    let pair = Pair::new();
    let (run, work) = pair.start_run().await;
    let tree = git(&work, &["rev-parse", "HEAD^{tree}"]);
    let unrelated = git(&work, &["commit-tree", &tree, "-m", "unrelated"]);
    git(&work, &["reset", "--quiet", "--hard", &unrelated]);
    let error = pack_result(&work, &pair.tip, MAX).await.unwrap_err();
    assert!(
        matches!(error, BundleError::NotDescendant { .. }),
        "{error}"
    );

    // Said to start from a commit it does not contain.
    git(&work, &["reset", "--quiet", "--hard", &pair.tip]);
    commit_file(&work, "result", b"result\n");
    let (head, bundle) = pair.result(&work).await;
    let beside = commit_file(&pair.origin, "beside", b"beside\n");
    let error = import_result(&pair.origin, run, &beside, &head, &bundle, "ticket")
        .await
        .unwrap_err();
    assert!(
        matches!(error, BundleError::NotDescendant { .. }),
        "{error}"
    );
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), pair.tip);
    assert_eq!(tendly_refs(&pair.origin), "");
}

#[tokio::test]
async fn a_bundle_needs_its_prerequisites() {
    let pair = Pair::new();
    let bundle = pair.outbound(&pair.tip).await;
    let empty = pair.path("empty");
    std::fs::create_dir(&empty).unwrap();
    git(&empty, &["init", "--quiet"]);
    let error = import_for_run(&empty, Uuid::new_v4(), &pair.tip, Some(&bundle))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, BundleError::MissingCommits(commits) if *commits == [pair.base.clone()]),
        "{error}"
    );
}

#[tokio::test]
async fn repositories_are_matched_by_the_commits_they_share() {
    let pair = Pair::new();
    let matched = async |here: &Path, there: &Path| {
        let reported = reported_commits(there).await.unwrap();
        !common_commits(here, &reported).await.unwrap().is_empty()
    };
    assert!(matched(&pair.origin, &pair.peer).await);
    assert!(matched(&pair.peer, &pair.origin).await);
    // Far ahead of what the other has, on a branch it never saw.
    git(&pair.peer, &["switch", "--quiet", "-c", "ahead"]);
    for step in 0..20 {
        commit_file(&pair.peer, "step", format!("{step}\n").as_bytes());
    }
    git(&pair.peer, &["branch", "--quiet", "-D", "main"]);
    git(
        &pair.peer,
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );
    assert!(matched(&pair.origin, &pair.peer).await);

    // The same directory name and files, another history.
    let stranger = pair.path("elsewhere/origin");
    std::fs::create_dir_all(&stranger).unwrap();
    git(&stranger, &["init", "--quiet"]);
    let none = reported_commits(&stranger).await.unwrap();
    assert!(none.is_empty(), "{none:?}");
    configure(&stranger);
    commit_file(&stranger, "readme", b"not shared\n");
    assert!(!matched(&pair.origin, &stranger).await);

    let error = common_commits(&pair.origin, &["--all".to_owned()])
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::Invalid(_)), "{error}");
}

#[tokio::test]
async fn a_run_hands_in_one_result_after_another() {
    let pair = Pair::new();
    let ticket = pair.ticket_worktree();
    let (run, work) = pair.start_run().await;
    let kept = format!("refs/tendly/in/{run}");
    let mut heads = Vec::new();
    for round in ["first", "second", "third"] {
        commit_file(&work, round, b"done\n");
        let (head, bundle) = pair.result(&work).await;
        let name = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
            .await
            .unwrap();
        assert_eq!(name, kept);
        assert_eq!(git(&pair.origin, &["rev-parse", &kept]), head);
        assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), head);
        assert!(ticket.join(round).exists());
        heads.push((head, bundle));
    }

    // One before the last, which arrives late, moves nothing back.
    let (last, _) = heads.last().unwrap();
    let (early, bundle) = &heads[0];
    let error = import_result(&pair.origin, run, &pair.tip, early, bundle, "ticket")
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::RefTaken(_)), "{error}");

    // Nor does one that left the last result out.
    git(&work, &["reset", "--quiet", "--hard", &pair.tip]);
    commit_file(&work, "rewritten", b"other\n");
    let (other, bundle) = pair.result(&work).await;
    let error = import_result(&pair.origin, run, &pair.tip, &other, &bundle, "ticket")
        .await
        .unwrap_err();
    assert!(matches!(error, BundleError::RefTaken(_)), "{error}");
    assert!(!has_object(&pair.origin, &other), "nothing of it is let in");
    assert_eq!(git(&pair.origin, &["rev-parse", &kept]), *last);
    assert_eq!(git(&pair.origin, &["rev-parse", "ticket"]), *last);
}

#[tokio::test]
async fn a_worktree_that_moved_on_meanwhile_is_left_alone() {
    for elsewhere in [true, false] {
        let pair = Pair::new();
        let ticket = pair.ticket_worktree();
        let (run, work) = pair.start_run().await;
        commit_file(&work, "result", b"result\n");
        let (head, bundle) = pair.result(&work).await;
        // As someone would, just between the look and the merge. The branch
        // they go to could be fast-forwarded as well.
        let place = ticket.clone();
        let base = pair.base.clone();
        let step = move || {
            if elsewhere {
                git(&place, &["switch", "--quiet", "-c", "mine", &base]);
            } else {
                git(&place, &["reset", "--quiet", "--hard", &base]);
            }
        };
        let listed = git(&ticket, &["rev-parse", "--show-toplevel"]);
        crate::worktree_cleanup::STEPS
            .lock()
            .unwrap()
            .insert((listed, "fast-forwarding"), Box::new(step));
        let error = import_result(&pair.origin, run, &pair.tip, &head, &bundle, "ticket")
            .await
            .unwrap_err();
        let expected = if elsewhere {
            "is on mine now"
        } else {
            "moved from"
        };
        assert!(
            matches!(&error, BundleError::BranchBlocked { reason, .. } if reason.contains(expected)),
            "{error}"
        );
        assert_eq!(git(&ticket, &["rev-parse", "HEAD"]), pair.base);
        assert!(!ticket.join("result").exists());
        let kept = format!("refs/tendly/in/{run}");
        assert_eq!(git(&pair.origin, &["rev-parse", &kept]), head);
    }
}

#[tokio::test]
async fn a_small_bundle_that_unpacks_to_too_much_is_refused_before_git_sees_it() {
    let pair = Pair::new();
    let small = |unpacked, object, objects| Limits {
        unpacked,
        object,
        objects,
    };
    // Zeros by the megabyte: next to nothing packed.
    let head = {
        git(&pair.origin, &["switch", "--quiet", "ticket"]);
        for (name, byte) in [("one", 0u8), ("two", 1), ("three", 2)] {
            write(&pair.origin, name, &vec![byte; 1024 * 1024]);
        }
        commit(&pair.origin, "zeros")
    };
    let bundle = pair.outbound(&head).await;
    assert!(bundle.size() < 64 * 1024, "{} bytes", bundle.size());
    let repo = Repo::of(&pair.peer).await.unwrap();
    for (limits, why) in [
        (small(2 << 20, 4 << 20, 100), "come to more than"),
        (small(8 << 20, 1 << 19, 100), "one object is"),
        (small(8 << 20, 4 << 20, 3), "objects; the limit is 3"),
    ] {
        forget_scratches();
        let refused = unpack(&repo, &bundle, &head, limits).await;
        let error = refused.err().expect("refused");
        assert!(
            matches!(&error, BundleError::TooLargeUnpacked(text) if text.contains(why)),
            "{error}"
        );
        let made = SCRATCHES.with(|all| all.borrow().len());
        assert_eq!(made, 0, "not even unpacked aside");
    }
    let fits = small(8 << 20, 4 << 20, 100);
    drop(unpack(&repo, &bundle, &head, fits).await.unwrap());

    // One object, named over and over.
    let one = blob(&pair.origin, &vec![7; 1024 * 1024]);
    let names: Vec<String> = (0..12).map(|n| format!("copy-{n}")).collect();
    let entries: Vec<_> = names
        .iter()
        .map(|name| ("100644", "blob", one.as_str(), name.as_str()))
        .collect();
    let copies = tree_commit(&pair.origin, &pair.tip, &entries);
    let bundle = pair.outbound(&copies).await;
    let error = unpack(&repo, &bundle, &copies, fits)
        .await
        .err()
        .expect("refused");
    assert!(
        matches!(&error, BundleError::TooLargeUnpacked(text) if text.contains("than before")),
        "{error}"
    );
    assert!(!has_object(&pair.peer, &copies));
}

#[tokio::test]
async fn deltas_are_weighed_by_what_they_make() {
    let pair = Pair::new();
    git(&pair.origin, &["switch", "--quiet", "ticket"]);
    // Nothing that packs well on its own, so that the next one is a delta.
    let mut noise = Vec::new();
    let mut seed = 1u64;
    while noise.len() < 1024 * 1024 {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        noise.extend_from_slice(&(seed >> 16).to_le_bytes()[..4]);
    }
    let mut head = String::new();
    for round in 0..4u8 {
        noise[round as usize] ^= 0xff;
        head = commit_file(&pair.origin, "noise", &noise);
    }
    git(&pair.origin, &["repack", "-adq"]);
    let bundle = pair.outbound(&head).await;
    assert!(bundle.size() < 2 * 1024 * 1024, "{} bytes", bundle.size());
    let header = read_header(bundle.path()).await.unwrap();
    let total = weigh(bundle.path(), &header, LIMITS).unwrap();
    assert!((4 << 20..5 << 20).contains(&total), "{total}");
}

#[test]
fn only_what_a_killed_process_left_is_swept() {
    let parent = Scratch::new().unwrap();
    let id = Uuid::new_v4;
    let in_use = Scratch::within(&parent.0).unwrap();
    // As if its process had been killed: still there, locked by no one.
    let left = parent.0.join(format!("{SCRATCH_PREFIX}{}", id()));
    let make = |path: &Path, mark: Option<&str>| {
        std::fs::create_dir(path).unwrap();
        std::fs::write(path.join("in.bundle"), b"part").unwrap();
        if let Some(mark) = mark {
            std::fs::write(path.join(SCRATCH_OWNER), mark).unwrap();
        }
    };
    make(&left, Some(SCRATCH_MARK));
    let unmarked = parent.0.join(format!("{SCRATCH_PREFIX}{}", id()));
    make(&unmarked, None);
    let others_mark = parent.0.join(format!("{SCRATCH_PREFIX}{}", id()));
    make(&others_mark, Some("something else\n"));
    let other_name = parent.0.join(format!("{SCRATCH_PREFIX}notes"));
    make(&other_name, Some(SCRATCH_MARK));
    let elsewhere = parent.0.join("elsewhere");
    make(&elsewhere, Some(SCRATCH_MARK));
    let link = parent.0.join(format!("{SCRATCH_PREFIX}{}", id()));
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();

    assert_eq!(sweep_scratches_in(&parent.0).unwrap(), 1);
    assert!(!left.exists());
    for kept in [&in_use.0, &unmarked, &others_mark, &other_name, &elsewhere] {
        assert!(kept.exists(), "{}", kept.display());
    }
    assert!(link.symlink_metadata().is_ok());
}

#[tokio::test]
async fn a_history_that_shares_nothing_is_refused_before_it_is_let_in() {
    let pair = Pair::new();
    let stranger = pair.path("stranger");
    std::fs::create_dir(&stranger).unwrap();
    git(&stranger, &["init", "--quiet", "--initial-branch=main"]);
    configure(&stranger);
    commit_file(&stranger, "other", b"another repository\n");
    let foreign = commit_file(&stranger, "more", b"of it\n");
    let packed = pack_for_peer(&stranger, &foreign, &[], MAX).await.unwrap();
    let Outbound::Bundle(whole) = packed else {
        panic!("expected a bundle");
    };
    let whole = std::fs::read(whole.path()).unwrap();
    // The same, claiming to need a commit that is here.
    let at = whole.iter().position(|b| *b == b'\n').unwrap() + 1;
    let mut claiming = whole.clone();
    claiming.splice(at..at, format!("-{} readme\n", pair.base).into_bytes());
    for bytes in [&whole, &claiming] {
        let error = import_for_run(
            &pair.peer,
            Uuid::new_v4(),
            &foreign,
            Some(&received(bytes).await),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, BundleError::Unrelated), "{error}");
        assert_eq!(tendly_refs(&pair.peer), "");
        assert!(!has_object(&pair.peer, &foreign));
    }

    // Sent whole, the history of this repository is as good as packed against it.
    let packed = pack_for_peer(&pair.origin, &pair.tip, &[], MAX).await;
    let Outbound::Bundle(bundle) = packed.unwrap() else {
        panic!("expected a bundle");
    };
    import_for_run(&pair.peer, Uuid::new_v4(), &pair.tip, Some(&bundle))
        .await
        .unwrap();
}
