// Opening a session: a link to one opens it on a cold page, a link to one that
// is gone says so, and opening a row moves nothing.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each step.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, endpointFor, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const shot = async (page, name) => { if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}.png`) }); };

let gateway, browser, api, workspace, other;
const made = {};
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway({ env: base => ({ TENDLY_INSTANCE_LABEL: 'here', TENDLY_PUBLIC_URL: `${base}/` }) });
  browser = await openBrowser(gateway, { width: 1440, height: 900 });
  api = browser.api;
  workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const make = title => createSession(api, workspace.id, { provider: 'claude_code', title, interaction_mode: 'structured' });
  // Oldest first: the list shows them the other way round, `never` well below the top.
  for (const name of ['never', 'stopped', 'running', 'other', 'filler one', 'filler two']) made[name] = await make(`${name} session`);
  for (const name of ['stopped', 'running']) await api(`/sessions/${made[name].id}/start`, {});
  await api(`/sessions/${made.stopped.id}/stop`, {});
  other = made.other;
});
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const lastTab = () => setLayout(api, paneFor('last', other));
const status = async id => (await api('/sessions')).find(session => session.id === id).status;
/** The one pane in front, by the session it holds. */
const inFront = (page, id) => page.locator(`.dock-pane.is-selected[data-pane-id="session-${id}"]`);
const savedCanvas = async () => JSON.stringify((await api('/canvas/layout')).layout);
/** A page opened at an address nothing led to: a pasted link, a notification, another machine. */
async function cold(path) {
  const page = await browser.newPage();
  await page.goto(gateway.base + path);
  return page;
}
async function opensAtOnce(page, session) {
  await inFront(page, session.id).waitFor({ timeout: 15000 });
  await until(() => new URL(page.url()).pathname === '/', 5000, 'the address to be the canvas again');
  // The tab is kept like any other, and the one from last time is still there.
  await until(async () => (await savedCanvas()).includes(session.id), 10000, 'the tab to be saved');
  assert.ok((await savedCanvas()).includes(other.id));
}

for (const [name, was] of [['running', /running|waiting/], ['stopped', /stopped/], ['never', /stopped/]])
  test(`a link opens a session on a cold page: ${name}`, async () => {
    await lastTab();
    assert.match(await status(made[name].id), was);
    const page = await cold(`/session/${made[name].id}`);
    await page.locator('.dock-pane').first().waitFor();
    await page.waitForTimeout(SHOTS ? 1500 : 0);
    await shot(page, `link-${name}`);
    await opensAtOnce(page, made[name]);
    assert.deepEqual(browser.errors, []);
  });

test('back does not return to the link', async () => {
  await lastTab();
  const page = await cold('/sessions');
  await page.locator('.sessions-title').first().waitFor();
  await page.goto(`${gateway.base}/session/${made.never.id}`);
  await opensAtOnce(page, made.never);
  await page.goBack();
  await until(() => new URL(page.url()).pathname === '/sessions', 5000, 'the page before the link');
});

test('a link to a session that is not here says so and leaves the canvas as it was', async () => {
  await lastTab();
  const before = await savedCanvas();
  const page = await cold(`/session/${randomUUID()}`);
  await page.locator('.dock-pane').first().waitFor();
  await page.waitForTimeout(SHOTS ? 1500 : 0);
  await shot(page, 'link-missing');
  const notice = page.locator('.toast', { hasText: '没能打开会话' });
  await notice.waitFor({ timeout: 10000 });
  await until(() => new URL(page.url()).pathname === '/', 5000, 'the address to be the canvas again');
  assert.equal(await notice.count(), 1);
  assert.equal(await savedCanvas(), before);
  await notice.getByRole('button', { name: '全部会话' }).click();
  await until(() => new URL(page.url()).pathname === '/sessions', 5000, 'all sessions');
  assert.deepEqual(browser.errors, []);
});

test('a machine with no workspace says it too, and is not left on the link', async () => {
  const empty = await startGateway();
  let there;
  try {
    there = await openBrowser(empty);
    const page = await there.newPage();
    await page.goto(`${empty.base}/session/${randomUUID()}`);
    await page.locator('.toast', { hasText: '没能打开会话' }).waitFor({ timeout: 10000 });
    await until(() => new URL(page.url()).pathname === '/', 5000, 'the address to be the canvas again');
  } finally { await there?.close(); await empty.stop(); }
});

test('Open on another machine arrives at the session, signed in by its ticket', async () => {
  await lastTab();
  const far = await startGateway({ host: 'localhost', env: base => ({ TENDLY_INSTANCE_LABEL: 'far', TENDLY_PUBLIC_URL: `${base}/` }) });
  let theirs;
  try {
    theirs = await openBrowser(far);
    const { address, code } = await api('/peers/invite', { grant: 'control' }).then(invite => invitation(invite));
    await theirs.api('/peers', { address, code, grant: 'control', origin: far.base });
    const page = await theirs.newPage();
    await page.goto(`${far.base}/settings/machines`);
    const peer = page.locator('.machine-row').filter({ has: page.locator('.machine-name strong', { hasText: 'here' }) });
    await peer.getByRole('button', { name: '会话' }).click();
    const [popup] = await Promise.all([
      theirs.context.waitForEvent('page'),
      peer.locator('.machine-workspace li', { hasText: 'never session' }).getByRole('button', { name: '打开' }).click(),
    ]);
    await popup.locator('.dock-pane').first().waitFor({ timeout: 15000 });
    await popup.waitForTimeout(SHOTS ? 1500 : 0);
    await shot(popup, 'link-machine');
    await opensAtOnce(popup, made.never);
  } finally { await theirs?.close(); await far.stop(); }
});
/** What an invite's link carries. */
function invitation(invite) {
  const link = invite.link ?? invite.url ?? `${gateway.base}/#tendly-pair=${invite.code}`;
  return { address: new URL(link).origin, code: link.split('tendly-pair=')[1] };
}

test('opening a session that never started moves no row, frame by frame', async () => {
  await lastTab();
  const page = await cold('/');
  const row = page.locator(`.workspace-groups [data-sidebar-session-id="${made.never.id}"]`);
  await row.waitFor();
  await page.waitForTimeout(1200); // the branch and the list have settled
  await page.evaluate(() => {
    window.frames = [];
    const sample = () => {
      const rows = [...document.querySelectorAll('.workspace-groups [data-sidebar-session-id]')];
      const now = rows.map(item => `${item.dataset.sidebarSessionId}@${Math.round(item.getBoundingClientRect().y)}`).join(' ');
      if (window.frames.at(-1) !== now) window.frames.push(now);
      requestAnimationFrame(sample);
    };
    requestAnimationFrame(sample);
  });
  await shot(page, 'row-1-before');
  await row.locator('.workspace-session').click({ position: { x: 60, y: 12 } }); // on the name, clear of the row's own buttons
  await inFront(page, made.never.id).waitFor();
  await shot(page, 'row-2-opened');
  await page.waitForTimeout(2500); // past the next poll of the list
  await shot(page, 'row-3-settled');
  const frames = await page.evaluate(() => window.frames);
  assert.equal(frames.length, 1, `the list was redrawn elsewhere:\n${frames.join('\n')}`);
  assert.deepEqual(browser.errors, []);
});

test("a notification's link opens the super agent, not a plain conversation", async () => {
  const claude = await endpointFor(api, 'claude_code');
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  await lastTab();
  const page = await cold(`/session/${brain.id}?orchestrator=1`);
  await page.locator('.dock-pane.is-selected[data-pane-id="orchestrator"]').waitFor({ timeout: 15000 });
  await until(() => new URL(page.url()).pathname === '/', 5000, 'the address to be the canvas again');
  await page.waitForTimeout(SHOTS ? 1500 : 0);
  await shot(page, 'link-notification');
  assert.equal(await page.locator(`[data-pane-id="session-${brain.id}"]`).count(), 0);
  assert.deepEqual(browser.errors, []);
});

test('a conversation still being read is not greeted as a new one, nor when it cannot be read', async () => {
  const session = await createSession(api, workspace.id, { provider: 'claude_code', title: 'spoken', interaction_mode: 'structured' });
  await api(`/sessions/${session.id}/conversation/message`, { id: randomUUID(), content: 'hello' });
  await until(async () => (await api('/sessions')).find(one => one.id === session.id).preview, 10000, 'its last words in the list');
  await setLayout(api, paneFor('spoken', session));
  const page = await browser.newPage(), pane = page.locator('[data-pane-id="spoken"]');
  let release = Promise.withResolvers(), refuse = false;
  await page.route(`**/api/sessions/${session.id}/conversation`, async route => {
    await release.promise;
    await (refuse ? route.abort() : route.continue()).catch(() => {});
  });
  await page.goto(gateway.base);
  await pane.locator('.chat-timeline .skeleton.shown').waitFor();
  assert.equal(await pane.locator('.chat-welcome').count(), 0, 'no welcome while it is read');
  await shot(page, 'conversation-unread');
  release.resolve();
  await pane.locator('.chat-message.user', { hasText: 'hello' }).waitFor();
  assert.equal(await pane.locator('.skeleton').count(), 0);
  refuse = true;
  await page.reload();
  await pane.getByRole('button', { name: '刷新对话' }).first().waitFor();
  assert.equal(await pane.locator('.chat-welcome').count(), 0, 'no welcome when it could not be read');
  assert.equal(await pane.getByText('启用对话界面').count(), 0, 'nor an offer to turn the conversation on');
  refuse = false;
  await pane.getByRole('button', { name: '刷新对话' }).first().click();
  await pane.locator('.chat-message.user', { hasText: 'hello' }).waitFor();
});

test('words typed as the line drops stay, and the session is not taken for one to turn on', async () => {
  const session = await createSession(api, workspace.id, { provider: 'claude_code', title: 'dropped', interaction_mode: 'structured' });
  await setLayout(api, paneFor('dropped', session));
  const page = await browser.newPage(), pane = page.locator('[data-pane-id="dropped"]'), input = pane.locator('.chat-composer textarea');
  // Read once; then nothing answers. Using the input starts the client, and reads the conversation again.
  let read = 0;
  await page.route(`**/api/sessions/${session.id}/conversation`, route => read++ ? route.abort() : route.continue());
  await page.route(`**/api/sessions/${session.id}/start**`, route => route.abort());
  await page.goto(gateway.base);
  await until(() => read === 1, 10000, 'the first read');
  await page.locator('.dock-pane').first().waitFor();
  await page.waitForTimeout(500);
  await input.blur();
  await input.focus();
  await input.fill('typed offline');
  await pane.getByRole('button', { name: '刷新对话' }).first().waitFor();
  assert.equal(await pane.getByText('启用对话界面').count(), 0, 'no offer to turn the conversation on');
  assert.equal(await input.inputValue(), 'typed offline');
});
