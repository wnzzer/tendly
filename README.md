<h3 align="center">
  <picture>     <source media="(prefers-color-scheme: dark)" srcset="docs/assets/wordmark-dark.png">     <img src="docs/assets/wordmark-light.png" alt="Tendly" width="300">   </picture><br>   Claude Code and Codex side by side on one canvas, with the diff next to them
</h3>

<p align="center">
  <a href="https://www.npmjs.com/package/@wnzzer/tendly"><img src="https://img.shields.io/npm/v/%40wnzzer%2Ftendly?logo=npm&label=npm&color=0f7f70" alt="npm"></a>   <a href="docs/"><img src="https://img.shields.io/badge/Docs-guides-4285F4?logo=readthedocs&logoColor=white" alt="Docs"></a>   <a href="README.zh-CN.md"><img src="https://img.shields.io/badge/README-中文-EA4335" alt="中文 README"></a>   <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-34A853" alt="License: MIT"></a>   <a href="https://github.com/wnzzer/tendly/stargazers"><img src="https://img.shields.io/github/stars/wnzzer/tendly?logo=github&color=FBBC04" alt="GitHub stars"></a>   <a href="https://gitcode.com/wnzzer/tendly"><img src="https://gitcode.com/wnzzer/tendly/star/badge.svg" alt="AtomGit stars"></a>
</p>

<p align="center">
  <img src="docs/assets/demo.gif" alt="Claude Code and Codex working side by side in Tendly. A message is added while Claude works, and the Git pane then shows its diff." width="100%">
</p>

Claude Code and Codex are at their best in a terminal, which also holds them to one agent per window, with the diff in a second window and the files in a third.

**Tendly** puts them on one web canvas, next to the files, Git and terminals they work on. It runs on the machine where your code lives and drives the CLIs you have already installed and signed in to, so your models, hooks, MCP servers and `CLAUDE.md` still apply, and permission prompts appear in the conversation. It has no agent loop of its own.

It supports **Claude Code and Codex**, as well as Pi and Antigravity (Google's `agy`), runs on **macOS, Linux and Windows**, and works in **desktop and phone browsers**.

## Contents

- [Install](#install)
- [The canvas](#the-canvas)
- [Super agent](#super-agent)
- [Accounts and endpoints](#accounts-and-endpoints)
- [From a phone or another computer](#from-a-phone-or-another-computer)
- [How it works](#how-it-works)
- [Development](#development)
- [License](#license)

## Install

Use **Node.js 24+**, with [Claude Code](https://www.npmjs.com/package/@anthropic-ai/claude-code) and/or [Codex](https://www.npmjs.com/package/@openai/codex) on the same machine:

```bash
npm install -g @wnzzer/tendly
tendly
```

Open <http://127.0.0.1:28789/>, pick a directory as the workspace, import your existing sign-in from *Settings → Official accounts*, and create a session.

| Command | Behavior |
|---|---|
| `tendly` | Start in the background, on loopback |
| `tendly status` | Show the URL and access token |
| `tendly logs` | Show the server log |
| `tendly update` | Install the latest release |
| `tendly stop` / `restart` | Stop or restart the server |
| `tendly service install` | Start with the computer (systemd, launchd or a Windows sign-in entry); `uninstall` undoes it |
| `tendly serve` | Run in the foreground, for systemd |

Prebuilt for macOS (arm64, x64), Linux (x64, arm64) and Windows (x64). State lives in `~/.tendly/` and Tendly sends no telemetry. See [Configuration](docs/configuration.md) for every option.

## The canvas

A canvas holds **agent sessions, a file tree and editor, a Git pane and terminals**, from any number of projects, in recursive splits and tabs. Panes don't own processes: close a pane or the browser and the session keeps running.

<p align="center">
  <a href="docs/assets/screenshot-canvas.png"><img src="docs/assets/screenshot-canvas.png" alt="The Tendly canvas: a Claude Code session on the left, a Codex session on the right, and the Git pane with a diff below it." width="100%"></a>
</p>

Tool calls fold into cards, and you can add to a turn while it runs:

<p align="center">
  <a href="docs/assets/screenshot-steer.png">     <img src="docs/assets/screenshot-steer.png" alt="A message added in the middle of a running turn, with the send menu open." width="100%">   </a>
</p>

| Action | How |
|---|---|
| Add to the running turn | <kbd>Enter</kbd> |
| Queue the next turn | <kbd>Alt</kbd>+<kbd>Enter</kbd> |
| Run two agents on one repository | Start each as an isolated task with its own worktree and branch, and merge it back when you have read the diff. Each workspace can list what to copy in (`.env`, `node_modules`) and a setup command |
| Resume old work | Open native Claude Code or Codex history from the workspace |
| Switch clients mid-task | Continue the conversation in a new session on another client, from Claude Code to Codex or back |

See [Sessions and canvas](docs/sessions-and-canvas.md) for layouts, docking and the Git pane.

## Super agent

When a goal is too big for one session, give it to a super agent. It splits the goal into tickets and, by default, waits for you to approve the plan. Each code ticket then goes to a worker with its own worktree and branch. Workers are ordinary sessions, so you can open one and write to it at any time. In their own worktrees they run tools without asking first.

<p align="center">
  <a href="docs/assets/screenshot-super-agent.png"><img src="docs/assets/screenshot-super-agent.png" alt="A super agent's conversation next to its tickets: one delivered, one in review, one running and one queued." width="100%"></a>
</p>

- **Review**: by default, when a worker reports that its code is ready, another session reviews the diff. Tendly prefers a different client and otherwise uses another endpoint of the same one. Blocking findings go back to the worker.
- **Order**: a ticket that depends on another waits until that one is delivered. Delivering a ticket does not merge its branch.
- **No extra agent**: the super agent is itself a session of one of the supported clients. Tendly stores the tickets, starts the workers and runs the checks.

See [Super agent](docs/super-agent.md) (in Chinese) for how planning, review and delivery work.

## Accounts and endpoints

Each session picks where its CLI signs in. Official accounts show how much of their quota is left, such as the 5-hour and weekly limits.

<p align="center">
  <a href="docs/assets/screenshot-accounts.png">     <img src="docs/assets/screenshot-accounts.png" alt="Official accounts with 5-hour and weekly quota rings." width="100%">   </a>
</p>

| Source | Use it for |
|---|---|
| Host sign-in | Whatever `claude` or `codex` already uses on this machine |
| Official account | More Claude Code, Codex or Antigravity sign-ins, each in its own client home |
| Endpoint profile | A custom gateway or API provider, with its own models |

See [Official accounts](docs/official-accounts.md) and [Endpoint profiles](docs/endpoint-profiles.md).

## From a phone or another computer

On a narrow screen, splits fold into tabs, menus become bottom sheets and a long press stands in for right-click.

<p align="center">
  <a href="docs/assets/screenshot-mobile.png">     <img src="docs/assets/screenshot-mobile.png" alt="Tendly on a phone: the split folded into tabs." width="300">   </a>
</p>

| Method | Reach |
|---|---|
| Tailscale (*Settings → Remote access*) | Your tailnet only, over HTTPS |
| `ssh -L 28789:127.0.0.1:28789 user@server` | Anyone with SSH access |
| `tendly --lan` | Your whole network, plain HTTP |

> [!WARNING]
> Tendly is for **a single trusted user**: anyone who can reach it has your user's permissions, and Tendly adds **no sandbox** around `claude`, `codex` or any other client. Read [Security](docs/security.md) before exposing it beyond localhost.

## How it works

```mermaid
flowchart LR
  browser["Browser<br/>Vue 3"] <-- "HTTP + WebSocket" --> server["tendly-server<br/>Rust"]
  server <--> claude["claude<br/>stream-json"]
  server <--> codex["codex<br/>app-server"]
  server <--> pi["pi<br/>RPC"]
  server <--> agy["agy<br/>ACP"]
```

The Rust server handles the protocol, auth, SQLite and process supervision, and maps each client's own interface to session events. Account sign-in, native history and file search use small Node.js helpers. See [Architecture](docs/architecture.md).

## Development

Use **Rust 1.89+, Node.js 24+ and pnpm 10.30.3**:

```bash
pnpm install --frozen-lockfile
pnpm run dev       # → http://127.0.0.1:5173/
pnpm run check && cargo test --workspace
```

See [Development](docs/development.md) for the full check list. [Issues](https://github.com/wnzzer/tendly/issues) and pull requests are welcome.

## License

Tendly is licensed under [MIT](LICENSE); see [third-party notices](docs/third-party-notices.md). Claude Code, Codex and Antigravity are products of Anthropic, OpenAI and Google; Tendly is an independent project, not affiliated with or endorsed by any of them. Thanks to the [LINUX DO](https://linux.do/) community.

[![Star History Chart](https://star-history.dera.page/svg?repos=wnzzer/tendly&type=Date)](https://star-history.dera.page/#wnzzer/tendly&Date)
