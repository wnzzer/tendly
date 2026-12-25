// The breathing mark on a session means work under way, and nothing else: not
// a client left open after its turn, and not a terminal, which does not say.
// Every state at once, beside fifteen sessions that have finished; then the
// mark as a turn starts, asks, ends, and the server goes away and comes back.
//
// TENDLY_E2E_SHOTS=/some/dir also saves pictures: desktop and phone, light and dark.
// With TENDLY_E2E_WEB_DIR set to an older page, only the pictures are of use.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { createSession, endpointFor, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
const DONE = 15;
let gateway, browser, api, workspace, brain, ticketSession;
const named = {}, done = [];

const say = (session, content) => api(`/sessions/${session.id}/conversation/message`, { id: randomUUID(), content });
const listed = async id => (await api('/sessions')).find(session => session.id === id);
const activity = (session, wanted) => until(async () => (await listed(session.id)).activity === wanted, 20000, `${session.title} to be ${wanted}`);
/** A conversation that keeps its name: the first message would give it another. */
async function chat(title) {
  const session = await createSession(api, workspace.id, { provider: 'codex', title, interaction_mode: 'structured' });
  return api(`/sessions/${session.id}`, { title }, 'PATCH');
}

before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1280, height: 1000 });
  api = browser.api;
  workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const claude = await endpointFor(api, 'claude_code');
  await endpointFor(api, 'codex');

  for (let i = 1; i <= DONE; i++) done.push(await chat(`说完了 ${i}`));
  // A few clients at a time: this machine has other work.
  for (let i = 0; i < DONE; i += 5) await Promise.all(done.slice(i, i + 5).map(async session => {
    await api(`/sessions/${session.id}/start`, {}); await say(session, 'hello');
    await activity(session, 'idle');
  }));

  brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  await api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), target_ref: { kind: 'session', id: brain.id }, content: `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: '订单', tickets: [{
    key: 'ORD1', title: '订单分页', task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'Read by the person', kind: 'person' }],
  }] } })}` });
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.requirement.id), 20000, 'the plan');
  await api(`/orchestrator/requirements/${requirement}/approve`, null);
  await until(async () => {
    const [ticket] = (await api(`/orchestrator/requirements/${requirement}`)).tickets;
    ticketSession = ticket.session_id;
    return ticket.session_id && ticket.activity === 'idle';
  }, 60000, 'the worker');

  for (const [state, title] of Object.entries({ stopped: '已停止', failed: '失败', waiting: '等你处理', working: '正在干活' })) named[state] = await chat(title);
  named.terminal = await createSession(api, workspace.id, { provider: 'terminal', title: '终端' });
  await Promise.all([named.terminal, named.stopped, named.waiting, named.working].map(session => api(`/sessions/${session.id}/start`, {})));
  await api(`/sessions/${named.stopped.id}/stop`, {});
  await say(named.waiting, 'approve'); await say(named.working, 'hold');
  await activity(named.waiting, 'waiting_for_approval'); await activity(named.working, 'working');
  const database = new DatabaseSync(join(gateway.home, 'state', 'tendly.db'));
  database.exec('PRAGMA busy_timeout = 5000');
  database.prepare("UPDATE sessions SET status = 'failed', error = 'Native chat failed to initialize' WHERE id = ?").run(named.failed.id);
  database.close();
  assert.equal((await api('/sessions')).filter(session => session.status === 'running' && session.activity === 'idle').length >= DONE, true);
}, { timeout: 170000 });
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const row = (page, id) => page.locator(`.workspace-groups [data-sidebar-session-id="${id}"]`);
/** The mark inside `place`: its kind, with "*" when it is one that moves; "none" when there is none. */
const markIn = place => place.evaluate(element => {
  const badge = element.querySelector('.status-badge');
  return badge ? badge.dataset.status + (badge.classList.contains('live') ? '*' : '') : 'none';
});
const mark = (page, session) => markIn(row(page, session.id));
const becomes = (page, session, wanted, ms) => until(async () => await mark(page, session) === wanted, ms, `${session.title} to be marked ${wanted}`);
/** What is moving in the sidebar, by the animations the browser runs. */
const moving = page => page.evaluate(() => document.getAnimations()
  .filter(animation => animation.playState === 'running' && animation.effect.getTiming().iterations === Infinity)
  .map(animation => animation.effect.target.closest('[data-sidebar-session-id]')?.dataset.sidebarSessionId).filter(Boolean));

/** Whether the client's icon is drawn faint, as a stopped session's is. */
const stepsBack = place => place.locator('.tab-icon > svg').first().evaluate(icon => Number(getComputedStyle(icon).opacity) < 0.6);

async function open(options = {}, path = '/') {
  const context = await browser.browser.newContext({ locale: 'zh-CN', viewport: { width: 1280, height: 1000 }, ...options, storageState: await browser.context.storageState() });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  page.on('pageerror', error => browser.errors.push(error.message));
  await page.goto(gateway.base + path);
  if (path === '/') {
    if (options.isMobile) await page.locator('.mobile-menu').first().tap();
    await row(page, named.working.id).waitFor({ timeout: 20000 });
    // The rest of a long list is behind a button.
    const more = page.locator('.workspace-groups button', { hasText: /更多|更早|显示/ });
    if (await more.count() && !(await row(page, done[0].id).count())) await more.first().click();
    await row(page, done[0].id).waitFor();
  }
  return page;
}
const STATES = () => ({ working: 'running*', waiting: 'waiting', failed: 'failed', stopped: 'none', terminal: 'none' });

test('every state is told apart, and fifteen finished sessions are quiet', async () => {
  await setLayout(api, { type: 'stack', id: 'stack', active: 0, children: [paneFor('a', named.working), paneFor('b', named.waiting), paneFor('c', done[0]), paneFor('d', named.stopped)] }).catch(() => setLayout(api, paneFor('a', named.working)));
  const page = await open();
  for (const [state, wanted] of Object.entries(STATES())) assert.equal(await mark(page, named[state]), wanted, state);
  for (const session of done) assert.equal(await mark(page, session), 'none', session.title);
  assert.deepEqual([...new Set(await moving(page))], [named.working.id], 'only the one at work moves');
  // No mark, three reasons: each says its own.
  const tip = async session => (await row(page, session.id).locator('.workspace-session').getAttribute('title')).split(' · ').at(-1);
  assert.match(await tip(done[0]), /没有在干活，客户端还开着/);
  assert.match(await tip(named.terminal), /终端不会说明/);
  assert.match(await tip(named.stopped), /已停止/);
  const faint = session => row(page, session.id).locator('.workspace-session-provider > svg').evaluate(icon => Number(getComputedStyle(icon).opacity));
  assert.ok(await faint(named.stopped) < 0.6 && await faint(done[0]) === 1, 'a stopped session steps back, a finished one does not');
  await page.context().close();
  assert.deepEqual(browser.errors, []);
});

test('All sessions, the tabs and the ticket row say what the sidebar says', async () => {
  const wanted = { ...STATES(), done: 'none' }, sessions = { ...named, done: done[0] };
  const all = await open({}, '/sessions');
  const words = { working: '工作中', waiting: '等你处理', failed: '失败', stopped: '已停止', terminal: '终端开着', done: '空闲' };
  for (const [state, session] of Object.entries(sessions)) {
    const line = all.getByRole('row').filter({ has: all.getByText(session.title, { exact: true }) });
    await line.first().waitFor();
    assert.equal(await markIn(line.first()), wanted[state], `All sessions: ${state}`);
    assert.equal((await line.first().locator('.status-pill').innerText()).trim(), words[state]);
  }
  await all.getByLabel('按状态筛选会话').selectOption('working');
  await until(async () => await all.locator('.sessions-title').count() === 1, 5000, 'the filter to keep the one at work');
  await all.context().close();

  for (const [state, session] of Object.entries(sessions)) {
    await setLayout(api, paneFor(state, session));
    const page = await open();
    const tab = page.locator(`[data-pane-tab-id="${state}"]`).first();
    await tab.waitFor();
    assert.equal(await markIn(tab), wanted[state], `tab: ${state}`);
    // A tab has no room for the word: its icon steps back as in the sidebar, and its name says it.
    assert.equal(await stepsBack(tab), state === 'stopped', `tab: ${state}`);
    assert.ok((await tab.getAttribute('aria-label')).endsWith(` · ${words[state]}`), `tab: ${state}`);
    assert.match(await tab.getAttribute('title'), new RegExp(words[state]), `tab: ${state}`);
    await page.context().close();
  }

  // The same worker, in its ticket's row: between turns, then at work. A
  // ticket has troubles of its own to show (a worker that said nothing is
  // blocked), so this one reports before it is looked at.
  await setLayout(api, { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await open();
  const ticket = page.locator('.ticket-state').first(), worker = { id: ticketSession };
  await ticket.waitFor();
  await until(async () => (await listed(ticketSession)).activity === 'idle', 15000, 'the worker to be done');
  await say(worker, `tendly-call ${JSON.stringify({ name: 'tendly_report', arguments: { state: 'progress', summary: 'Half way' } })}`);
  await until(async () => await markIn(ticket) === 'none', 15000, 'the ticket of a worker between turns to have no mark');
  assert.match(await ticket.getAttribute('aria-label'), /空闲/);
  await until(async () => (await listed(ticketSession)).activity === 'idle', 15000, 'the worker to be done again');
  await say(worker, 'hold');
  await until(async () => await markIn(ticket) === 'running*', 15000, 'the ticket to be at work');
  await api(`/sessions/${ticketSession}/conversation/interrupt`, {});
  await until(async () => await markIn(ticket) !== 'running*', 15000, 'the ticket to stop saying it is at work');
  await page.context().close();
});

test("the phone's open views tell the states apart, by more than colour, and to a screen reader", async () => {
  const wanted = { ...STATES(), done: 'none' }, sessions = { ...named, done: done[0] };
  // What stands at the end of a row: a mark of its own shape, or the word.
  const shown = { working: '', waiting: '', failed: '', stopped: '已停止', terminal: '终端开着', done: '空闲' };
  const said = { ...shown, working: '工作中', waiting: '等你处理', failed: '失败' };
  await setLayout(api, { type: 'stack', kind: 'stack', id: 's', panes: Object.entries(sessions).map(([state, session]) => paneFor(state, session)).concat({ type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } }), activePaneId: 'working' });
  for (const colorScheme of ['light', 'dark']) {
    const phone = await open({ ...PHONE, colorScheme });
    for (const [state, session] of Object.entries(sessions)) assert.equal(await mark(phone, session), wanted[state], `phone sidebar: ${state}`);
    await phone.goto(gateway.base);
    await phone.locator('.mobile-title').tap();
    const items = phone.locator('.switcher-item');
    await items.nth(Object.keys(sessions).length).waitFor();
    await phone.waitForTimeout(400);
    if (SHOTS) await phone.screenshot({ path: join(SHOTS, `open-views-phone-${colorScheme}.png`) });
    for (const [state, session] of Object.entries(sessions)) {
      const item = items.filter({ has: phone.locator('strong', { hasText: new RegExp(`^${session.title}$`) }) }), button = item.locator('.sheet-row');
      assert.equal(await markIn(item), wanted[state], `open views: ${state}`);
      assert.equal(await stepsBack(item), state === 'stopped', `open views: ${state}`);
      const word = item.locator('.session-state-word');
      assert.equal(await word.count() ? await word.innerText() : '', shown[state], `open views: ${state}`);
      const [, name] = (await button.ariaSnapshot()).match(/^- button "(.*?)"/);
      assert.ok(name.replace(session.title, '').includes(said[state]), `open views: ${state} is read as ${name}`);
      const box = await button.evaluate(row => { const end = row.lastElementChild.getBoundingClientRect(), all = row.getBoundingClientRect(); return end.width > 0 && end.right <= all.right && row.scrollWidth <= row.clientWidth; });
      assert.ok(box, `open views: ${state} fits its row`);
    }
    // The super agent's view says how its own session stands.
    assert.equal(await items.last().locator('.session-state-word').innerText(), '空闲', 'open views: super agent');
    await phone.context().close();
  }
  assert.deepEqual(browser.errors, []);
});

test('the mark follows a turn as it happens, without waiting for the list to be read again', async () => {
  const session = done[1];
  await setLayout(api, paneFor('one', named.working));
  const page = await open();
  // The list is not answered again from here on: what changes was told.
  let asked = 0;
  await page.route(/\/api\/sessions$/, route => { asked++; return route.abort(); });
  await say(session, 'hold');
  await becomes(page, session, 'running*', 3000);
  await api(`/sessions/${session.id}/conversation/interrupt`, {});
  await becomes(page, session, 'none', 3000);
  await say(session, 'approve');
  await becomes(page, session, 'waiting', 3000);
  const { events } = await api(`/sessions/${session.id}/conversation`);
  const request = events.filter(event => event.type === 'approval').at(-1).id;
  await api(`/sessions/${session.id}/conversation/approval`, { request_id: request, decision: 'accept' });
  await becomes(page, session, 'none', 3000);
  await api(`/sessions/${session.id}/stop`, {});
  await until(() => row(page, session.id).locator('.workspace-session-provider.off').count(), 3000, 'the stop to show');
  await api(`/sessions/${session.id}/start`, {});
  await page.context().close();
  console.log(`# list requests refused meanwhile: ${asked}`);
});

test('with less motion asked for, nothing breathes and the marks still differ', async () => {
  const page = await open({ reducedMotion: 'reduce' });
  assert.equal(await mark(page, named.working), 'running*');
  assert.deepEqual(await moving(page), []);
  const halo = await row(page, named.working.id).locator('.status-badge').evaluate(badge => getComputedStyle(badge, '::after').display);
  assert.equal(halo, 'none');
  await page.context().close();
});

if (SHOTS) test('pictures', async () => {
  await setLayout(api, paneFor('one', named.working));
  for (const colorScheme of ['light', 'dark']) for (const [size, options] of [['desktop', {}], ['phone', PHONE]]) {
    const page = await open({ colorScheme, ...options });
    await page.waitForTimeout(500);
    await page.screenshot({ path: join(SHOTS, `sidebar-${size}-${colorScheme}.png`) });
    await page.goto(gateway.base + '/sessions');
    await page.getByText(named.working.title, { exact: true }).last().waitFor();
    await page.waitForTimeout(500);
    await page.screenshot({ path: join(SHOTS, `all-${size}-${colorScheme}.png`) });
    await page.context().close();
  }
});

test('the server going away and coming back, and a connection lost, leave the marks right', async () => {
  await setLayout(api, paneFor('one', named.working));
  const page = await open();
  // Offline while a turn begins: the page has to find out by itself.
  await page.context().setOffline(true);
  await say(done[2], 'hold'); await activity(done[2], 'working');
  await page.context().setOffline(false);
  await becomes(page, done[2], 'running*', 20000);
  // The turns under way end with the server: nothing may go on breathing.
  await gateway.restart();
  await until(async () => (await moving(page)).length === 0 && await page.locator('.workspace-groups .status-badge.live').count() === 0, 30000, 'the marks of ended turns to go');
  for (const session of [named.working, done[2]]) assert.notEqual((await listed(session.id)).activity, 'working');
  await api(`/sessions/${done[3].id}/start`, {}); await say(done[3], 'hold');
  await becomes(page, done[3], 'running*', 20000);
  await page.context().close();
});
