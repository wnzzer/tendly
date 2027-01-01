# Tendly MVP API

Default origin: `http://127.0.0.1:28789`. Node-run Vite proxies the same `/api` surface, including WebSocket upgrades. The development toolchain is Node 24+ and pnpm 10.30.3; see the README for install/run commands.

All mutations require `X-Tendly-Client: web`. Unknown Host and untrusted Origin are rejected. When `TENDLY_TOKEN` is configured, private routes additionally require a bearer token or the HttpOnly login cookie.

```text
GET  /api/health
GET  /api/auth                 -> {required,authenticated}
POST /api/auth {token}         -> HttpOnly SameSite=Strict session cookie
```

## Workspaces and sessions

```text
GET  /api/workspaces
POST /api/workspaces {name,root_path}
GET  /api/workspaces/:id
PATCH /api/workspaces/:id {worktree_setup}
GET  /api/sessions?workspace_id=:id
POST /api/workspaces/:id/sessions {provider,title,endpoint_profile_id,model?,effort?,environment?,interaction_mode?,ephemeral?,handoff_source_id?}
GET  /api/sessions/:id
PATCH /api/sessions/:id {title}
DELETE /api/sessions/:id
POST /api/sessions/:id/keep
PATCH /api/sessions/:id/environment {environment}
POST /api/sessions/:id/start
POST /api/sessions/:id/stop
GET  /api/sessions/:id/restart             -> {running,busy,pending,supported,reason,changes}
POST /api/sessions/:id/restart {immediate?} -> {restart:"done"|"queued",changes?,message}
DELETE /api/sessions/:id/restart           (drop a restart waiting for its turn)
POST /api/sessions/:id/launch-plan?force=true   (tendly resume; this machine only)
POST /api/sessions/:id/message {content}
WS   /api/sessions/:id/pty/ws?cols=120&rows=40
GET  /api/sessions/:id/role                -> {role}
PUT  /api/sessions/:id/role {role}         (worker | brain | null; 409 while running)
GET  /api/sessions/:id/reports             -> {reports:[{id,state,summary,detail,question,created_at}],last_turn,unreported}
```

A session's `role` gives it a part in supervised work, and with it the Tendly agent tools and instructions of that part (see [Agent tools](agent-tools.md#roles)). It is read when the session connects, so it changes only while the session is stopped. `reports` are what a worker said through `tendly_report`, oldest first, at most the newest 200. `last_turn` is the worker's latest finished turn (`started_at`, `ended_at`, `status`, `reported`, `reminded`), and `unreported` is true when that turn ended without a report. Neither route is reachable with a session's own agent token.

```text
GET  /api/orchestrator/requirements?brain_session_id=     -> {requirements:[{requirement,tickets,progress}]}
GET  /api/orchestrator/requirements/:id                   -> {requirement,tickets,progress}
GET  /api/orchestrator/usage?brain_session_id=[&since=]   -> {tickets:{<ticket id>:{available,input,output,cached,total,today?:{since,available,input,output,cached,total,undated},sessions,measured_sessions,unmeasured:[{session_id,provider,reason}],review:{input,output,cached,total,sessions}}}} (tokens the clients reported, summed over every worker session a ticket has had, restarts included, and every reviewer and verifier session those workers started, whose share is also given apart as `review`; `input` includes cache reads and writes, `total` is `input + output`, as the usage report's total counts them; a Codex turn's count is every model request it made, its sub-agents' threads included, read from the growth of the thread's running total; a session with no report is listed under `unmeasured` with `terminal_session` or `no_turn_reported`, never estimated. With `since` (RFC 3339, the client's local midnight) each ticket also gets `today`: the same sum over reports stored from that instant on; reports stored before turns were dated are counted in `undated`, not placed in a day; a bad `since` is 400)
POST /api/orchestrator/requirements/:id/approve           (draft -> active; its draft tickets are queued; 409 otherwise)
POST /api/orchestrator/requirements/:id/cancel
POST /api/orchestrator/requirements/:id/acceptance/:index [{met}]
POST /api/orchestrator/requirements/:id/recheck           (re-run non-manual file/command checks in their specified workspace roots; 409 unless active)
POST /api/orchestrator/tickets/:id/accept                 {report_id,force?} (409 unless the ticket is in review)
POST /api/orchestrator/tickets/:id/settle                 {reason?,confirmed?} (review: delivered, open review ended; R2/R3 need reason and confirmed: true. delivered with a review open: review ended. 409 otherwise; the ticket's `settle` field says which applies)
POST /api/orchestrator/tickets/end-review                 {ticket_ids} -> {ended:[{ticket_id,key}],skipped:[{ticket_id,key,reason}]} (delivered tickets whose review goes on after delivery)
POST /api/orchestrator/tickets/:id/acceptance/:index      {met,report_id}
POST /api/orchestrator/tickets/:id/recheck                (re-run non-manual file/command checks in checkout; 409 for draft/delivered/cancelled)
POST /api/orchestrator/tickets/:id/review/switch-endpoint (a review that could not be carried out leaves the endpoint it failed on out and goes to another at once, without waiting for the backoff; 409 when no review has failed, or the requirement is not active. A later `recheck` brings the endpoint back)
POST /api/orchestrator/tickets/:id/cancel
POST /api/orchestrator/tickets/:id/retry                  (queued tickets only, 409 otherwise; lifts the 2s→60s backoff so the next scheduler pass tries the start now; the error stays shown until that attempt)
PUT  /api/orchestrator/tickets/:id/executor {provider,endpoint_id,model?,effort?,codex_fast?}  (409 once started; 400 without a usable endpoint_id: there is no default)
POST /api/orchestrator/tickets/:id/restart [{provider?,endpoint_id?,model?,effort?,codex_fast?,machine?}]  (running or held-up tickets only, 409 otherwise; same worktree, new worker session; `machine`: see Restarting with a machine)
POST /api/orchestrator/tickets/:id/continue [{message?,resend?}]  (a ticket on another machine whose worker was interrupted, or may not have got a message)
GET  /api/orchestrator/endpoint-holds                     -> {holds:[{endpoint_id,kind,reason,since,until}]}
DELETE /api/orchestrator/endpoint-holds/:endpoint_id      -> {released}
GET  /api/orchestrator/brains                             -> {brains:[{session,running,waiting,requirements,worker_session_ids,ticket_sessions:[{session_id,ticket_key,role:worker|reviewer|verifier,ticket_id?,requirement_id?,machine?,machine_name?}]}]}
POST /api/orchestrator/brains {provider?,endpoint_profile_id,title?}  -> 201 session (role brain; claude_code by default; several may run, sharing the slots; 400 without a usable endpoint_profile_id)
POST /api/orchestrator/brains/:id/switch {provider,endpoint_profile_id,configuration_revision,confirmed:true} -> {switch:"done",session,error} | {switch:"queued",to}
DELETE /api/orchestrator/brains/:id/switch -> {cancelled} (drops only a waiting switch)
POST /api/orchestrator/brains/:id/handoff {provider,endpoint_profile_id,model?,title?}  -> {handoff:"done",session} | {handoff:"queued",to,message}  (a new brain on another client takes over the open requirements, tickets, inbox and recent conversation; waits for a running turn; 400 for the same client or an unusable endpoint, 409 when already handed off; DELETE /api/sessions/:id/restart drops one still queued)
GET  /api/orchestrator/brains/:id/handoff                 -> {handed_off_to,taken_over_from,pending,switch_supported,switch_pending}
GET  /api/orchestrator/settings                           -> {slots,per_requirement,per_endpoint,paused,check_timeout_secs,native_chat_limit,idle_stop_minutes,native_chats:{running,limit,activity,released,refused_secs_ago,idle_stop:{minutes,idle,next_secs}},slots_in_use:{total,reviews,repairs,by_endpoint:{<endpoint id>:n},tickets:[{id,key,title,requirement_id,endpoint_id,work}]}}   (slots_in_use: the workers and reviewers working now, across every super agent, as the scheduler counts them; `reviews`, `repairs` and `remote_runs`, the [tickets of other machines](#tickets-run-for-another-machine) at work here, are part of `total`, the last only there when it is not 0; `work` is `worker`, `review` or `repair`)
PUT  /api/orchestrator/settings {slots,per_requirement?,per_endpoint?,paused?,check_timeout_secs?,native_chat_limit?,idle_stop_minutes?}   (native_chats and slots_in_use are read only: sending them back is refused; native_chat_limit is 8–128, default 32; idle_stop_minutes is 0–1440, default 15, 0 off)
```

The super agent's ledger ([Super agent](super-agent.md)). The brain plans requirements and tickets with `tendly_ticket`; these routes are the person's side, and a session's agent token cannot reach them. Every change answers with the requirement as `GET` shows it. A ticket's `stage` is `draft`, `queued`, `running`, `review`, `delivered` or `cancelled`; `deliverable` is `code`, `file`, `conclusion` or `external`. An acceptance condition is `{id,label,kind,met,met_at,status,workspace?,checked_at?,output?,manual,judged_by?,run_as?,verifier?,reruns?}` with `kind` `command` (`run`), `file` (`path`), `person` or `review`, and `status` `pending`, `running`, `passed` or `failed`. `judged_by` is `tendly` (an exit code, a file), `verifier` (a review) or `person`; `run_as` is the equivalent command the verifier had Tendly run instead; `verifier` is its last conclusion `{session_id,verdict,summary,issues?,at}` with `verdict` `pass`, `blocking`, `environment` or `real_failure`; `reruns` counts the reruns it asked for this round (at most 2).

A ticket for another paired machine carries `machine` (the pairing's id; absent for this machine, migration 0051) and `machine_name` (null when that pairing is gone). Its `executor` is checked against that machine's endpoints instead of this one's: 400 when that machine answers and the endpoint will not do, and `warning` in the answer when it did not answer and nothing could be checked there. How it runs there, and the `remote` object that says so, are under [Tickets sent to another machine](#tickets-sent-to-another-machine).

Ticket acceptance and passing a condition on a ticket in review take the displayed `delivery_report.id` as `report_id`. Use `null` when the ticket has no ready report. If a newer ready report arrives, the write returns 409 and asks the caller to refresh. If checks are still pending after confirmation, Tendly delivers automatically when they pass and the confirmed report is still current. A different ready report requires a new confirmation. The brain reads the handoff with `tendly_ticket` get and `fields: ["delivery_report"]`. It can call `accept` with `ticket_id` and `report_id` when every condition on its ticket is already met.

Tendly evaluates `file` and `command` checks automatically when a worker reports `ready` (moving the ticket to `review`), again for any unmet checks when the person clicks `accept`, and on demand via `recheck`. Requirement-level `file` and `command` checks run against each condition’s specified workspace root once all non-cancelled tickets are delivered (or on `requirements/:id/recheck`). `file` checks resolve relative to the ticket's checkout (its worker's worktree when isolated, otherwise the workspace root) and refuse absolute paths, `..` traversal or symlinks escaping the checkout. `command` checks run in the background through the shell in that same checkout and worker environment (stripping Tendly secrets and host `GIT_*`), never running twice concurrently for the same ticket, keeping the tail of output (up to 4 KiB) on the condition, and terminating the whole process group after `check_timeout_secs` (default 900 s / 15 min, range 1–7200). Commands come from the brain's plan and only execute after the person has approved the requirement (`active`; never in `draft`). `review` conditions go to a read-only `reviewer` session in the worker's checkout and are met when the reviewer returns `pass` or the person overrides the condition. The scheduler prefers another client and can fall back to another endpoint on the same client. When the review cannot start, it stays `pending` with `met: false`, the reason appears in `output`, and Tendly retries automatically. A review condition's `review_retry` carries `round.reviewer` (the reviewer session of the round under way) and, after an attempt failed and until a new round starts, `last_failure` `{kind, endpoint, endpoint_name, session, error, at}` (`kind`: `launch`, `turn`, `exited`, `model`, `quota`, `rate_limit`, `auth` or `gone`; `endpoint` and `session` are absent when the reviewer session was gone), so a client opens the reviewer's session and says what failed without reading `output`. A failed `command` goes to a separate `verifier` session for triage. That session can ask for reruns. See [Super agent](super-agent.md#验收-agent).

Any condition kind may be ticked over HTTP via `/acceptance/:index`: `met: true` marks it `passed` (recording `manual: true` for non-`person` checks so an in-flight command cannot overwrite the person's decision), and `{"met":false}` resets it to `pending`. `accept` marks `person` conditions met and re-evaluates unmet `file`/`command` checks; `accept` with `{"force":true}` overrides all remaining unmet conditions as manually passed (`manual: true`) and delivers the ticket immediately. Delivery wakes the scheduler so dependent tickets start. Failed checks are reported to the brain with the failing condition label and output tail. A requirement is `done` once every ticket not cancelled is delivered and its own conditions are met; the brain cannot set that. Cancelling leaves delivered tickets as they are, and does not stop a worker.

Approved tickets are started by the scheduler, a task in the server: a queued ticket whose dependencies are delivered gets a worker session (role `worker`, the ticket's client, endpoint and model, a worktree of its own when `isolated`) whose first message is the ticket. A worker in its own worktree runs its tools without asking. A worker's `ready` report moves its ticket to `review`. `settings` limit the workers and reviewers working at once: `slots` overall (default 4), `per_requirement`, `per_endpoint` (`{profile id: n}`) and `account_soft_limit` per native sign-in, each 1–32. Super agents and sessions the person starts do not count.

A slot is held by a running ticket's worker, by a reviewer judging a round, by the worker of a ticket in review while it repairs or answers, and by a run of another machine's ticket that is at work here. The worker of a ticket sent to another machine takes none of this machine's slots, endpoint or account places; it counts only for `per_requirement`, where one is set. Its review runs here and takes a slot like any other. Every limit counts the same holders, a reviewer on its own endpoint and account. A worker that waits for a person, a held-up ticket, an idle reviewer and a ticket waiting for acceptance hold none. A worker lets go of its slot when it reports `ready`, before that turn ends, so the review can take it. Even one slot runs work, review, repair and second review in turn. Reviews and repairs that are due take free slots before new tickets. While no slot is free they wait like a queued ticket: `waiting_for` is set on the ticket in `review`, no retry or repair attempt is spent, and nobody is notified. A review uses another eligible endpoint with room if there is one. Lowering a limit stops nothing that runs.

The account cap is optional. Missing or `null` adds no limit. A number applies independently to each account, counting profiles with the same provider and native source together. The endpoint cap applies only to its own profile. In `endpoint_load`, `soft_limit` reports the endpoint setting or, if absent, the global slots. `account_limit` reports the separate account cap or `null`. `reviewing` is how many of `running` are reviewers. Saving settings wakes the scheduler.

`paused` starts nothing new: running workers go on and still report, and the brain's `list` says dispatch is paused. A start that fails is retried from 2 s, doubling up to a minute, and the ticket shows why as `start_error` until it starts. A ticket whose endpoint cannot run it now (see `usable` below), or one planned before endpoints were required that names none, is not started at all: it stays queued with `blocked` saying why, is looked at again on every pass, and starts once the endpoint is usable or the person chooses another. A queued ticket is either *waiting* or *blocked*, never both. It only waits when a resource is busy: the endpoint's or the account's concurrency is full, every worker slot is taken (overall or in its requirement), native chat slots are full, or the endpoint's quota is below its reserve until it resets. That is not a failure: the ticket view carries `waiting_for` `{kind,endpoint?,used?,limit?,reason,position?}` (`kind` is `endpoint_slots`, `account_slots`, `global_slots`, `requirement_slots`, `native_chat_slots`, for a ticket with a `machine` those [below](#tickets-sent-to-another-machine), `switch_slot`, `review_first` (the free slots go to reviews and repairs that are due) or `quota_reserve`; `position` is its place in the line, from 1), `blocked` and `start_error` stay null, and it is not counted among what waits for the person and does not wake the brain. It starts by itself when the resource frees. What needs fixing (the endpoint is unusable, disabled, unavailable or its client missing, the base is wrong, the start failed) stays in `blocked` or `start_error`. `tendly_ticket` list and get return the same fields. `tendly_ticket` plan/add refuse a ticket without `endpoint_id` or with an unusable one; update refuses a client change without a new `endpoint_id`. Workers' reports go to their brain as one message once the brain is running and idle; a stopped brain is not started for them.

A worker that stops by itself holds up its ticket. Tendly looks at every worker turn that ends, at a worker client that exits or fails by itself (not one `idle_stop` intentionally put to sleep), on startup reconciliation after a restart (`stall::reconcile_after_restart`), and on each scheduler pass at running tickets whose current worker is no longer live (except dangling turns the watchdog can automatically resume once). It reads structured signals first: a `failed` turn and the client's `error` events, which every bridge emits (Claude Code's `is_error` result, Codex's turn error, Antigravity's failed `session/prompt`, Pi's `stopReason: "error"`). It then matches their words, and as a fallback the turn's last reply, against the rules in `crates/server/src/stall.rs`. The rules recognise quota (`Individual quota reached`, `usage limit reached`, `hit your usage limit`, `RESOURCE_EXHAUSTED`, `credit balance is too low`, …), rate limits (`rate_limit_error`, `429`, `too many requests`, …) and authentication failures (`invalid api key`, `please run /login`, `OAuth token has expired`, `401`, …). A reply counts only through the specific rules, only when it is at most 600 characters long, and only when the words appear in its first 80 characters, so a worker writing about quotas is not taken to be out of one. The reset time is read from `resets in 3h51m26s`, `try again in 2 hours 5 minutes`, `retry after 30 seconds` or Claude Code's `limit reached|<unix time>`. A turn the person interrupted is never treated as a stall. Any other non-live worker session on a running ticket (including after a server restart or process exit while waiting on a question) is marked `exited` and notifies the brain. When a waiting question's automatic `check` succeeds while the worker is gone, Tendly marks the check `met`, parks the automatic answer on the ticket, and automatically restarts a replacement worker in the same checkout (or notifies the brain if dispatch is paused or no eligible endpoint is available). A reply from the person or brain only marks a waiting question answered once delivered or queued to a live worker (never while `parked`).

A held-up ticket stays `running` and gets `stall`: `{kind,reason,detail?,session_id,endpoint_id?,resets_at?,since}`, where `kind` is `quota`, `rate_limit`, `auth`, `failed` or `exited`, and `reason` is one line such as `哈基米 pro 额度用尽，3h51m 后重置`. Tendly records a `blocked` report for the worker with that line as its summary and what the client said as its detail. Like any report, it puts the ticket in front of the person and goes to the brain, with a hint to restart. The worker is not reminded to report. A held-up ticket does not take a slot. For `quota`, `rate_limit` and `auth`, Tendly also holds the worker's endpoint. Until the reset time, or until 1 h (quota), 5 min (rate limit) or 30 min (auth) have passed when no reset time was given, no queued ticket starts on that endpoint. Such a queued ticket shows the hold as `held_endpoint`. The brain's `list` shows the holds as `held_endpoints`. Holds live in memory, and a turn that completes normally on the endpoint, or `DELETE endpoint-holds/:id`, ends a hold early. `stall` clears when the worker reports again, when a later turn completes normally, or when the ticket is restarted.

`restart` moves a started ticket to a new worker session: by default with the ticket's client, its endpoint while the client stays the same, and the endpoint's model. Changing clients requires a usable `endpoint_id` for the new client. If the old worker still runs, Tendly stops it. Tendly keeps the old session and its conversation, and it stays among the brain's `worker_session_ids`. The new session works in the same checkout: the same worktree, branch and base when the old one had a worktree, otherwise the workspace. Its first message is the ticket plus a note that it takes over from a worker that stopped and should start with `git status`, `git log` and `git diff`. The ticket's `session_id`, `provider`, `endpoint_id` and `model` move to the new session, and `restarts` records `{from_session_id,from_provider,from_endpoint_id,to_session_id,to_provider,to_endpoint_id,by,reason?,at}`. The brain does the same with `tendly_ticket` `{action:"restart",ticket_id,provider?,endpoint_id?,model?}`.

`brains` is what the sidebar's super agent entry shows: per brain, its tickets running, what waits for the person (a draft plan, a ticket in review unless only its running checks are left, a failed start, a worker that asks, is stuck or held up, waits for an approval), its open requirements, and the sessions it owns, which workspace lists leave out unless the person shows them. Brain creation takes no workspace. New brains run in a neutral directory under the Tendly data directory. Existing brain sessions keep their launch directories.

#### Super agent session management

- `PATCH /api/sessions/{id}` accepts `{"title":"New name"}`. A super agent can also rename itself with `tendly_session` using `{"action":"rename","title":"New name"}`.
- `GET /api/orchestrator/brains/{id}/impact` returns `active_tickets` (running and queued tickets) and `worktree_paths` (distinct worktree paths recorded on the brain and its associated sessions).
- `PATCH /api/sessions/{id}/archive` accepts `{"archived":true,"ticket_action":"continue"}` or `ticket_action: "cancel"`. The server returns 409 if there are active tickets and the action is omitted. The cancel action stops those workers. Archiving defers automatic report delivery to the brain. Send `{"archived":false}` to restore the session and resume delivery. The brain list returns active entries in `brains` and archived session IDs in `archived_brain_ids`.
- `DELETE /api/sessions/{id}` permanently deletes a super agent. It stops the workers before cascading deletion to requirements and tickets. Worker sessions, worktrees, branches and uncommitted changes stay on disk.

In `tendly_ticket plan`, `add` and `update`, `workspace` accepts a registered workspace name or id. Omission selects the only workspace when exactly one exists. Multi-workspace requests must name one and receive the available choices if they omit it. The ledger stores the resolved `tickets[].workspace_id`. Requirement-level `command` and `file` conditions accept `workspace` using the same rules and store its resolved id there. `depends_on` accepts a local ticket key or the id of a ticket in any requirement owned by the same brain.

The person's views of a requirement add to every ticket its `progress_note` (`done`, `current`, `next`, `findings`, `uncommitted`, `revision`, `session_id`, `updated_at`; null until its worker writes one with `tendly_report` `notes`) and to each ticket with a worker its `last_report` (on another machine the worker's own: what holds it up is in `stall` and `remote`), `unreported`, `activity` and `run` (while a turn is running: `{turn_started_at, tool}`, the tool's name only, never its input or command line), and once it has one its `verifier_session_id` and `verifier_activity`. The canvas pane kind `orchestrator` shows a brain (`metadata.brain_session_id`, which must have role brain) and optionally one `requirement_id`.

`progress` is computed from the ledger: `tickets` and `delivered` (not counting cancelled ones), `stages` (count per stage), `estimate` (0–1, the mean of stage weights draft/queued 0, running 0.35, review 0.75, delivered 1; an estimate by stage, not a measure of the work), `critical_path` (keys of the longest chain of undelivered tickets, first step first), `off_path` (undelivered tickets not on it), `acceptance` (`met`/`total` over the requirement's and its tickets' conditions) and `requirement_acceptance`.

Providers: `claude_code`, `codex`, `terminal`. Create records a stopped session and an immutable `endpoint_snapshot`; profile environment defaults plus explicit request overrides form the session's effective `environment` map. A new isolated/custom-profile session may override its model; native-reference profiles keep the native model setting. Start is idempotent for a running process. Stop is idempotent for an existing stopped session. Clients cannot PATCH runtime states. The UI calls start when the user opens/reopens a session, coalescing concurrent requests; ordinary view remounts never revive stopped sessions. End is a secondary, confirmed menu action. These lifecycle APIs remain available even though primary Start/Stop buttons were removed. Opening environment settings from the sidebar gear or pane menu only inspects configuration and never starts a session.

`POST /api/sessions/:id/launch-plan` is what `tendly resume <id>` runs: `{program,args,cwd,env,env_remove,title,provider,provider_session_id}` for continuing the session's conversation in a terminal of one's own, built by the same launch layer as an escape-hatch terminal (pinned configuration revision, checkout, endpoint, model, effort, permission and resume selector) without recording a session. Because `env` carries the endpoint's resolved key, it answers only connections from a loopback address, and takes `X-Tendly-Client: cli` (or `web`) plus the usual authentication. A session Tendly is running is refused with 409 unless `force=true`; a client session without a native conversation yet is refused with 409; a terminal session opens its shell in the session's directory.

`PATCH /api/sessions/:id {title}` changes the Tendly display title and returns the same session record. The session ID, workspace, native resume identity, conversation history and live process are unchanged. The title is propagated to every open canvas tab bound to that session. For a newly started or explicitly reopened isolated Claude Code session, Tendly also forwards the title as Claude Code's native `--name`; imported/native-reference sessions keep their original client-owned naming and history identity. Blank or oversized titles are rejected.

`ephemeral` marks a temporary session and can only be set at creation. Closing its
canvas window discards it — the one place where closing a view ends a process, allowed
only because the user opted in up front. A terminal goes with its tab at once; only a
conversation in the middle of a turn asks first. A restart clears temporary sessions
instead of leaving them as stopped records. The persisted layout keeps a temporary
window's pane, marked `metadata.ephemeral`, so a refresh keeps it open and closable; a
marked pane whose session is gone is dropped on load rather than resurrected.

`DELETE /api/sessions/:id` stops the session and removes the record, returning `{id}`.
It returns `409` for a permanent session: a session that was safe to keep can never be
destroyed by closing a window. Archive a permanent session instead.

`POST /api/sessions/:id/keep` promotes a temporary session to a permanent one and
returns the updated record. It is deliberately one-way — there is no request shape that
makes an existing session temporary, so the destructive path can never be opened on a
session the user has been treating as durable.

`handoff_source_id` optionally copies a source conversation into a new structured session. The server persists the history and includes up to 64 KiB of recent conversation text with the first message, using the same mechanism as endpoint changes. Tool output is excluded; `/clear` boundaries are respected.

`interaction_mode` is `"pty"` or `"structured"`. The HTTP default remains `pty` for backwards compatibility; the current Web client requests `structured` for new Agent sessions when the backend advertises it. Terminal cannot use structured mode. `/start` dispatches to the session's selected runtime; `?automatic=true` marks a start the client only implies (focusing a stopped chat), which is refused with 409 for a super agent, worker, reviewer or verifier while dispatch is paused. `/message {content}` is the legacy PTY input endpoint and rejects structured sessions; use the receipt-bearing conversation endpoint below instead.

The WebSocket only **attaches**; it never starts/restarts a process. Binary frames carry raw terminal data. Client text controls:

```json
{"type":"input","data":"..."}
{"type":"resize","cols":120,"rows":40}
```

Server text controls: `exit` with exit code, `gap` when output was lost, or `error` with message. A reconnect that names the process and last frame it drew resumes from the next frame while the bounded 1 MiB replay still holds it; otherwise the view is reset and redrawn from that replay. Session records/config directories persist across server restarts, not the live PTY. Input is capped at 64 KiB; sizes at 1000×500 cells.

The UI distinguishes backend process state from stream state and limits the WebSocket handshake to 8 seconds. A dropped or silent view is re-attached on its own with backoff (0.3 s up to 10 s, eight tries in a row), and a quiet one is probed with a ping every 15 s while the page is in front (`features/session-stream.ts`); after the last try it shows an explicit reconnect action. Only the view is retried: it never starts/stops a process or replays user input. Replaying terminal **output** on an explicit attach is separate from replaying input. In the observed macOS case, Node-run Vite fixed a Bun-run Vite proxy handshake timeout; the frontend runtime change did not require stopping the existing backend or sessions.

The unscoped `/api/pty/ws` and arbitrary state PATCH endpoints have been removed.

## Structured conversations

```text
GET  /api/sessions/:id/conversation
POST /api/sessions/:id/conversation/open
GET  /api/sessions/:id/conversation/speed -> {fast,supported,sent_fast,failed,busy,configuration_revision}
PUT  /api/sessions/:id/conversation/speed {fast,configuration_revision,ticket_id?}
POST /api/sessions/:id/conversation/message {id,content,configuration_revision?,target_ref?,mentions?}
POST /api/sessions/:id/conversation/steer   {id,content,configuration_revision?,target_ref?,mentions?}
GET  /api/sessions/:id/conversation/message/:message_id -> {id,state,delivery?,reason?}   (state: arrived, closed or absent)
POST /api/sessions/:id/conversation/message/:message_id/release -> the same
POST /api/sessions/:id/conversation/interrupt
POST /api/sessions/:id/conversation/model {model?,effort?}   (202; the client's answer follows as a `settings` or an `error` event)
POST /api/sessions/:id/conversation/approval {request_id,decision,answers?}
PATCH /api/sessions/:id/configuration {endpoint_profile_id,model?,effort?,confirmed:true}
WS   /api/sessions/:id/chat/ws
```

`open` returns a Session. It initializes or attaches the supervised bridge without sending a prompt. Explicitly opting in can convert a stopped/failed Agent PTY record to structured mode; it never takes over a running PTY. Ordinary chat WebSocket attachment only reads events and does not open a native process.

At most `native_chat_limit` native chat clients may run at once: 32 unless the person set another number in the scheduling settings (`PUT /api/orchestrator/settings`, 8–128; outside that range the save is refused, and a value written into `orchestrator.json` by hand is brought back into it before it is applied). The limit protects the host's memory and CPU, so it can be moved but not switched off; lowering it ends nothing that is running. A start past it answers 409 with the count and what it is made of: `At most 32 native chat processes can run at once (32 running: 18 working, 12 idle, 2 starting)`. A place belongs to a supervised client, not to the session record, and every way one can end gives it back: an initialization that times out, a client that cannot be started, one that exits or crashes by itself, a stopped session, and a cancelled or restarted ticket. A registration nothing stands behind any more — its supervisor ended, its process exited, or it named no process and has been starting for over two minutes — is released by the next look at the count instead of needing a server restart. `GET /api/orchestrator/settings` carries that same count as `native_chats:{running,limit,activity,released}`, where `activity` splits `running` into `starting`, `working`, `idle` and `waiting_for_approval`, `limit` is the limit in force, and `refused_secs_ago` is the seconds since a start was last refused for it (null when none was, or once a later start got its place). The ticket panel shows the count in the panel its slots open, and on its status line only from 80% of the limit on or within two minutes of a refusal. `native_chats` is read only: a `PUT` that sends it back is refused.

A native client does not exit when its turn ends, so helpers whose work is over are put to sleep instead of holding a place. Tendly stops, with a plain stop, a session it started for a ticket once it has been idle (no turn, no pending approval) for `idle_stop_minutes` (default 15; 0 turns all of this off): the worker of a delivered or cancelled ticket, and a reviewer or verifier whose ticket is in review, delivered or cancelled after it gave a verdict, with no review running, requested or waiting for a reviewer, no automatic repair round under way (blockers sent back to the worker and the loop not stopped: the same reviewer is meant to take the recheck), no verifier job queued and no acceptance command running. A worker of a ticket in review is never stopped, since automatic repair sends the blockers to it. Neither is a brain, a session of the person's own, or a helper something still waits on: a supervising agent's queued message, a routed message queued or parked for it or its ticket, or a question check still watching for it. When a start would be refused for the limit, Tendly stops eligible helpers in longest-idle order, including workers of running tickets that have been idle for two hours or more, until there is a place; only if that is not enough is the start refused as above (reviewer dispatch does the same before it gives up for the limit). The stopped session keeps its history and resumes like any other: the person opens it, the brain writes to its old `session_id`, or a verifier job reopens it; a later review can reopen its sleeping reviewer if its checkout and endpoint are available. Its record carries `stop_reason` (for example `Stopped automatically after 16 min idle; ticket A was delivered`) until its status next changes, and the ticket view carries it as `worker_stop_reason` and `verifier_stop_reason`; the brain is not told. A worker of a running ticket stopped this way does not hold the ticket up. `native_chats.idle_stop` gives the panel the wait in `minutes` (0 when off), how many finished helpers sit `idle` now, and `next_secs` until the first of them is stopped.

`message` requires a UUID `id` and 1–32768 bytes of nonblank text without NUL. It returns **202 Accepted**, not a guarantee that a model completed or even received the request. The UUID/content-hash receipt and user event are committed atomically before dispatch. An identical retry returns 202 without re-dispatch, including after restart or configuration switch; the same ID with different text returns 409. Dispatch failures remain visible and never cause automatic input replay. A caller must inspect the outcome before explicitly submitting different work with a new UUID. Only one active turn is allowed.

`message` and `steer` hold a new message to its `configuration_revision` at the moment of delivery, under the lock a configuration change takes: another revision is refused with 409 and nothing is dispatched. Deduplication comes first, so an ID the session already has stays a duplicate whatever has changed since. Without the field nothing is checked.

`GET message/:message_id` says what became of a message whose answer was lost, and only reads. `release` asks the same before its words go again under another ID: an ID that is `absent` is given up for good, so the original request is refused with 409 should it still arrive. Both answer for the messages sent from this session or to it, a super agent's chat for what the person wrote there to a ticket included; any other message is `absent`. After a handoff the successor also answers for what was written to its tickets and requirements in the chat it took over, but the predecessor not for what is written in the successor's. A message to a ticket stored before Tendly recorded the chat it was written in still counts as known to the predecessor, so that its words are not sent twice. A UUID names the same message in every spelling (case, hyphens), here and when it is sent.

Structured Codex chats start at Standard. The `speed` route changes the session's requested speed (`fast`) for the next new turn. A worker shares this setting with its current ticket. Pass `ticket_id` to reject a write if the ticket has moved. The ticket's `codex_fast` boolean can also be set during planning, editing and restart. A change of client or endpoint resets it unless explicitly selected for the destination. A same-endpoint restart keeps it. A speed saved with the worker while a restart is on its way stands. Leave `codex_fast` out to keep what the ticket has where it can go on; when that is dropped, the answer says why in `codex_fast_note`. A ticket with a `machine` is always Standard: `codex_fast: true` for one is refused (400) when planning, adding, editing and restarting, and one that moves to a machine loses its Fast with a `codex_fast_note`. Reviewers, new chats and follow-up tickets start separately.

`conversation/model` changes the running client. `effort` is a level, or an empty string to take the session's own depth away: the session goes back to its endpoint's `effort` as it is now, or to the client's own default where the endpoint sets none. The `settings` event that confirms it has `effort_default: true`, with the level in effect as `effort` when the client says it, and the session's `endpoint_snapshot` keeps the choice (`effort_default: true`), so a restart follows the default as well. A session that was started with its endpoint's depth and never changed has no `effort_default`.

Fast requires a client with verified per-turn support (Codex 0.167 or later) and a model advertising the Fast priority tier. The active client checks its own catalog before sending `turn/start` with `serviceTierForTurn` set to `priority` or `default`. Steering leaves the running turn alone. While checking, `supported` can be null. The `sent_fast` field describes the latest turn request in this process and is null before dispatch. A failed Fast turn sets `failed`. Codex does not report actual billing in this reply. [Fast can use more allowance or credits](https://developers.openai.com/codex/speed/) and is independent of reasoning effort.

In a super agent's conversation, `mentions` lists up to four tickets or requirements (`ticket:<uuid>`, `requirement:<uuid>` or `{kind,id}`) the message is about; `target_ref` alone still picks the recipient. Each must be in that brain's ledger (404 otherwise; 400 for more than four, another kind of object, or any other conversation). The server names them from the ledger, stores that snapshot with the message (`mentions` on its conversation event and its message event, no migration), and puts a `Tendly refs:` header ahead of the text the recipient's client reads (`- ticket:<uuid> KEY "title" · stage · in requirement:<uuid> "title"`); a `/command` goes without it.

Message, interruption and approval acknowledgements have a JSON body: `{accepted:true,id:string|null,duplicate:boolean}`. A message receipt uses its submitted UUID, so a manual retry can confirm an already-accepted message even after its display event was trimmed. It does not claim model success. The Web client also pins `configuration_revision` on each send/retry; a stale revision returns 409 before a new dispatch, preventing another window's configuration change from redirecting an old draft. Already-accepted identical receipts remain acknowledgeable without dispatch regardless of the current revision. API clients should send the revision from the session record as well.

`restart` ends a chat session's client and starts it again on its endpoint's current configuration, continuing the same native conversation (the client's resume ID). It pins the endpoint as it is now -- environment, proxy, address, key, permission mode, and the context window set for it -- while the session keeps its own model, reasoning depth and the environment values it set over the endpoint's. While a turn runs it waits for the turn to end (`queued`); `immediate` cuts the turn instead. A session that is being started and has not got its task yet gets the task first and restarts when the turn of that ends (`queued`, with `immediate` too). It is refused (409), never replaced by a fresh conversation, when the conversation cannot be continued: a terminal session, a conversation whose client never named its native session, or an endpoint that now points at another client home. `GET` lists what a restart would change for a running client (`environment`, `proxy`, `endpoint`, `context_window`); the session header shows it as "endpoint settings changed, restart to apply". The conversation records a `restarted` event.

`interrupt` returns 202 and forwards a native turn interruption; it is not session shutdown or a pause/resume implementation. To terminate the supervised process, use the separately confirmed session end action (`POST /sessions/:id/stop`).

`approval` returns 202 after queueing a response to a currently pending native request. `decision` must be one of that request's offered `accept`, `decline`, `cancel` choices; expired/unsupported decisions return 409. `answers` maps question IDs to arrays of selected/free-text answers. Native rules remain authoritative: Tendly does not grant session-wide permissions or silently accept unsupported interactions. Validation failures do not settle the native request. Do not infer model completion from approval submission. A ticket worker's or verifier's session is fully trusted (`docs/permission-boundary.md`): an ordinary permission request its client still makes is granted by Tendly at once and appears in the transcript as an `approval` event with `automatic: true`, which is never pending and cannot be answered — answering one returns 409. A request the client itself marks as one no automatic approval may answer (Claude Code's `classifier_approvable: false`, Codex's `kind: "humanCommand"`) stays a normal pending approval for the person.

HTTP conversation responses and the first WebSocket message use:

```json
{"type":"snapshot","mode":"structured","running":true,"events":[],"truncated":false}
```

The WebSocket then emits sequenced stored events. Subscribe-before-snapshot plus monotonic `seq` lets clients ignore duplicates. A lagged consumer receives a replacement snapshot rather than silently missing output. The socket is a read-only event transport (plus Ping/Pong); messages, approvals and interruptions use HTTP mutation routes.

Event bodies are listed below; persisted events also have `seq`:

```ts
{ type: "ready"; native_session_id?: string; commands?: string[] }
{ type: "message"; id: string; role: "user" | "assistant"; text: string; delta?: boolean }
{ type: "tool"; id: string; name: string; status: "running" | "completed" | "failed"; text?: string }
{ type: "approval"; id: string; title: string; text: string; choices: string[];
  questions?: Array<{ id: string; header?: string; question: string;
    options: Array<{ label: string; description?: string }>;
    multiSelect?: boolean; isSecret?: boolean; isOther?: boolean }> }
{ type: "approval_resolved"; id: string }
{ type: "turn"; id?: string; status: "running" | "completed" | "failed" | "interrupted" }
{ type: "usage"; input_tokens?: number; output_tokens?: number; context_tokens?: number; context_window?: number }
{ type: "error"; message: string }
{ type: "exit" }
{ type: "configuration"; id: string; profile_name: string; text: string }
```

`delta:true` appends assistant text; `delta:false` replaces that message's text. Tool text and usage are snapshots, not values to add repeatedly. `configuration` is generated by the backend, not a native CLI event. The bridge emits initial `ready` without a native ID when none exists; a later ready event records the native session ID. Bridge stderr is not forwarded. Text fields are bounded at 64 KiB with a truncation marker, and final serialized Node output frames at 192 KiB. Rust accepts at most 256 KiB per event before its own validation/persistence.

A usage field that is absent was not reported: a client that has no count yet sends none, and it is never filled in with a zero. `context_tokens` is the prompt size of one request (input plus cache reads and writes), so it is the share of `context_window` a session is using; `context_window` is only what the client stated for the model it ran, and a page marks a window the client assumed (Claude Code answers 1M for a model it does not recognise) rather than read. Claude Code states usage per message, so its adapter reads the prompt from the `message_delta` of a gateway that counts only when the stream ends, and passes on nothing when neither it nor the assistant message carries a reading.

SQLite schema 9 keeps a recent 2,000-event / 8 MiB display window. Latest control anchors and up to 32 unresolved approval cards are retained separately and merged back by sequence, so the complete snapshot may exceed that window. A truncated history is explicitly marked. Submission receipts retain UUIDs and SHA-256 content hashes, not a second permanent plaintext prompt copy, and remain available to prevent replay after display-window trimming. Transcript text itself may contain sensitive user/native output; protect the database and its backups.

### Confirmed configuration changes

`PATCH /sessions/:id/configuration` requires `confirmed:true`, a profile from the same CLI — usable when it differs from the current one; `endpoint_profile_id:null` only keeps a session that has no endpoint (one loaded from the client's own history, or made before endpoints were required) as it is, and is refused for a session that has one — and optional model/effort overrides only where supported. A running PTY is rejected. Structured sessions must have no active turn or unresolved approval; the old bridge is stopped before switching. Native-reference profiles keep their original model and reasoning settings.

The transaction resets the native conversation/history association, increments `configuration_revision`, and replaces the effective environment with the new profile's defaults (or empty defaults). Generated isolated configuration lives in the new revision's directory, not the old credential home. Earlier UI history and receipts remain, but are not sent to the new endpoint; the next explicit message starts a fresh native context. No account is switched silently, and this endpoint does not start a new model turn.

Already-imported native history currently supplies CLI resume context only. The structured API **does not backfill its older full transcript**. See [the implementation boundary](structured-agent-ui.md).

## Load native history

```text
GET  /api/native-history/sources
GET  /api/workspaces/:id/native-history?source_id=codex-default
POST /api/workspaces/:id/native-history/import
     {source_id,native_id,confirmed_original_config:true,environment?}
```

Sources are server-configured, not arbitrary client-supplied paths. Default IDs are `codex-default` and `claude-default`. Source views return `{id,provider,label,path,available}`. Listings return `{items:[{id,provider,title,cwd,updated_at,imported_session_id}],truncated}`. Search is fuzzy matching on these loaded metadata fields, not transcript search.

Codex uses native app-server `thread/list`; Claude's saved sessions are read directly from its configuration home for the exact workspace directory. No inference, native resume or account copying occurs during listing/import. Import revalidates source membership and canonical workspace path, is idempotent, and requires explicit original-configuration confirmation. Optional `environment` sets explicit overrides for a newly imported record. Omitting it preserves the effective map of an existing import; passing a different explicit map returns 409 without changing that session. An empty object is an explicit map, not equivalent to omission. The UI omits the field when no history overrides are entered.

The imported stopped session has `native_source_id`, `provider_session_id` and its explicit `environment`; its pinned configuration path is internal and excluded from session JSON. PTY opening uses `codex resume ID` or `claude --resume ID` with the original native configuration, without adding permission/model/endpoint overrides. Structured mode adapts the original client to stdio transport; Codex calls `thread/resume` only for the first explicit message. Explicit environment overrides affect the child process, not native configuration files. Changing the source directory fails closed rather than applying another account to the old association. This links a saved native context, not an external live PTY, and older full message bodies are not yet imported into the structured Web transcript. SQLite schema 3 added the association; schema 6 adds environment maps with empty defaults.

Tendly reads all of this itself, without Node.js. Reading has time, output and page limits, and returns explicit unsupported-client errors. See the [Codex app-server API](https://developers.openai.com/codex/app-server/).

## Explicit environment overrides

`EndpointProfile.environment` is a template; `Session.environment` is the effective explicit map, not a snapshot of the host environment. Both return `{}` for migrated records without overrides. The map has this JSON-compatible shape:

```ts
type EnvironmentValue =
  | { kind: "literal"; value: string }
  | { kind: "secret_ref"; reference: string }
  | { kind: "unset" };
type EnvironmentOverrides = Record<string, EnvironmentValue>;
```

New sessions merge profile defaults first and request overrides second, validate the combined result, and snapshot it. Later profile changes do not alter that effective map. The original endpoint snapshot remains unchanged when session environment settings are edited.

`PATCH /api/sessions/:id/environment {environment}` requires a complete map and **replaces**, rather than merges, the existing effective map. Saving is permitted only for `stopped` / `failed` records whose runtime is not live. The handler shares the start/stop operations lock and checks persisted status again during the update; conflicts return 409. It never starts/stops/restarts a process. The sidebar settings gear and pane menu can open this editor without opening/launching the session; live sessions can inspect it read-only.

The native/custom/history launch builders receive this overlay after constructing the base launch configuration:

- `literal` assigns the exact string without shell expansion. `$PATH`, `${NAME}`, `~` and command-looking text remain literal environment contents. Plain values are stored in local metadata and returned to the editor: they are **not a secret store**.
- `secret_ref` accepts only `env:TENDLY_SECRET_` followed by one or more uppercase ASCII letters, digits or underscores. The backend resolves that reference only at launch. Missing or invalid resolved values fail launch without returning the value. References, not their resolved secrets, are persisted and exposed through the API.
- `unset` removes the variable from the child launch environment. It differs from deleting an override: deleting a new-session override reveals the profile default, while deleting an entry from an existing session's replacement map leaves the base launch environment to apply. Native config files may still supply their own settings according to the CLI's precedence.

Validation is shared by profile, session, import and launch paths:

- At most 64 entries and 64 KiB of serialized JSON. Keys match `[A-Za-z_][A-Za-z0-9_]{0,127}`. Literal and resolved secret values are at most 8192 UTF-8 bytes, with no NUL.
- Reserved keys, case-insensitively: `HOME`, `USERPROFILE`, `PWD`, `OLDPWD`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `CLAUDECODE`, and every `TENDLY_*` key. A secret may be referenced from that namespace, but an override cannot assign to it.
- Key names containing `TOKEN`, `SECRET`, `PASSWORD`, `PRIVATE_KEY`, `API_KEY` or `AUTHORIZATION` reject literal values; use `secret_ref` or `unset`. `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and names ending in `_BASE_URL` also reject literal URL user information. Detection is case-insensitive. Do not put other credentials into benign-looking literal keys; validation is not a general secret detector.
- Invalid keys/value variants are rejected rather than interpreted as shell code. Profile defaults plus session overrides must satisfy limits after merging as well as individually.

Inheritance means the **backend process's environment**, subject to the existing native/isolated-account filtering and explicit removals. Tendly does not expose or persist that inherited environment, source shell rc files, import another terminal's aliases/functions/temporary exports, or reconstruct the unrecorded environment of an old history entry. Native source files are never rewritten by this API, and their precedence remains native-client behavior. Tendly's secret-reference namespace and access token are removed from child inheritance except for the explicitly resolved destination variable.

Optional interactive Terminal sessions still follow their shell's own startup-file behavior; that is separate from Tendly importing or reconstructing a native-history environment.

SQLite schema 6 adds `environment` JSON columns with `{}` defaults without rewriting old endpoint snapshots or moving credentials. `/api/health` advertises `session_environment`; clients must disable editing and avoid these payload fields/routes if the capability is absent. A newer frontend does not upgrade a running older backend. Enabling the API on that deployment requires an orderly backend upgrade/restart after preserving or ending active sessions; a frontend refresh must not terminate them.

## Files

`GET /api/host/directories?root=0&path=relative/folder` browses configured host locations for the workspace picker. It returns roots, current absolute/relative path, parent and directory entries only. Protected directories, traversal and symlinks are rejected. `TENDLY_BROWSE_ROOTS` limits the picker; manual registration remains a trusted-admin workflow, not an OS sandbox.

```text
GET /api/workspaces/:id/files?path=src
GET /api/workspaces/:id/file?path=src/main.rs
PUT /api/workspaces/:id/file?path=src/main.rs {content,expected_version}
GET /api/workspaces/:id/asset?path=assets/preview.png
WS  /api/workspaces/:id/files/ws
```

The files socket reports changes on disk so the tree and open files follow edits made outside the browser. It is read-only (plus Ping/Pong). The first message is `{"type":"ready"}` once the host watches the workspace, or `{"type":"unavailable","message":...}` when it cannot (for example an exhausted inotify limit), after which the socket closes and clients fall back to polling. Changes arrive in batches of about 200 ms as `{"type":"changed","paths":["src/app.ts"],"git":false}`. `paths` is `null` when anything may have changed, such as an overflowing batch or a lagged reader. `git` means repository metadata moved, so status may differ. Protected paths, `.git/objects`, lock files and dependency or build directories (`node_modules`, `target` and similar) are not reported. All sockets for one workspace share one watcher, which stops with the last of them.

Text replies: `{path,content,version}`. Existing-file writes require the last-read version and return 409 on conflict. Creates omit the version. Files are atomically replaced; application writes are serialized. Independent host processes can still modify files.

Paths are relative to the registered workspace; traversal and outward symlinks are rejected. Repository/private CLI metadata are protected. Media uses Range/HEAD support through the file service and a sandbox CSP. Browser codec support still applies.

## Git

```text
GET  /api/workspaces/:id/git/status
GET  /api/workspaces/:id/git/diff?path=src/main.rs&staged=false
POST /api/workspaces/:id/git/stage   {paths:["src/main.rs"]}
POST /api/workspaces/:id/git/unstage {paths:["src/main.rs"]}
POST /api/workspaces/:id/git/discard {paths:["src/main.rs"]}
POST /api/workspaces/:id/git/apply   {path,patch,cached?,reverse?}
POST /api/workspaces/:id/git/commit  {message:"...",amend?}
POST /api/workspaces/:id/git/ignore  {path}
POST /api/workspaces/:id/git/init

GET  /api/workspaces/:id/git/log?rev=&path=&all=&skip=&limit=
GET  /api/workspaces/:id/git/commit/detail?rev=&stash=
GET  /api/workspaces/:id/git/commit/diff?rev=&path=&original_path=&untracked=

GET  /api/workspaces/:id/git/branches
POST /api/workspaces/:id/git/switch  {branch,create?,start_point?,detach?,stop_sessions?}
POST /api/workspaces/:id/git/merge   {rev,no_ff?,squash?}
POST /api/workspaces/:id/git/rebase  {rev}
POST /api/workspaces/:id/git/cherry-pick {rev}
POST /api/workspaces/:id/git/revert  {rev}
POST /api/workspaces/:id/git/reset   {rev,mode:"soft"|"mixed"|"hard"}
POST /api/workspaces/:id/git/operation {action:"continue"|"abort"|"skip"}
POST /api/workspaces/:id/git/resolve {path,side:"ours"|"theirs"}

GET  /api/workspaces/:id/git/remotes
POST /api/workspaces/:id/git/remotes        {name,url}
POST /api/workspaces/:id/git/remotes/edit   {name,to?,url?}
POST /api/workspaces/:id/git/remotes/remove {name}
POST /api/workspaces/:id/git/fetch {remote?}
POST /api/workspaces/:id/git/pull  {mode?:"merge"|"rebase"|"ff-only"}
POST /api/workspaces/:id/git/push  {remote?,branch?,set_upstream?,force?,tag?,delete?}

GET  /api/workspaces/:id/git/stashes
POST /api/workspaces/:id/git/stashes       {message?,include_untracked?,keep_index?,paths?}
POST /api/workspaces/:id/git/stashes/apply {index,hash,pop?}
POST /api/workspaces/:id/git/stashes/drop  {index,hash}
GET  /api/workspaces/:id/git/tags
POST /api/workspaces/:id/git/tags        {name,rev?,message?}
POST /api/workspaces/:id/git/tags/delete {name}
```

Status includes `branch`, `files[{index,worktree,path,original_path?}]`, optional ahead/behind counts, `upstream` (`origin/main`) and `operation` when a merge, rebase, cherry-pick or revert stopped part-way. Branches add `local` and `remote` with each tip's hash, subject, date and, for local branches, upstream and ahead/behind. Diff supports staged, deleted and untracked files. No shell interpolation, external diff or textconv; output is bounded at 8 MiB per command and timeouts are enforced. Git hooks/signing remain native for explicit commits. No editor is ever opened: continuing an operation keeps the message Git prepared.

Every revision, branch, tag and remote name is checked by Git (`rev-parse --verify`, `check-ref-format`) before use, and nothing shaped like an option reaches a command line as one. Remote URLs using `ext::` or `fd::` are refused. `apply` takes one hunk of a diff the client showed, for exactly one named file. Merge, rebase, cherry-pick, revert, pull, stash apply and continue return `{conflicts,message}`: conflicts are an outcome, not an error, and the conflicted files appear in status to resolve. Stash apply and drop name both the index and the hash the client saw, and are refused if the stash list moved. Fetch, pull and push use the host's Git credentials (SSH agent or credential helper); with prompts disabled, a remote that needs a password fails with Git's message instead of waiting.

## Checkouts and isolated tasks

```text
POST /api/sessions/:id/checkout {branch?,create?,path?}          (move by hand)
POST /api/sessions/:id/checkout {isolated:true,branch?,base?}    (isolated task)
GET  /api/sessions/:id/task
GET  /api/sessions/:id/task/diff?path=
POST /api/sessions/:id/task/merge {squash?,message?,confirm}
POST /api/sessions/:id/task/close {discard?,confirm}
```

A session works in the workspace directory or in a Git worktree of the same repository beside it (`<repo>.worktrees/<branch>`), recorded as `checkout_path`/`checkout_branch`. Moving a session stops it if it is idle and starts a new native context there; a turn in progress refuses. A move by hand goes to the branch's existing checkout -- the workspace directory, or a worktree other sessions may share -- or makes a worktree.

`isolated:true` is the one way to a directory nobody else uses: a **new** worktree on a branch checked out nowhere else, named `branch` or, when absent, `tendly/<title>` (numbered on when taken; a piece of the session id when the title spells nothing). A new branch starts at `base`, a local branch, by default the one the session is on. A branch already checked out anywhere -- the workspace directory's included -- is refused with 409. The session records `checkout_base`; any later move by hand clears it.

`worktree_setup` on a workspace, `{copy:[relative paths], command?}` or `null`, is set only by the person. When Tendly makes a worktree for a session, each `copy` path present in the workspace directory is copied in (as a clone on APFS and reflink file systems), then `command` runs in the worktree through the user's shell (`TENDLY_SHELL`, else `$SHELL` as a login, interactive shell) with `TENDLY_WORKSPACE_ROOT`, `TENDLY_WORKTREE` and `TENDLY_BRANCH` set, stdin closed, a 20-minute limit and Tendly's own secrets removed from its environment. Progress is one conversation event, `{type:"setup",id,status:"running"|"completed"|"failed",copy,command,log?}`, sent again under the same id when it ends, with the last 16 KiB of output. Starting the session's client waits for the setup; a failed setup does not keep it from starting.

`task` reports `{branch,base,worktree,ahead,behind,uncommitted,files[{path,added?,removed?,untracked?}],files_truncated,base_checkout,base_is_workspace,upstream,compare_url,preparing,confirm?}`; `files` and `task/diff` cover everything since the merge base, committed or not (untracked files are listed, not diffed). `merge` requires an idle session and a clean worktree. It checks with `git merge-tree` first and refuses conflicts with 409 before anything changes. Where the base is checked out it merges there (`--squash` plus a commit with `message`, default the session title, when `squash`; a squash refuses if changes are staged there); where it is checked out nowhere it writes the merge from trees alone and moves the base ref only if it has not moved. Then, like `close`, it removes the worktree and branch, moves the session (and any other stopped session bound there) back to the workspace directory and archives it. `close` without `discard` refuses while commits or uncommitted changes are not on the base. Both refuse, before anything is merged or removed, a worktree that is no longer on the task's branch, one with another checkout or a workspace in it, and one that is not what `confirm` from `task` was given for, or a request without it ("Deleting a worktree by hand"). `confirm` is compared again right before the worktree goes. Discarding a temporary isolated session removes its worktree and branch only when they hold nothing.

### Deleting a worktree by hand

```text
POST /api/workspaces/:id/git/worktrees/remove   {path,confirm,force?}   -> branches
GET  /api/workspaces/:id/git/branches/cleanup
POST /api/workspaces/:id/git/branches/cleanup   {branches:[...],confirmed?:{base,worktrees:{<branch>:path|null}}}
```

`remove` deletes the directory and keeps the branch. A running session refuses it; stopped sessions bound there move back to the workspace directory. `force` only gives up uncommitted and untracked files. Forced or not, it is a 409 and nothing is deleted when:

- **Something else is inside**: another worktree of the repository, a workspace's directory, or any other Git checkout anywhere in it, build output and ignored directories included. The message names the path. A checkout is a directory with a `.git` directory, link, or file that starts with `gitdir:`, or a bare repository; so an initialized submodule counts (its commits may exist only there; `git submodule deinit` first), and one that was never initialized does not. A directory that cannot be read counts as well.
- **`confirm` is missing or no longer fits.** It is the entry's `confirm` in `GET worktrees/cleanup`, and changes with the worktree's Git directory, the directory's identity (device and inode; creation time on Windows), its branch and commit, the name, size and time of every changed, untracked or ignored file, and the mode and object ID each changed file has in the index. Build output (`REBUILDABLE`) that Git ignores is left out, and so is a directory of such a name inside another ignored one; a file or link of that name is not. After this 409 the list is read again and the person asked again; it is never retried by itself.

The worktree is claimed as in a cleanup while this goes on, and the search of the disk, which can take seconds in a big one, holds no shared lock. `confirm` is computed again after that search, right before `git worktree remove`. What remains is the moment between the two, and the time Git itself takes to delete: something another program writes into an ignored directory just then goes too, and so does a checkout made inside build output after the search passed it.

`branches/cleanup` applies the same checks to the worktree of each merged branch and also leaves one with ignored files other than build output, named in its `reason`, or with changes hidden from Git (assume-unchanged, skip-worktree), and any branch that got new commits meanwhile. A branch or worktree that belongs to a ticket between two machines is not listed, and is skipped with the `reason` when asked for; the other branches are cleaned up as asked. For a ticket this machine sent out that holds until its run is over, also when the ticket was cancelled or another worker took it over, while `branches/delete` and `worktrees/remove` allow those. For a ticket run here for another machine it holds on the same terms as those two.

`confirmed` is what the person was shown: `base` from the `GET`, and for every branch in `branches` its `worktree`, or `null` for none (a branch left out is a 400). It is compared before anything goes. If the base is another, or a branch has a worktree it did not have or at another path, the answer is 412 and nothing is deleted; the page reads the list again and asks again. A confirmed worktree that is gone by then is no such change: less goes than was confirmed, and the branch is checked as ever. Each branch's worktrees are looked up again when its turn comes, and one with a worktree that was not confirmed is skipped with a `reason`. Without `confirmed`, as an older page asks, no branch with a worktree is deleted. An older server answers 422 to the field and deletes nothing; the page says to update it and does not ask the old way. Paired machines do not pass this route on (`permitted` in `peer_proxy.rs`), so it is always a page and its own server.

Deleting an isolated session does the same checks as a clean-up, also that the worktree is still on the session's branch and has no commit past its base, and leaves the worktree and branch if any fails; so one with a copied `.env` stays.

### Worktree cleanup

```text
GET  /api/workspaces/:id/worktrees/cleanup
POST /api/workspaces/:id/worktrees/cleanup {paths:[...],mode:"artifacts"|"worktree"}
```

A ticket's worktree is recorded when Tendly makes it (`ticket_worktrees`, migration 0050, plus the record's id in the worktree's own Git directory). Only a recorded one is ever cleaned up by itself; the repository's own checkout, worktrees made by hand and arbitrary paths never are. A ticket's worktree from before the record is listed with the reason `legacy` and goes only through this `POST`, by the same rules. When a worktree cannot be recorded the ticket starts all the same, and the worktree is treated as an old one.

Once the ticket is delivered or cancelled:

1. No uncommitted change and no commit past where it started: the worktree is removed at once. Its branch stays, as always. `git/cleanup` lists it with the other merged branches.
2. Otherwise only build output goes: directories named `target`, `node_modules`, `__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `.turbo` or `.gradle` (`REBUILDABLE` in `worktree_cleanup.rs`) that Git ignores as a whole and that hold no tracked file and no other Git checkout, of any repository.
3. Three days after the ticket ended or after its commits were first found safe, whichever is later, with every commit on a remote-tracking branch or in the base the ticket started from (merged, rebased or squashed; another branch does not count, and neither does a base that is gone), the worktree is removed and the local branch stays.

`status` is `in_use` (nothing is touched), `removable`, `artifacts_only` or `needs_decision` (only build output may go). `reasons` says why:

- `in_use`: `session_running`, `preparing`, `ticket_active` (any stage but delivered or cancelled), `review_open`, `needed_by_ticket` (an open ticket depends on it, follows it up or starts from its branch), `workspace_root`, `nested_worktree`.
- `artifacts_only`: `waiting_period`; `auto_at` is when the worktree goes by itself.
- `needs_decision`: `uncommitted_changes`, `untracked_files`, `hidden_changes` (assume-unchanged or skip-worktree files), `local_commits`, `ignored_files` (other than build output, such as `.env`; `ignored_files` on the entry lists up to 20 names, never contents), `git_operation`, `branch_changed`, `locked`, `unsafe_path` (a symbolic link on the way), `not_managed`, `missing`, `check_failed`, and `nested_worktree` again when a checkout is inside build output.
- `legacy` may accompany any of them.

`GET` answers `{worktrees:[{path,branch,ticket,sessions,size_bytes,reclaimable_bytes,status,reasons,auto_at,ignored_files?,confirm?}],reclaimable_bytes,measuring}`. `confirm` is for deleting the entry by hand; it is absent while a session runs there or the worktree could not be read. Sizes are measured in the background and kept for 30 minutes; they are `null`, with `measuring: true`, until known. `POST` answers `{results:[{path,outcome,freed_bytes,reason}]}` with `outcome` `removed`, `artifacts_removed` or `skipped`. It never forces. `removed` counts the whole worktree in `freed_bytes`. `artifacts_removed` has a `reason` when something that was asked for stayed: some of the build output, or with `mode: "worktree"` the worktree itself. Besides the reasons above, a path may be skipped as `not_a_worktree`, `main_checkout`, `no_artifacts`, `changed` (different files or build output than a moment before) or `failed` (tried again later). Discarding changes on purpose stays with `git/worktrees/remove` and its `force`.

The first look that finds a recorded worktree's commits pushed or merged notes the commit and the time (`saved_commit`, `saved_at`); commits that are not safe, or other ones, start the time over. Tendly may first look up to 6 hours after a push, so the worktree can stay that much longer. A `legacy` one has no such note and goes by the ticket's end.

Each worktree is claimed first, in memory: until it is done no session starts there or moves there, and every request that names it is a 409. It is then measured, checked in full a last time, and what may go is deleted where it is, following no link: build output first, each directory only after it was searched for other checkouts and the worktree, the ignore rule and tracked files were checked once more, then, after the same full check again, the rest by `git worktree remove` without force, which refuses changed and untracked files itself. Nothing is renamed or set aside, no other worktree is touched, and no shared lock is held meanwhile. A deletion that stops halfway leaves part of a build directory, which goes next time. Should Git itself fail halfway through removing the rest, what is left has nothing that is not on the branch, and Tendly leaves it to the person.

Accepted, and not guarded against: between the last check and the deletion there is a very short time in which a program other than Tendly may write into an ignored directory, or replace a directory on purpose. Tendly's own sessions and operations are kept out.

Tendly looks 5 minutes after starting and every 30 minutes, one worktree at a time and only at finished tickets'. A failure is logged and tried again an hour later. Its own runs and `tendly_worktree` clean only worktrees whose record and id in the Git directory agree. The record stays when a worktree is removed, and a `legacy` one gets its record and id before anything of it is deleted (if they cannot be written nothing is; if the removal then fails it is a recorded one, tried again by the same rules), so one made by hand at the same path later is `not_managed`, whatever sessions were bound there. A session whose worktree was removed keeps its conversation and its binding, so it is refused a restart instead of going on in the workspace directory.

## Profiles

```text
GET    /api/endpoint-profiles   -> [profile + {usable, reason, reason_text}]
POST   /api/endpoint-profiles {name,provider,endpoint_url?,model?,effort?,permission_mode?,secret_ref?,environment?}
GET    /api/endpoint-profiles/:id
PATCH  /api/endpoint-profiles/:id
DELETE /api/endpoint-profiles/:id
POST   /api/endpoint-profiles/discover-models <profile fields>
POST   /api/endpoint-profiles/:id/models
POST   /api/endpoint-profiles/:id/availability/retry
GET    /api/host/native-configurations
POST   /api/endpoint-profiles/import-native {source_id,name?,confirmed_shared_config:true}
```

PATCH supports null to clear optional scalar fields; `environment` must be an object and `{}` clears its defaults. Provider type cannot change in place. Deleting an ordinary template preserves existing session snapshots. A profile owned by the official-account manager cannot be independently deleted into a dangling account association.

`host/native-configurations` returns server-configured sources `{id,provider,label,path,available,config_env}`. An available source has a canonical `path` and can be referenced; it does not mean authentication is valid. The import operation returns 200 and an `EndpointProfile` with `native_config: {source_id,config_dir,config_env}`. The directory and its original launch context are pinned by the server. `config_env: null` means the native directory variable stays unset; a string preserves the original absolute directory environment value, including spelling. This is path metadata, not a credential. Relative directory variables are rejected. The import request accepts a source ID, optional display name and confirmation, not arbitrary paths, native directory-environment context or credential/configuration contents. Import is idempotent for provider/source/directory/environment context and does not start a client or read credentials.

`GET /api/endpoint-profiles` adds to each profile whether it can start a session now: `usable`, and when not, `reason` (`no_key`, `incomplete`, `signed_out`, `quota_exhausted`, `balance_exhausted`, `catalog_auth_rejected`, `turn_auth_rejected` or `model_unavailable`) and an English `reason_text`. `tendly_list endpoints` carries the same three fields. There is no default endpoint: creating an agent session (`POST /api/workspaces/:id/sessions`) or a super agent without `endpoint_profile_id`, with another client's, or with one that is not usable is a 400 that says why; a terminal session takes none. Creating a session or super agent, or switching a session to another endpoint, records it as the client's `last_endpoint_profile_id` in `GET /api/preferences`, which the forms preselect while it is usable; `PUT /api/preferences` keeps it when not sent. A 0.1.140 `endpoint_profile_id` preference is read once and turned into `last_endpoint_profile_id` if still usable, else dropped.

For these native-reference profiles, PATCH allows only `name` and `environment` (either or both). Direct endpoint, secret, model, effort, alias, proxy and permission fields remain rejected; `permission_mode` remains `native`. The optional environment template is a process-only overlay, not an edit to source settings. New sessions still use `endpoint_profile_id`, but model and effort overrides are rejected. The binding and environment defaults are snapshotted in the session; source settings themselves are **live** and are not copied. Provider/path/native-directory-environment-context changes fail closed at creation and launch. The original CLI keeps the referenced `CODEX_HOME`/`CLAUDE_CONFIG_DIR` value or its original absence. A fresh context does not receive login/model/permission-policy overrides; structured mode adds transport/control flags, and an established session may resume by its recorded native ID. Removing an ordinary host reference preserves existing snapshots and source files; managed-account profiles cannot be independently unlinked. SQLite schema 4 added native references; schema 6 adds environment maps, and schema 9 adds reasoning-effort defaults while preserving older profiles and snapshots.

Profiles additionally accept `proxy_url?: string|null` and `model_aliases?: {alias: actual_model_id}`. Model alias resolution is one step and never translates provider protocols. Proxies support HTTP/HTTPS; inline credentials and SOCKS are rejected. SQLite schema version 2 migrates profiles without changing existing session snapshots.

For a saved profile, `POST /api/endpoint-profiles/:id/models` bypasses the catalog cache and records authentication outcomes. `POST /api/endpoint-profiles/:id/availability/retry` clears turn refusals and rechecks any outstanding catalog authentication refusal. A successful retry returns 204. The profile list exposes `availability_retry` when saved connection or model evidence can be retried.

`discover-models` accepts unsaved profile settings and returns `{models:[{id,name,efforts?}],source_url,has_more}`. `efforts` is present only when the source advertises supported reasoning levels. Native Codex without a custom endpoint/key reference uses its isolated app-server catalogue (`codex://model/list`). Custom endpoints call their models API; credentials are resolved on the server, redirects are disabled, timeout/body limits apply, and no inference is requested. Claude Code's known native effort vocabulary is available in its picker; Codex choices remain model-catalog driven.

`probe-models` is the only route that runs inference, and only because a person pressed a button: `POST {profile: <same draft fields as discover-models>, models: [id, …]}` returns `[{model,status,latency_ms?,detail?}]` in the order asked. Each model gets **one minimal request** in the shape its client would send — `max_tokens`/`max_output_tokens` of 1, `store:false` where the API takes it, path per client and per Pi `api` (`/v1/messages`, `/v1/responses`, `/v1/chat/completions`, `:generateContent`) — and the reply is discarded. The endpoint bills each one as a very short call, so the interface states the cost before running and a request is capped at 24 models, 4 in flight, 20 s each. The Web UI asks in batches of 8 so rows fill in and Stop takes effect at once, and caps one press at 24 models: anything beyond that is reported as remaining rather than sent. Each row carries `api`, the wire protocol the check spoke (`anthropic-messages`, `openai-responses`, `openai-completions`, `google-generative-ai`): the same model can answer on one API and fail on another, so an answer without its protocol would be ambiguous. Claude Code always speaks Anthropic Messages and Codex always speaks Responses; Pi speaks whichever `api` the profile names, or the one its URL suggests. `status` is `ok`, `unauthorized` (401/403 — the key, not the model), `not_found` (404), `rate_limited` (429), `timeout`, or `failed`; a 2xx whose body carries a non-empty `error` counts as `failed`. `detail` is the server's own fixed wording, never the endpoint's text, which may echo the credential. Redirects stay blocked, response bodies are read to 64 KiB, and a profile with a `native_config` is refused: an official account's models run through its own client. Pruning is a client-side edit of `models`, saved by the ordinary PATCH.

`probe-plan` answers what a check *would* send without sending it: `POST` the same draft profile fields as `discover-models`, and it returns `{client, api, path, guessed}`. It contacts no endpoint, so the form may call it on every keystroke; `guessed` is true when the profile names no API and the server inferred one from the URL, which on Pi decides the request and is worth knowing before a batch of failures rather than after.

`effort` is one of `low`, `medium`, `high`, `xhigh` or `max`. A profile stores a default; a new session may override it, and the effective value is captured in that session's endpoint snapshot. Native-reference profiles cannot receive model or effort overrides. The Claude adapter forwards `--effort`; the Codex adapter writes `model_reasoning_effort` to its generated per-session configuration. Empty/omitted means the provider default.

Secret references must use `env:TENDLY_SECRET_NAME`. Resolved secret values are not stored in profile metadata or returned to the Web UI; explicit environment literals, by contrast, are plaintext metadata and must not contain secrets. Generated native configuration uses per-session directories; it does not silently replace global client config.

Permission intents are not equivalent security guarantees: native uses CLI defaults; interactive uses native conservative prompts; trusted uses Claude acceptEdits and Codex on-request + workspace-write; Claude-only `plan` forwards Claude Code's native plan mode. Codex keeps its native approval model and rejects the `plan` intent rather than pretending it has an equivalent. Blocked refuses launch. Tendly never adds a bypass flag.

Codex configuration follows [official configuration documentation](https://developers.openai.com/codex/config-advanced/) and [credential storage](https://developers.openai.com/codex/auth/); CLI version differences still require adapter testing.

## Layouts

```text
GET /api/workspaces/:id/layout
PUT /api/workspaces/:id/layout <LayoutDocument>
```

Version 1: recursive `split` (id, direction, ratio, first, second), `stack` (id, panes, activePaneId), and `pane` (id, kind, title?, metadata?). IDs must be unique; type/ratio/depth/body-size guards apply. Responsive collapse is a view projection, never destructive persistence of the canonical layout.

### Shared cross-workspace canvas

```text
GET /api/canvas/layout
    -> {layout: LayoutDocument|null, revision: number}
PUT /api/canvas/layout {layout: LayoutDocument, expected_revision: number}
    -> {revision: number}
```

SQLite schema 5 adds an independent singleton with initial `layout:null, revision:0`. It does not merge or rewrite legacy workspace layouts, sessions or profiles. Saves atomically compare the expected revision, increment it on success, and return 409 without modification for a stale revision. GET never silently replaces invalid stored data with a default layout.

The shared canvas uses the same canonical split/stack format. `metadata.workspace_id` must identify a registered workspace. Bound files (`metadata.path`), Git and preview panes require that scope. Paths must be relative without traversal or NUL. Session panes additionally carry `metadata.session_id`; the ID must exist and belong to the specified workspace, and kind/provider must agree with the registered session. Empty agent/editor/terminal placeholders may remain unbound. Nonempty legacy `collapsed` snapshots must be restored to the canonical tree before saving.

Current `/api/health` capabilities include `shared_canvas`, `native_configurations`, `native_history`, `host_directories`, `endpoint_models`, `session_environment`, `structured_chat`, `official_accounts` and `session_configuration`. A running older server does not acquire these routes from a frontend refresh. Gate each feature independently: missing `shared_canvas` selects browser-local layout storage; missing `structured_chat` retains PTY; missing account/configuration/environment capabilities disables those operations. Legacy `/workspaces/:id/layout` remains available for migration and older clients.

## Official accounts

```text
GET  /api/accounts
POST /api/accounts {name,provider}
GET  /api/accounts/:id
POST /api/accounts/:id/refresh {refresh_token:false}
POST /api/accounts/:id/login {mode:"device"|"browser"}
POST /api/accounts/:id/cancel-login
POST /api/accounts/:id/logout {confirmed:true}
POST /api/accounts/:id/reset-quota {confirmed:true,idempotency_key,credit_id?}
POST /api/accounts/:id/usage
```

These routes require `official_accounts` support and use `Cache-Control: no-store`. Account creation makes a private account record/configuration home and its associated native-reference profile; it does not log in or start a conversation. There is no raw-credential upload/download API and no account DELETE endpoint.

Responses are `AccountView` objects (a list for GET `/accounts`): `id`, `name`, `provider`, `profile_id`, `storage_path`, `status`, nullable `email`, `plan`, `checked_at`, `error`, `login`, `limits`, `guidance`, `reset_outcome`, optional `usage`, plus `capabilities:{login,refresh_token,quota,reset_quota,logout,usage}`. A pending official login may expose `{url,id,user_code}`. Limits may contain `primary`/`secondary` windows (`used_percent`, nullable `window_minutes`/`resets_at`) and `reset_credits`. Missing/unknown data is not zero or a promise of available quota.

GET reads metadata/cached state. Explicit refresh invokes the official native status APIs; `refresh_token:true` asks Codex to refresh its own token. Codex login/cancel/logout, status and quota use official app-server operations. Authentication changes and reset-credit consumption require no active session using that account; they return a conflict rather than automatically stopping sessions. Pending login/maintenance also blocks conflicting new account use.

Quota reset is only the official **earned reset-credit consumption** operation when supported and eligible. It is not a way to reset arbitrary account limits. The server durably records the idempotency authorization before the bridge can consume a credit. Keep the same key for an uncertain retry; do not blindly issue a new key. Only `reset`, `alreadyRedeemed`, `nothingToReset` and `noCredit` are accepted terminal outcomes. Unsupported or failed requests remain explicit errors, not fabricated success.

Claude keeps login and token refresh under the official client. `POST /accounts/:id/usage` is different: it is an explicit, user-triggered read that uses the official native OAuth credential in memory to call `https://api.anthropic.com/api/oauth/usage` with the same `oauth-2025-04-20` beta header used by CPA/CLIProxyAPI. The token is never returned to the browser or logs, there is no background polling, and quota reset is still not offered for Claude. See [official account storage and maintenance](official-accounts.md) for the security and verification boundaries.

## Attachments

```text
POST /api/workspaces/:id/attachments?name=<file name>
```

Raw request body (`application/octet-stream`), so a phone upload costs no base64 inflation. Max 10 MiB per file; the route carries its own body limit rather than the shared 3 MiB JSON cap. Returns `{path, name, bytes}`.

The file is written inside the workspace under `.tendly-files/<date>/`, and the workspace-relative `path` is what a session is given. Both native clients can already read workspace files with their own tools, so this works for every provider and every file type without depending on one client's inline-content protocol.

Only the base name of `name` is used, so a path from a file picker cannot steer the write; the stored file name is slugified (no spaces) because an agent receives it as text, while the returned `name` keeps the user's own spelling. Each upload gets a unique file name, so two photos with the same camera name both survive. A scoped `.tendly-files/.gitignore` containing `*` is created on first use, so uploads do not appear as pending Git changes; no `.gitignore` belonging to the user is edited.

## Agent clients

```text
GET  /api/clients
POST /api/clients/:provider/install {confirmed:true}
```

Requires `agent_clients`. `GET` is read-only discovery: for Claude Code and Codex it reports the `program` a session would launch, where it came from (`source`: `override` | `path` | `managed` | `missing`), the `version` the client reports, its `npm_package`, whether an executable of it is published for this machine (`install_available`) and where it would come from (`install_source`), and whether a Tendly copy exists but is outranked (`shadowed`). Looking installs nothing.

Resolution order is `TENDLY_*_BIN` override, then the server's `PATH`, then Tendly's own copy. A client already on the host always wins, so installing here can never silently repoint existing sessions at a different binary.

`install` downloads the client's published executable into `<state_dir>/clients/native` — Claude Code and Codex from the package registry, Pi from its GitHub releases — checks it against the published checksum and starts it once with `--version`. It needs neither npm nor Node, runs no install scripts, and needs no elevated permissions. The program will run on this host, so `confirmed:true` is required and one install runs at a time. When the result is `shadowed`, the install succeeded but sessions keep using the host copy — the response says so rather than implying a change.

`GET /api/installs` reports the installs under way by name (`tendly` or the client's command) as `{downloading, received, total}`; `total` is null when the size is unknown.

### Claude usage check

`POST /api/accounts/:id/usage` is a Claude-only, user-triggered read; Codex returns a bad-request and should use `refresh` instead. It first tries the official OAuth usage endpoint, then falls back to the optional status-line capture. It reports `capabilities.usage` and a `usage` object with `availability`, `source`, and optional capture metadata:

| `availability` | Meaning |
| --- | --- |
| `capture_disabled` | Capture is not enabled on this server, so nothing is ever recorded. |
| `capture_missing` | Capture is enabled but no session has written a payload yet. |
| `credential_unavailable` | The native Claude OAuth credential was not available to the server process. |
| `query_failed` | A credential was found but the official usage endpoint could not be reached; a local capture may still be shown. |
| `not_reported` | A payload exists without usage fields — Claude Code adds `rate_limits` only after a session's first API response, and only for subscription accounts. |
| `stale` | The stored payload predates its own reset time. |
| `available` | Usage windows are present and current. |

The preferred source is the official Claude OAuth usage response (`five_hour`, `seven_day`, and optional model windows), using `utilization` and `resets_at`. The same response shape is used by [CPA Usage Keeper](https://github.com/Willxup/cpa-usage-keeper) through [CLIProxyAPI](https://github.com/router-for-me/CLIProxyAPI); Tendly only adopts its read-only request and normalization, not its proxy, account pool, or routing logic. OAuth provenance is carried by `usage.source: "claude_oauth_usage"`; the two named windows map to `primary`/`secondary`. The status-line fallback uses `mapping_basis: "status_line_window"`. Nothing polls, and an absent or malformed response is never rendered as zero usage.

Recording that payload requires adding a status line command to the Claude sessions Tendly starts, which overrides the account's own configuration for those sessions, so it is opt-in: set `TENDLY_CLAUDE_USAGE_CAPTURE=1` on the server. The overlay is passed per launch with `--settings` — no settings file belonging to the user is written — and a status line the account already configured is run with the same payload and its output passed through unchanged. Sessions started outside Tendly are never modified and record nothing.

## Paired machines

```text
GET    /api/peers                      this machine's name; each paired machine, whether it answers now and at which address (url, via), and the addresses that did not do (unused: [{url,via,problem}])
POST   /api/peers                      { invite, grant } redeem another machine's invite link
                                       { url, grant, asked } or pair with a machine of the same Tailscale account
POST   /api/peers/invite               { grant } a one-time invite to this machine, with a link for each of its addresses
PUT    /api/peers/{id}                 { grant } what that machine may do here
DELETE /api/peers/{id}                 unpair, on both sides
GET    /api/peers/{id}/sessions        its workspaces and sessions
GET    /api/peers/{id}/endpoints       its endpoints, for a ticket sent there: {endpoints:[{id,name,provider,model,usable,reason,catalog_error}],problem}
GET    /api/peers/sessions             every paired machine's sessions at once, each with online and problem (the sidebar); a session's role is "brain" for a super agent, else null, and absent from an older version
ANY    /api/machines/:id/*             a call or socket for a session of a paired machine, passed on with this machine's key; needs full control there
POST   /api/peers/{id}/open            { session_id?, super_agent?, over_tailnet? } a link to its window, signed in once; with super_agent it opens on that session as a super agent
POST   /api/peers/back                 { address } whether the machine there could reach this one back, before pairing
GET    /api/peers/discover             machines on the tailnet, whether they run Tendly and whether they are this account's (mine)
```

Requires `peers`. `grant` is `view`, `spawn` or `control`; `granted` in a listing is what the other machine allows this one. Machines call each other under `/api/peer/` (`pair`, `channel`, `hello`, `granted`, `unpair`, `sessions`, `ticket`, `call`, `runs/…`) with `X-Tendly-Client: peer` and the key the called machine issued; nothing else accepts that key. `POST /api/auth` takes `{ ticket }` as well as `{ token }`. See [Security → Paired machines](security.md#paired-machines).

An invite answers with `code`, `expires_in` (seconds), `links`, one `{ kind, url, link }` for each address (`public`, `lan`, `tailnet`, or `page` for the one the page is open at when it is none of these), all with the same code, and `loopback_only`, whether this machine listens on loopback only and so has no LAN link. `url` and `link` are the preferred one of them.

In a listing, `url` is the address in use just now and `via` what it is (`lan`, `tailnet`, `other`, or `borrowed` over the connection that machine keeps to this one, when `url` is null); while the machine does not answer, `via` is absent and `url` is the one it is known by. `tailnet_url` is its tailnet address while it is reached at another one: `open` with `over_tailnet` links there, for a browser that does not get to the address in use, and answers 409 when it has none. `open` without it answers 409 as well for a `borrowed` machine that has no tailnet address, as a browser cannot use that connection. Each link has a ticket of its own. `loopback_only` is true when it is reached over the tailnet and said itself that it listens on loopback only; `back_by_tailnet` when the address in use, or the one it was paired at, is on a LAN, this machine listens on loopback only with no `TENDLY_PUBLIC_URL`, and its tailnet address is published. The tailnet is then the only address of this machine the other may have; it does not say that the other can use it. Without it, that one uses the connection this machine makes. `PUT` answers with both, or with neither when the machine was not reached. `hello` and `sessions` answer with the called machine's `url` and `lan`, and `set` when `url` is its `TENDLY_PUBLIC_URL`; a caller says with `X-Tendly-Channel` that it takes channels, as `channel` in the answer to `pair` does, and names its own LAN address in `X-Tendly-Lan` (empty for none); older versions ignore all of these, and `peer_api` stays 1.

`link` says what keeps the two from using each other over the connection one of them makes, or is null: `confirm`, this machine has to allow it first (a pairing from before this, with `spawn` or `control`); `waiting`, the other one has to; `old`, its version cannot do this. The last two are given only while it is not reached. `PUT /api/peers/{id}` with the same `grant` allows it, with `view` lets that machine only look; either answers `confirm`. A machine whose connection is down has `online` false and `problem`, and no `via`.

Besides a session's own calls, `/api/machines/:id/` passes on `POST workspaces/{id}/sessions`, and `GET` of `workspaces/{id}`, `workspaces/{id}/file`, `workspaces/{id}/files/search`, `workspaces/{id}/git/branches`, `workspaces/{id}/git/status`, `host/file`, `host/raw`, `endpoint-profiles` and `endpoint-profiles/{id}/models`. Anything else is 403 `That is not part of a session`, which is also what an older version says to a file. 502 means the call did not get there; 504, that it was sent and not answered, so a change may have been made all the same: look before sending it again.

`GET /api/peers` also gives each machine that answered `tickets_problem`, including one that no longer accepts this machine (`online` is false then; one that is only away has none): why it cannot run tickets for this one, or null when it can. It needs a grant of at least `spawn` and a `ticket_runs` of 1 or more in its `hello`. Absent means it does not support them. `tickets_running` is how many tickets of this machine it is at work on, as last heard; absent when there are none.

### Tickets sent to another machine

The other side of [the runs below](#tickets-run-for-another-machine): a ticket with a `machine` is worked on there and accepted and reviewed here. When its turn comes, Tendly makes its local worktree as for any ticket, asks the machine whether it can take it, sends the commits it lacks and starts a run under an id written down before (`remote_dispatches`, migration 0053). A stand-in session on this machine, which never has a client, is bound to the ticket and its worktree. A start whose answer was lost is asked for again under the same id with the same words; one that failed gets a new id. After a lost answer, or one that says the machine failed over it, only a refusal it gives after looking for the run (`busy`, `endpoint_unavailable`, `missing_commits` and the like) shows that nothing was started and puts the ticket back in the queue; any other, such as `not_allowed`, is shown in `problem` while the same id is asked for again. A ticket cancelled while its code is being sent is not started.

Each pairing gets fresh credentials and a fresh id. When a queued ticket loses its pairing, the scheduler can move it to a single current pairing whose installation key matches the verified key for the old id. It preserves the endpoint and rechecks the destination during placement. An unused placement is retired under its original id. A run already started or awaiting a start reply stays with the original pairing. Without proof, including for pairings removed before identity support, the ticket stays queued with a `blocked` reason. Use `tendly_machines` and `tendly_ticket` with `action: "update"` and `changes: {machine, endpoint_id}` to select a destination.

The peer API remains v1. An optional `X-Tendly-Identity-Version: 1` on `pair` and `hello` requests negotiates `identity_version` and `identity` in the response. The caller also sends its proof in `X-Tendly-Identity` on `hello`. The pairing request JSON is unchanged. The `platform` in `hello` is the server binary's OS. Native Windows advertises `ticket_runs: 0` and refuses new work with `unsupported_platform`. Linux under WSL advertises Linux. For older peers that omit the platform, a Windows drive or UNC root in the prepared workspace blocks dispatch before upload.

While it waits, `waiting_for` names the machine in `reason`, and its `kind` is `machine` (another ticket is being sent there), `machine_away` (it does not answer), `machine_endpoint` (the endpoint there cannot run it now, for its quota for example), `machine_slots` (no place is free there) or `quota_reserve` (the endpoint there is down to the quota that machine keeps back by its own settings; `endpoint` is then the name of the machine). A full endpoint or its reserve holds up only the tickets for that endpoint. What needs a person is in `blocked`: no workspace there has this repository, the pairing is gone or refuses, or the ticket is no longer one that may be sent (R2 or above, a push target, code without `isolated`). It never starts here instead.

`GET /api/peers/{id}/endpoints` is what the window offers when a ticket is sent out anew. It needs the `spawn` grant there. A machine that is away answers 200 with no endpoints and the reason in `problem`; one that refuses, or is too old to run tickets, is an error. `catalog_error` says why an endpoint could not list its models; that alone does not make it unusable.

Tickets carry `remote` once they were sent, in every answer that shows them to the person:

| Field | Meaning |
| --- | --- |
| `run_id`, `machine_id`, `machine_name` | the run and the machine it is on |
| `state` | how far this side is: `placing`, `starting`, `running`, `closing` (the ticket is over, the machine is still to be told) or `closed` |
| `status` | what the machine said last (the statuses below), the same as `state` before its first answer, `blocked` for a queued placement that requires intervention, or `lost` when a started run loses its pairing |
| `message` | all of it in a sentence, such as `Waiting for approval on Studio` |
| `activity` | what stands in for a session's activity: `starting`, `working`, `waiting_for_approval`, `idle` or `stopped` |
| `reachable`, `problem`, `updated_at` | whether it answered last time, why not, and when it last did |
| `workspace` | `{id,name,path}` of the workspace it runs in there |
| `other_workspaces`, `workspace_note` | the others with this repository, and which was chosen and why; the note is null when there is no other |
| `refused` | why a machine that answers does nothing for this ticket any more: `not_allowed` (it lets this one do less than before) or `unsupported` (its version does not run tickets); otherwise null |
| `long_away` | nothing was heard of it for 30 minutes; the super agent was reminded once |
| `can_continue`, `continuing` | whether `continue` is possible now, and whether that decision is on its way |
| `endpoint` | `{id,name,provider}` of the endpoint the worker uses there; null from an older version |
| `session_id`, `can_open` | the worker's session there, and whether this machine has full control and so can open it |
| `branch`, `base`, `head` | its branch there, the commit it started from, and the last commit fetched to here |
| `head_there` | the commit the worker is at there, as last heard; other than `head` when it has commits that are not here yet |
| `fetch_error` | why its newest code could not be fetched; the ticket does not go to review meanwhile |
| `code_refused` | why the code of its last `ready` report was not taken, for example names that differ only in case. The worker was told and the ticket stays `running`; `null` again once code is taken |
| `reason`, `last_turn`, `last_activity_at`, `last_reply`, `approval`, `failure`, `uncommitted` | as in the view below, as text to show |
| `messages` | `waiting` (not known to have arrived), `taken` (the machine has it, the worker not yet), and `uncertain`: `{message_id,text,error}` of each message it is not known whether the worker got, `text` being how it begins. Such a one is never sent again by itself; `continue` with `resend` sends it as a new one |
| `acknowledged`, `kept` | whether the machine was told that everything is here, and what it did not delete: `{reason,message,files}`, with the reasons of `acknowledge` below, `not_fetched` (its last commits could not be taken over, so it was not told to delete anything) or `lost` (contact ended first) |

Which workspace: only one that shares history with this repository will do, whatever its name. Of several, the one that has the commit to start from comes first, then the one that shares most of the commits asked about, then the newest.

- A `ready` report moves the ticket to `review` only after the code was fetched, its commit compared with the one the run names and the ticket's branch moved forward to it. Until then the reason is in `fetch_error` and it is tried again. A review with blockers is sent to the worker there by itself. A failed acceptance is told to the super agent, as for any ticket, and what it answers goes to the worker. The code is then fetched again for the same run. Commits that do not contain the ones handed in before are refused, and the worker is told. The branch, the report and the move to `review` are one step: whatever the ticket delivers, the branch moves only while the worktree here is on it, that worktree has to be at the commit afterwards, and a run that says it changed nothing has to be at the commit it started from. Until then the commits are only at `refs/tendly/in/<run>`, and accepting the ticket delivers what was reported before. Should the branch have them all the same without their report, `accept` and `settle` answer 409 and it is not delivered by itself.
- Reports are taken once each, by run and number; one that is here already fetches no code and starts no acceptance again. A `check` or `command` in one is shown and never run here.
- The machine is told to clean up once the ticket is delivered and its reviews have ended, or it is cancelled. If it is away, that is kept and done later. Commits it made after the delivery are put on a branch `tendly/late-<run>` first. So is a result that arrives while the ticket is being delivered; its report is then kept as `progress` and says so.
- Nothing goes on, is sent out anew or is started here by itself after an interruption or a loss of contact; see [When it does not simply go on](#when-it-does-not-simply-go-on).
- `waiting` of `GET /api/orchestrator/brains` counts such a ticket by how its run stands, whether or not the super agent's panel is open: once when it is `lost`, `refused`, `interrupted` or has an `uncertain` message, and not for these while a decided `continue` is on its way or the machine is only away. Any other counts by the rules for a ticket here.
- In `ticket_sessions` the stand-in's entry alone has `ticket_id`, `requirement_id`, `machine` and `machine_name`: opening it opens the ticket.
- The stand-in cannot be started, restarted or given a terminal (409), nor deleted before the machine has cleaned up. Messages to it go to the worker there.
- Until the machine has cleaned up, the ticket's worktree and branch stay: `worktrees/remove`, `task/merge`, `task/close` (for any session in that worktree), `branches/rename` and `branches/delete` answer 409, and the clean-ups leave both out. If the worktree is lost all the same, acceptance and review fail and say so; they never look at the workspace directory instead.
- A message or repair counts against `per_requirement` from when it is queued until the machine was asked how the worker stands after it. While a machine is away, a waiting message does not make this one ask more often.

`tendly_ticket` list and get carry a short `remote`: `status`, `message`, `updated_at`, `workspace` (its name) and `session_id`. When messages may be lost it also has `messages`: `uncertain`, the newest 3 as `{message_id,text}`, and `uncertain_count`. `get` with `fields: ["details"]` has the same `remote` in `ticket`, with all of them.

#### When it does not simply go on

A ticket that needs someone stays `running` and gets a `stall`, with a `blocked` report for the super agent, as a worker held up here does. `stall.reason` names the machine, what happened and what can be done. It goes away by itself once the reason has.

| What happened | What is shown | What is done |
| --- | --- | --- |
| The machine does not answer | `reachable: false`, `message` with `Last updated …`; no stall | asked again by itself, on from the last report. After 30 minutes the super agent is reminded once (`long_away`). Never sent elsewhere by itself |
| Tendly or the client ended there | `status: interrupted`, stall `exited` | nothing until someone chooses `continue` or `restart` |
| It is not known whether a message arrived | `messages.uncertain`, stall `exited` unless the worker is at work | never sent again by itself, under the old id or another, whether the call or the run's view says so. `continue` with `resend`, or `restart` |
| This machine lets less be done, or its version runs no tickets | `refused`, stall `exited` | asked every 5 minutes; goes on by itself once put right |
| The pairing ended here, or the machine does not know the run (it was paired anew) | `status: lost`, stall `exited` | neither cancelled nor done nor sent out again. `restart`, or cancel |
| The worker's endpoint has no quota, is limited or signed out, or a turn failed | stall `quota`, `rate_limit`, `auth` or `failed`, naming the machine and the endpoint | message it once that works again, or `restart` |
| The worker ended its turn without a report | it is reminded once there; then stall `unreported` with its last reply | message it, `adopt_report` (the code is fetched first; refused while files are not committed), or `restart` |
| The machine kept something when it cleaned up | `kept`, and `message` says what and why | nothing failed; look at it there |

`continue` answers with the requirement, and `continued`: `{continued,key,run_id,machine_id,machine_name,message_id,note}`. Without a body the worker is told to look at how far it got and go on; `message` says something else, and `resend` is the `message_id` of one in `messages.uncertain`, sent once more under a new id; while that copy is on its way, asking again finds the same one. So does asking again without `resend` for what a `continue` already sent, until that arrived; a `message` that says something else is a new one. The message goes with `resume: true` as soon as the machine can be reached, also after a restart here. While one is on its way a second `continue` changes nothing; after another interruption it can be used again. Once the machine took it, the run counts as going on until the machine says that it was interrupted again. 409 when there is nothing to go on with: the run was not interrupted, is `lost`, refused or superseded, or its session was deleted there. The super agent has the same as `tendly_ticket` `{action:"continue",ticket_id,message?,resend?}`, except while dispatch is paused.

#### Restarting with a machine

A ticket that has a `machine` is only restarted when `machine` is given, by name or id: the same one, another, or an empty string for this machine. Without it the answer is 409. A ticket that runs here goes to another machine in the same way. The rules of planning hold again (R0 or R1, no push target, `isolated` for code, no backup endpoints), and a new machine or client, or coming back here, needs an `endpoint_id` of that machine. In `review` only the person can do it, once the worker is not at work.

- The old run no longer counts from that moment. It is cancelled there, now or once the machine is back. What it still reports is kept as `progress` and says so; commits that were not here yet go to `tendly/late-<run>`, not into the ticket.
- A message the old worker was sent and may have got is not given to the next one, there or here: it ends as `uncertain`, and the super agent is told once. One that certainly did not get there, because it was not sent or was refused, goes to the next worker.
- Coming back here takes a free place of this machine and of the endpoint. Without one the ticket waits as `queued`.
- The new run has a new id and stand-in. It starts from the last commit that is here. The same machine has to have stopped the old run first; another one is not waited for.
- Until it is sent out the ticket is `queued` and keeps the old `session_id`. `restarts` gets its entry when the new session is bound, with `by: "scheduler"` and the reason the last worker was held up, as for a restart that waits for a slot here.
- The person's answer has `restart`: `{note,warning}`, and the super agent's `note`: which commits are here, on which branch, and which commits or files are not. `warning` says what the machine could not be asked.
- `remote_earlier` on the ticket lists its earlier runs, newest first: `run_id`, `machine_id`, `machine_name`, `session_id`, `state`, `cancel_pending`, `lost`, `problem`, `fetch_error`, `updated_at`, `branch`, `head` (fetched), `head_there`, `uncommitted`, `message` and `kept`. It is left out when there are none.

### Tickets run for another machine

A paired machine can have a ticket of its own worked on here: it sends the code, starts a **run**, and fetches the reports and the new commits. It asks, this machine only answers, so only this one has to be reachable. How the parts fit together is in [架构 → 替另一台机器执行工单](architecture.md#替另一台机器执行工单).

```text
POST /api/peer/runs/prepare                { commit, commits, workspace?, provider, endpoint_id?, model? }
PUT  /api/peer/runs/{run}/bundle           ?workspace=<id>&commit=<oid>, the code bundle as the body
POST /api/peer/runs/{run}/start            { workspace_id, commit, title, task, provider, endpoint_id, model?, effort? }
GET  /api/peer/runs/{run}                  how it stands
GET  /api/peer/runs/{run}/reports          ?after=<report id>&limit=<1–100, 20 by default>
GET  /api/peer/runs/{run}/bundle           the new commits
POST /api/peer/runs/{run}/messages         { message_id, text, resume? }
POST /api/peer/runs/{run}/cancel           no body needed
POST /api/peer/runs/{run}/acknowledge      { report_cursor?, head? }
```

All of them need `X-Tendly-Client: peer`, the key this machine issued and the `spawn` grant, and work through the encrypted channel as well as over HTTPS or the tailnet. `{run}` is a UUID the calling machine makes. `hello` says `"ticket_runs": 1` when a machine has these calls; without the field it is too old for them (`GET /api/peers` shows it as `ticket_runs: 0`). Commits are always full lowercase ids. Unknown fields are refused.

- **prepare** finds the workspace that shares history with `commits` (at most 1024 the caller has) or already has `commit`, only among those named `workspace` (name or id) if that is given. It answers with `workspace` and `other_workspaces` (`id`, `name`, `path`), `have` (which of `commits` are here, to pack against), `has_commit` (nothing needs to be sent), `endpoint` and `endpoints` (`id`, `name`, `model`, `usable`, `reason`, `message`), `slot` (`available`, `reason`, `message`, `running`, `limit`), `max_bundle_bytes`, `max_unpacked_bytes` and `max_task_bytes`. No key or account is ever in it. Without `endpoint_id`, the only usable endpoint is chosen; with several, `endpoint.reason` is `choose_one`. An endpoint that cannot be used and a full machine are answers here, not errors. It reserves nothing.
- **bundle (PUT)** takes at most 64 MiB, written to disk as it arrives; every other call keeps the 3 MiB limit. It answers `{ run_id, commit, bytes }`, and may be repeated. The bundle must unpack to at most 2 GiB in at most 1,000,000 objects of at most 256 MiB each, and may not make a checkout more than 2 GiB larger. Submodules, LFS pointers and names that collide are refused, and so is code that shares no history with the workspace (`no_repository`), before any of it is taken in. A run that was confirmed before it was started takes no code and no start any more (`acknowledged`). Skip this call when `has_commit` is true.
- **start** answers with the run's view and `created`, false when this very request had started it already: repeat it freely when an answer is lost. `title` is one line of at most 120 characters, `task` at most 30 KiB. Starting goes on after the answer; watch `status`. A refusal (`busy`, `endpoint_unavailable`, `missing_commits`) starts nothing and leaves the id usable for the same request.
- **The view** has `run_id`, `status`, `reason`, `error`, `title`, `workspace_id`, `session_id`, `branch`, `base`, `created_at`, `last_activity_at`, `last_turn`, `last_report_id`, `last_report_state`, `report_cursor`, `phase`, `endpoint` (`id`, `name`, `provider`), `notes` (the worker's progress note, with its `revision`), `queued_messages` (a count), `failed_messages` (`message_id` and `error` of each message the worker could not be given, until it is sent again or one sent later is delivered), `uncertain_messages` (the same of each message it is not known whether the worker got, until one sent later is delivered), `acknowledged` and `cleaned`. While it waits for an approval, `approval` has the `kind` and `count`; it is decided on this machine. After a turn, `failure` (`kind`, `message`, `resets_in_seconds`) says what went wrong with the client or endpoint, and `reported` whether the worker reported; if not, `reminder_lost` says that it was to be reminded and that something ended first, and `last_reply` has the end of what it said. When it is not at work, `head` is its commit and `uncommitted` counts the files that are only in its worktree: changed and untracked ones, and also those Git does not show, which are counted apart as `ignored_files` (what a build makes again, such as `target` and `node_modules`, is left out; an ignored directory counts once) and `hidden_changes` (marked `assume-unchanged` or `skip-worktree`). None of them is in the bundle, and `ready` is refused only for the first kind, so look at these counts before confirming.

| `status` | Meaning |
| --- | --- |
| `received` | the code is here; not started |
| `starting` | the session and worktree are being made |
| `running` | the worker works, or has a message to take |
| `waiting_for_approval` | a native approval or question is open on this machine |
| `waiting_for_answer` | the last report asked something; answer with a message |
| `finished` | the last turn ended by itself. Whether the work is done is what the reports say |
| `delivery_failed` | the last turn ended, and then a message could not be given to the worker (`failed_messages`): the reports are from before it. Send it again, with the same `message_id` |
| `delivery_uncertain` | as `delivery_failed`, for a message in `uncertain_messages`. More often such a run is `interrupted` |
| `interrupted` | the last turn was cut off. `reason`: `restarted` (Tendly here), `client_exited` (the client ended or was stopped by the person here), `turn_interrupted` (only the turn was) or `session_deleted` |
| `start_failed` | `error` says why. Also when the client turned the task itself away |
| `cancelled` | by the other machine, or because the pairing ended or was replaced |

- **reports** come oldest first as `reports`, with `cursor` to pass as `after` next time and `more`. Each has `id` (it only grows), `state`, `summary`, `detail`, `question`, `options`, `command`, `phase`, `endpoint_failure` and `created_at`. Reading them again changes nothing, and they stay readable after the clean-up.
- **bundle (GET)** answers with the bundle of `base..HEAD` (`application/octet-stream`, the commit in `X-Tendly-Head`, the base in `X-Tendly-Base`), or with JSON `{ "changes": false, base, head, message }` when there is no new commit. It may be asked for at any time and any number of times until the clean-up. Uncommitted changes are never in it; `ready` is refused while there are any.
- **messages** answers `{ run_id, message_id, delivery, status }`. The same `message_id` is delivered once however often it is sent. `delivery` is `delivered`, or `queued` while the worker is busy: it then gets the message when the turn ends, in the order they came. An interrupted run takes a message only with `resume: true`, which is for the person to decide and good for that one call: if the run is interrupted again before the message was delivered, it waits until `resume: true` is sent again. When Tendly here ended just as a message was handed over, it may be unknown whether the worker got it: the message is then in `uncertain_messages`, is never sent again, and sending it again is refused with `delivery_uncertain`. The person decides from what the run did, and goes on with a new `message_id`. `text` is at most 32 KiB.
- **cancel** stops the client, withdraws open approvals and undelivered messages, and answers with the view. It may be repeated, also for a run that ended. The worktree and commits stay until they are confirmed.
- **acknowledge** says that the caller has everything: `report_cursor`, the last report it has, and `head`, the commit. Only then are the worktree, the branch and `refs/tendly/run/{run}` deleted, and only what was made for this run; the session stays. It answers `{ run_id, acknowledged, cleaned, kept }`. When something is not deleted, `cleaned` is false and `kept` has the `reason`, a `message` and `files` (the first 20 names); the same call may be made again. The reasons are `uncommitted_changes`, `ignored_files` and `hidden_changes` (as counted in the view), `other_commits`, `in_use` (another session on this machine uses the worktree, or another checkout or a workspace is in it), `unknown_worktree` (the worktree in its place or on its branch is not the one made for the run), `busy`, `changed`, `workspace_gone` and `failed`. A run that is at work or interrupted has to be cancelled first.

A refusal is `{ error, code }`, sometimes with `reason` or another field:

| Status | `code` |
| --- | --- |
| 400 | `invalid` (also 415 and 422 for a body that is not the JSON expected), `bad_bundle` |
| 401, 403 | `unknown_machine`, `not_allowed` |
| 404 | `not_found`: no such run of this machine's, or no such workspace |
| 409 | `no_repository`, `endpoint_unavailable` (`reason`), `busy` (`reason`: `paused`, `machine_limit`, `slots`, `endpoint_limit`, `chat_limit`, `uploads`, `quota_reserve`), `missing_commits`, `unsupported_code`, `run_conflict`, `message_conflict`, `not_started`, `interrupted`, `session_deleted`, `no_worktree`, `delivery_failed`, `delivery_uncertain`, `cancelled`, `acknowledged`, `not_finished` (`status`), `not_final` (`last_report_id` or `head`), `cleaned`, `conflict` |
| 413 | `too_large` |
| 500 | `failed` |

**Places.** One machine may have four things at work here: its unfinished runs (`starting`, `running` and both kinds of waiting) and the sessions it started with `tendly_spawn` that still have a client, together. Besides that, a run needs one of this machine's own slots, which it shares with the tickets here, a place on its endpoint if that has a limit, and a native client; and nothing starts while dispatch is paused. The tickets here count these runs too, for the slots and the endpoint limit; a ticket of this machine that is worked on elsewhere takes nothing here but its review. A new run also leaves the endpoint the quota kept back in the settings of this machine, as a ticket started here does (`quota_reserve`). A finished, interrupted or cancelled run holds no place, and takes one again when a message sets it to work.

**When a pairing ends**, is replaced by pairing again at the same address, or is not there any more at a start, the runs of that machine are cancelled: their clients stop, open approvals are withdrawn and their places are free. Nothing is deleted, confirmed or not. From then on the person here may delete the sessions, and finds the worktrees in the workspace's list of worktrees to clean up. If the file with the pairings cannot be read, that is not taken for having none: the runs and what protects them stay as they are, and the log says so.

## Updates

```text
GET  /api/update[?refresh=true]
POST /api/update[?official=true]
PUT  /api/update/registry {url:string|null}
POST /api/update/restart
```

Requires `self_update`. `GET` reports `current`, the `latest` release the registry in use has (cached for ten minutes; `refresh=true` asks again), whether it is `available`, a version already `installed` and waiting for a restart, the install `method` (`npm`, `file` for a single executable, or `manual` for a source build), whether the server's user can replace it (`writable`), the `command` to run by hand when it cannot, how a restart would happen (`restart`: `daemon` | `supervisor` | `manual`), how many sessions a restart would stop (`running_sessions`) and how many of those are ticket workers (`running_workers`), and `check_error` when the lookup failed. `mirror_behind` is a newer release that registry.npmjs.org has, with this machine's binary, and the configured npm registry does not show yet (a lagging mirror); it is not `available`, and `official_command` is the by-hand install of it from the official registry. Both are null unless the configured registry differs from the official one and the official one answered.

`POST /api/update` replaces this install with the latest release, after downloading and trying it, and answers with the new status. It is refused with 409 for a source build or an unwritable install, when already current, or when that version is already installed; a failed download or check answers 502 and leaves the install as it was. `?official=true` installs `mirror_behind` instead, from registry.npmjs.org; 409 when there is no `mirror_behind`. Nothing restarts.

`registry` is where packages come from, `registry_choice` the one chosen through `PUT /api/update/registry` (`null` clears it), and `registry_fixed` says `TENDLY_NPM_REGISTRY` decides instead.

`POST /api/update/restart` answers first and then restarts after a moment; 409 when `restart` is `manual`. The page then polls `/api/health` until it reports the new version. See [Configuration → Updating](configuration.md#updating).
