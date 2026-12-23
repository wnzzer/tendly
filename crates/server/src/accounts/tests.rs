mod allowance;
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use tendly_persistence::Store;
use tendly_runtime::RuntimeManager;
use tower::ServiceExt;

struct Fixture {
    state: AppState,
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = env::temp_dir().join(format!("tendly-account-test-{}", Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let root = dunce::canonicalize(root).unwrap();
        let state = AppState {
            store: Arc::new(Store::open(":memory:").unwrap()),
            runtime: RuntimeManager::new(),
            state_dir: root.clone(),
            roots: crate::host_roots::HostRoots::fixed(vec![root.clone()], vec![root.clone()]),
            host_grants: crate::host_grants::HostGrants::default(),
            html_previews: crate::html_preview::HtmlPreviews::default(),
            native_sources: vec![],
            native_bridge: root.join("unused-history.mjs"),
            chat_fixture: None,
            chats: crate::conversations::ChatManager::default(),
            watches: crate::file_watch::FileWatches::default(),
            accounts: AccountManager::default(),
            reserve_notices: Default::default(),
            endpoint_health: Default::default(),
            model_catalog: crate::model_catalog::catalog_cache(),
            brain_notices: Default::default(),
            slots: Default::default(),
            security: crate::security::Security::for_test("127.0.0.1:8787".parse().unwrap(), None),
            tailnet: crate::tailscale::Tailnet::disabled(),
            peers: crate::peers::Peers::default(),
            claude_manual_mode: true,
            operations: Arc::new(tokio::sync::Mutex::new(())),
            agents: crate::agent::AgentRegistry::default(),
            activity: crate::activity::Activity::default(),
            setups: crate::worktree_setup::Setups::default(),
            metrics: None,
            unreported_escalation: Arc::new(false.into()),
        };
        Self { state, root }
    }
    async fn create(&self, provider: ProviderKind) -> AccountView {
        create(
            State(self.state.clone()),
            Json(CreateAccount {
                name: "Fixture account".into(),
                provider,
            }),
        )
        .await
        .unwrap()
        .0
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn accounts_create_only_protected_metadata_and_link_a_reusable_profile() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    assert_eq!(account.status, "unknown");
    assert!(account.email.is_none());
    assert!(account.limits.is_none());
    let path = PathBuf::from(&account.storage_path);
    assert!(
        !path.join("auth.json").exists(),
        "Creating an account must not log in or copy credentials"
    );
    let metadata = fs::read_to_string(path.join("account.json")).unwrap();
    assert!(!metadata.contains("token"));
    let profile = f
        .state
        .store
        .get_endpoint_profile(account.profile_id)
        .unwrap()
        .unwrap();
    let reference = profile.native_config.unwrap();
    assert_eq!(reference.source_id, format!("account:{}", account.id));
    assert_eq!(
        reference.config_env.as_deref(),
        Some(account.storage_path.as_str())
    );
    assert_eq!(pin(&f.state, &reference.source_id).unwrap().1, reference);
    assert_eq!(list(State(f.state.clone())).await.unwrap().0.len(), 1);
    // No token read is needed to use/validate this reference, even if the
    // native client's credential format is opaque to Tendly.
    write_new(
        &path.join("auth.json"),
        b"opaque fixture credentials - intentionally not JSON",
    )
    .unwrap();
    assert_eq!(
        read(State(f.state.clone()), RoutePath(account.id))
            .await
            .unwrap()
            .0
            .status,
        "unknown"
    );
    assert_eq!(
        validate_reference(&f.state, &ProviderKind::Codex, &reference).unwrap(),
        path
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(path.join("account.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(path.join("config.toml"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[tokio::test]
async fn import_native_links_existing_home_without_copying_credentials() {
    let mut f = Fixture::new();
    let native = f.root.join("native-codex");
    fs::create_dir(&native).unwrap();
    f.state
        .native_sources
        .push(crate::native_history::NativeSource {
            id: "fixture-codex".into(),
            provider: ProviderKind::Codex,
            label: "Fixture Codex".into(),
            config_dir: native.clone(),
            config_env: None,
        });
    let account = import_native(
        State(f.state.clone()),
        Json(ImportNativeAccount {
            source_id: "fixture-codex".into(),
            name: Some("Imported fixture".into()),
            confirmed_shared_config: true,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(account.native_source_id.as_deref(), Some("fixture-codex"));
    // A linked account's sign-in lives in a directory the host owns, so
    // anything else editing it changes this account too. Saying so is the
    // difference between "my account stopped working for no reason" and
    // "the thing I share it with switched it".
    assert!(account.shared_configuration);
    assert_eq!(account.storage_path, native.to_string_lossy());
    assert!(
        !f.root
            .join("accounts")
            .join(account.id.to_string())
            .join("auth.json")
            .exists()
    );
    let profile = f
        .state
        .store
        .get_endpoint_profile(account.profile_id)
        .unwrap()
        .unwrap();
    assert_eq!(profile.native_config.unwrap().source_id, "fixture-codex");
    assert!(owns_profile(&f.state, account.profile_id));
    let duplicate = import_native(
        State(f.state.clone()),
        Json(ImportNativeAccount {
            source_id: "fixture-codex".into(),
            name: Some("Should not duplicate".into()),
            confirmed_shared_config: true,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(duplicate.id, account.id);
    assert_eq!(f.state.store.list_endpoint_profiles().unwrap().len(), 1);
    assert_eq!(
        import_native(
            State(f.state.clone()),
            Json(ImportNativeAccount {
                source_id: "fixture-codex".into(),
                name: None,
                confirmed_shared_config: false
            })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
}
#[tokio::test]
async fn claude_has_native_guidance_without_managed_subscription_oauth_or_quota() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    assert!(
        !account.capabilities.login
            && !account.capabilities.quota
            && !account.capabilities.reset_quota
            && !account.capabilities.refresh_token
    );
    let guidance = account.guidance.clone().unwrap();
    assert!(guidance.contains("claude auth login"));
    // An account Tendly created owns its directory, so nothing else on
    // the host edits its sign-in.
    assert!(!account.shared_configuration);
    // And its sign-in has to land in that directory. Without the override
    // the command writes into the host configuration instead, leaving this
    // account empty while it still appears in the list.
    assert!(
        guidance.contains(&format!("CLAUDE_CONFIG_DIR='{}'", account.storage_path)),
        "an owned account signs in into its own directory: {guidance}"
    );
    assert_eq!(
        login(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Login {
                mode: "device".into()
            })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        refresh(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Refresh {
                refresh_token: true
            })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
    assert!(!f.state.accounts.pending(account.id));
}
#[tokio::test]
async fn usage_is_an_explicit_claude_only_check_that_never_reports_quota_capability() {
    let f = Fixture::new();
    let claude = f.create(ProviderKind::ClaudeCode).await;
    // Usage exists as an on-demand check; it is not managed quota, so it
    // must not imply a reset credit or a quota interface.
    assert!(claude.capabilities.usage);
    assert!(!claude.capabilities.quota && !claude.capabilities.reset_quota);
    // Nothing is reported until the user asks, so a fresh account shows no
    // usage snapshot at all rather than an assumed zero.
    assert!(claude.usage.is_none() && claude.limits.is_none());
    let codex = f.create(ProviderKind::Codex).await;
    assert!(!codex.capabilities.usage);
    assert_eq!(
        usage(State(f.state.clone()), RoutePath(codex.id))
            .await
            .unwrap_err()
            .status,
        StatusCode::BAD_REQUEST
    );
    assert!(!f.state.accounts.pending(claude.id));
}
#[tokio::test]
async fn a_failed_usage_query_keeps_previous_figures_without_calling_them_current() {
    let f = Fixture::new();
    let base = f.create(ProviderKind::ClaudeCode).await;
    let window = |percent: f64| LimitWindow {
        used_percent: percent,
        window_minutes: Some(300.0),
        window_kind: Some(WindowKind::FiveHour),
        mapping_basis: Some(WindowMappingBasis::OAuthUsage),
        resets_at: None,
    };
    let succeeded = AccountView {
        checked_at: Some("2026-09-15T02:00:00Z".into()),
        limits: Some(Limits {
            primary: Some(window(36.0)),
            ..Default::default()
        }),
        usage: Some(UsageView {
            availability: "available".into(),
            source: Some("claude_oauth_usage".into()),
            ..empty_usage()
        }),
        ..base.clone()
    };
    let failed = || AccountView {
        checked_at: Some("2026-09-15T02:05:00Z".into()),
        limits: None,
        usage: Some(UsageView {
            availability: "rate_limited".into(),
            retry_after_seconds: Some(30),
            ..empty_usage()
        }),
        ..base.clone()
    };

    let mut current = failed();
    retain_previous_usage(&mut current, Some(succeeded.clone()));
    let usage = current.usage.as_ref().unwrap();
    // The figures survive, but they are stamped as the earlier reading and
    // the attempt still reports why it failed.
    assert_eq!(current.limits.unwrap().primary.unwrap().used_percent, 36.0);
    assert_eq!(usage.availability, "rate_limited");
    assert_eq!(usage.retry_after_seconds, Some(30));
    assert_eq!(
        usage.retained_checked_at.as_deref(),
        Some("2026-09-15T02:00:00Z")
    );
    // Provenance follows the figures, never the failed attempt.
    assert_eq!(usage.source.as_deref(), Some("claude_oauth_usage"));

    // With nothing worth keeping, the failure stands on its own rather than
    // inventing a retained reading.
    let mut current = failed();
    retain_previous_usage(&mut current, Some(base.clone()));
    assert!(current.limits.is_none());
    assert!(current.usage.unwrap().retained_checked_at.is_none());

    // A successful query always wins over the previous figures.
    let mut current = AccountView {
        limits: Some(Limits {
            primary: Some(window(12.0)),
            ..Default::default()
        }),
        usage: Some(UsageView {
            availability: "available".into(),
            ..empty_usage()
        }),
        ..base.clone()
    };
    retain_previous_usage(&mut current, Some(succeeded));
    assert_eq!(current.limits.unwrap().primary.unwrap().used_percent, 12.0);
    assert!(current.usage.unwrap().retained_checked_at.is_none());
}
#[tokio::test]
async fn a_paid_for_usage_reading_survives_refreshes_and_restarts() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    let cached = CachedUsage {
        limits: Limits {
            primary: Some(LimitWindow {
                used_percent: 30.0,
                window_minutes: Some(300.0),
                window_kind: Some(WindowKind::FiveHour),
                mapping_basis: Some(WindowMappingBasis::OAuthUsage),
                resets_at: None,
            }),
            ..Default::default()
        },
        checked_at: "2026-09-15T03:58:00Z".into(),
        verified: true,
        source: Some("claude_oauth_usage".into()),
    };
    write_usage_cache(&f.state, account.id, &cached);

    // A fresh view — the state a restart or a plain status refresh leaves
    // behind — still shows the figures instead of an empty panel.
    let restored = view(&f.state, account.id).unwrap();
    let limits = restored.limits.as_ref().unwrap();
    assert_eq!(limits.primary.as_ref().unwrap().used_percent, 30.0);
    let usage = restored.usage.as_ref().unwrap();
    // They are labelled with when they were read, never presented as live.
    assert_eq!(
        usage.retained_checked_at.as_deref(),
        Some("2026-09-15T03:58:00Z")
    );
    assert_eq!(usage.source.as_deref(), Some("claude_oauth_usage"));
    assert_eq!(usage.availability, "cached");

    // The cache lives in Tendly's own directory, never the native client's.
    let path = usage_cache_path(&f.state, account.id).unwrap();
    assert!(path.starts_with(&f.root) && path.ends_with("usage.json"));

    // A corrupt or oversized cache is ignored rather than failing the page.
    fs::write(&path, b"{not json").unwrap();
    assert!(read_usage_cache(&f.state, account.id).is_none());
    assert!(view(&f.state, account.id).is_ok());
}
#[tokio::test]
async fn an_account_proxy_applies_to_its_own_operations_and_never_carries_credentials() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    let patch = |value: Option<&str>| {
        let body = ProxyPatch {
            proxy_url: value.map(str::to_owned),
        };
        set_proxy(State(f.state.clone()), RoutePath(account.id), Json(body))
    };

    assert_eq!(
        patch(Some("http://127.0.0.1:7890"))
            .await
            .unwrap()
            .0
            .proxy_url
            .as_deref(),
        Some("http://127.0.0.1:7890")
    );
    // It is durable, so a sign-in after a restart still uses it.
    assert_eq!(
        record(&f.state, account.id).unwrap().proxy_url.as_deref(),
        Some("http://127.0.0.1:7890")
    );
    assert_eq!(
        view(&f.state, account.id).unwrap().proxy_url.as_deref(),
        Some("http://127.0.0.1:7890")
    );
    assert_eq!(
        patch(Some("https://proxy.internal:8443"))
            .await
            .unwrap()
            .0
            .proxy_url
            .as_deref(),
        Some("https://proxy.internal:8443")
    );

    // Credentials in the URL are refused: the account page displays it.
    for rejected in [
        "http://user:secret@127.0.0.1:7890",
        "http://user@127.0.0.1:7890",
        "ftp://127.0.0.1:21",
        // SOCKS is refused because the native Claude client cannot use it;
        // offering it would be an option that silently does nothing.
        "socks5h://10.0.0.1:1080",
        "not a url",
        "http://",
    ] {
        assert_eq!(
            patch(Some(rejected)).await.unwrap_err().status,
            StatusCode::BAD_REQUEST,
            "{rejected} must be refused"
        );
    }
    // A refused value leaves the previous one in place.
    assert_eq!(
        record(&f.state, account.id).unwrap().proxy_url.as_deref(),
        Some("https://proxy.internal:8443")
    );

    // Clearing returns the account to a direct connection.
    for cleared in [None, Some("   ")] {
        assert_eq!(patch(cleared).await.unwrap().0.proxy_url, None);
    }

    // Both cases are exported: Node's --use-env-proxy reads the lowercase
    // names while the native CLIs read the uppercase ones.
    let exported = proxy_environment("http://127.0.0.1:7890");
    let keys: Vec<_> = exported.iter().map(|(key, _)| *key).collect();
    assert!(keys.contains(&"https_proxy") && keys.contains(&"HTTPS_PROXY"));
    assert!(
        exported
            .iter()
            .all(|(_, value)| value == "http://127.0.0.1:7890")
    );
}
#[tokio::test]
async fn accounts_can_be_renamed_and_removed_without_touching_a_linked_native_home() {
    let mut f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    let storage = PathBuf::from(&account.storage_path);

    // The name is shared with the endpoint profile, so the two cannot drift.
    let renamed = rename(
        State(f.state.clone()),
        RoutePath(account.id),
        Json(RenameAccount {
            name: "  Work Claude  ".into(),
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(renamed.name, "Work Claude");
    assert_eq!(record(&f.state, account.id).unwrap().name, "Work Claude");
    assert_eq!(
        f.state
            .store
            .get_endpoint_profile(account.profile_id)
            .unwrap()
            .unwrap()
            .name,
        "Work Claude"
    );
    for bad in ["", "   ", "bad\nname"] {
        assert_eq!(
            rename(
                State(f.state.clone()),
                RoutePath(account.id),
                Json(RenameAccount { name: bad.into() })
            )
            .await
            .unwrap_err()
            .status,
            StatusCode::BAD_REQUEST
        );
    }

    // Removal is deliberate, never implicit.
    assert_eq!(
        remove(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Confirm { confirmed: false })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
    assert!(storage.exists());
    remove(
        State(f.state.clone()),
        RoutePath(account.id),
        Json(Confirm { confirmed: true }),
    )
    .await
    .unwrap();
    assert!(!storage.exists());
    assert!(
        f.state
            .store
            .get_endpoint_profile(account.profile_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        record(&f.state, account.id).unwrap_err().status,
        StatusCode::NOT_FOUND
    );

    // A linked account owns only its metadata: the referenced native home
    // and everything the user keeps there must survive removal untouched.
    let config = f.root.join("native-codex-home");
    fs::create_dir(&config).unwrap();
    fs::write(config.join("auth.json"), "user credential").unwrap();
    f.state
        .native_sources
        .push(crate::native_history::NativeSource {
            id: "fixture-codex".into(),
            provider: ProviderKind::Codex,
            label: "Fixture Codex".into(),
            config_dir: config.clone(),
            config_env: None,
        });
    let linked = import_native(
        State(f.state.clone()),
        Json(ImportNativeAccount {
            source_id: "fixture-codex".into(),
            name: None,
            confirmed_shared_config: true,
        }),
    )
    .await
    .unwrap()
    .0;
    remove(
        State(f.state.clone()),
        RoutePath(linked.id),
        Json(Confirm { confirmed: true }),
    )
    .await
    .unwrap();
    assert!(
        config.join("auth.json").exists(),
        "the native home must be left alone"
    );
    assert_eq!(
        fs::read_to_string(config.join("auth.json")).unwrap(),
        "user credential"
    );
}
fn empty_usage() -> UsageView {
    UsageView {
        availability: String::new(),
        capture_path: None,
        captured_at: None,
        source: None,
        retry_after_seconds: None,
        retained_checked_at: None,
    }
}
#[tokio::test]
async fn account_maintenance_blocks_bound_sessions_and_requires_explicit_consent() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let workspace = f
        .state
        .store
        .create_workspace("fixture", f.root.to_str().unwrap())
        .unwrap();
    let session = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::Codex,
            "fixture",
            Some(account.profile_id),
        )
        .unwrap();
    f.state
        .store
        .set_session_status(session.id, SessionStatus::Running)
        .unwrap();
    assert_eq!(
        logout(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Confirm { confirmed: true })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        login(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Login {
                mode: "device".into()
            })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::CONFLICT
    );
    assert_eq!(
        logout(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Confirm { confirmed: false })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        reset_quota(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(ResetQuota {
                confirmed: false,
                idempotency_key: "fixture".into(),
                credit_id: None
            })
        )
        .await
        .unwrap_err()
        .status,
        StatusCode::BAD_REQUEST
    );
    f.state
        .store
        .set_session_status(session.id, SessionStatus::Stopped)
        .unwrap();
    let guard = begin_maintenance(&f.state, account.id).await.unwrap();
    let reference = pin(&f.state, &format!("account:{}", account.id)).unwrap().1;
    assert_eq!(
        build(&f.state, &ProviderKind::Codex, &reference, f.root.clone())
            .unwrap_err()
            .status,
        StatusCode::CONFLICT
    );
    drop(guard);
    assert!(
        !f.state
            .accounts
            .inner
            .lock()
            .unwrap()
            .maintenance
            .contains(&account.id)
    );
}
#[cfg(unix)]
#[tokio::test]
async fn account_metadata_and_credentials_symlinks_are_rejected_without_reading_targets() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let outside = f.root.join("outside-fixture");
    write_new(&outside, b"unchanged fixture").unwrap();
    let auth = PathBuf::from(&account.storage_path).join("auth.json");
    symlink(&outside, &auth).unwrap();
    assert_eq!(
        pin(&f.state, &format!("account:{}", account.id))
            .unwrap_err()
            .status,
        StatusCode::BAD_REQUEST
    );
    fs::remove_file(auth).unwrap();
    let metadata = PathBuf::from(&account.storage_path).join("account.json");
    fs::remove_file(&metadata).unwrap();
    symlink(&outside, &metadata).unwrap();
    assert_eq!(
        record(&f.state, account.id).unwrap_err().status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(fs::read(outside).unwrap(), b"unchanged fixture");
}
#[tokio::test]
async fn account_routes_keep_management_authentication() {
    let mut f = Fixture::new();
    f.state.security = crate::security::Security::for_test(
        "127.0.0.1:8787".parse().unwrap(),
        Some("fixture-token-long-enough"),
    );
    let request = Request::builder()
        .uri("/api/accounts")
        .header("host", "127.0.0.1:8787")
        .body(Body::empty())
        .unwrap();
    let response = crate::router(f.state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let request = Request::builder()
        .uri("/api/accounts")
        .header("host", "127.0.0.1:8787")
        .header("authorization", "Bearer fixture-token-long-enough")
        .body(Body::empty())
        .unwrap();
    let response = crate::router(f.state.clone())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(to_bytes(response.into_body(), 4096).await.unwrap(), "[]");
}

#[tokio::test]
async fn reset_retry_authorization_is_private_bounded_and_survives_manager_restart() {
    let mut f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let generation = Uuid::new_v4();
    f.state
        .accounts
        .inner
        .lock()
        .unwrap()
        .generations
        .insert(account.id, generation);
    let metadata = record(&f.state, account.id).unwrap();
    apply_event(
        &f.state,
        &metadata,
        generation,
        json!({"type":"reset_authorized","idempotency_key":"original-retry-key"}),
    )
    .unwrap();
    f.state.accounts = AccountManager::default();
    assert_eq!(
        reset_keys(&f.state, account.id).unwrap(),
        vec!["original-retry-key"]
    );
    assert!(
        apply_event(
            &f.state,
            &metadata,
            generation,
            json!({"type":"reset_authorized","idempotency_key":"stale-attempt"})
        )
        .is_err()
    );
    for index in 0..66 {
        persist_reset_key(&f.state, account.id, &format!("attempt-{index}")).unwrap();
    }
    let keys = reset_keys(&f.state, account.id).unwrap();
    assert_eq!(keys.len(), 64);
    assert_eq!(keys[0], "attempt-2");
    assert!(!Path::new(&account.storage_path).join("auth.json").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = Path::new(&account.storage_path).join("quota-reset-attempts.json");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(f.root.join("outside-retry-file"), path).unwrap();
        assert!(reset_keys(&f.state, account.id).is_err());
    }
}

#[cfg(unix)]
fn fixture_process_live(pid: u32) -> bool {
    let output = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&output.stdout);
    !status.trim().is_empty() && !status.trim().starts_with('Z')
}
#[cfg(unix)]
async fn process_group_fixture() -> (tokio::process::Child, u32) {
    let mut child = tokio::process::Command::new("/bin/sh")
        .args(["-c", "trap '' TERM; sleep 60 & echo $!; wait"])
        .process_group(0)
        .kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap()).lines();
    let descendant = tokio::time::timeout(Duration::from_secs(3), reader.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .parse()
        .unwrap();
    (child, descendant)
}
#[cfg(unix)]
async fn assert_fixture_exited(pid: u32) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while fixture_process_live(pid) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("owned fixture descendant must not remain running");
}
#[cfg(unix)]
#[tokio::test]
async fn account_group_cleanup_kills_term_ignoring_descendants() {
    let (mut child, descendant) = process_group_fixture().await;
    let mut group = OwnedGroup::new(child.id());
    close_group(&mut group, &mut child).await;
    assert_fixture_exited(descendant).await;
    for pid in [None, Some(0), Some(1)] {
        assert!(OwnedGroup::new(pid).pid().is_none());
    }
}
#[cfg(unix)]
#[tokio::test]
async fn aborting_account_actor_also_drops_its_owned_native_process_group() {
    let (child, descendant) = process_group_fixture().await;
    let (ready, sent) = oneshot::channel();
    let task = tokio::spawn(async move {
        let _child = child;
        let _group = OwnedGroup::new(_child.id());
        let _ = ready.send(());
        std::future::pending::<()>().await;
    });
    sent.await.unwrap();
    task.abort();
    let _ = task.await;
    assert_fixture_exited(descendant).await;
}

#[test]
fn login_urls_must_be_official_https_without_credentials() {
    let official = |raw: &str| is_official_login_url(&url::Url::parse(raw).unwrap());
    assert!(official("https://auth.openai.com/oauth/authorize?x=1"));
    assert!(official("https://chatgpt.com/login"));
    assert!(!official("http://auth.openai.com/oauth"), "not HTTPS");
    assert!(!official("https://evil-openai.com/"), "a lookalike domain");
    assert!(
        !official("https://openai.com.evil.example/"),
        "the domain as a prefix"
    );
    assert!(
        !official("https://user:pass@auth.openai.com/"),
        "embedded credentials"
    );
    assert!(
        !official("https://user@auth.openai.com/"),
        "an embedded username"
    );
}

#[test]
fn proxies_are_plain_http_urls_and_reach_every_proxy_variable() {
    assert_eq!(validated_proxy(None).unwrap(), None);
    assert_eq!(
        validated_proxy(Some("   ")).unwrap(),
        None,
        "blank means none"
    );
    assert_eq!(
        validated_proxy(Some(" http://127.0.0.1:7890 "))
            .unwrap()
            .as_deref(),
        Some("http://127.0.0.1:7890")
    );
    for bad in [
        "socks5://127.0.0.1:1080",
        "http://u:p@host:1",
        "http://host:1/path",
        "http://a b",
    ] {
        assert!(validated_proxy(Some(bad)).is_err(), "{bad}");
    }
    assert!(validated_proxy(Some(&format!("http://{}.example", "a".repeat(400)))).is_err());
    let names: Vec<_> = proxy_environment("http://p:1")
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    for name in [
        "http_proxy",
        "https_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "all_proxy",
    ] {
        assert!(names.contains(&name), "{name}");
    }
}

#[test]
fn account_names_are_trimmed_and_bounded() {
    assert_eq!(bounded_account_name("  Work  ").unwrap(), "Work");
    assert!(bounded_account_name("   ").is_err());
    assert!(bounded_account_name(&"x".repeat(121)).is_err());
    assert_eq!(bounded_account_name(&"x".repeat(120)).unwrap().len(), 120);
    assert!(bounded_account_name("tab\there").is_err());
}

#[test]
fn a_quota_refusal_is_told_from_other_errors_and_its_reset_time_is_read() {
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-02T17:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let agy = "Antigravity refused: transport error (ResourceExhausted, HTTP 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 3h51m.";
    assert_eq!(quota_refusal(agy), Some(true));
    assert_eq!(
        reset_hint(agy, now),
        Some(now + chrono::Duration::seconds(3 * 3600 + 51 * 60))
    );
    assert_eq!(
        reset_hint("Resets in 1h27m29s.", now),
        Some(now + chrono::Duration::seconds(3600 + 27 * 60 + 29))
    );
    let codex = "You've hit your usage limit. Try again in 2 hours 3 minutes.";
    assert_eq!(quota_refusal(codex), Some(true));
    assert_eq!(
        reset_hint(codex, now),
        Some(now + chrono::Duration::seconds(2 * 3600 + 3 * 60))
    );
    let later = now.timestamp() + 600;
    assert_eq!(
        reset_hint(&format!("Claude AI usage limit reached|{later}"), now),
        chrono::DateTime::from_timestamp(later, 0)
    );
    // A brief rate limit is a refusal, but not a used-up allowance.
    assert_eq!(quota_refusal("429 Too Many Requests"), Some(false));
    assert_eq!(quota_refusal("The native client is not ready."), None);
    assert_eq!(reset_hint("Individual quota reached.", now), None);
}

#[test]
fn checks_wait_their_interval_and_back_off_after_failures() {
    let now = chrono::Utc::now();
    let minutes = |n: i64| chrono::Duration::minutes(n);
    let mut state = RefreshState::default();
    // Never checked and no figures: due at once, as after a restart.
    assert!(due(&state, None, FREE_INTERVAL, now));
    // Figures read a minute ago are not checked again yet, even after a restart.
    assert!(!due(&state, Some(now - minutes(1)), FREE_INTERVAL, now));
    assert!(due(&state, Some(now - minutes(6)), FREE_INTERVAL, now));
    state.last_attempt_at = Some(now - minutes(2));
    assert!(!due(&state, Some(now - minutes(60)), FREE_INTERVAL, now));
    // A failure waits until its own time, not the interval.
    state.failures = 1;
    state.not_before = Some(now + minutes(3));
    assert!(!due(&state, None, FREE_INTERVAL, now));
    state.not_before = Some(now - minutes(1));
    assert!(due(&state, None, FREE_INTERVAL, now));
    // A refused session forces a check, but not twice within a minute.
    let forced = RefreshState {
        forced: true,
        not_before: Some(now + minutes(60)),
        last_attempt_at: Some(now - minutes(5)),
        ..Default::default()
    };
    assert!(due(&forced, Some(now), RATIONED_INTERVAL, now));
    let just_tried = RefreshState {
        last_attempt_at: Some(now - chrono::Duration::seconds(10)),
        ..forced
    };
    assert!(!due(&just_tried, Some(now), RATIONED_INTERVAL, now));

    assert_eq!(backoff(FREE_INTERVAL, 1, None), FREE_INTERVAL);
    assert_eq!(backoff(FREE_INTERVAL, 3, None), FREE_INTERVAL * 4);
    assert_eq!(backoff(FREE_INTERVAL, 30, None), LONGEST_WAIT);
    assert_eq!(
        backoff(FREE_INTERVAL, 1, Some(3600)),
        Duration::from_secs(3600)
    );
}

fn agy_view(base: &AccountView, used: f64, resets_in: i64) -> AccountView {
    let resets = chrono::Utc::now().timestamp() + resets_in;
    AccountView {
        status: "signed_in".into(),
        checked_at: Some(chrono::Utc::now().to_rfc3339()),
        limits: Some(Limits {
            primary: Some(LimitWindow {
                used_percent: used,
                window_minutes: Some(300.0),
                resets_at: Some(json!(resets)),
                window_kind: Some(WindowKind::FiveHour),
                mapping_basis: None,
            }),
            ..Default::default()
        }),
        usage: Some(UsageView {
            availability: "available".into(),
            source: Some("agy_quota".into()),
            ..empty_usage()
        }),
        ..base.clone()
    }
}

#[tokio::test]
async fn gemini_refresh_updates_the_quota_cache_and_endpoint_sign_in() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Gemini).await;
    let proxy = "http://127.0.0.1:7890";
    let Json(configured) = set_proxy(
        State(f.state.clone()),
        RoutePath(account.id),
        Json(ProxyPatch {
            proxy_url: Some(proxy.into()),
        }),
    )
    .await
    .unwrap();
    assert_eq!(configured.proxy_url.as_deref(), Some(proxy));
    f.state
        .store
        .set_preferences(&json!({"auto_refresh_accounts":[account.id]}))
        .unwrap();
    let bridge = f.root.join("native-bridge");
    fs::create_dir(&bridge).unwrap();
    fs::write(bridge.join("history.mjs"), "").unwrap();
    fs::write(
        bridge.join("account.mjs"),
        r#"import { existsSync } from 'node:fs';
import { createInterface } from 'node:readline';
const input = createInterface({ input: process.stdin });
input.once('line', line => {
  const job = JSON.parse(line);
  if (job.provider !== 'gemini' || job.action !== 'usage' ||
      process.env.HTTPS_PROXY !== 'http://127.0.0.1:7890' ||
      process.env.NO_PROXY !== '') process.exit(1);
  const signedIn = existsSync(`${job.config_dir}/fixture-signed-in`);
  console.log(JSON.stringify({ type: 'view', view: {
    status: signedIn ? 'signed_in' : 'signed_out',
    checked_at: new Date().toISOString(),
    limits: signedIn ? { primary: { used_percent: 25, window_kind: 'five_hour' } } : null,
    capabilities: { login: false, refresh_token: false, quota: false, reset_quota: false, logout: false, usage: true },
    usage: { availability: signedIn ? 'available' : 'not_reported', source: 'agy_quota' },
  } }));
  input.close();
  process.stdin.destroy();
});"#,
    )
    .unwrap();
    write_usage_cache(
        &f.state,
        account.id,
        &CachedUsage {
            limits: agy_view(&account, 80.0, 3600).limits.unwrap(),
            checked_at: "2026-11-30T00:00:00Z".into(),
            source: Some("agy_quota".into()),
            verified: true,
        },
    );
    let profile = f
        .state
        .store
        .get_endpoint_profile(account.profile_id)
        .unwrap()
        .unwrap();

    refresh_due(&f.state).await;
    let signed_out = view(&f.state, account.id).unwrap();
    assert_eq!(signed_out.status, "signed_out");
    assert_eq!(signed_out.usage.unwrap().availability, "not_reported");
    let quota = signed_out.quota_refresh.unwrap();
    assert!(quota.stale);
    assert_eq!(quota.failures, 0);
    assert!(quota.last_error.is_none());
    assert_eq!(
        crate::endpoint_usability::of(&f.state, &profile)
            .await
            .unwrap()
            .0,
        Some(crate::endpoint_usability::Reason::SignedOut)
    );

    let signed_in_path = Path::new(&account.storage_path).join("fixture-signed-in");
    fs::write(signed_in_path, "").unwrap();
    let signed_in = refresh(
        State(f.state.clone()),
        RoutePath(account.id),
        Json(Refresh {
            refresh_token: false,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(signed_in.status, "signed_in");
    assert!(!signed_in.quota_refresh.unwrap().stale);
    let cached = read_usage_cache(&f.state, account.id).unwrap();
    // The cache records the instant the figures were read; compare instants,
    // since it is written in RFC 3339 with an explicit offset.
    let instant = |at: &str| chrono::DateTime::parse_from_rfc3339(at).unwrap();
    assert_eq!(
        instant(&cached.checked_at),
        instant(&signed_in.checked_at.unwrap())
    );
    assert_eq!(cached.limits.primary.unwrap().used_percent, 25.0);
    assert!(
        crate::endpoint_usability::of(&f.state, &profile)
            .await
            .unwrap()
            .usable()
    );
}

#[tokio::test]
async fn old_cached_figures_are_marked_stale_and_failures_are_remembered() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Gemini).await;
    write_usage_cache(
        &f.state,
        account.id,
        &CachedUsage {
            limits: agy_view(&account, 40.0, 3600).limits.unwrap(),
            checked_at: "2026-12-02T10:07:00Z".into(),
            verified: true,
            source: Some("agy_quota".into()),
        },
    );
    let restored = view(&f.state, account.id).unwrap();
    let refresh = restored.quota_refresh.clone().unwrap();
    assert!(refresh.stale, "figures read hours ago are not current");
    assert_eq!(
        refresh.figures_checked_at.as_deref(),
        Some("2026-12-02T10:07:00+00:00")
    );
    assert!(!refresh.automatic);
    let summary = quota_summary(&restored);
    assert_eq!(summary["checked_at"], "2026-12-02T10:07:00+00:00");
    assert_eq!(summary["stale"], true);
    assert_eq!(summary["windows"][0]["window"], "five_hour");
    assert_eq!(summary["windows"][0]["remaining_percent"], 60.0);
    assert_eq!(summary["remaining_percent"], 60.0);

    // A failed check is remembered and pushes the next one out.
    note_attempt(
        &f.state,
        account.id,
        ProviderKind::Gemini,
        Err("agy could not read this account's quota."),
    );
    let failed = view(&f.state, account.id).unwrap().quota_refresh.unwrap();
    assert_eq!(failed.failures, 1);
    assert_eq!(
        failed.last_error.as_deref(),
        Some("agy could not read this account's quota.")
    );
    assert!(failed.stale);

    // A current reading clears both.
    let current = agy_view(&account, 10.0, 3600);
    note_attempt(&f.state, account.id, ProviderKind::Gemini, Ok(&current));
    let mut annotated = current.clone();
    annotate(&f.state, account.id, &mut annotated);
    let refresh = annotated.quota_refresh.unwrap();
    assert_eq!(refresh.failures, 0);
    assert!(!refresh.stale);
    assert!(refresh.last_success_at.is_some());
    assert!(annotated.exhausted.is_none());
}

#[tokio::test]
async fn a_used_up_window_or_a_refused_session_marks_the_account_exhausted() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Gemini).await;

    // Figures that show a window fully used, not yet reset.
    let mut full = agy_view(&account, 100.0, 1800);
    annotate(&f.state, account.id, &mut full);
    let used_up = full.exhausted.clone().unwrap();
    assert_eq!(used_up.reason, "five-hour window used up");
    assert!(used_up.resets_at.unwrap() > chrono::Utc::now());
    // Past its reset, the same window is open again.
    let mut reset = agy_view(&account, 100.0, -60);
    annotate(&f.state, account.id, &mut reset);
    assert!(reset.exhausted.is_none());
    assert_eq!(
        quota_summary(&reset)["windows"][0]["remaining_percent"],
        100.0
    );

    // A session on this account refused for quota.
    let workspace = f
        .state
        .store
        .create_workspace("w", f.root.to_str().unwrap())
        .unwrap();
    let session = f
        .state
        .store
        .create_session_with_profile(
            workspace.id,
            ProviderKind::Gemini,
            "s",
            Some(account.profile_id),
        )
        .unwrap();
    note_session_error(
        &f.state,
        session.id,
        "Antigravity refused: Individual quota reached. Resets in 3h51m.",
    )
    .await;
    let marked = exhausted_for_test(&f, account.profile_id).unwrap();
    let resets = marked.resets_at.unwrap() - chrono::Utc::now();
    assert!(
        resets > chrono::Duration::minutes(3 * 60 + 50)
            && resets <= chrono::Duration::minutes(3 * 60 + 51)
    );
    assert!(marked.reason.contains("Individual quota reached"));
    // The account is checked again at once.
    assert!(f.state.accounts.inner.lock().unwrap().refresh[&account.id].forced);
    // A successful check showing room does not lift a refusal with a reset
    // time: the window refused may be one the figures do not show.
    note_attempt(
        &f.state,
        account.id,
        ProviderKind::Gemini,
        Ok(&agy_view(&account, 5.0, 3600)),
    );
    assert!(exhausted_for_test(&f, account.profile_id).is_some());

    // Other errors change nothing, and an unrelated profile has no account.
    note_session_error(&f.state, session.id, "The native client is not ready.").await;
    assert!(exhausted(&f.state, Uuid::new_v4()).is_none());
}

fn exhausted_for_test(f: &Fixture, profile: Uuid) -> Option<Exhaustion> {
    exhausted(&f.state, profile)
}

#[tokio::test]
async fn only_current_verified_quota_can_block_an_endpoint() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::ClaudeCode).await;
    let profile = f
        .state
        .store
        .get_endpoint_profile(account.profile_id)
        .unwrap()
        .unwrap();
    let now = chrono::Utc::now();
    let mut cached = CachedUsage {
        limits: Limits {
            secondary: Some(LimitWindow {
                used_percent: 100.0,
                resets_at: Some(json!((now + chrono::Duration::days(6)).timestamp())),
                window_kind: Some(WindowKind::Weekly),
                window_minutes: Some(10080.0),
                mapping_basis: None,
            }),
            ..Default::default()
        },
        checked_at: now.to_rfc3339(),
        source: Some("claude_oauth_usage".into()),
        verified: false,
    };
    let check = async |stale: bool| {
        let current = view(&f.state, account.id).unwrap();
        assert_eq!(quota_summary(&current)["stale"], stale);
        assert_eq!(current.exhausted.is_none(), stale);
        assert_eq!(
            reserve_quota(&f.state, profile.id, false).await.is_none(),
            stale
        );
        let usable = crate::endpoint_usability::of(&f.state, &profile)
            .await
            .unwrap();
        assert_eq!(
            usable.0 == Some(crate::endpoint_usability::Reason::QuotaExhausted),
            !stale
        );
    };
    write_usage_cache(&f.state, account.id, &cached);
    check(true).await;

    cached.verified = true;
    cached.checked_at = (now - chrono::Duration::minutes(31)).to_rfc3339();
    write_usage_cache(&f.state, account.id, &cached);
    check(true).await;

    cached.checked_at = now.to_rfc3339();
    write_usage_cache(&f.state, account.id, &cached);
    check(false).await;

    note_attempt(&f.state, account.id, account.provider, Err("query failed"));
    check(true).await;
}

#[tokio::test]
async fn slow_background_checks_overlap_and_manual_reads_share_only_the_in_flight_result() {
    let f = Fixture::new();
    let mut accounts = Vec::new();
    for _ in 0..5 {
        accounts.push(f.create(ProviderKind::Gemini).await);
    }
    let ids: Vec<_> = accounts.iter().map(|account| account.id).collect();
    f.state
        .store
        .set_preferences(&json!({"auto_refresh_accounts":ids}))
        .unwrap();
    let bridge = f.root.join("native-bridge");
    fs::create_dir(&bridge).unwrap();
    fs::write(bridge.join("history.mjs"), "").unwrap();
    fs::write(bridge.join("account.mjs"), r#"
import { appendFileSync, existsSync } from 'node:fs';
import { createInterface } from 'node:readline';
const input = createInterface({input:process.stdin});
input.once('line', async () => {
  appendFileSync('checks', 'x');
  while (!existsSync('release')) await new Promise(done => setTimeout(done, 10));
  console.log(JSON.stringify({type:'view', view:{
    status:'signed_in', checked_at:new Date().toISOString(),
    limits:{primary:{used_percent:12}},
    capabilities:{login:false, refresh_token:false, quota:false, reset_quota:false, logout:false, usage:true},
    usage:{availability:'available',source:'agy_quota'}
  }}));
  input.close();
  process.stdin.destroy();
});
"#).unwrap();
    let overlap = async {
        let started =
            |account: &&AccountView| Path::new(&account.storage_path).join("checks").exists();
        while accounts.iter().filter(started).count() < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // No process has been released: even a fifth *launch* is too many.
        assert_eq!(f.state.accounts.inner.lock().unwrap().generations.len(), 4);
        let slow = accounts.iter().find(started).unwrap();
        let slow_dir = Path::new(&slow.storage_path);
        for account in accounts.iter().filter(|a| a.id != slow.id) {
            fs::write(Path::new(&account.storage_path).join("release"), "").unwrap();
        }
        while accounts
            .iter()
            .filter(|a| a.id != slow.id)
            .any(|a| !quota_figures_fresh(&view(&f.state, a.id).unwrap()))
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(view(&f.state, slow.id).unwrap().checked_at.is_none());
        let (first, second, ()) = tokio::join!(
            biased;
            usage(State(f.state.clone()), RoutePath(slow.id)),
            refresh(State(f.state.clone()), RoutePath(slow.id), Json(Refresh { refresh_token:false })),
            async {fs::write(slow_dir.join("release"), "").unwrap()}
        );
        let first = first.unwrap().0;
        assert_eq!(first.checked_at, second.unwrap().0.checked_at);
        assert_eq!(first.limits.unwrap().primary.unwrap().used_percent, 12.0);
        slow
    };
    let ((), slow) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(refresh_due(&f.state), overlap)
    })
    .await
    .expect("all other checks must finish while one account is held");
    let slow_dir = Path::new(&slow.storage_path);
    assert_eq!(fs::read(slow_dir.join("checks")).unwrap(), b"x");
    // A later explicit check still goes to the provider.
    let _ = usage(State(f.state.clone()), RoutePath(slow.id))
        .await
        .unwrap();
    assert_eq!(fs::read(slow_dir.join("checks")).unwrap(), b"xx");
}

#[tokio::test]
async fn codex_quota_and_bridge_failures_keep_the_original_windows_but_never_reset_credits() {
    let f = Fixture::new();
    let account = f.create(ProviderKind::Codex).await;
    let bridge = f.root.join("native-bridge");
    fs::create_dir(&bridge).unwrap();
    fs::write(bridge.join("history.mjs"), "").unwrap();
    fs::write(
        bridge.join("account.mjs"),
        r#"
import { existsSync } from 'node:fs';
process.stdin.once('data', () => {
  if (existsSync('crash')) process.exit(1);
  const failed = existsSync('failed');
  console.log(JSON.stringify({type:'view',view:{
    status:'signed_in', checked_at:new Date().toISOString(),
    error:failed ? 'Official account request timed out.' : null,
    limits:failed ? null : {primary:{used_percent:42},reset_credits:1},
    capabilities:{login:true, refresh_token:true, quota:!failed, reset_quota:!failed, logout:true}
  }}));
  process.stdin.destroy();
});
"#,
    )
    .unwrap();
    let read = || {
        refresh(
            State(f.state.clone()),
            RoutePath(account.id),
            Json(Refresh {
                refresh_token: false,
            }),
        )
    };
    let success = read().await.unwrap().0;
    let original = figures_at(&success).unwrap();
    assert!(quota_figures_fresh(&success));
    for (attempt, flag) in ["failed", "crash"].into_iter().enumerate() {
        fs::write(Path::new(&account.storage_path).join(flag), "").unwrap();
        let result = read().await;
        assert_eq!(result.is_err(), flag == "crash");
        let retained = view(&f.state, account.id).unwrap();
        assert_eq!(figures_at(&retained), Some(original));
        assert!(!quota_figures_fresh(&retained));
        assert_eq!(retained.quota_refresh.unwrap().failures, attempt as u32 + 1);
        let limits = retained.limits.unwrap();
        assert_eq!(limits.primary.unwrap().used_percent, 42.0);
        assert!(limits.reset_credits.is_none());
        assert!(!retained.capabilities.reset_quota);
    }
}
