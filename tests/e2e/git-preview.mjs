// A throwaway gateway with a repository that has grown: many branches, over
// twenty worktrees, long names, uncommitted work and running sessions. Used by
// git-worktrees.e2e.mjs, and by hand to look at the Git views:
//
//   node tests/e2e/git-preview.mjs        # prints an address; Ctrl+C removes it all
//
// `/worktrees/cleanup` is answered here, in a proxy in front of the gateway, so
// that every state and any size can be shown; what it removes, it removes from
// the fixture only. cleanup-preview.mjs has the server's own answers.
import { execFileSync } from 'node:child_process';
import { existsSync, realpathSync } from 'node:fs';
import { mkdir, rm, writeFile } from 'node:fs/promises';
import { createServer, request as httpRequest } from 'node:http';
import { connect } from 'node:net';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { startGateway } from './harness.mjs';

const MB = 1024 ** 2, GB = 1024 ** 3;
/** branch, status, reasons, size, reclaimable, ticket title; `session` names one that works there, `dirty` leaves work uncommitted. */
const TREES = [
  { branch: 'tendly/gitui-git', status: 'in_use', reasons: ['session_running'], size: 4.2 * GB, free: null, ticket: ['GITUI', '前端：重做 Git 界面，工作树能直接看到和删除'], session: '重做 Git 界面', running: true, dirty: true },
  { branch: 'tendly/wtclean-agent', status: 'in_use', reasons: ['ticket_active'], size: 6.1 * GB, free: null, ticket: ['WTCLEAN', '后端：工作树自动清理与 agent 接口'], session: '工作树自动清理' },
  { branch: 'feature/a-very-long-branch-name-that-someone-generated-from-a-ticket-title-and-never-shortened-2026-12', status: 'needs_decision', reasons: ['uncommitted_changes'], size: 1.3 * GB, free: 1.1 * GB, ticket: ['LONGNAME', '把所有端点的余额、额度和并发上限合并到同一个面板里，并且在手机上也能完整显示而不需要横向滚动，同时保留旧入口一个版本'], dirty: true },
  { branch: 'spike/local-only', status: 'needs_decision', reasons: ['local_commits'], size: 220 * MB, free: 0 },
  { branch: 'fix/env-kept', status: 'needs_decision', reasons: ['ignored_files'], ignored: ['.env', '.env.local', 'certs/dev.pem', 'config/secrets.json', 'notes.local.md'], size: 96 * MB, free: 0 },
  { branch: 'tendly/rel170', status: 'artifacts_only', reasons: ['waiting_period'], size: 5.4 * GB, free: 5.2 * GB, ticket: ['REL170', '发布 0.1.170'], days: 2 },
  { branch: 'tendly/scrollfix', status: 'artifacts_only', reasons: ['waiting_period'], size: 3.3 * GB, free: 3.1 * GB, ticket: ['SCROLL', '手机上滚动不跟手'], days: 1 },
  ...Array.from({ length: 17 }, (_, i) => ({ branch: `tendly/done-${String(i + 1).padStart(2, '0')}`, status: 'removable', reasons: i === 16 ? ['legacy'] : [], size: (180 + i * 37) * MB, free: (180 + i * 37) * MB, ticket: [`DONE-${i + 1}`, `已完成的小改动 ${i + 1}`] })),
];

export async function startGitPreview({ cleanup = true, measureMs = 0 } = {}) {
  const server = createServer();
  await new Promise(done => server.listen(0, '127.0.0.1', done));
  const base = `http://127.0.0.1:${server.address().port}`;
  const gateway = await startGateway({ env: () => ({ TENDLY_ALLOWED_ORIGINS: base }) });
  // As Git and the gateway name it: macOS keeps its temporary directory behind a symlink.
  const root = join(realpathSync(gateway.home), 'demo-app');
  await mkdir(root);
  const git = (...args) => execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', ...args], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
  git('init', '-q', '-b', 'main');
  for (const name of ['README.md', 'src-app.ts', 'src-a-file-with-a-really-long-name-that-does-not-fit-in-a-narrow-list.ts']) await writeFile(join(root, name), `# ${name}\n`);
  git('add', '.'); git('commit', '-qm', 'Initial');
  for (let i = 1; i <= 6; i++) { await writeFile(join(root, `n${i}.txt`), `${i}\n`); git('add', '.'); git('commit', '-qm', `Step ${i}: a commit subject long enough to be cut in a narrow list`); }
  const remote = join(gateway.home, 'origin.git');
  execFileSync('git', ['init', '-q', '--bare', remote]);
  git('remote', 'add', 'origin', remote); git('push', '-q', '-u', 'origin', 'main');
  // Not merged into main, so they are plain recent branches.
  for (let i = 1; i <= 16; i++) {
    const name = i === 3 ? 'feature/another-extremely-long-branch-name-to-see-how-the-popover-cuts-it' : `feature/topic-${i}`;
    const commit = git('commit-tree', 'HEAD^{tree}', '-p', 'HEAD', '-m', `Work ${i}`).trim();
    git('branch', name, commit);
    if (i < 6) git('push', '-q', 'origin', name);
  }
  for (const tree of TREES) {
    tree.path = join(`${root}.worktrees`, tree.branch.replaceAll('/', '-'));
    const commit = git('commit-tree', 'HEAD^{tree}', '-p', 'HEAD', '-m', `Work on ${tree.branch}`).trim();
    git('worktree', 'add', '-q', '-b', tree.branch, tree.path, commit);
    if (tree.dirty) await writeFile(join(tree.path, 'uncommitted.txt'), 'not saved anywhere\n');
  }
  await writeFile(join(root, 'README.md'), '# Demo\nedited\n'); await writeFile(join(root, 'new.txt'), 'new\n');

  // Everything goes through here, signed in, so the page needs no token.
  const headers = { 'X-Tendly-Client': 'web', 'Content-Type': 'application/json' };
  const signedIn = await fetch(`${gateway.base}/api/auth`, { method: 'POST', headers, body: JSON.stringify({ token: gateway.token }) });
  const cookie = signedIn.headers.getSetCookie().map(value => value.split(';')[0]).join('; ');
  const api = async (path, body, method = body ? 'POST' : 'GET') => {
    const response = await fetch(`${gateway.base}/api${path}`, { method, headers: { ...headers, cookie }, body: body && JSON.stringify(body) });
    if (!response.ok) throw Error(`${path}: ${response.status} ${await response.text()}`);
    return response.json();
  };
  const workspace = await api('/workspaces', { name: 'demo-app', root_path: root });
  const sessions = {};
  for (const tree of TREES.filter(tree => tree.session)) {
    const session = await api(`/workspaces/${workspace.id}/sessions`, { provider: 'terminal', title: tree.session });
    await api(`/sessions/${session.id}/checkout`, { branch: tree.branch, create: false });
    if (tree.running) await api(`/sessions/${session.id}/start`, {});
    sessions[tree.branch] = session;
  }

  const started = Date.now(), cleaned = new Set(), state = { cleanup, calls: [], started };
  const measured = () => Date.now() - state.started >= measureMs;
  async function listing() {
    // What a deletion is confirmed with is the gateway's own.
    const { worktrees } = await api(`/workspaces/${workspace.id}/worktrees/cleanup`);
    const confirm = Object.fromEntries(worktrees.map(tree => [tree.path, tree.confirm]));
    const trees = TREES.filter(tree => existsSync(tree.path));
    const free = tree => (cleaned.has(tree.path) ? 0 : tree.free);
    return {
      worktrees: trees.map(tree => ({
        path: tree.path, branch: tree.branch, confirm: confirm[tree.path],
        ticket: tree.ticket ? { id: tree.ticket[0], key: tree.ticket[0], title: tree.ticket[1], stage: tree.status === 'in_use' ? 'running' : 'done' } : null,
        sessions: tree.session ? [{ id: sessions[tree.branch].id, title: tree.session, running: !!tree.running }] : [],
        size_bytes: measured() ? tree.size - (cleaned.has(tree.path) ? tree.free : 0) : null,
        reclaimable_bytes: measured() ? free(tree) : null,
        status: tree.status, reasons: tree.reasons, ...(tree.ignored && { ignored_files: tree.ignored }),
        auto_at: tree.days ? new Date(started + tree.days * 86400e3).toISOString() : null,
      })),
      reclaimable_bytes: measured() ? trees.filter(tree => tree.status !== 'in_use').reduce((sum, tree) => sum + free(tree), 0) : null,
      measuring: !measured(),
    };
  }
  function clean({ paths, mode }) {
    state.calls.push({ paths, mode });
    const results = paths.map(path => {
      const tree = TREES.find(item => item.path === path && existsSync(path));
      if (!tree || (mode === 'worktree' ? tree.status !== 'removable' : tree.status === 'in_use')) return { path, outcome: 'skipped', freed_bytes: 0, reason: tree?.reasons[0] ?? 'missing' };
      if (state.refuse === tree.branch) return { path, outcome: 'skipped', freed_bytes: 0, reason: 'uncommitted_changes' };
      if (mode === 'artifacts') { cleaned.add(path); return { path, outcome: 'artifacts_removed', freed_bytes: tree.free, reason: null }; }
      git('worktree', 'remove', path);
      return { path, outcome: 'removed', freed_bytes: tree.size, reason: null };
    });
    return { results };
  }
  const { hostname, port: upstreamPort } = new URL(gateway.base);
  server.on('request', (req, res) => {
    if (/^\/api\/workspaces\/[^/]+\/worktrees\/cleanup$/.test(req.url.split('?')[0])) {
      // A server from before the clean-up has no such address.
      if (!state.cleanup) { req.resume(); return void res.writeHead(404, { 'content-type': 'application/json' }).end('{"error":"Not found"}'); }
      const chunks = [];
      req.on('data', chunk => chunks.push(chunk)).on('end', async () => {
        if (state.drop && req.method === 'POST' && state.calls.length >= state.drop) return void res.destroy();
        const answer = req.method === 'POST' ? clean(JSON.parse(Buffer.concat(chunks))) : await listing();
        res.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(answer));
      });
      return;
    }
    const upstream = httpRequest({ hostname, port: upstreamPort, path: req.url, method: req.method, headers: { ...req.headers, cookie } }, answer => { res.writeHead(answer.statusCode, answer.headers); answer.pipe(res); });
    upstream.on('error', () => res.destroy());
    req.pipe(upstream);
  });
  server.on('upgrade', (req, socket, head) => {
    const upstream = connect(Number(upstreamPort), hostname, () => {
      const lines = Object.entries({ ...req.headers, cookie }).map(([name, value]) => `${name}: ${value}`);
      upstream.write(`${req.method} ${req.url} HTTP/1.1\r\n${lines.join('\r\n')}\r\n\r\n`);
      upstream.write(head); upstream.pipe(socket); socket.pipe(upstream);
    });
    for (const end of [upstream, socket]) end.on('error', () => { upstream.destroy(); socket.destroy(); });
  });
  return {
    base, token: gateway.token, home: gateway.home, root, git, api, workspace, sessions, state, trees: TREES,
    async stop() { server.closeAllConnections(); server.close(); await gateway.stop(); await rm(gateway.home, { recursive: true, force: true }); },
  };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const preview = await startGitPreview({ measureMs: 6000 });
  await preview.api('/canvas/layout', { expected_revision: (await preview.api('/canvas/layout')).revision, layout: { version: 1, root: { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: preview.workspace.id } } } }, 'PUT');
  console.log(`Git preview: ${preview.base}  (Ctrl+C to stop and remove it)`);
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => void preview.stop().then(() => process.exit(0)));
}
