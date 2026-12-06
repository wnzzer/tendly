# Development

Building from source, the development loop and verification. Back to the [README](../README.md).

## Build from source (macOS / Linux / Windows)

Requires Rust via rustup (the repository pins the version in `rust-toolchain.toml`), **Node.js 24+** and **pnpm 10.30.3**. `.nvmrc` / `.node-version` and CI use Node 24; an installed newer Node is also supported by the project engine range. Install Claude Code and/or Codex separately.

```sh
pnpm install --frozen-lockfile
pnpm run build:web
cargo run -p tendly-server
```

Open **http://127.0.0.1:28789/**. The Rust server serves the built Web client and API on the same origin.

For development, run `pnpm run dev` to start Cargo + Vite, then open **http://127.0.0.1:5173/**. If Rust is already running, use only `pnpm run dev:web`. Vite proxies `/api` and WebSockets to Rust. pnpm manages the workspace and dependencies; Vite, Vue SFC typechecking, tests and the native-history bridge run under Node. Rust builds still use Cargo.

The previous Bun lockfile and version pin are retained under `docs/toolchain-history/` as historical evidence, not an active toolchain. Do not use them for current installs. In the observed macOS debugging case, the backend WebSocket opened directly but timed out through Bun-run Vite; running Vite under Node restored the proxy handshake. The existing development frontend on 5173 was switched to Node without restarting the running backend (then on its old port, 8787) or its Agent processes.

Choose an existing host directory in the workspace picker, then create/open a session. New Web-created Agent sessions use structured conversation cards on a capable backend; existing PTY sessions keep their original interface. Tool approvals remain native decisions, rendered by the Web client. **Interrupt** cancels current work, while **End session** remains a separate, confirmed secondary action. Closing a pane never ends its process.

## Repository layout

| Path                     | Contents                                                     |
| ------------------------ | ------------------------------------------------------------ |
| `crates/server`          | HTTP/WebSocket API, daemon, security, accounts, workspace IO |
| `crates/agent-runtime`   | Process and PTY supervision (built as `tendly-runtime`)      |
| `crates/persistence`     | SQLite store and migrations (`migrations/`)                  |
| `crates/domain`          | Shared domain model                                          |
| `packages/native-bridge` | Node bridges: structured chat (the default layer), account sign-in, native history, file search |
| `packages/protocol`      | DTOs and layout model shared with the client                 |
| `apps/web`               | Vue 3 + TypeScript client and layout engine                  |
| `npm/`                   | Packaging for `@wnzzer/tendly` and platform packages      |

### Building in a ticket worktree

Tendly worker and verifier clients launched in isolated worktrees receive `CARGO_TARGET_DIR=<worktree>/target` by default. This overrides the server's inherited Cargo target directory and Cargo's configured `build.target-dir`, including a shared directory in `~/.cargo/config.toml`. The session can explicitly set or unset `CARGO_TARGET_DIR`.

This repository ignores `/target`, so Tendly's close and merge actions reclaim the directory with the worktree. Each worktree can use more than 1 GB for Rust builds. To free the cache while keeping a worktree, run `cargo clean --target-dir target` from its root. Other Rust repositories should ignore their root `target/` as well so Git can remove a clean worktree along with its build output.

### Disk space

Before it starts a worker or a reviewer, the scheduler reads the free space on the volumes of the workspace, the checkout and the scratch directory. Below **Minimum free space** (Preferences → Disk space, default 20 GiB, 0 turns the gate off) it first reclaims Tendly's own build output on that volume, least recently used first; if that is not enough the ticket stays queued as "Disk space low, waiting for space" and its brain is told once.

Tendly reclaims only directories it registered when it made them (records in `<state>/disk-artifacts`):

- a worker's `<worktree>/target` that Tendly allocated, once the ticket is delivered or cancelled, no session in that checkout is running, Git lists `target/` as ignored and untracked, and no process has a file open in it (`lsof`);
- a reviewer's or verifier's `TENDLY_SCRATCH_DIR` (`<temp>/tendly-scratch-<session>`, which also holds its `CARGO_TARGET_DIR`), once that session has stopped.

A record whose directory was replaced, is a link, contains a link or crosses a mount point is skipped. Every removal is logged with its path and size. Directories Tendly did not make, such as `~/.cargo/shared-target` or a leftover test instance under the temp directory, are listed in Preferences but never removed. On Windows, where `lsof` is missing, nothing is reclaimed automatically.

Worker clients start without the server's `TENDLY_STATE_DIR`, so integration tests that launch a separate Tendly instance can select their own state. The worker's Tendly MCP uses its injected server URL and session credentials.

## Verify

```sh
cargo fmt --all -- --check
pnpm run build:web
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm run check
```

`pnpm run check` starts with `prettier --check`; `pnpm run format` lays out `apps/web/src` (Rust stays with `cargo fmt`). Tests that pin a CSS rule or a template attribute read the source through `apps/web/src/source-text.mjs`, which compacts it, so they keep passing however the formatter breaks a line.

See [API contract](api.md) and [acceptance record](mvp-status.md). Earlier design documents describe the broader roadmap, not finished features.

### Read-only UI preview and deployment caution

With the development frontend running, `http://127.0.0.1:5173/ui-preview.html` renders the actual UI components against clearly labeled local snapshots. It does not call the user's Agent backend. Its 390px container previews narrow-screen layout; it is **not** a real-phone or touch-device acceptance test.

### Screenshots of one component

`http://127.0.0.1:5173/ui-shot.html` renders the model-check panel alone, against a fixture catalogue and a local stand-in for the check, so no request leaves the page. `?mode=done|chosen` picks how much of the panel is filled in, `?api=…` picks the protocol it claims to have used, `?guessed=1` marks that protocol as inferred, and `?all404=1` makes every model fail the way a wrong protocol does. Harness layout lives in the page's own `<style>`, because `apps/web/src/features/design-tokens.test.mjs` walks every file under `src/` and counts literal font sizes.

Neither harness page is reachable from the built app: Vite only builds `index.html`, so `dist/` carries no copy of them. Verify layout claims by measuring the DOM (`getBoundingClientRect`, `scrollWidth > clientWidth`, a bounding-box check for escapes) rather than by describing a PNG.

The existing 5173/8787 development installation has four user-owned active sessions; do not restart its backend or end those sessions merely to expose new capabilities. Use an explicitly separate state/database/port for feature previews (8788 is the designated preview port), and record what was actually verified there. Do not infer live OAuth success, a paid model turn, Linux deployment or mobile-device acceptance from compiled code, fixtures or the read-only preview.

## Release

Start on an up-to-date `main`. Update `[workspace.package].version` in `Cargo.toml`, run `cargo update --workspace --offline` to refresh the workspace versions in `Cargo.lock`, and review the lockfile diff. If the local Cargo cache lacks a dependency, fetch it before repeating the check. Preflight the version commit with the same checks the release gate runs:

```sh
pnpm install --frozen-lockfile
pnpm format:check
pnpm build:web
pnpm typecheck:bridge
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm test
```

Commit both Cargo files, create the tag for that commit, and push the commit and tag together. Replace the example version with the one in the manifest.

```sh
version=x.y.z
git add Cargo.toml Cargo.lock
git commit -m "Release ${version}"
git tag "v${version}"
git push --atomic origin HEAD:refs/heads/main "refs/tags/v${version}"
```

You can push immediately after preflight. The push starts a Check run on `main` and the Release run at the same time. Release does not repeat the three-platform Check when it can avoid it: its first job (`main Check`) looks up the Check run on `main` for exactly the tagged commit (push event, branch `main`) and reuses it when the run succeeded and the ubuntu, macOS and Windows jobs all passed. If that Check is still running, the job waits for it, up to 15 minutes. If no Check was found (a tag on a commit that never reached `main`, a failed or cancelled run, a timeout, an API error), Release runs the full Check as before. Manual runs (`workflow_dispatch`) always run the full Check. Either way, npm and GitHub Release wait for the Check result (reused or fresh) and all five builds to succeed, then start independently.

Because a reused Check is the one `main` already ran, a flaky failure there is not rerolled inside Release: rerun the failed jobs of the Check run on `main` (the run id stays the same, and so does what Release looks up), or, if the main Check is already red, Release falls back to a fresh full Check. For the fastest release, push `main` first, wait for its Check to turn green, then push the tag; the atomic push above also works, it just spends the Check's duration waiting.

If the Check or build fails before either destination publishes, delete the remote and local tag, fix the commit, rerun preflight, and tag and push the corrected commit. For example, with `version` still set, run `git push origin --delete "refs/tags/v${version}"` and `git tag -d "v${version}"`. If publication has started, keep the tag and rerun the failed jobs on the same commit. The npm job skips versions already in the registry and waits for all platform packages before publishing the main package.

### Checking a release

The npm job ends with a **Verify on the official registry** step: for the main package and each of the five platform packages it runs `npm view @wnzzer/<pkg>@<version> version --registry https://registry.npmjs.org/`, retrying for about a minute, and fails the job if any is missing. A tag push only counts as published when that step is green.

Do the same by hand with the official registry, one package and one exact version at a time. Do not use `dist-tags` (`latest` can name a version whose platform package is missing or moves while a publish is half done) and do not use the machine's default registry (a mirror such as npmmirror can serve the main package without the platform ones, and caches a 404 for a while):

```sh
for p in tendly tendly-darwin-arm64 tendly-darwin-x64 tendly-linux-x64 tendly-linux-arm64 tendly-win32-x64; do
  npm view "@wnzzer/$p@${version}" version --registry https://registry.npmjs.org/
done
```

Each line must print `${version}`; take the package list from `dist-npm/publish-order.txt` if it differs. People whose npm points at a lagging mirror see "your npm mirror has not synced it yet" in the update hint until it catches up, and can install from the official registry meanwhile (see [Configuration → Updating](configuration.md#updating)).

Land Rust toolchain upgrades and dependency changes on `main` ahead of the version commit when you want the first release to use a warm cache. Change the Rust pin in `rust-toolchain.toml`. The push starts a cache-only build for each target. If a cache was evicted, `gh workflow run release.yml --ref main` can rebuild it. Manual runs build artifacts and exercise npm packaging with `--dry-run`.
