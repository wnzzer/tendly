//! Starting a conversation's client and supervising it until it ends.

use super::*;

/// Caller holds operations. Initialization has no prompt/model request.
pub async fn start_locked(state: &AppState, session: &Session) -> Result<Arc<ChatRuntime>> {
    let id = session.id;
    crate::remote_dispatch::refuse_stand_in(state, id).await?;
    if crate::agent_sessions::never_briefed(session) {
        return Err(ApiError::conflict(
            "This worker was stopped before it got its task and is not started again; the ticket gets another one.",
        ));
    }
    if session.provider == ProviderKind::Terminal
        || session.interaction_mode != InteractionMode::Structured
    {
        return Err(ApiError::conflict(
            "This session uses the native terminal interface",
        ));
    }
    if state
        .runtime
        .get(&id.to_string())
        .is_some_and(|r| r.running())
    {
        return Err(ApiError::conflict(
            "End the original terminal session before enabling chat; it will not be taken over",
        ));
    }
    if let Some(existing) = state.chats.get(id) {
        if existing.running() {
            existing.ready().await?;
            // A start whose request was dropped mid-way -- the page reloaded
            // while the client was coming up -- leaves a running client
            // recorded as starting. The next start or open puts that right.
            if matches!(session.status, SessionStatus::Starting) {
                db(state, move |s| {
                    s.set_session_status(id, SessionStatus::Running)
                })
                .await?;
            }
            return Ok(existing);
        }
        // Do not let an old supervisor append its exit after a replacement has
        // begun emitting the next conversation's events.
        state.chats.stop(id).await?;
    }
    // At the limit, helpers whose work is over give up their places first,
    // idle longest first (crate::idle_stop); the start is refused only when
    // that is not enough.
    let load = super::chat_load(state);
    if load.running >= load.limit {
        crate::idle_stop::make_room_locked(state, load.running + 1 - load.limit).await;
    }
    if let Err(load) = super::admit_chat(state) {
        // The count comes back with what it is made of: a number that does not
        // match what the person sees has to say why.
        return Err(ApiError::conflict(format!(
            "At most {} native chat processes can run at once ({} running: {})",
            load.limit,
            load.running,
            load.detail()
        )));
    }
    let (spec, window) = crate::launch::prepare_with_window(state, session).await?;
    // A ticket's worker or verifier brings its own permission policy: either
    // the unattended launch, or the stricter mode its endpoint chose.
    let policy = crate::preferences::worker_policy(state, session).await?;
    let init = chat_init(&spec, session, policy);
    #[cfg(test)]
    if let Some(script) = &state.chat_fixture {
        let mut command = crate::bridge::node_command(&[], script);
        command.current_dir(&spec.cwd).envs(&spec.env);
        for key in &spec.env_remove {
            command.env_remove(key);
        }
        let child = command.spawn().map_err(ApiError::internal)?;
        let runtime = run_adapter(
            state,
            session,
            crate::chat_fixture::FixtureAdapter::new(child)?,
            init,
        )
        .await?;
        *runtime.launch_window.lock().expect("launch window") = Some(window);
        return Ok(runtime);
    }
    let speed = crate::codex_chat::SharedSpeed::default();
    if session.provider == ProviderKind::Codex {
        let fast = db(state, move |store| store.codex_fast(id)).await?;
        speed.lock().expect("Codex speed").fast = fast;
        // A turn queued at Fast needs the endpoint's word before it starts.
        // Otherwise it is asked for when the control is first read.
        if fast {
            super::speed::ask_endpoint(state, session, &speed).await;
        }
    }
    let adapter = match session.provider {
        ProviderKind::Pi => crate::pi_chat::adapter(&spec.env, &spec.env_remove),
        ProviderKind::Gemini => crate::gemini_chat::adapter(&spec.env, &spec.env_remove),
        ProviderKind::ClaudeCode => crate::claude_chat::adapter(&spec.env, &spec.env_remove),
        _ => crate::codex_chat::with_speed(&spec.env, &spec.env_remove, speed.clone()),
    };
    let runtime = supervise_adapter(state, session, adapter, init, speed).await?;
    *runtime.launch_window.lock().expect("launch window") = Some(window);
    Ok(runtime)
}

/// The job a client starts with: its launch and its permission policy. A
/// reviewer gets the same permissions as a worker on the same client.
pub(crate) fn chat_init(
    spec: &tendly_runtime::SpawnSpec,
    session: &Session,
    policy: Option<crate::preferences::WorkerPolicy>,
) -> ChatInit {
    ChatInit {
        full_trust: policy == Some(crate::preferences::WorkerPolicy::Trusted),
        #[cfg(test)]
        provider: session.provider.as_str().to_owned(),
        program: spec.program.clone(),
        args: spec.args.clone(),
        cwd: spec.cwd.to_string_lossy().into_owned(),
        resume_id: session.provider_session_id.clone(),
        effort_default: session
            .endpoint_snapshot
            .as_ref()
            .is_some_and(|profile| profile.effort_default),
    }
}

#[cfg(test)]
pub(crate) async fn run_adapter<A: ClientAdapter>(
    state: &AppState,
    session: &Session,
    adapter: A,
    init: ChatInit,
) -> Result<Arc<ChatRuntime>> {
    supervise_adapter(state, session, adapter, init, Default::default()).await
}

/// Record, supervise and initialize a conversation on `adapter`.
async fn supervise_adapter<A: ClientAdapter>(
    state: &AppState,
    session: &Session,
    adapter: A,
    init: ChatInit,
    speed: crate::codex_chat::SharedSpeed,
) -> Result<Arc<ChatRuntime>> {
    let id = session.id;
    let managed_permissions = pinned_permissions(state, session, &init).await?;
    let (commands, receiver) = mpsc::channel(8);
    let runtime = Arc::new(ChatRuntime {
        speed,
        commands,
        stop: Notify::new(),
        changed: Notify::new(),
        done: Notify::new(),
        running: AtomicBool::new(true),
        finished: AtomicBool::new(false),
        ready: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        last_turn_ended: Mutex::default(),
        heard: AtomicI64::new(0),
        quota_exhausted: AtomicBool::new(false),
        endpoint: session
            .endpoint_snapshot
            .as_ref()
            .filter(|_| session.native_source_id.is_none() && session.environment.is_empty())
            .map(|profile| {
                (
                    crate::endpoint_health::Key::new(state, profile),
                    crate::providers::resolve_model(profile),
                )
            }),
        turn_health: Mutex::default(),
        approvals: Mutex::default(),
        pid: Mutex::new(adapter.pid()),
        worker: Mutex::default(),
        supervisor: Mutex::default(),
        registered: Instant::now(),
        launch_window: Mutex::default(),
        depth: Mutex::default(),
    });
    db(state, move |s| {
        s.set_session_status(id, SessionStatus::Starting)
    })
    .await?;
    state
        .chats
        .sessions
        .lock()
        .expect("chat sessions")
        .insert(id, runtime.clone());
    crate::activity::session_changed(state, id).await;
    let task = tokio::spawn(supervise(
        state.clone(),
        id,
        runtime.clone(),
        adapter,
        receiver,
        init,
    ));
    // Kept, so a task that ended without clearing its own flag can be told
    // from one that is still working.
    runtime.supervised_by(task);
    if let Err(error) = runtime.ready().await {
        runtime.stop().await;
        // A client that never came up must not hold one of the limit's places
        // until the server is restarted. One that is still a process keeps its
        // place: starting another over it would put two clients on one
        // conversation, and START_LIMIT bounds how long that can last.
        if !runtime.has_client() {
            runtime.retire();
        }
        db(state, move |s| {
            s.set_session_result(
                id,
                SessionStatus::Failed,
                Some("Native chat failed to initialize"),
            )
        })
        .await?;
        crate::activity::session_changed(state, id).await;
        return Err(error);
    }
    let mode = start_permission(state, session, managed_permissions).await?;
    if let Some(mode) = mode {
        let _ = runtime
            .send(json!({"type": "permission", "mode": mode}))
            .await;
    }
    db(state, move |s| {
        s.set_session_status(id, SessionStatus::Running)
    })
    .await?;
    crate::activity::session_changed(state, id).await;
    Ok(runtime)
}

/// Whether a session's launch pinned its own permission mode: the unattended
/// launch, a review, or a worker whose endpoint asks for more
/// care than trust. Such a session is never moved to a preference.
async fn pinned_permissions(state: &AppState, session: &Session, init: &ChatInit) -> Result<bool> {
    Ok(init.full_trust
        || crate::preferences::worker_policy(state, session)
            .await?
            .is_some())
}

/// The permission mode to tell a client just after it started, if any: the
/// mode last chosen for this session, or the client's preference. A launch
/// that pinned its own mode is left alone.
pub(crate) async fn start_permission(
    state: &AppState,
    session: &Session,
    pinned: bool,
) -> Result<Option<String>> {
    if pinned {
        return Ok(None);
    }
    if let Some(mode) = state.chats.chosen_permission(session.id) {
        return Ok(Some(mode));
    }
    crate::preferences::initial_permission(state, session).await
}

#[allow(clippy::too_many_arguments)]
async fn supervise<A: ClientAdapter>(
    state: AppState,
    id: SessionId,
    runtime: Arc<ChatRuntime>,
    mut adapter: A,
    mut commands: mpsc::Receiver<Value>,
    init: ChatInit,
) {
    let mut failure = None;
    let mut native_exit = false;
    // Its output ended without an exit: the process died.
    let mut closed = false;
    // Every way out of here releases the registration, including a panic in
    // anything below: a conversation that ended while still recorded as
    // running holds one of the limit's places for ever.
    let _release = ReleaseOnExit(&runtime);
    // A client that never takes its initialization is a failure, not a
    // conversation to wait on for ever.
    match tokio::time::timeout(START_LIMIT, adapter.start(&init)).await {
        Ok(Err(message)) => failure = Some(message),
        Ok(Ok(())) => {}
        Err(_) => failure = Some("Native chat initialization timed out"),
    }
    *runtime.pid.lock().expect("chat pid") = adapter.pid();
    while failure.is_none() && !native_exit {
        tokio::select! {
            _=runtime.stop.notified()=>break,
            command=commands.recv()=> {
                let Some(command)=command else{break;};
                match ChatCommand::parse(&command) {
                    Ok(ChatCommand::Shutdown)=>break,
                    Ok(command)=>if let Err(message)=dispatch(&mut adapter,command).await{failure=Some(message);},
                    // The bridge answered a command it could not take with an
                    // error event and carried on; so does this.
                    Err(message)=>if handle_event(&state,id,&runtime,json!({"type":"error","message":message})).await.is_err(){failure=Some("Could not persist native conversation; stopping to avoid losing output");},
                }
            }
            event=adapter.next_event()=> {
                let event=match event {None=>{closed=true;break},Some(Err(message))=>{failure=Some(message);continue;},Some(Ok(event))=>event};
                let Some(event)=normalize_event(event) else {failure=Some("Native chat returned an unsupported event; update the installed bridge/client");continue;};
                if event["type"]=="exit" {native_exit=true;continue;}
                if handle_event(&state,id,&runtime,event).await.is_err(){failure=Some("Could not persist native conversation; stopping to avoid losing output");}
            }
        }
    }
    if let Some(message) = failure {
        let _ = persist(&state, id, json!({"type":"error","message":message})).await;
    }
    adapter.shutdown().await;
    runtime.running.store(false, Ordering::Release);
    runtime.ready.store(false, Ordering::Release);
    runtime.busy.store(false, Ordering::Release);
    runtime.changed.notify_waiters();
    let unresolved = runtime
        .approvals
        .lock()
        .expect("approvals")
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    for request_id in unresolved {
        let request = request_id.clone();
        let _ = db(&state, move |store| {
            store.finish_native_approval(id, &request, None)
        })
        .await;
        let _ = persist(
            &state,
            id,
            json!({"type":"approval_resolved","id":request_id}),
        )
        .await;
    }
    runtime.approvals.lock().expect("approvals").clear();
    let _ = persist(&state, id, json!({"type":"exit"})).await;
    // The client ended by itself or failed, not stopped by the person or
    // Tendly: a worker's ticket is held up (crate::stall).
    let unexpected =
        (native_exit || closed || failure.is_some()).then(|| failure.map(str::to_owned));
    runtime.finished.store(true, Ordering::Release);
    runtime.done.notify_waiters();
    let _guard = state.operations.lock().await;
    if state
        .chats
        .get(id)
        .is_some_and(|current| Arc::ptr_eq(&current, &runtime))
    {
        let _ = db(&state, move |s| {
            if s.get_session(id)?.is_some_and(|record| {
                matches!(
                    record.status,
                    SessionStatus::Stopped | SessionStatus::Failed
                )
            }) {
                return Ok(true);
            }
            s.set_session_status(
                id,
                if failure.is_some() {
                    SessionStatus::Failed
                } else {
                    SessionStatus::Stopped
                },
            )
        })
        .await;
        crate::activity::session_changed(&state, id).await;
    }
    if let Some(failure) = unexpected {
        crate::stall::exited(&state, id, failure).await;
    }
}

/// How long a client may take to accept its initialization before the start
/// is a failure. Longer than every adapter's own allowance (in-process start
/// 5 s, its stop 6 s, a launch probe 30 s), so nothing still coming up is cut.
const START_LIMIT: Duration = Duration::from_secs(60);

/// Releases a conversation's registration when its supervisor ends, however it
/// ends: normally, or by panicking, where nothing below would run.
struct ReleaseOnExit<'a>(&'a ChatRuntime);

impl Drop for ReleaseOnExit<'_> {
    fn drop(&mut self) {
        self.0.retire();
    }
}
