# Agent tools

Claude Code, Codex, Pi and Gemini sessions can look at Tendly and, with your say, configure it: set up an endpoint, change new-session defaults, add a workspace, start another session in parallel, or point you at a file. Back to the [README](../README.md).

## How agents reach it

Every agent session Tendly launches carries an `tendly` MCP server, added through that launch alone: `--mcp-config` for Claude, `-c mcp_servers.tendly.*` for Codex, a small generated extension named by `--extension` for Pi (it registers the server for that run), and the ACP session's `mcpServers` for Gemini. Your `~/.claude`, `~/.codex`, `~/.pi` and any host configuration a profile points at are never written. Terminals get only the environment variables below.

The MCP server is `tendly mcp`, a stdio relay: it forwards tool calls to the running Tendly server, which decides everything. To use the same tools from a client you run yourself, outside Tendly:

```sh
claude mcp add tendly -- tendly mcp
codex mcp add tendly -- tendly mcp
```

Such a caller is *external*: it has no session of its own, so the session tools below are not available to it.

Each launch also gets `TENDLY_URL`, `TENDLY_SESSION_ID` and its own `TENDLY_AGENT_TOKEN`. The token is good only while that session's process runs, and only for `/api/agent/`. `TENDLY_URL` is the address Tendly is bound to: `127.0.0.1` by default, or another loopback address (`[::1]`) or a LAN address when it listens only there. Bound to every address it is `127.0.0.1` for `0.0.0.0` and `[::1]` for `[::]`.

The relay runs in its client's environment, so it sees whatever proxy the session's endpoint sets (every proxy variable, with `NO_PROXY` empty). It never uses a proxy to reach Tendly on this machine (the server at its own `TENDLY_URL`, on a LAN address too): through one it would fail to list the tools, and a client that cannot list them drops the server silently. Antigravity does that, which is how Gemini sessions on an account with a proxy lost every Tendly tool from 0.1.134 to 0.1.152.

Turn it off for every session under **Settings → Preferences → Tendly tools for agents**, or for one session from its **⋯** menu (**Tendly tools: Default / On / Off**; one session's choice wins over the preference). Either applies from the session's next start, when the tools are injected. A session cannot change its own setting: the switch is not reachable with its agent token.

## Tools

| Tool | What it does | Asks you first |
| --- | --- | --- |
| `tendly_status` | Which session, workspace, directory, branch and endpoint is calling, and how many other sessions share that directory (the three most recent are named; `include_sessions: true` names them all) | — |
| `tendly_list` | Workspaces, sessions (metadata only, one page of 20 at a time with filters and a cursor), endpoint profiles (whether a key is set, never the key; whether each is enabled, its environment with secrets only as set or not, its context windows; each with its last balance reading and an official account's last quota), installed clients | — |
| `tendly_endpoint` | Create, change (including environment variables and context windows), enable, disable, delete, test, or import a host configuration as an endpoint profile | Yes, except `test` |
| `tendly_preferences` | New-session defaults per client: endpoint, effort, permission; the interface and terminal theme | Only a switch to running tools without asking |
| `tendly_workspace` | Add a directory as a workspace | — |
| `tendly_spawn` | Start a Claude Code, Codex, Pi or Gemini session with a first message, optionally as an isolated task | The first time per session |
| `tendly_session` | Follow sessions it started (`list`, `result`, `wait`, `message`); rename or keep its own; `restart` one it started (or its ticket's worker) or itself on the endpoint's current configuration; a super agent's `handoff` to another client (the person confirms; after this turn) | — |
| `tendly_show` | Open a file at a line, the Git changes, or a session in your window | — |
| `tendly_usage` | The quota its official account last reported | — |
| `tendly_canvas` | List the tabs on the canvas; close some or all | Only when it would discard a temporary session still working |
| `tendly_machines` | The other machines this one is [paired with](security.md#paired-machines), whether each answers now, and what each lets it do; its `id`, `version`, and whether it can run tickets for this one (`can_run_tickets`, or why not in `tickets_problem`) | — |

`tendly_list`, `tendly_spawn` and `tendly_session` take an optional `machine`: the call then runs on that paired machine. A start there takes `workspace` (by name or id; the default is the one named like the caller's own), and asks you here the first time per session; that machine allowed it when it made the invite. The session runs there, in that machine's copy of the repository, and is kept in its list with the caller's machine in its title. A session can follow only the ones it started there.

## What you see

A change that asks you first appears in the Tendly window as a card: who is asking, what would change, and **Approve** / **Decline**. The call waits up to five minutes for your answer; with no Tendly window open it fails at once instead. Only an open Tendly window can answer a card: each window gets a key of its own over its activity connection, and an answer without one is refused (403) and logged. So no agent -- the super agent included, with its token or through loopback, where the API needs none -- can approve what it asked for, and every answer is written to the server log with the card it answered. On a machine where other local programs should not reach Tendly at all, set an access token (see [Configuration](configuration.md#settings-file)).

When an endpoint needs an API key, the card has a key field. The key goes from that field to Tendly's key store (see [Configuration](configuration.md#state-and-credentials)) and never through the agent or its conversation. Agents are told never to ask for a key in chat.

Everything an agent changes without asking is shown as a notice, with **Undo** for endpoint profiles and defaults, and **Open** for a session it started.

## Isolated tasks

`tendly_spawn` with `isolated: true` (or a `branch` name) gives the new session a worktree and branch of its own, started from the branch the caller is on: the two never edit the same files. The card asking you says so. The worktree is prepared as the workspace's setup says before the task is sent (the call returns at once and says it is preparing). The new branch must be checked out nowhere else; agents are told not to make worktrees or switch branches themselves for this. Merging the task back, or throwing it away, is yours: the session's branch chip opens **Review and finish**.

`tendly_status` reports `checkout`: the directory, branch, `isolated_from` (the base, for an isolated task), `shared_count` and `shared_with`, the three most recently created of the other sessions working in the same directory, with a note on what not to do there. `shared_more` says how many were left out; `include_sessions: true` (or `full: true`) names them all. The note is what decides whether a branch may be switched, so it is always there.

`tendly_list` with `what: "sessions"` returns one page: `sessions`, `count`, `total` and `has_more`, plus a `next` when there is more. Pass `next` back for the following page. `limit` is 20 by default and at most 200; `cursor` (from `next`) or `offset` says where to start; `workspace_id`, `status`, `query` (a title substring, any case) and `since` (a date like `2026-12-01`, or an RFC 3339 time) narrow it. A list is never silently cut: `total` is every match, not the page.

### Return size limits

Every tool answer is capped so one call cannot bury the conversation: 32 KiB of JSON by default, or 512 KiB when the caller asked for the full text — `tendly_ticket get` with `fields`, `tendly_status` with `include_sessions`/`full`, `tendly_list` with its own `limit`/`cursor`/`offset`, `tendly_session` with `full_reply` or an `offset`, `tendly_review_diff` with an `offset`. An answer over the cap comes back as `{truncated: true, tool, bytes, limit_bytes, preview, preview_is_partial, continue}`: the start of the JSON text, marked as cut mid-value, and the call that reads the rest. Nothing is quietly shortened, and no field of a full read is clipped.

## Roles

These roles are the ground the [super agent](super-agent.md) is built on. A session can be given a part in supervised work (`PUT /api/sessions/:id/role`, while it is stopped), which changes the tools it is offered and what it is told when it connects. Every client is offered both by the MCP server. Antigravity (Gemini) files the MCP instructions away instead of reading them, so a worker on it learns its part from the task itself, and its brain is told through its system prompt (below).

| Role | Tools | Told to |
| --- | --- | --- |
| none (ordinary session) | everything above | — |
| `worker` | `tendly_status`, `tendly_report`, `tendly_usage`, `tendly_show`, `tendly_note` (list only) | do only the work it was given, commit in its own directory and branch, open files inside its own worktree for the person to inspect with `tendly_show`, and report with `tendly_report` whenever how its work stands changes and before every turn ends |
| `brain` | `tendly_ticket`, `tendly_note`, `tendly_status`, `tendly_list`, `tendly_machines`, `tendly_session`, `tendly_usage`, `tendly_balance`, `tendly_endpoint`, `tendly_worktree` | plan requirements and tickets with `tendly_ticket` (drafts until the person approves) and do none of the work; choose where work runs by each endpoint's balance or quota; keep summaries and ids, read details when needed |
| `reviewer` | `tendly_status`, `tendly_review_diff`, `tendly_verdict` | read only this ticket's baseline diff (trusting author-reported passing checks without re-running full suites), stay within the review budget, and report blocking issues via `tendly_verdict`. Tendly starts it on a different client. |

A tool a role does not list is refused when called, not only left out of the list. For a `worker`, `tendly_show` is restricted to files inside its own checkout (its worktree, or the workspace directory if not isolated), its own Git changes, and its own session; paths outside its checkout are refused.

Where a client has the flags, a launch with a role also says so in the client's own system prompt, and the brain loses the client's own tools for doing the work:

| Client | Told its role through | Brain |
| --- | --- | --- |
| Claude Code | `--append-system-prompt` | `--tools Read,Grep,Glob`: no shell, no edits |
| Codex | `-c developer_instructions=…` | shell tools off (`features.shell_tool`, `features.unified_exec`); it keeps its patch tool and may change code, within the sandbox and approvals of its permission mode |
| Pi | `--append-system-prompt` | cannot be the brain: its tools cannot be taken away |
| Gemini (Antigravity) | the brain only: ACP `_meta.antigravity.systemPrompt.append` on each new conversation, with the full brain instructions | its own tools stay (agy cannot remove them): it runs in agy's `default` mode and Tendly declines every permission request except Tendly's own tools (`mcp_tendly_*`); tools agy runs without asking (reading its own folder, `list_resources`, `read_resource`, `manage_task`, anything the person's `permissions.allow` covers) cannot be declined; structured chat only |

`tendly_worktree` (brain only, checked on the server at every call) takes back the disk space of finished tickets' worktrees. `{action:"list",workspace_id,limit?,cursor?}` pages through them (20 by default, at most 50): `id`, `branch`, `ticket`, `status`, `reasons`, `size_bytes`, `reclaimable_bytes`, `auto_at`. `{action:"clean",ids,mode:"artifacts"|"worktree"}` takes only ids from that list, never a path, and has no force; what does not meet the rules is skipped with the reason. A worktree without an `id` was not recorded by Tendly and is only listed. The rules are in [API → Worktree cleanup](api.md#worktree-cleanup).

A session with a role always gets Tendly's tools, whatever the preference or its own switch says: a worker without them could not report. The brain keeps any MCP servers of your own; they are not Tendly's to take away.

The person can switch a brain’s client in the current chat or hand its open work off to a new brain. Where a client's launch can take tools away (Claude Code, Codex), the brain loses the ones that would let it do the work itself; elsewhere (Antigravity, Pi) it keeps its own tools and is asked to hand work out.

New `tendly_ticket` code tickets get a cross-review condition unless they already specify `kind: "review"` in `acceptance`. Set `review: false` on a ticket to disable review, or mark an integration ticket with `integration: true` so R0/R1 non-integration code tickets in its `depends_on` (without `review: true`) defer cross-review until the integration ticket is reviewed ("Will be reviewed in {key}"). R2/R3 constituents (including R1 tickets raised to R2 by workspace sensitive paths) keep standalone cross-review. Cancelling the integration ticket restores cross-review on uncovered constituents. Preferences controls the default. When no usable endpoint on a different client has known quota above its reserve, Tendly skips the review and continues evaluating the other conditions.

`tendly_review_diff` reads the assigned ticket's diff against its recorded baseline (or the incremental diff since the previous reviewed HEAD on round 2+). Call it with no arguments for the first page, then pass the returned `next_offset` as `offset` until it is null. Reviewers should focus strictly on this ticket's changes, trust checks already reported as passed by the author in `ready`, and only run small targeted read-only checks if a concrete bug is suspected. Further `tendly_review_diff` calls are refused once the round's tool-call or duration budget limit is reached. Tendly sets the review depth from the diff size.

`tendly_verdict` (reviewer) takes the `condition` number its job named, a `verdict` and a short `summary`. The verdict is `pass` (meets it) or `blocking` with `issues`, one per problem (fails it; the brain and the person are told). When stopping because the review budget was nearly exhausted or reached, set `limited: true` and list untouched files or checks in `uncovered`. When reviewing an `integration: true` ticket, prefix each blocking issue with `[Key]` when it belongs to a constituent ticket so follow-up fix drafts preserve attribution. A reviewer judges only `review` conditions: a `command` passes or fails by its exit code as Tendly runs it, and a failure goes to the brain with what it printed. A verdict is refused when the worktree's code changed since the job was handed out (HEAD, tracked changes or untracked files; ignored files such as installed dependencies do not count), and once the ticket left review or the person decided the condition.

For a review verdict, copy the `review_round` UUID from the current job message. Tendly accepts it only from the assigned reviewer while that round is active. A review already running with a job message from before round IDs were introduced can omit the field.

`tendly_report` takes a `state` (`progress`, `waiting`, `ready`, `blocked`, `failed`, `no_action`), a short `summary`, an optional `detail`, and, only with `waiting`, a `question` for the person. Use optional `phase: "coding" | "verification" | "wrap_up"` to tell dispatch how much implementation remains. On a `blocked` report, `endpoint_failure: "quota" | "rate_limit" | "auth"` identifies a failure of the worker's own endpoint. Tendly keeps the report as evidence and attempts automatic recovery before issuing a blocked notification. `GET /api/sessions/:id/reports` lists reports.

A report may also carry `notes`, the ticket's **progress note**: an object with the text fields `done`, `current` (the step it is on), `next`, `findings` (key findings and decisions) and `uncommitted` (what is changed and not yet committed), each at most 3,000 characters and none holding a credential. A field sent replaces that field's text (so a worker repeats what still holds), a field left out keeps it, and an empty string clears it. The note belongs to the ticket, not to the session: Tendly keeps it in its own database (`ticket_progress_notes`, migration 0045), never in a file in the worktree, where a commit, a merge or the removal of the checkout could take it away or carry it into the diff. Only the ticket's current worker may write it; a session a restart replaced is refused. The worker instructions ask for an update at each important point (a plan settled, a step finished, before a long build or test, before anything that may cut it off), not with every report. The result of a report that carried notes includes `notes_revision`. When a restart or a change of endpoint or client gives the ticket a new worker, its first message carries the newest note and a summary of the worktree (see [Super agent](super-agent.md#换端点续做)); the person reads the same note in the ticket's detail.

A question can be made quick to answer. With a `question` (and only then) a report may add:

- `options`: up to 6 short replies (each at most 80 characters), e.g. `["A", "B"]` or `["Done"]`. The ticket row and the "Waiting for you" list show them as buttons; one click sends that reply to the worker. Typing an answer stays possible.
- `command`: one command the person is asked to run (e.g. `git push origin refs/tags/v1.2.3`), shown in a code line with a copy button.
- `check`: for a question that only waits for the person to do something outside ("tell me when X is done") which the worker can detect read-only. `{ "run": "git ls-remote --exit-code origin refs/tags/v1.2.3", "expect": "…", "every_seconds": 45, "timeout_minutes": 60 }`. Tendly runs `run` in the worker's own checkout every `every_seconds` (30–300, default 45) until `timeout_minutes` (1–240, default 60). When it exits 0, and its output contains `expect` if given, Tendly records the question as answered automatically and sends the worker "Done — Tendly detected it automatically", so it goes on without the person coming back. The row shows "Goes on by itself once done" while it watches.

  `run` is one command without a shell, quotes, expansions or redirections, and only a read-only `git` subcommand (`ls-remote`, `rev-parse`, `show-ref`, `cat-file`, `log`, `describe`, `merge-base`, `status`) or `gh` (`release view|list`, `run view|list`, `pr view|checks|list`); options that write a file, run a program or open a browser (`--upload-pack`, `--output`, `-c`, `--web`, …) are refused. Each run has stdin closed, prompts disabled and a 20-second timeout. A check stops when the worker reports again, when its ticket leaves running or changes worker, when anyone answers the question, or when its time runs out (the row then asks for a manual answer). It waits while dispatch is paused and the worker is stopped.

  Tendly, not the worker, polls: a worker looping inside its turn would keep the turn open, run into its client's command timeout, spend tokens and stop at a restart.

Every question records who answered it (`person`, `brain` or `auto`) and what was said: a message from the person or from the brain (`tendly_session` `message`) to a worker whose newest report is an unanswered question answers it. The row then shows "You answered", "The brain answered" or "Detected done automatically" until the worker reports again, and the ticket no longer counts as waiting for the person. The brain sees a question's replies, command and check in its inbox line.

A worker's turn that ends without a report is noticed by its turn, not its words: each finished turn is recorded with whether a report came during it. After a turn that completed without one, Tendly asks once (a message telling it to report and start nothing new). It does not ask after a turn you interrupted or one that failed, nor again after the turn its own reminder started, so a worker that will not report is left as it is and shown as unreported.

For `tendly_session` with `action: "message"`, `mode` defaults to `"queue"`. An idle
session receives the message immediately. A busy session receives it on its next
turn. Pending messages for the same session are joined in arrival order with blank
lines, within the 32 KiB message limit. They survive a Tendly restart and appear in
the worker's chat queue. `mode: "steer"` injects into a running turn on supported
clients, or queues with a `reason` when steering is unavailable. The response's
`delivery` is `"delivered"`, `"queued"`, or `"steered"`. A stopped structured session
resumes through the normal message path, which reports any startup error.

What each client can do in supervised work, and what it falls back to, is part of `GET /api/clients` and `tendly_list clients` (`capabilities`: `steer`, `approvals`, `role_prompt` and plain-language `limits`). Every client can be steered: a message sent while Antigravity works is another ACP prompt, which agy joins to the running turn. Pi never asks before running a tool, which its chat says.

## Limits

- A session can read and message only the sessions it started, and a session started this way cannot start more. At most four it started may run at once. Started sessions are temporary unless the agent asks to keep them.
- Agents cannot answer or even see the cards: those live under `/api/agent-activity/`, which an agent token does not open.
- A call from another machine never reaches a third, and a session another machine started cannot start sessions, there or anywhere.
- Agents cannot read other sessions' conversations, approve their own tool calls, change their own permission mode, or sign accounts in or out.

The token identifies the caller; it is not the security boundary. On a deployment without an access token (the local default), any process running as you can already call Tendly's whole API. What protects the changes that matter is the confirmation in your window.

### Planning across workspaces

The brain can discover every registered workspace with `tendly_list {what:"workspaces"}`. Its `tendly_status` gives the session, working directory and endpoint. Workspace and checkout metadata belong to its workers.

Set `workspace` to a workspace name or id for each `tendly_ticket plan` or `add` ticket and in `update.changes`. When exactly one workspace exists, the field can be omitted. With multiple registered workspaces, an omitted or ambiguous selection returns the available names and ids. The resolved `workspace_id` determines the worker directory, worktree and branch, verification, and where worker reports and `tendly_show` resolve file paths. Restarting a ticket keeps that checkout. Changing providers on restart requires the new provider’s usable `endpoint_id`.

Requirement-level `command` and `file` acceptance conditions each take their own `workspace` with the same selection rules. Each check runs at its named workspace root. Ticket-level checks use the ticket checkout.

Use local ticket keys in `depends_on` or use ticket ids from `tendly_ticket get` to depend on another requirement's tickets. A dependency can cross workspace boundaries as long as both tickets belong to the same brain. Tendly dispatches the dependent ticket after the upstream ticket is delivered.

### Naming another machine for a ticket

`tendly_ticket plan`, `add` and `update.changes` accept `machine`: the name or id of a [paired machine](security.md#paired-machines). Tendly stores the pairing's id and shows it as `machine`, with `machine_name` beside it (null once unpaired). Omit it for this machine; an empty string in `update` goes back to this one. A ticket that has started cannot change it. It never starts here instead: while the machine is away or full the ticket waits, with the machine and the reason in `waiting_for`.

The brain finds machines with `tendly_machines`, and their endpoints and workspaces with `tendly_list` and `machine`. It has no `tendly_spawn`; a worker has neither.

Planning refuses, and says how to fix it:

- a machine that is not paired, or a name that several have (give the id);
- a risk above R1, any `push_to`, an `external` or `release` deliverable, `integration`, and code with `isolated: false`;
- a missing `endpoint_id`, which must be one of that machine's, and any `fallback_endpoints` or `providers`. Changing the machine needs the new endpoint in the same call;
- when the machine answers: a grant below `spawn`, a version that cannot run tickets, and an endpoint that is missing, unusable or for another client, or does not have the model or effort.

A machine that no longer accepts this one is not away: planning is refused until the two are paired again. When it cannot be reached or answers 5xx, the ticket is still saved and the result says what was not checked: `warnings` (`key`, `message`) from `plan`, `warning` from `add` and `update`. If the person raises the ticket to R2 or above later, it is held until its machine is changed.

Acceptance commands and reviews still run on this machine. Files on the other machine's disk cannot be read here, so conclusions belong in the report or in commits on the branch. The commands run the code that came from the other machine; the ticket says where it is from.

Not supported yet: choosing a machine by itself, R2/R3 tickets, pushing, cloning a missing repository, submodules and Git LFS, attachments, passing a ticket on to a third machine, and Windows.

A ticket that was sent has `remote` in `list` and `get`: `status`, a `message` that says it in a sentence, `updated_at`, and the `workspace` and `session_id` there. Its reports, questions and messages work as for any ticket: `tendly_session message` with the ticket's id reaches the worker there. When its worker was interrupted there, or may not have got a message, nothing goes on by itself; the person decides between two actions:

- `continue` (`ticket_id`, optional `message`, or `resend` with the id of the message that may be lost, from `remote.messages.uncertain` in `list` and `get`) has the same worker go on;
- `restart` with `machine` sends the ticket out again as a new run: to the same machine, to another one, or here with an empty string. Another machine or client, or coming back here, needs an `endpoint_id` of that machine in the same call. The rules above apply. `note` in the answer says which work is here and which is not.

See [When it does not simply go on](api.md#when-it-does-not-simply-go-on).

### Choosing a ticket's model and thinking depth

`tendly_list` with `what: "endpoints"` lists each usable endpoint's `models` (IDs, names and per-model `efforts`), the available `efforts` across those choices, and `models_fetched_at`. Discovery uses the same cached model catalog as ordinary sessions. A configured model list limits the choices. If discovery fails, the response includes `catalog_error` and retains the configured choices.

Set optional `model` and `effort` on a `plan` or `add` ticket, in `update.changes`, or at the top level of `restart`. An unlisted model is rejected with the available IDs. Effort values are `low`, `medium`, `high`, `xhigh` and `max`. New tickets, endpoint changes and restarts use the destination endpoint's settings for omitted fields. For an update on the same endpoint, send an empty string to clear an override. A worker ignores the requested depth if its model exposes no depth control.

Choose faster, cheaper models with low effort for mechanical tasks and stronger models with high effort for design, troubleshooting and merges.

### Choosing a ticket's base and push targets

For isolated tickets, `tendly_ticket plan`, `add` and `update.changes` accept `base` (a Git ref) and `push_to` (an array of existing branch names on `origin`, plus optionally `refs/tags/<name>` entries that each authorize creating one new tag). With a base, Tendly fetches before resolving the starting commit, unless the base is a full commit ID the repository already has: that one is used as it is, without the network. A failed fetch or a missing base holds the ticket with a reason. Omit the base to start from the workspace's current local branch. To clear it before the worker starts, update it to an empty string. An empty `push_to` grants no push targets. The requirement API and `tendly_ticket get` show both fields. Restart keeps the worktree and push policy.

To cherry-pick a fix into the test branch before testing, set `"base": "origin/test"` and `"push_to": ["test"]`. Tell the worker to run `git cherry-pick <sha>` in its worktree and stop and report if it conflicts. After a successful pick, it can run `git push origin HEAD:test` and hand off for testing. Pushes must be fast-forward updates to the named branches. Worker instructions forbid force options, deleting remote branches and bypassing Git hooks.

A `push_to` entry of the form `refs/tags/v0.1.153` lets the worker push that one tag, and only if `origin` does not have it yet. The worktree's push protection rejects an existing tag of the same name (so it can never be moved or overwritten), tag deletion, any tag not listed, and wildcards are refused when the ticket is saved. Because a tag push publishes, a ticket that lists a tag is at least R3. When a push is blocked, the message says it comes from the ticket worktree's push protection and points to pushing from the main repository or authorizing the ref in `push_to`.

### Ticket risk tiers

Set optional `risk` (`R0`, `R1`, `R2`, or `R3`) and `risk_reason` on tickets in `plan` and `add`, or in `update.changes`. Use R0 for read-only conclusions, R1 for ordinary code, R2 for sensitive code, and R3 for release or production. With no tier specified, a conclusion with no push targets defaults to R0 and other work to R1. A main, master, or release push target, or a new tag in `push_to`, or a `release` deliverable raises the ticket to R3. An external deliverable is at least R2. A ready change matching a workspace brief's sensitive paths raises it to R2.

Only the person can lower a tier, and the ledger records their reason. R0/R1 are delivered automatically after their automated checks pass by default. Add a `person` condition when a person must check the result, such as confirming a screenshot. R2/R3 require human acceptance, and R2/R3 code changes keep cross-review even when the cross-review preference is off. Non-code deliverables (`external`, `conclusion`, `release`, `file`) without code commits relative to baseline do not trigger code cross-review even at R2/R3; they rely on command checks and human acceptance.

### Integration review & review budgets

- **Integration tickets (`integration: true`)**: Available in `tendly_ticket` `plan`, `add`, and `update.changes` on `code` tickets (`review: false` is rejected on integration tickets). R0/R1 non-integration `code` tickets listed in `depends_on` defer cross-review unless `review: true` was explicitly set on them. The integration review covers `review_base..HEAD` and lists constituent tickets, risk tiers, branches, and commits in the reviewer prompt; blocking findings should prefix `[Key]` when attributable.
- **Review budget settings**: Configurable in `orchestrator.json` / `GET`+`PUT /api/orchestrator/settings` via `review_max_tool_calls` (1–500, default `30`) and `review_max_duration_secs` (1–3600, default `300`). Approaching the cap (~80% tool calls or ~70% duration) sends a warning to the running reviewer; hitting the cap (~100% tool calls or ~90% duration) tells the reviewer to submit `tendly_verdict` immediately (`limited: true` + `uncovered` allowed). Timing out at 100% duration without a verdict invokes the unsubmitted-verdict handler (`verifier::handle_unsubmitted_verdict`), stopping the turn and notifying the brain.
- **No-commit non-code deliverables**: `external` (e.g., test-instance deploy & regression, R2 by rule), `conclusion` (read-only investigation), and `release` (R3 external publish) tickets do not auto-attach `Cross-review` when they have no code commits relative to baseline. If a `review` condition is present on such a ticket without commits (or on any `release` ticket), Tendly skips launching a reviewer and marks the condition passed with the skip reason on ready. If an `external` or `conclusion` ticket actually commits changes (e.g., hitting sensitive paths), cross-review runs as usual.

`settle` (`ticket_id`, `reason`) marks a finished ticket done when its conditions cannot all be met, such as a reviewer that never concludes: a ticket waiting for acceptance is delivered with its unmet conditions overridden on record, and any open review is ended. On a delivered ticket it ends the review still running or retrying after delivery. `end_review` (`ticket_id` or `ticket_ids`) ends those reviews for one or more delivered tickets: the reviewer is stopped and nothing is retried or notified. At R0/R1 the brain does both at once. At R2/R3 `settle` needs a `reason`, and the person confirms in the Tendly window (the call waits up to 5 minutes; a decline or no open window is an error).

### Routing tickets to backup endpoints

`tendly_ticket plan`, `add`, and `update.changes` accept the following optional fields.

- `fallback_endpoints` is an ordered array of up to 32 profile IDs from `tendly_list endpoints`. An empty array keeps dispatch on the selected endpoint. An omitted field uses inference. Update it to `null` to restore inference.
- `providers` lists allowed clients using `claude_code`, `codex`, `pi`, or `gemini`, including the primary client. It also restricts an explicit fallback list. Update it to `[]` to remove this restriction.

Dispatch tries `endpoint_id` first, then the ordered alternatives. Inference considers the selected client by default. A scope under `apps/web`, `frontend`, or `ui` also admits Claude Code and Gemini. Within the allowed clients, Tendly considers the last-used profiles and recent endpoint health. A backup uses the model and thinking depth configured on that profile. Use `get` with `ticket_id` and `fields: ["details"]` to inspect the stored policy and switch history.

### Managing endpoints

`tendly_endpoint` changes an endpoint only once you approve its card in the window; with no window open it fails and nothing changes. This holds for `delete` as well. Everything below also works on an endpoint that uses the host's own configuration (`host_configuration: true`): there, `update` takes only `name`, `environment` and `context_windows`, and none of them writes to the host's files.

- `disable` with `id`, and optionally `reason` and `until` (RFC 3339): no new tickets or reviews go to it, backup routing skips it, and `tendly_ticket plan`/`add` naming it is refused with that reason. Running sessions carry on; its configuration and key are kept. `enable` switches it back on; a pause with `until` ends by itself. The notice offers **Undo**.
- `update` with `environment` merges into the endpoint's variables for new sessions: a string sets one, `null` removes the entry, `{"kind": "unset"}` removes the variable from the session's environment. For example `{"action": "update", "id": "…", "environment": {"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"}}`. Secrets are refused: a key or token name with a plain value, a secret reference, or a change to a variable that holds one. You type those in the window.
- `update` with `context_windows` merges windows for that endpoint's models: `{"<model id>": {"context_window": 180000, "auto_compact": true}}`, or `null` to remove one. A window larger than the model's own is refused. `auto_compact` (Claude Code only) has it compact there through `CLAUDE_CODE_AUTO_COMPACT_WINDOW`. Nothing is set unless asked.
- `tendly_list endpoints` shows `enabled`, `disabled` (`reason`, `until`), `environment` (a secret only as `{"kind": "secret", "set": true}`), `context_windows`, and `context_limit`: a limit its own setup puts on Claude Code, from its environment or its host configuration's `settings.json` (`CLAUDE_CODE_AUTO_COMPACT_WINDOW` only), as `{"tokens": 150000, "source": "host_settings"}`. A session runs with the smallest of that, its window and the published one. A disabled one has `usable: false` and `reason: "disabled"`.

See [Configuration](configuration.md#managing-an-endpoint) for the window's side.

### 额度保留

`tendly_list endpoints` 的 `below_reserve` 表示该端点是否低于保留线，`quota_reserve` 包含阈值、未知状态、提示及各窗口剩余和重置时间。选择 worker 端点时同时查看 `usable` 和 `below_reserve`。

`tendly_ticket plan` 的 `warnings` 和 `add`、`update`、`restart` 的 `warning` 会提示低额度。调度器优先找额度充足的备选端点。可用端点尚未腾出时，工单排队并显示原因。运行中的编码工单可以在回合间自动换端点，验证或收尾阶段可继续使用原端点。

### Brain query summaries

`tendly_ticket` with `action: "list"` returns open requirements and brief ticket rows with their IDs, stage, provider, endpoint, model, current worker ID and latest report summary. Done requirements are counted and can be included with `include_done: true`. Cancelled tickets are counted in their requirement. If a response contains `next`, pass that object to `tendly_ticket` for the next page.

`tendly_ticket` with `action: "get"` and a `requirement_id` or `ticket_id` returns summaries. Task text and acceptance output show up to 200 characters and their original character counts. Acceptance includes status and the reviewer's conclusion when available. Default list and get responses fit within 12,000 bytes of JSON. Use `next` for omitted rows.

Request the full stored text for one ticket with `{"action":"get","ticket_id":"…","fields":["task","acceptance_output","report"]}`. Select only the fields needed. `report` returns the ticket's latest report, `acceptance` returns the full conditions and triage records, and `details` returns the ticket record. For requirement-level acceptance, output or details, pass `requirement_id` without `ticket_id`. Explicit full-field responses can exceed the default budget.

`tendly_session` with `action: "restart"` ends a session's client and starts it again on its endpoint's current configuration (environment, proxy, context window; the session's model and depth stay), continuing the same conversation. With `id` it restarts a session the caller started, or the current worker of a ticket it owns: after the running turn by default, or at once with `immediate: true`, which cuts that turn. Without `id` (or with its own) it restarts the caller itself, always after the caller's current turn ends, since ending its client mid-call would cut off the answer; it returns `restart: "queued"` saying so, and `immediate` is refused. A session that is being started and has not got its task yet restarts after the turn of that task, with `immediate` too (`restart: "queued"`): nothing reaches a client ahead of its task. A restarted session asked for by an agent gets a short `[Tendly] This session was restarted…` message that starts its next turn. A conversation that cannot be continued is refused, never restarted fresh.

`tendly_session` with `action: "result"`, `"wait"` or `"message"` accepts a session ID or a locally owned ticket ID. A ticket ID follows its current worker. An explicit session ID can follow a previous worker. The response links the session, ticket and requirement, including the previous or next session when applicable. `result` and `wait` return a bounded `last_reply`. When clipped, pass the returned `last_reply_full` arguments to `tendly_session` to read the full reply.

### `tendly_note`

The brain keeps what Tendly remembers: one line each, global (no
`workspace_id`) or for one workspace. A worker may `list` its own
workspace's notes and the global ones, but writes none.

| Action | Additional arguments |
| --- | --- |
| `list` | None, or `workspace_id`. Returns the notes in that scope. |
| `add` | `content` (one line), optional `workspace_id`. |
| `update` | The note `id`, `content`, and the same `workspace_id`. |
| `remove` | The note `id`, and the same `workspace_id`. |

A note that looks like a credential is refused. When a worker starts, its
first message carries its workspace's notes and the global ones, within a
budget; the worker follows up with `tendly_note action=list`. The person asks
the super agent in chat to remember, change or forget a note, and can also
edit a workspace's notes from its menu in the Tendly window. Use `list` for
current values, including after context compaction.
