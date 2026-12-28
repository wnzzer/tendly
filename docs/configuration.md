# Configuration

Commands, state directory, credentials, host-configuration reuse, per-session environment and every `TENDLY_*` variable. Back to the [README](../README.md).

## Commands

| Command             | Description                                                    |
| ------------------- | -------------------------------------------------------------- |
| `tendly`            | Start the server in the background and wait until it responds  |
| `tendly --lan`   | Same, but reachable from other machines on the network         |
| `tendly status`  | Show whether it is running, its URL and the access token       |
| `tendly logs`    | Print the background server's log                              |
| `tendly restart` | Stop, then start again                                         |
| `tendly stop`    | Stop the background server                                     |
| `tendly service install` | Start Tendly with this computer (see below)            |
| `tendly service uninstall` | Stop starting it with this computer, and stop it     |
| `tendly service status` | Whether the service is installed and answering           |
| `tendly serve`   | Run in the foreground (for systemd or another supervisor)      |
| `tendly init`    | Create the state directory without starting anything           |
| `tendly mcp`     | Tendly's [agent tools](agent-tools.md) as a stdio MCP server |
| `tendly update`  | Install the latest npm release over this install (see below)   |
| `tendly update --check` | Only say whether a newer release exists                 |
| `tendly update --official` | Install a release your npm registry has not synced, from registry.npmjs.org |

If a start fails, the command prints the reason from the log and exits with a non-zero code. On Windows, `tendly stop` ends the gateway and its agents at once, since Windows has no gentler signal to send a background console program.

### Starting with the computer

`tendly start` is gone after a reboot. `tendly service install` registers Tendly with the system's own per-user mechanism, so no administrator is needed, and starts it now:

- **Linux**: a systemd user unit, `~/.config/systemd/user/tendly.service`, running `tendly serve` with `Restart=on-failure`. Lingering is switched on (`loginctl enable-linger`) so it starts at boot rather than at sign-in; where that is refused, the command prints the `sudo` line to run.
- **macOS**: a launch agent, `~/Library/LaunchAgents/com.wnzzer.tendly.plist`, kept alive after a failed exit. It starts when you sign in.
- **Windows**: a `Tendly` value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` that runs `tendly start` at sign-in.

The service is written with this binary's path, the state directory, the `--lan`/`--tailscale` flags given to `install`, and the `PATH` of the shell that ran it, since a service manager would not otherwise find `claude`, `codex` or `node`. Run `install` again after changing any of those. Port, token and other settings stay in `config.toml`. The log is the same `tendly.log`, so `tendly logs` still works. On Linux and macOS, once the service is installed, `tendly start`, `stop` and `restart` go through the service manager, and an update restart works through it (exit 75).

A unit or agent at that path that `tendly service install` did not write is left alone: `install` and `uninstall` refuse and say so, unless given `--force`.

### Updating

`tendly update`, or **Settings → Updates** in the page, downloads the new release from the npm registry, checks it against its published SHA-512, tries it, and only then replaces this install's own files. Neither npm nor Node is run. It works for an npm global install and for a single executable from a release; a source build is not updated, and the page shows the release link instead. The page and the terminal show how far the download is.

The registry is, in this order: `TENDLY_NPM_REGISTRY`; the one chosen under **Settings → Updates → Download source**; `npm_config_registry`; the `registry` in the user's `~/.npmrc` (with its `_authToken` and `https-proxy`, if any); registry.npmjs.org. Installing a client from **Settings → Clients** uses the same one, except Pi, whose executables are published on GitHub. What a registry serves runs on this server, and its checksums come from it too, so name only one you trust.

If that registry is a mirror (npmmirror, a company proxy) that lags the official one, the release can exist on registry.npmjs.org while the mirror still has no binary package for this machine for it, so it is not offered. The server asks registry.npmjs.org as well (only when the registry in use is a different one, and a failure or timeout there is ignored) and, when the official registry has a newer release with this machine's binary, the page and the top bar say **your npm mirror has not synced it yet**. The button then installs that version from registry.npmjs.org; when the install is not writable the page shows the command instead. `tendly update --official` does the same from a terminal.

While there is an update to finish, the page's top bar shows an icon for it: the new version number while a release is available, **Restart to finish updating** once it is installed. Hovering names the current and new versions; clicking opens the release notes link and the same install and restart steps as Settings → Updates. It cannot be dismissed. It is read from the server on every page load and every 30 minutes, so it survives reloads and restarts and goes away only when the server runs the newest version. A failed check or an install that cannot update itself shows nothing there; Settings → Updates explains those.

Installing does not restart anything: a restart stops every running session, so the new version waits on disk until you choose. In the page, restarting says how many sessions (and how many ticket workers) it will stop and asks again. It restarts a background gateway (`tendly` / `tendly start`) through a detached `tendly restart`; a gateway systemd runs as `tendly serve` exits with status 75 so the unit restarts it (`Restart=always` or `Restart=on-failure`). Anything else — a `serve` in a terminal, another supervisor — is restarted by hand.

A global install made with `sudo` is not writable by the server's user, so the page shows the `sudo npm install -g …` command to run instead. Reinstalling without `sudo` under your own npm prefix (`npm config get prefix`) lets the button update it next time.

Tarballs with `SHA256SUMS` are also attached to every [release](https://github.com/wnzzer/tendly/releases).

## State and credentials

New installations initialize state at **`~/.tendly/`**, independently of project directories. Run **`pnpm run init`** (not `pnpm init`, which is pnpm's package-initialization command), or `tendly-server init` for a built binary; first server startup can also initialize it. This creates state only, not a system service or a downloaded installation.

Path priority: `TENDLY_STATE_DIR` → `TENDLY_HOME` → an existing `./.tendly/tendly.db` for legacy compatibility → `~/.tendly`. Existing local data is never silently moved. Set `TENDLY_HOME` explicitly to use the home directory while running from an older checkout. Keep the selected state directory between restarts:

```text
~/.tendly/
├── tendly.db
├── sessions/<session-id>/   # generated native CLI configuration/history
│   └── configurations/<revision>/ # fresh isolated home after confirmed configuration switches
└── accounts/<account-id>/   # private manifest and native-owned account configuration
```

Configuration directories are 0700, generated Codex config files are 0600. The native client manages its login cache. These paths can contain credentials; don't commit/share them. Use SQLite Online Backup for the DB and protect backups of native state separately.

API-key profiles hold a **reference**, e.g. `env:TENDLY_SECRET_WORK`, never the key itself. The key behind it lives in one of two places:

- **Saved in Tendly** (the default in the profile form): paste the key and it is written to `<state>/secrets.toml` (0600, owner only) under a name made from the profile's name. It is usable at once, with no restart, and the API only ever lists names, never values. Deleting a profile removes a saved key no other profile uses.
- **A server environment variable**: set `TENDLY_SECRET_WORK` for the server (or as `secret-work` in `config.toml`) and restart. When both exist, the environment wins.

Tendly resolves the selected reference on the backend and injects its value into the selected child-process destination variable.

New sessions without a host-reference profile use separate generated native configuration directories. **Loaded native histories are different:** resuming uses the original client configuration/login/history directory, after explicit confirmation. These loaded sessions share their source account/configuration, do not copy credentials into Tendly, and do not add endpoint/model/permission-policy overrides. Structured mode supplies the required stdio transport flags separately. Explicit advanced environment overrides are optional. Metadata listing uses official SDK/app-server APIs, makes no model request, returns at most 500 workspace-scoped items, and reports truncation. Missing/incompatible native clients produce an actionable error rather than scraping terminal output.

### Reuse the host's existing configuration

In **Endpoint profiles → Import existing configuration**, choose the host's Codex or Claude Code source, name it, and confirm shared configuration. Then choose that profile when creating a new session. Repeated imports return the same profile instead of duplicating it.

There is no default endpoint. The new-session and new-super-agent forms preselect only the endpoint this client last used, while it is still usable (the server remembers it as `last_endpoint_profile_id` in preferences whenever a session is started on it); otherwise nothing is preselected and you choose. Endpoints that cannot start a session (no key, not configured, signed out, allowance or balance used up) are listed greyed out with the reason. Preferences no longer have a "Default endpoint" setting; a default saved by 0.1.140 or earlier becomes the last-used endpoint if it is still usable and is dropped otherwise. Refreshing the profile list never silently replaces a valid account already displayed in an open form. See [Endpoint profiles](endpoint-profiles.md).

Importing **does not rebind existing sessions**. If a session still asks for login, check its configuration badge: an isolated session uses a separate login environment even when a host profile exists. Create a new session with the imported host profile to reuse its valid sign-in. The UI now distinguishes this case explicitly.

- Discovery checks directory availability only. It does not inspect credential contents, claim that login is valid, launch a client, or perform inference.
- Source resolution follows the same deployment settings as native history: `TENDLY_CODEX_HISTORY_DIR` → `CODEX_HOME` → `~/.codex`, and `TENDLY_CLAUDE_HISTORY_DIR` → `CLAUDE_CONFIG_DIR` → `~/.claude`. These are the **server user's** directories, not the browser machine's.
- A reference pins the provider, source ID, canonical directory and original directory-environment context. A changed/deleted source is rejected at create/start. The **directory's contents remain live**, not an immutable copy; native configuration changes can affect subsequent starts.
- The original unset-versus-explicit `CODEX_HOME`/`CLAUDE_CONFIG_DIR` state is preserved. On macOS, explicitly setting even the default Claude directory can select a different Keychain login context. Explicit absolute paths keep their original spelling; relative directory variables are rejected because the workspace changes the child's working directory.
- Tendly neither creates a new config home nor rewrites the source settings. The native client still manages its own credential refresh and conversation history. Existing login is reused when valid; reauthorization can still be required by the provider.
- Host-reference profiles support rename, advanced environment defaults and removal of the reference. Direct endpoint/model/proxy/permission fields and the native source identity remain read-only. Removing one never deletes the native home, logs out the account, or removes snapshots from existing sessions.
- Native clients inherit the backend process's environment, excluding Tendly's private secret namespace/access token and required native-context removals. Tendly does not source shell startup files or import aliases, shell functions, temporary exports or flags from another terminal. There is no generic import/conversion of CLIProxyAPI token JSON.

This is an explicit **shared native configuration reference**, not a copied account or a claim of process-level credential isolation. The separate official-account manager creates its own private account directories; imported host references retain their existing source directory. Each new session gets its own process/conversation; loading a specific old conversation remains **Load existing session**. Managed account/profile ownership must not be broken by deleting its profile independently.

## Settings file

Everything a deployment decides — whether it is reachable from other machines, on which port, with which token — lives in **`<state>/config.toml`**, so it is written once rather than remembered as a handful of variables:

```toml
lan = true              # reachable from other machines (same as --lan)
port = 28789            # or addr = "192.168.0.9:28789"
token = "..."           # TENDLY_TOKEN
instance_label = "novel box"
allowed-origins = ["http://box.local:28789"]
```

Any other key names the `TENDLY_` variable it spells (`shell`, `claude-bin`, `browse-roots`, …); dashes and underscores are the same, a full `TENDLY_*` name is accepted as written, and a list becomes the comma-separated form those variables already take. Keys always land under that prefix, so this file cannot set a variable outside Tendly's namespace.

### Conversation runtime

Structured Codex, Claude Code and Pi conversations run directly in Rust. There is no JavaScript chat adapter or runtime selection. Account sign-in, native history and file search still use Node helpers.

Precedence is command line → environment → file → default. `--lan` outranks the file only about the host: a port written down is still the port that was meant. `TENDLY_HOME` and `TENDLY_STATE_DIR` cannot come from the file, which lives inside the directory they choose.

## Managing an endpoint

**Settings → Endpoint profiles** manages each endpoint; agents do the same through `tendly_endpoint` ([Agent tools](agent-tools.md#managing-endpoints)), and every change they make waits for you to approve it in the window.

All three settings below belong to Tendly, so an endpoint that runs on the host's own configuration (an imported **Host Claude Code configuration**, or an official account) takes them too: pausing it, its environment variables and its context windows never write to the host's configuration files. Such an endpoint names no model of its own; its window applies to the model its catalog reports as its default (once that list has been read), or to the model a session picks.

### Enable and disable

Each endpoint in the list has a switch; an open endpoint shows the same switch at the top of its settings, with an optional **Reason** and **Enable again at** time. A disabled endpoint carries a *Disabled* badge and its reason in the list.

- It takes no new tickets and is never chosen as a cross-reviewer. Backup routing and automatic endpoint switches skip it, and `tendly_ticket plan`/`add` naming it is refused with its reason, so the brain picks another endpoint. A queued ticket that names it waits (or moves to a backup endpoint) as it would for any endpoint that cannot be used now.
- Sessions already running on it are not stopped.
- Its configuration and key stay as they are: switched back on, it can be used at once. A pause with an end enables itself when that time passes.
- REST: `PUT /api/endpoint-profiles/{id}/enabled` with `{"enabled": false, "reason": "…", "until": "2026-12-08T09:00:00Z"}` or `{"enabled": true}`. The list (`GET /api/endpoint-profiles`) shows `enabled`, `disabled` (`at`, `reason`, `until`), and `reason: "disabled"` while it lasts. Stored in the `disabled` column (SQLite migration 0047).

Deleting an endpoint still asks first in the window, and so does `tendly_endpoint delete`; disable one you may want back instead.

![A disabled host-configuration endpoint: the list switch and badge, and its reason and end in its settings](assets/endpoint-management.png)

### Environment variables

An endpoint's variables are given to every session started on it afterwards (see [Advanced environment configuration](#advanced-environment-configuration) for the rules): set a value, remove the entry, or **Unset** a variable the session would otherwise inherit. A secret reference shows only whether it is **Set** or **Not set**; its value is typed in that row and goes straight to Tendly's key store, and is never shown again. REST: `PATCH /api/endpoint-profiles/{id}` with `environment`.

For example, to have Claude Code compact at 400k tokens on one Claude endpoint, add `CLAUDE_CODE_AUTO_COMPACT_WINDOW` = `400000` as a plain value there, or ask an agent to:

```json
{"action": "update", "id": "<profile id>", "environment": {"CLAUDE_CODE_AUTO_COMPACT_WINDOW": "400000"}}
```

Agents cannot write secrets: a key, a token or a secret reference is refused, and so is changing or removing a variable that holds one.

![Endpoint environment variables: a value, an Unset, and a secret shown only as set](assets/endpoint-environment.png)

![An agent's tendly_endpoint change waiting for approval in the window](assets/endpoint-agent-confirm.png)

### Context windows by endpoint and model

Every endpoint has the same **Context windows** list under **Advanced**, whether it is an endpoint of your own, an imported host configuration or an official account: a row per model with its window, a row to add one (the default model, the chosen ones and the catalog's are offered), and for Claude Code **Compact at the window**. The model list no longer has a second place to set a window. Agents set the same windows through `tendly_endpoint update` with `context_windows`.

Ordinary chats and super agents use the same launch settings. After editing an endpoint, **restart the session** to reload the environment and window while continuing the conversation. A busy session can restart after its turn. An in-place endpoint switch or a handoff starts a new native conversation with the destination's settings. Neither operation copies the old endpoint's variables.

A window for this endpoint and model takes precedence over the shared model setting. Clearing it restores the shared setting, if any, then the client's own behavior. Published sizes are references and never become launch overrides. A named window cannot exceed a known model capacity. For Codex and Claude Code, when no model was selected, Tendly looks for the cached catalog's default model and then the endpoint's `default` row. Use `default` when the client chooses its own model and its catalog may be unavailable. A session with an explicit model skips that fallback.

- **Codex** gets `-c model_context_window=…` on each launch, including shared native configurations. Set this under **Context windows**. A similarly named environment variable has no special meaning in Tendly. The meter shows the usable window Codex reports after the next request. When it differs from the launch setting, hover over the meter to see both values. Codex controls automatic compaction separately through `model_auto_compact_token_limit`. Tendly leaves that setting alone.
- **Claude Code** gets `CLAUDE_CODE_MAX_CONTEXT_TOKENS`. **Compact at the window** also sets `CLAUDE_CODE_AUTO_COMPACT_WINDOW`. Explicit environment entries, including **Unset**, override these defaults. The `context_limit` field in `tendly_list endpoints` summarizes Claude environment and host settings. The per-model settings appear in `context_windows`.
- **Pi** gets `contextWindow` in the models of Tendly's generated provider. A restart refreshes that provider in the session's private `models.json`. Native Pi configurations remain client-managed.
- **agy** chooses its own context window. The meter uses its reported size when available.

**Reading the Claude Code meter.** A Claude Code session's context limit can also come from its environment, including `CLAUDE_CODE_AUTO_COMPACT_WINDOW` (or `CLAUDE_CODE_MAX_CONTEXT_TOKENS`) set to a number in the endpoint's or session's variables, or `CLAUDE_CODE_AUTO_COMPACT_WINDOW` in the `env` of a host configuration's `settings.json` (Tendly reads that one key and nothing else from the file). The session pane measures the context against the smallest of the endpoint or model window, that environment limit and the published window, and names where it came from: `63k/150k (host settings.json)`. With none of these set, the client's own figure stands as before. Claude Code can still report its model's full capacity. When that differs from the limit used for the meter, the tooltip also shows the client's reading. The client decides when it actually compacts.

REST: `GET`/`PUT /api/endpoint-profiles/{id}/context-windows` with `{"models": {"<model id>": {"context_window": 180000, "auto_compact": true}}}` (an empty `models` removes them all; the answer also carries `host_settings`, that one key's value). `GET /api/models/context?model=…&session=…` (or `&endpoint=…`) answers with `context_window` and `source` (`endpoint`, `model`, `environment`, `host_settings` or `published`), beside `configured`, `environment` and `published`. Windows are kept in `<state>/model-limits.json` beside the per-model windows, which `PUT /api/models/limits` replaces without touching an endpoint's own.

![The context windows list on a host-configuration endpoint, with the host's settings.json limit and the window in force](assets/endpoint-context-window.png)

![The same list on an endpoint of your own](assets/endpoint-context-window-regular.png)

![A session on a host-configuration endpoint measured against the 150k its settings.json sets, though Claude Code reports 1M](assets/session-context-in-force.png)

## Advanced environment configuration

Expand **Advanced environment** in an endpoint profile, new-session form or native-history loader. To inspect an existing session without launching it, use its sidebar settings gear or the pane's session-actions menu. A running session is read-only here; only `stopped` / `failed` sessions can save changes. Saving never starts, stops or restarts a process. Changes apply at its next explicit launch.

- Profile environment defaults are merged with new-session overrides and snapshotted into that session's effective explicit map. Existing sessions keep their snapshot until you restart on the updated endpoint. A restart retains the model, effort and session variables that differ from the prior endpoint snapshot. Editing an existing session **replaces the entire effective map**, not a partial merge.
- History loading with no overrides omits the environment field and preserves an already-imported session's map. Repeating an import with different explicit overrides returns a conflict (409); it never silently changes a running session.
- The inherited backend environment is not copied into SQLite or exposed by the editor. Another terminal's exports, shell startup configuration and an old session's temporary environment cannot be reconstructed from history. Native configuration files retain the CLI's own precedence; an environment overlay does not rewrite those files or promise to override every native setting.
- **Literal** assigns the exact value: `$PATH`, `${NAME}`, `~` and command-looking text are not shell-expanded. Literal values are plaintext local metadata, so never enter credentials there. **Secret reference** accepts only `env:TENDLY_SECRET_NAME`; type its value in the endpoint editor (Tendly's key store) or set that variable for the backend, and it is resolved only at launch, never returned as an editor value. **Unset** explicitly removes a child-process variable.
- Deleting an override is not the same as **Unset**. In a new-session draft it reveals any profile default; in an existing session's replacement map it drops that explicit value and leaves the base launch environment to apply. Native config-file settings still follow native-client behavior.
- Names use `[A-Za-z_][A-Za-z0-9_]{0,127}`. `HOME`, `USERPROFILE`, `PWD`, `OLDPWD`, `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `CLAUDECODE` and all `TENDLY_*` names are reserved, case-insensitively. Names containing `TOKEN`, `SECRET`, `PASSWORD`, `PRIVATE_KEY`, `API_KEY` or `AUTHORIZATION`, and proxy/base URLs containing user information, require a secret reference instead of a literal value (or may be unset).
- Limits: 64 explicit entries and 64 KiB of serialized JSON; literal and resolved secret values are at most 8192 UTF-8 bytes and cannot contain NUL. Profile defaults and per-session overrides must also fit the limits after merging.

An optional interactive **Terminal** still follows its shell's own startup-file behavior; that does not make those files or an old terminal's exports an imported native-session snapshot.

SQLite schema 6 adds explicit environment maps with empty defaults, preserving older records and snapshots. The backend advertises `session_environment` in `/api/health`; editors are disabled with an upgrade explanation when it is absent. Updating frontend files alone does not enable this API on an already-running old backend. Upgrade that backend through an orderly restart after saving/ending its active native sessions; do not interrupt them merely to enable the editor.

```text
TENDLY_DB                  # optional database path
TENDLY_HOME                # installation/state home; default ~/.tendly for new installs
TENDLY_STATE_DIR           # optional persistent state directory
TENDLY_ADDR                # default 127.0.0.1:28789
TENDLY_TOKEN               # access token; required by a binding that reaches other machines
TENDLY_ALLOWED_ORIGINS     # optional extra browser origins, comma-separated
TENDLY_WEB_DIR             # state-dir/web if installed, else source apps/web/dist
TENDLY_NPM_REGISTRY        # registry updates and clients are downloaded from; see Updating
TENDLY_JS_RUNTIME          # runs a client that is itself a script, such as an npm shim on Windows; default node
TENDLY_NODE_BIN            # legacy runtime override, used only if JS_RUNTIME is unset/empty
TENDLY_CODEX_HISTORY_DIR   # optional history source; otherwise CODEX_HOME or ~/.codex
TENDLY_CLAUDE_HISTORY_DIR  # optional history source; otherwise CLAUDE_CONFIG_DIR or ~/.claude
TENDLY_CLAUDE_BIN          # optional absolute path to claude
TENDLY_CODEX_BIN           # optional absolute path to codex
TENDLY_SHELL               # optional shell; defaults to SHELL or /bin/sh
TENDLY_BROWSE_ROOTS        # optional directory-picker roots, OS path-list (`:` on macOS/Linux, `;` on Windows);
                           # default: working directory and home, or every drive on Windows
TENDLY_WORKSPACE_ROOTS     # optional roots a new workspace may sit under; defaults to the browsing roots
TENDLY_INSTANCE_LABEL      # optional UI label for isolated preview deployments; also this machine's name to paired machines
TENDLY_PUBLIC_URL          # optional address other machines reach this one at (reverse proxy, LAN name), for pairing;
                           # not needed when this one reaches the other: see Paired machines in security.md
```

In `config.toml` the two root lists may be written as TOML lists, and are joined the way the system splits them; use single quotes for Windows paths so backslashes stay literal:

```toml
workspace-roots = ['E:\code', 'C:\Users\me']
```

Folders added in **Settings → Preferences → Available folders** widen both lists while the gateway runs, take effect at once and are kept in `<state>/folders.json`. Only a browser on the machine Tendly runs on (loopback, not the tailnet) may add or remove one; everyone else sees them read-only.
