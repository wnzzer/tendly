// What a worker's session is called where sessions are listed: its ticket's key
// and title. The reference that ends its first message is for the agent only.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each list.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { endpointFor, openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const shot = async (page, name) => { if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}.png`) }); };

let gateway, browser, api, workspace;
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1440, height: 900 });
  api = browser.api;
  workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
});
after(async () => { await browser?.close(); await gateway?.stop(); });
async function cold(path) {
  const page = await browser.newPage();
  await page.goto(gateway.base + path);
  return page;
}

test("a worker's session is listed by its ticket's name, without the ticket's ID", async () => {
  const claude = await endpointFor(api, 'claude_code');
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const say = content => api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), content, target_ref: { kind: 'session', id: brain.id } });
  await say(`tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: '订单', tickets: [['ORD1', '订单列表分页'], ['ORD2', '订单导出']].map(([key, title]) => ({
    key, title, task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'code', review: false,
    workspace: 'E2E', acceptance: [{ label: 'Read by the person', kind: 'person' }],
  })) } })}`);
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.requirement.id), 20000, 'the plan');
  await api(`/orchestrator/requirements/${requirement}/approve`, null);
  const tickets = async () => (await api(`/orchestrator/requirements/${requirement}`)).tickets;
  await until(async () => (await tickets()).every(ticket => ticket.session_id && ticket.activity === 'idle'), 60000, 'the workers');
  const [first, second] = await tickets();

  // One as an older version stored it, its ID cut off by the length limit.
  const database = new DatabaseSync(join(gateway.home, 'state', 'tendly.db'));
  database.exec('PRAGMA busy_timeout = 5000');
  const old = `${`Ticket ORD2: 订单导出 [ticket:${second.id}]`.slice(0, 60)}…`;
  database.prepare('UPDATE sessions SET title = ? WHERE id = ?').run(old, second.session_id);

  // Read everywhere before anything is judged, so a failure comes with every picture.
  const titles = {};
  const read = async (place, rows) => {
    await rows.first().waitFor({ timeout: 10000 });
    // A long list's rows have no text to read until they have been drawn once.
    await until(async () => (await rows.allInnerTexts()).every(text => text.trim()), 5000, `the names in ${place}`);
    titles[place] = (await rows.allInnerTexts()).map(text => text.trim()).sort();
    await shot(page, `title-${place}`);
  };
  let page = await cold('/sessions');
  await read('all-sessions', page.locator('.sessions-title strong').filter({ hasText: 'Ticket ORD' }));
  await page.keyboard.press('ControlOrMeta+k');
  await page.locator('.palette input').fill('Ticket ORD');
  await read('search', page.locator('.palette-item .palette-copy > :first-child').filter({ hasText: 'Ticket ORD' }));
  await page.close();
  await setLayout(api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
  page = await cold('/');
  await page.getByRole('tab', { name: /工作树/ }).click();
  await read('worktrees', page.locator('.git-tree-session > span').filter({ hasText: 'Ticket ORD' }));
  const clean = ['Ticket ORD1: 订单列表分页', 'Ticket ORD2: 订单导出'];
  assert.deepEqual(titles, { 'all-sessions': clean, search: clean, worktrees: clean });

  // Only what is shown changed: the row in the database and the message the worker got are whole.
  assert.equal(database.prepare('SELECT title FROM sessions WHERE id = ?').get(second.session_id).title, old);
  database.close();
  for (const ticket of [first, second])
    assert.ok(JSON.stringify(await api(`/sessions/${ticket.session_id}/conversation`)).includes(`[ticket:${ticket.id}]`), 'the message the worker got');
});
