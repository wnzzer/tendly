// A throwaway gateway where real tickets have ended, each leaving a worktree in
// a different state, for the worktree cleanup against the real server. Used by
// worktree-cleanup.e2e.mjs, and by hand to try deleting and cleaning up:
//
//   node tests/e2e/cleanup-preview.mjs    # prints an address; Ctrl+C removes it all
//
// Everything is under one temporary directory: the repository, its worktrees
// and the gateway's own state. Nothing of this machine's is read or deleted.
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { realpathSync } from 'node:fs';
import { appendFile, mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { pathToFileURL } from 'node:url';
import { endpointFor, openBrowser, setLayout, startGateway, until } from './harness.mjs';

const MB = 1024 ** 2;
/** Build output Git ignores: `target` and `node_modules`. */
export async function buildOutput(tree, size = 3 * MB) {
  for (const directory of ['target/debug', 'node_modules/pkg']) {
    await mkdir(join(tree, directory), { recursive: true });
    await writeFile(join(tree, directory, 'blob.bin'), Buffer.alloc(size, 1));
  }
}
const say = (tree, ...args) => execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', ...args], { cwd: tree, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
async function commit(tree, name) { await writeFile(join(tree, name), `${name}\n`); say(tree, 'add', name); say(tree, 'commit', '-qm', `Add ${name}`); }

/** key, title, and what the worker left behind; `open` ones are not accepted, `old` ones lose their record. */
const TICKETS = [
  { key: 'READ', title: '只读检查：没有改任何文件', leave: tree => buildOutput(tree) },
  { key: 'READ2', title: '又一个只读检查', leave: () => undefined },
  { key: 'CODE', title: '已合并的代码，等保留期', leave: async (tree, root) => { await commit(tree, 'code.txt'); await buildOutput(tree); say(root, 'merge', '-q', '--no-edit', say(tree, 'rev-parse', 'HEAD').trim()); } },
  { key: 'DIRTY', title: '有没提交的改动', leave: async tree => { await buildOutput(tree); await appendFile(join(tree, 'README.md'), 'edited\n'); } },
  { key: 'NEWFILE', title: '有没跟踪的文件', leave: tree => writeFile(join(tree, 'draft.md'), 'only here\n') },
  { key: 'LOCAL', title: '有只在本机的提交', leave: tree => commit(tree, 'local.txt') },
  { key: 'ENV', title: '有被忽略的 .env', leave: async tree => { await writeFile(join(tree, '.env'), 'EXAMPLE=1\n'); await writeFile(join(tree, 'notes.local'), 'x\n'); await buildOutput(tree); } },
  { key: 'RUN', title: '已验收，会话还开着', running: true, leave: () => undefined },
  { key: 'ACTIVE', title: '还没验收的工单', open: true, leave: () => undefined },
  { key: 'OLD', title: '旧版本留下的，没有改动', old: true, leave: tree => buildOutput(tree) },
  { key: 'OLD2', title: '旧版本留下的，有本机提交', old: true, leave: async tree => { await commit(tree, 'old.txt'); await buildOutput(tree); } },
];

export async function startCleanupPreview() {
  const gateway = await startGateway();
  const home = realpathSync(gateway.home), root = join(home, 'demo-app');
  await mkdir(root);
  say(root, 'init', '-q', '-b', 'main');
  await writeFile(join(root, 'README.md'), '# Demo\n'); await writeFile(join(root, '.gitignore'), 'target/\nnode_modules/\n.env\n*.local\n');
  say(root, 'add', '.'); say(root, 'commit', '-qm', 'Initial');
  const browser = await openBrowser(gateway, { width: 1440, height: 900 });
  const { api } = browser;
  const claude = await endpointFor(api, 'claude_code');
  const { native_chats: _a, slots_in_use: _b, endpoint_load: _c, ...settings } = await api('/orchestrator/settings');
  await api('/orchestrator/settings', { ...settings, slots: TICKETS.length }, 'PUT');
  const workspace = await api('/workspaces', { name: 'demo-app', root_path: root });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const message = (session, content, target = { kind: 'session', id: session }) => api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  /** Has `session` call one of Tendly's tools as itself; what it was answered. */
  async function call(session, name, args, target) {
    const text = async () => JSON.stringify(await api(`/sessions/${session}/conversation`));
    const count = async () => (await text()).split('tendly-call: ').length;
    const before = await count();
    await message(session, `tendly-call ${JSON.stringify({ name, arguments: args })}`, target);
    await until(async () => (await count()) > before, 20000, `${name} to answer`);
    return (await text()).split('tendly-call: ').at(-1);
  }
  await message(brain.id, `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: '清理演示', tickets: TICKETS.map(({ key, title }) => ({
    key, title, task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'code', review: false,
    workspace: 'demo-app', acceptance: [{ label: 'Read by the person', kind: 'person' }],
  })) } })}`);
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.requirement.id), 20000, 'the plan');
  await api(`/orchestrator/requirements/${requirement}/approve`, null);
  const tickets = async () => (await api(`/orchestrator/requirements/${requirement}`)).tickets;
  await until(async () => (await tickets()).every(ticket => ticket.session_id && ticket.activity === 'idle'), 90000, 'the workers to finish their first turn');
  const trees = {};
  for (const ticket of await tickets()) {
    const spec = TICKETS.find(item => item.key === ticket.key);
    const session = (await api(`/sessions/${ticket.session_id}`));
    trees[ticket.key] = { ...spec, id: ticket.id, session: ticket.session_id, path: session.checkout_path, branch: session.checkout_branch };
    await spec.leave(session.checkout_path, root);
    await message(ticket.session_id, `tendly-call ${JSON.stringify({ name: 'tendly_report', arguments: { state: 'ready', summary: `${ticket.key} is done` } })}`, { kind: 'ticket', id: ticket.id });
  }
  await until(async () => (await tickets()).every(ticket => ticket.stage === 'review' && ticket.activity === 'idle'), 60000, 'all to wait for acceptance');
  for (const ticket of await tickets()) if (!trees[ticket.key].open) await api(`/orchestrator/tickets/${ticket.id}/accept`, { report_id: ticket.delivery_report?.id ?? null });
  // Tendly ends a finished ticket's idle worker after a while; here at once.
  await Promise.all(Object.values(trees).filter(tree => !tree.open && !tree.running).map(tree => api(`/sessions/${tree.session}/stop`, {})));
  // From before Tendly kept a record: no row, no id in the worktree's Git directory.
  const database = new DatabaseSync(join(home, 'state', 'tendly.db'));
  database.exec('PRAGMA busy_timeout = 5000');
  for (const tree of Object.values(trees)) if (tree.old) {
    database.prepare('DELETE FROM ticket_worktrees WHERE path = ?').run(tree.path);
    execFileSync('rm', [join(say(tree.path, 'rev-parse', '--absolute-git-dir').trim(), 'tendly-ticket-worktree')]);
  }
  database.close();
  // Made by hand, with and without work in it.
  const hand = { path: join(home, 'by-hand'), branch: 'hand/made' };
  say(root, 'worktree', 'add', '-q', '-b', hand.branch, hand.path);
  await writeFile(join(hand.path, '.env'), 'HAND=1\n');
  trees.HAND = hand;
  await setLayout(api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
  return {
    gateway, browser, api, workspace, brain, trees, root, home, call, git: (...args) => say(root, ...args),
    listing: () => api(`/workspaces/${workspace.id}/worktrees/cleanup`),
    clean: (paths, mode) => api(`/workspaces/${workspace.id}/worktrees/cleanup`, { paths, mode }).then(answer => answer.results),
    async stop() { await browser.close(); await gateway.stop(); },
  };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  console.log('Starting tickets, about half a minute…');
  const preview = await startCleanupPreview();
  await preview.browser.close();
  console.log(`Worktree cleanup: ${preview.gateway.base}/#tendly-token=${preview.gateway.token}`);
  console.log(`Repository: ${preview.root}\nCtrl+C stops it and removes everything.`);
  for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => void preview.gateway.stop().then(() => process.exit(0)));
}
