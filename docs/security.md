# Security and boundaries

Remote access and what this server can and cannot reach. Back to the [README](../README.md).

## Private remote access

```sh
tendly --lan
```

Binds every interface, generates an access token if `TENDLY_TOKEN` does not
provide one, and prints it; `tendly status` prints it again. The token is
kept in the state directory, readable only by its owner — a background gateway
cannot show it to you any other way, and deleting the file issues a new one.

Reaching the machine at its own address needs nothing further: a `Host` that is
an IP literal on the bound port is answered for, because DNS rebinding requires
a *name* and cannot produce one. `TENDLY_ALLOWED_ORIGINS` remains for the
hostnames a reverse proxy serves under. Cross-site requests stay blocked by the
Origin and `sec-fetch-site` checks either way.

Traffic is plain HTTP, so on a network you do not control, prefer SSH port
forwarding — `ssh -L 28789:127.0.0.1:28789 user@server` — or put an HTTPS
reverse proxy in front that preserves Host and WebSocket upgrades. Do not expose
this trusted-host workspace to untrusted users: whoever holds the token can run
agents, read and write files, and open terminals on that machine.

## Paired machines

Settings → **Machines** pairs this Tendly with others, for seeing their sessions, opening them, and letting agents start work there (`machine` in [agent tools](agent-tools.md)). There is no server in between: each machine stays the only authority over its own sessions.

- **Pairing** starts with an invite on the machine to be reached: a link to its own address with a one-time code in the fragment, good once, for ten minutes. Ten wrong codes withdraw every open invite. The other machine redeems it by calling that address directly. Each side then holds a key the other issued; the side that is called keeps only its SHA-256, in `peers.json` in the state directory, owner-only.
- **Machines signed in to the same Tailscale account** pair without an invite: the machine adding calls the other's tailnet address, and `tailscale serve` there sets `Tailscale-User-Login` to the caller's account, replacing any the caller sent. When that is the account the called machine is signed in to, it pairs, taking the grant the caller asked for. The header counts only on the tailnet listener, the loopback port `serve` forwards to; elsewhere it is ignored. A tagged machine, or another account's, still needs an invite. The machine adding needs an address the other can call back, so the page turns Remote access on first.
- **A key opens `/api/peer/` and nothing else**, as an agent token opens only `/api/agent/`. Each machine decides what each other one may do there: *see its sessions* (names and status, never conversations), *start sessions too* (what `tendly_spawn` with `machine` needs; it also lets that machine send the code of a ticket and have a worker run it here), or *full control* (open its window, signed in, from the other machine, and use its sessions from that machine's own window). Either side can change its own choice or remove the pairing alone; removing it removes the key at once. What that machine has open here through its key, a terminal or a conversation, ends at once when the pairing is removed, its key changes or *full control* is taken back, however it was reached; the terminal itself goes on running. A window of this machine that was opened, signed in, from there is a browser signed in here like any other, and is not ended by this.
- **A ticket another machine sends runs as you**, like any session here, with that machine's code and task. It is a worker: on an endpoint of this machine's, in a worktree of its own from which every push is refused by the ticket push hook, unable to start sessions. Its native approvals are decided on this machine; only full control lets the other one do so, in this machine's window. That machine reaches only the runs it made, and its bundles are checked before anything of them enters the repository. You can stop such a session at any time; unpairing stops them all and leaves what they made for you to delete. The machine that sent the ticket fetches the commits and runs the ticket's acceptance commands on them itself, so code written there runs here: send tickets only to machines you trust as much as this one. Only R0/R1 tickets go out, and none may push. See [API](api.md#tickets-run-for-another-machine).
- **Which session started which** across machines is kept in `peer-sessions.json` beside it, owner-only, so a restart neither lets a session follow what another started nor frees a session another machine started to start more.
- **Opening the other machine's window** asks it for a sign-in ticket, good once, for a minute, carried in the link's fragment. The page itself may be opened by a link from another site (the paired machine's own); the API still refuses every cross-site request.
- **An invite has a link for every address this machine has**: `TENDLY_PUBLIC_URL` when set (behind a reverse proxy, say), its LAN address when it listens there, and Remote access through Tailscale. All carry the same code, so the first use of any of them spends it. The LAN address is the one the page is open at, else the one this machine leaves its network from. A machine that listens on loopback only has no LAN link; the page says so when Tailscale is all there is, with how to change it (`lan = true` in `config.toml` and `tendly restart` from a terminal not opened in Tendly, or `tendly --lan`), and never changes it itself. With no address at all there is no invite.
- The machine redeeming an invite gives one address of its own, `TENDLY_PUBLIC_URL`, else the tailnet's, else its LAN address, and needs no page open at that: it takes the address it reaches the other from, when it listens there. A machine without one can still pair with one that has it, and is then used over the connection it makes (next); the page says so first.
- **A machine the other cannot call is used over a connection it makes itself.** Where only one of the two can reach the other (one listens on loopback only, or is behind a router), that one keeps a connection open to the other, and the other sends its calls back over it. No port is opened for it, and it is proved and encrypted as below. A call that comes over it has exactly the grant given to that machine, is checked and logged like any other, and never counts as one from this computer itself, also where no `TENDLY_TOKEN` is set. An address that works is always used before it. Unpairing ends it at once, as does taking *full control* back; it is then made anew for what is still allowed.
- **A pairing from before this is not widened silently.** Where the other machine was given *start sessions too* or *full control* while it had no way to use it, Settings → Machines first asks on this computer: **Allow**, or **Let it only look**. Until then the other machine cannot use this one, and says that it waits for that. Both machines need a version that can do this.
- **On a shared network the LAN address is used first**, and Tailscale or the public address when it does not answer. Two paired over the tailnet tell each other their LAN address as well, inside the calls they make anyway, and use it once the machine there has proved itself (below). An address that failed is left alone for half a minute while another works, looked at again alongside the next call, and used again once it answers. To keep a machine's traffic off the LAN address, set an HTTPS `TENDLY_PUBLIC_URL` on it. A `TENDLY_PUBLIC_URL` set on the other machine, also later, goes before both. A machine reached over Tailscale because it said that it listens on loopback only has that said on its row in Settings → Machines, as has one on this LAN that can come back here only over Tailscale, this machine listening on loopback only. A LAN address that is known and did not do is named there with why; where the reason is not known, none is given.
- **Every call to a plain-HTTP address goes through an encrypted connection of its own** (`/api/peer/channel`). A LAN address may be a stranger's on the next network, so both machines first show, on that very connection, that they hold the pairing: a Noise handshake (`NNpsk0`, X25519, ChaCha20-Poly1305) whose pre-shared key is the SHA-256 of the pairing's key, which both sides know. The key and the call are sent inside. A stranger gets neither; someone in between can pass the bytes on but not read, change or replay them; and nothing proved on one connection counts for the next. An address the other machine names is kept only after such a handshake.
- **An older version, which has no channel, is still called over plain HTTP with the key**, but only at the address it was paired with, and only when it said itself that it is older: while pairing, or by calling here with its key. A failed handshake is never taken for one. A pairing from before this whose machine has said nothing yet is not called until it has: update it, open Settings → Machines there once when it can reach this one, or pair again. Once a machine has used a channel it is held to it.
- What this does not do: pairing itself, over plain HTTP, sends both keys readable, as does every call to or from an older version, which a stranger at its address could also be sent. Opening the other machine's window at a LAN address is the browser's own plain HTTP: the page, and the one-time ticket, can be read there. From a page open over Tailscale it is the tailnet address that is opened, unless Tailscale has a direct way to that browser on the LAN the machine is on. From any other page the LAN address is opened, also where the browser itself does not get to it; a machine that has a Tailscale address as well can be opened there instead, with the button beside it and a ticket of its own. Where that matters, set `TENDLY_PUBLIC_URL` to an HTTPS address. Whoever can read `peers.json` can take the place of the machines in it.

Full control is what it says: anyone with that machine's window can do there what you can.
- **Using a session from another machine's window goes through `/api/peer/proxy/`**, which takes a key with full control and reaches only what a session's pane uses: sessions, starting one in a workspace there, a workspace's attachments, assets, branches and status, the endpoint list, and reading a file a session names: one of its workspace, or one in the folders Tendly may browse on that machine. Files are read only: nothing there can be listed, changed or deleted this way, and which folders may be browsed is decided on that machine. Pairing, sign-in, settings and updates stay out of reach, and a proxied call cannot be forwarded to a third machine.

## Boundaries

This is a **single trusted user's host workspace**, not a multi-tenant sandbox. Native tool permissions remain native. A working-directory check or config directory is not an OS isolation boundary.

### What this server can reach

- **Network**: loopback only by default. A non-loopback bind refuses to start without an access token (`TENDLY_TOKEN`, or one it generates), and Origin/Host must be allow-listed.
- **Directory picker**: limited to `TENDLY_BROWSE_ROOTS`, defaulting to the working directory and the server user's home — on Windows, to every drive, since code there seldom lives under the home folder. With `--lan` or the tailnet on Windows, set the variable to narrow it.
- **New workspaces**: limited to `TENDLY_WORKSPACE_ROOTS`, defaulting to the browsing roots. Workspaces created before this rule keep working; it governs new ones.
- **Added folders**: Settings can add folders to both, kept in `<state>/folders.json`. Only a loopback browser not arriving through the tailnet may add or remove one, and never an agent: the route is outside `/api/agent/`. The file system root and credential folders are refused.
- **File read/write**: confined to a workspace root. Paths are canonicalised and anything resolving outside is refused, as are `.git`, `.tendly` and client configuration files. Deleting never follows a symlink out of the tree.
- **Agent processes are not confined by any of the above.** `claude` and `codex` run with your full user permissions. Tendly sets their working directory and forwards their permission prompts; it never answers one for you, and it never reads their credentials. What an Agent can reach is decided by that client's own permission settings, not by this server.

Anyone who can reach the API has the authority of the user running the server. Treat the token as that user's credentials.

- Browser disconnection preserves processes; server shutdown stops managed processes. Restart marks old running records stopped. It does not revive a lost PTY.
- State and database ownership locks prevent two new-version servers from managing the same sessions. Port binding and ownership checks happen before migration/reconciliation. `init` also respects these locks and never resets running-session status. Keep state on a local filesystem with working OS file locks; do not remove lock files while a process is alive.
- Terminal replay is the most recent 1 MiB in memory, not a durable transcript. After a server restart use the native client's history/resume workflow.
- Model-generation and paid API requests are not part of the automated tests; sign in or supply your own provider reference.
- No custom Agent reasoning loop, token-exchange server, provider reverse proxy, Keychain editor, automatic account import, strong cross-process credential isolation, hunk staging, Git network/PR workflow, LSP or computer-desktop control in this MVP.
- Media playback depends on browser codecs. Text editing limit: 2 MiB. Large Git output is rejected; no silent truncation.
- Common proxy support is HTTP/HTTPS without inline passwords. Claude Code does not support SOCKS. Empty proxy follows host settings (official account checks and balance queries go out directly instead); explicit profiles override inherited proxy variables for that process only.
- Model listing never performs inference. HTTP requests have time/body limits and do not follow redirects with credentials; non-compatible endpoints keep manual model entry as fallback. A separate, explicitly pressed model check (`probe-models`) does send one minimal request per model, at the endpoint's expense; it is capped, it is never scheduled, and it never runs from discovery or from opening a profile.
- Resource guardrails bound layout depth/nodes, event windows and runtime replay. Managed process groups receive bounded cleanup; deliberately detached daemons remain outside that group boundary.
- macOS has been run locally. Linux has a CI target, not a claim of a completed deployment here.
