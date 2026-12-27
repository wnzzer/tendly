// Tickets another machine works on, as this one shows them. Two gateways are
// paired and a real ticket goes from one to the other: it runs, asks for
// approval, opens in a tab here, is out of reach while that machine is down,
// comes back and is handed over. What two gateways on one computer cannot be
// brought to in reasonable time (a lost pairing, half an hour out of reach, a
// message nobody knows the fate of) is that same ticket with other fields in
// the server's answer. One interrupted for real is in remote-recovery.e2e.mjs.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each state, on a desktop
// and a phone.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { after, before, test } from 'node:test';
import { endpointFor, openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const DESKTOP = { viewport: { width: 1440, height: 1000 } };
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
const SIZES = { desktop: DESKTOP, 'phone-390': PHONE };
const LONG = 'the-studio-machine-in-the-back-room-with-a-very-long-name.example';

let here, there, mine, theirs, brain, requirement, peer, back;
const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
const say = (api, session, content) =>
  api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: { kind: 'session', id: session } });
const tickets = async () => (await mine.api(`/orchestrator/requirements/${requirement}`)).tickets;
const ticket = async key => (await tickets()).find(item => item.key === key);
/** Its worker there asks to run a command. */
async function asking() {
  const { status, session_id } = (await ticket('R1')).remote;
  if (status !== 'waiting_for_approval') await say(theirs.api, session_id, 'danger');
  await settled('R1', item => item.remote.status === 'waiting_for_approval', 'to ask there');
}
/** Full control there: its sessions open here. */
async function control() {
  await theirs.api(`/peers/${back}`, { grant: 'control' }, 'PUT');
  await settled('R1', item => item.remote.can_open, 'to open from here');
}
const settled = (key, holds, what) => until(async () => holds(await ticket(key)), 45000, `${key}: ${what}`);

before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  const machine = name => base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${base}/` });
  [here, there] = await Promise.all([
    startGateway({ env: machine('mac-here') }),
    startGateway({ host: 'localhost', env: machine('studio') }),
  ]);
  [mine, theirs] = await Promise.all([openBrowser(here), openBrowser(there)]);
  await mine.api('/workspaces', { name: 'Shop', root_path: here.workspace });
  // The machine there has the same repository, as a workspace of its own and as a second copy.
  for (const name of ['shop', 'shop-copy']) {
    execFileSync('git', ['clone', '-q', here.workspace, join(there.home, name)]);
    await theirs.api('/workspaces', { name, root_path: join(there.home, name) });
  }
  const { link } = await theirs.api('/peers/invite', { grant: 'spawn', origin: there.base });
  await mine.api('/peers', { invite: link, grant: 'spawn' });
  peer = (await mine.api('/peers')).peers[0].id;
  back = (await theirs.api('/peers')).peers[0].id;

  const [claude, remote] = await Promise.all([endpointFor(mine.api, 'claude_code'), endpointFor(theirs.api, 'claude_code')]);
  brain = await mine.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  await setLayout(mine.api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const common = { task: 'Look into it', provider: 'claude_code', deliverable: 'code', review: false, workspace: 'Shop', acceptance: [{ label: 'Read by the person', kind: 'person' }] };
  await say(mine.api, brain.id, call('tendly_ticket', { action: 'plan', title: 'Orders', tickets: [
    { ...common, key: 'R1', title: 'Order export', machine: 'studio', endpoint_id: remote.id },
    { ...common, key: 'L1', title: 'Order list', endpoint_id: claude.id },
  ] }));
  await until(async () => (requirement = (await mine.api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.requirement.id), 20000, 'the plan');
  await mine.api(`/orchestrator/requirements/${requirement}/approve`, null);
  await settled('R1', item => item.remote?.session_id && item.remote.status === 'finished', 'to run there');
  await settled('L1', item => item.session_id && item.activity === 'idle', 'to run here');
}, { timeout: 150000 });
after(async () => {
  await mine?.close(); await theirs?.close();
  await here?.stop(); await there?.stop();
});

/** A page of its own size and colours, signed in here; `change` edits the tickets of every answer about them. */
async function open(t, options = {}, { path = '/', change, settings } = {}) {
  const context = await mine.browser.newContext({ locale: 'zh-CN', ...DESKTOP, ...options });
  t.after(async () => {
    // An answer still being changed when the page goes is nobody's any more.
    await page.unrouteAll({ behavior: 'ignoreErrors' });
    await context.close();
  });
  await context.request.post(here.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: here.token } });
  const page = await context.newPage();
  page.setDefaultTimeout(12000);
  page.failed = [];
  page.on('pageerror', error => page.failed.push(error.message));
  if (change)
    await page.route(/\/api\/orchestrator\/requirements(\/[^/]+)?(\?|$)/, async route => {
      if (route.request().method() !== 'GET') return route.continue();
      const response = await route.fetch();
      const body = await response.json();
      for (const view of body.requirements ?? [body]) if (view.tickets) view.tickets = change(view.tickets);
      await route.fulfill({ response, json: body });
    });
  if (settings)
    await page.route(/\/api\/orchestrator\/settings$/, async route => {
      const response = await route.fetch();
      await route.fulfill({ response, json: settings(await response.json()) });
    });
  await page.goto(here.base + path);
  return page;
}
async function shoot(page, name, target) {
  if (!SHOTS) return;
  await page.waitForTimeout(500);
  await (target ?? page).screenshot({ path: join(SHOTS, `${name}.png`) });
}
/** The ticket panel, which a narrow page keeps shut. */
async function panel(page) {
  // A phone may draw it open for a moment before it knows how narrow it is.
  if (page.viewportSize().width < 600) await page.locator('.orch-sheet-handle').click();
  await page.locator('.orch-drawer [data-ticket]').first().waitFor();
}
const rowOf = (page, id) => page.locator(`.orch-drawer [data-ticket="${id}"]`);
/** A row and what is said under it, up to the next row. */
const said = (page, id) => rowOf(page, id).evaluate(row => {
  const parts = [row.innerText];
  for (let next = row.nextElementSibling; next && !next.matches('[data-ticket]'); next = next.nextElementSibling) parts.push(next.innerText);
  return parts.join('\n');
});
/** Nothing sticks out of the page, and nothing is laid over its neighbour in the rows. */
async function tidy(page, what) {
  const wrong = await page.evaluate(() => {
    const found = [];
    if (document.documentElement.scrollWidth > innerWidth) found.push('the page scrolls sideways');
    for (const row of document.querySelectorAll('.orch-drawer [data-ticket], .orch-drawer .tr-note, dialog[open] .td-body, .machine-row')) {
      if (!row.getClientRects().length) continue;
      const box = row.getBoundingClientRect();
      if (box.right > innerWidth + 1) found.push(`${row.className} is wider than the page`);
      if (row.scrollWidth > row.clientWidth + 1 && !row.matches('.tr-note')) found.push(`${row.className} overflows by ${row.scrollWidth - row.clientWidth}`);
    }
    return found;
  });
  assert.deepEqual(wrong, [], what);
}
async function details(page, id) {
  await rowOf(page, id).locator('.tr').click({ position: { x: 60, y: 10 } });
  const dialog = page.locator('dialog.ticket-details[open]');
  await dialog.waitFor();
  return dialog;
}

test('a row names the machine of a ticket that is elsewhere, and only of that', async t => {
  const page = await open(t);
  await panel(page);
  const [remote, local] = [await ticket('R1'), await ticket('L1')];
  assert.equal(await rowOf(page, remote.id).locator('.run-machine').innerText(), 'studio');
  assert.equal(await rowOf(page, local.id).locator('.run-machine').count(), 0);
  assert.doesNotMatch(await said(page, local.id), /studio/);
  // No more is said of one here in its details.
  const dialog = await details(page, local.id);
  assert.equal(await dialog.locator('[data-there], [data-code-from]').count(), 0);
});

test('its details say where it runs, which workspace was taken and that it is judged here', async t => {
  const { id } = await ticket('R1');
  for (const [size, options] of Object.entries(SIZES)) for (const colorScheme of ['light', 'dark']) {
    const page = await open(t, { ...options, colorScheme });
    await panel(page);
    const dialog = await details(page, id);
    const text = await dialog.locator('[data-there]').innerText();
    assert.match(text, /studio/);
    assert.match(text, /刚刚更新/);
    assert.match(text, /那边有 2 个工作区.*shop/s);
    // With the lesser grant it does not open here, and the page says what would change that.
    assert.match(text, /完全控制/);
    assert.equal(await dialog.getByRole('button', { name: '打开对方会话' }).count(), 0);
    assert.equal(await dialog.locator('[data-code-from]').innerText(), '代码来自 studio，在本机验收');
    await tidy(page, `${size} ${colorScheme}`);
    await shoot(page, `details-running-${size}-${colorScheme}`);
  }
});

/** The real ticket in each state, as the server words them. */
const STATES = {
  approval: [{ status: 'waiting_for_approval', message: 'Waiting for approval on studio' }, /在 studio 上等待批准/, { activity: 'waiting_for_approval' }],
  away: [{ status: 'running', reachable: false, problem: 'connection refused', updated_at: new Date(Date.now() - 12 * 60_000).toISOString() }, /联系不上 studio · 最后更新 12 分钟前/],
  interrupted: [{ status: 'interrupted', reason: 'restarted', can_continue: true }, /被中断/, { activity: 'stopped' }],
  uncertain: [{ status: 'running', messages: { waiting: 0, taken: 0, uncertain: [{ message_id: 'm', text: 'Use the new column names', error: 'timed out' }] }, can_continue: true }, /不确定对方（studio）是否收到上一条消息，不会自动重发/],
  lost: [{ status: 'lost', reachable: false, problem: 'this machine was paired anew' }, /与 studio 失联|与该机器失联/, { activity: 'stopped' }],
  longaway: [{ status: 'running', reachable: false, long_away: true, problem: 'studio cannot be reached', updated_at: new Date(Date.now() - 50 * 60_000).toISOString() }, /联系不上 studio · 最后更新 50 分钟前/],
  strange: [{ status: 'running', reachable: false, problem: 'the frobnicator is wedged' }, /联系不上 studio/],
  fetch: [{ status: 'finished', fetch_error: 'no space left on device' }, /结果还没从 studio 取回|取回/],
  unknown: [{ status: 'teleported', message: 'Doing something new on studio' }, /Doing something new on studio/],
  markup: [{ status: 'teleported', message: '<img src=x onerror=alert(1)> <b>bold</b>' }, /<img src=x onerror=alert\(1\)> <b>bold<\/b>/],
};
const TITLES = { approval: 'Waits for approval', away: 'Out of reach', interrupted: 'Interrupted', uncertain: 'Message not confirmed', lost: 'Paired anew', longaway: 'Out of reach for long', strange: 'An unknown reason', fetch: 'Result not here', unknown: 'A newer state', markup: 'Text, not markup', long: 'A machine with a long name and a long title that does not fit', queued: 'Waits for the machine', slots: 'Waits for a slot', blocked: 'Cannot be sent' };
const gallery = items => {
  const real = items.find(item => item.key === 'R1'), local = items.find(item => item.key === 'L1');
  const made = (name, changes) => ({ ...real, id: `state-${name}`, key: name.toUpperCase().slice(0, 4), title: TITLES[name], stage: 'running', stall: null, ...changes });
  const rows = Object.entries(STATES).map(([name, [remote, , changes]]) => made(name, { ...changes, remote: { ...real.remote, message: 'AN ENGLISH SENTENCE', ...remote } }));
  const queued = { stage: 'queued', remote: null, session_id: null, activity: null };
  return [
    ...rows,
    made('long', { machine_name: LONG, remote: { ...real.remote, machine_name: LONG, status: 'running' }, activity: 'working' }),
    made('queued', { ...queued, waiting_for: { kind: 'machine_slots', reason: 'studio: 3 of 3 places are taken' } }),
    made('slots', { ...queued, machine: undefined, machine_name: undefined, waiting_for: { kind: 'global_slots', used: 3, limit: 3, reason: '3 of 3 slots' } }),
    made('blocked', { ...queued, blocked: 'studio has no workspace with this repository. Add the repository there as a workspace first; it is not cloned for you.' }),
    local,
  ];
};
const others = body => ({ ...body, slots_in_use: { ...body.slots_in_use, total: 3, remote_runs: 2 } });

test('each state is said in the page\'s language, fits, and offers nothing that cannot be done from here', async t => {
  for (const [size, options] of Object.entries(SIZES)) for (const colorScheme of ['light', 'dark']) {
    const page = await open(t, { ...options, colorScheme }, { change: gallery, settings: others });
    await panel(page);
    for (const [name, [, expected]] of Object.entries(STATES)) {
      const text = await said(page, `state-${name}`);
      assert.match(text, expected, name);
      assert.doesNotMatch(text, /AN ENGLISH SENTENCE/, name);
    }
    assert.equal(await page.locator('.orch-drawer img[src="x"]').count(), 0);
    assert.match(await said(page, 'state-queued'), /等 studio：那边没有空位/);
    assert.match(await said(page, 'state-slots'), /3\/3.*其中 2 个是其他机器派来的/);
    assert.match(await said(page, 'state-blocked'), /studio 上没有包含这个仓库的工作区/);
    // State first, machine after it; the machines end at one line, unless a button follows.
    const ends = await page.locator('.orch-drawer .tr-line:has(.run-machine)').evaluateAll(lines => lines
      .filter(line => !/选择下一步/.test(line.innerText))
      .map(line => {
        const machine = line.querySelector('.run-machine').getBoundingClientRect();
        const states = [...line.querySelectorAll('.tr-st, .run-what, .run-time')].filter(state => state.getClientRects().length);
        return { end: Math.round(machine.right), before: states.every(state => state.getBoundingClientRect().right <= machine.left + 1) };
      }));
    assert.ok(ends.length > 2);
    assert.ok(ends.every(row => row.before), JSON.stringify(ends));
    assert.ok(Math.max(...ends.map(row => row.end)) - Math.min(...ends.map(row => row.end)) <= 1, JSON.stringify(ends));
    // A long name is cut, and whole in the hover.
    const long = rowOf(page, 'state-long').locator('.run-machine > span');
    assert.equal(await long.evaluate(name => name.scrollWidth > name.clientWidth), true);
    assert.match(await rowOf(page, 'state-long').locator('.run-chip').getAttribute('title'), new RegExp(LONG));
    await tidy(page, `${size} ${colorScheme}`);
    await shoot(page, `rows-top-${size}-${colorScheme}`);
    await rowOf(page, 'state-slots').scrollIntoViewIfNeeded();
    await shoot(page, `rows-bottom-${size}-${colorScheme}`);
    assert.deepEqual(page.failed, []);
  }
});

test('the details of what went wrong there say why, and what was left behind', async t => {
  const kept = { reason: 'uncommitted_changes', message: 'It has uncommitted changes', files: ['src/orders.ts', 'src/export.ts'] };
  // Handed over, and then something goes wrong with it.
  const review = (items, name, from, changes, remote) => {
    const item = items.find(item => item.id === `state-${from}`);
    return { ...item, id: `state-${name}`, title: name, stage: 'review', activity: 'idle', ...changes, remote: { ...item.remote, ...remote } };
  };
  const change = items => { const made = gallery(items); return [
    ...made,
    review(made, 'review-lost', 'lost'),
    review(made, 'review-interrupted', 'interrupted'),
    review(made, 'review-uncertain', 'uncertain', {}, { status: 'finished' }),
    review(made, 'review-working', 'uncertain', { activity: 'working' }),
    review(made, 'review-failed', 'interrupted', {}, { status: 'finished', failure: { kind: 'failed', message: 'The model crashed' } }),
    review(made, 'review-fine', 'interrupted', {}, { status: 'finished' }),
  ].map(item => item.id === 'state-away' || item.id === 'state-lost' ? { ...item, remote: { ...item.remote, kept } } : item); };
  /** What each says, and what the person can do about it. */
  const cases = {
    approval: [/请到 studio 上批准/, []],
    away: [/那边没有应答/, []],
    strange: [/原文/, []],
    longaway: [/那边没有应答/, ['重派…', '取消工单']],
    fetch: [/磁盘已满/, []],
    interrupted: [/不会自动继续/, ['继续', '重派…']],
    uncertain: [/Use the new column names/, ['重新发送', '重派…']],
    lost: [/失联.*有未提交的改动 · src\/orders\.ts/s, ['重派…', '取消工单']],
    'review-lost': [/失联/, ['重派…', '取消工单']],
    'review-interrupted': [/不会自动继续/, ['继续', '重派…']],
    'review-uncertain': [/Use the new column names/, ['重新发送', '重派…']],
    // Its worker is at work: it is not taken from it.
    'review-working': [/Use the new column names/, ['重新发送']],
    'review-failed': [/The model crashed/, ['重派…']],
    'review-fine': [/studio/, []],
  };
  for (const [size, options] of Object.entries(SIZES)) for (const colorScheme of ['light', 'dark']) {
    const page = await open(t, { ...options, colorScheme }, { change });
    await panel(page);
    for (const [name, [expected, buttons]] of Object.entries(cases)) {
      const dialog = await details(page, `state-${name}`);
      const text = await dialog.locator('[data-there]').innerText();
      assert.match(text, expected, name);
      // The server's own words are not shown as they are; unknown ones are folded.
      assert.doesNotMatch(await dialog.innerText(), /paired anew|cannot be reached|connection refused|no space left|timed out|frobnicator/, name);
      assert.deepEqual(await dialog.locator('[data-remote-actions] button').allInnerTexts(), buttons, name);
      if (name === 'strange') {
        await dialog.locator('.machine-why summary').click();
        assert.match(await dialog.locator('.machine-why pre').innerText(), /^the frobnicator is wedged$/);
      }
      if (buttons.length) await dialog.locator('[data-remote-actions]').scrollIntoViewIfNeeded();
      await tidy(page, `${name} ${size}`);
      await shoot(page, `details-${name}-${size}-${colorScheme}`);
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
    }
  }
});

test('the settings say how many slots the tickets of other machines take, and nothing when there are none', async t => {
  for (const [size, options] of Object.entries(SIZES)) {
    const page = await open(t, options, { path: '/settings/orchestration', settings: others });
    const note = page.locator('[data-remote-runs]');
    await note.waitFor();
    assert.match(await note.innerText(), /3.*其中 2 个是其他机器派来的/);
    await note.scrollIntoViewIfNeeded();
    await tidy(page, size);
    await shoot(page, `slots-settings-${size}`);
  }
  const page = await open(t, {}, { path: '/settings/orchestration' });
  await page.locator('.slot-stepper, [class*=stepper]').first().waitFor();
  await page.waitForTimeout(300);
  assert.equal(await page.locator('[data-remote-runs]').count(), 0);
});

test('a paired machine says how many tickets run there and whether it takes them', async t => {
  await asking();
  for (const [size, options] of Object.entries(SIZES)) for (const colorScheme of ['light', 'dark']) {
    const page = await open(t, { ...options, colorScheme }, { path: '/settings/machines' });
    const line = page.locator('.machine-row .machine-tickets');
    await line.waitFor();
    assert.match(await line.innerText(), /1 张工单在那边执行.*可以接工单/s);
    await tidy(page, size);
    await shoot(page, `machines-${size}-${colorScheme}`);
  }
  const page = await open(t, {}, { path: '/settings/machines' });
  await page.locator('.machine-tickets').waitFor();
  await page.locator('select[data-grant="here"]').first().selectOption('spawn');
  await page.getByText('接收工单代码并执行').first().waitFor();
  // The other reasons, on three more machines.
  const base = { grant: 'view', paired_at: '2026-01-01T00:00:00Z', url: 'http://x.invalid' };
  const peers = [
    { ...base, id: 'old', name: 'old-box', granted: 'spawn', online: true, tickets_problem: 'Its version of Tendly (0.1.170) does not run tickets for another machine. Update Tendly there.' },
    { ...base, id: 'look', name: 'look-box', granted: 'view', online: true, tickets_problem: 'It lets this machine only look. In its Settings → Machines, let this machine start sessions too.' },
    { ...base, id: 'away', name: LONG, granted: 'spawn', online: false, problem: 'connection refused' },
  ];
  for (const [size, options] of Object.entries(SIZES)) {
    const page = await open(t, options);
    await page.route(/\/api\/peers$/, route => route.fulfill({ json: { name: 'mac-here', peers } }));
    await page.goto(here.base + '/settings/machines');
    await page.locator('.machine-row').nth(2).waitFor();
    const text = await page.locator('.machines-page').innerText();
    for (const why of [/版本过旧/, /只允许查看/, /不能接工单.*联系不上/, /那边没有应答/]) assert.match(text, why);
    assert.doesNotMatch(text, /connection refused/);
    await tidy(page, size);
    await shoot(page, `machines-reasons-${size}`);
  }
});

test('an approval there is named, and decided from here once this machine has full control', async t => {
  await asking();
  const page = await open(t);
  await panel(page);
  const { id } = await ticket('R1');
  await until(async () => /在 studio 上等待批准/.test(await said(page, id)), 15000, 'the row to say so');
  await control();
  await page.reload();
  await panel(page);
  const dialog = await details(page, id);
  await dialog.locator('[data-there]').getByRole('button', { name: '打开对方会话' }).click();
  const pane = page.locator('.remote-pane[data-machine="studio"]');
  await pane.locator('.permission-request, [data-approval], .chat-permission').first().waitFor({ timeout: 15000 });
  await shoot(page, 'remote-session-approval-desktop');
  await pane.getByRole('button', { name: /^(允许|批准|允许一次)/ }).first().click();
  await settled('R1', item => item.remote.status === 'finished', 'to go on');
});

test('the session that stands in for it here is nobody to talk to: it opens the ticket', async t => {
  const item = await ticket('R1');
  const page = await open(t, {}, { path: `/session/${item.session_id}` });
  await page.locator('[data-stand-in], dialog.ticket-details[open]').first().waitFor();
  assert.equal(await page.locator('[data-stand-in] textarea').count(), 0);
  await shoot(page, 'stand-in-desktop');
  const button = page.locator('[data-stand-in]').getByRole('button', { name: '打开工单' });
  if (await button.isVisible()) await button.click();
  await page.locator('dialog.ticket-details[open] [data-there]').waitFor();
});

test('while the other machine is down its tab says so, keeps what it showed, and goes on when it is back', async t => {
  await control();
  const worker = (await ticket('R1')).remote.session_id;
  const session = { type: 'pane', id: `remote-${worker}`, kind: 'agent_chat', title: 'Order export', metadata: { machine_id: peer, machine_name: 'studio', remote_session_id: worker, provider: 'claude_code' } };
  const kept = (await mine.api('/canvas/layout')).layout.root;
  await setLayout(mine.api, session);
  const pages = [];
  for (const [size, options] of Object.entries(SIZES)) {
    const page = await open(t, options);
    await page.locator('.remote-pane textarea').waitFor({ timeout: 20000 });
    pages.push([size, page]);
  }
  const address = there.base;
  await there.down();
  for (const [size, page] of pages) {
    const banner = page.locator('.remote-pane-down');
    await banner.waitFor({ timeout: 30000 });
    assert.match(await banner.innerText(), /联系不上 studio/);
    assert.match(await banner.innerText(), /那边没有应答/);
    // The sidebar says the same, without waiting for its own next look.
    if (size === 'desktop') await page.locator('.other-machine[data-machine="studio"] .other-machine-dot.offline').waitFor({ timeout: 5000 });
    assert.ok(await page.locator('.remote-pane .chat-messages, .remote-pane .chat-log, .remote-pane textarea').count());
    await tidy(page, size);
    await shoot(page, `disconnected-${size}`);
  }
  await settled('R1', item => item.remote.reachable === false, 'to be out of reach');
  await there.up();
  assert.equal(there.base, address);
  for (const [, page] of pages) await page.locator('.remote-pane-down').waitFor({ state: 'detached', timeout: 30000 });
  // It can be talked to again, without a reload.
  const [, page] = pages[0];
  await page.locator('.other-machine[data-machine="studio"] .other-machine-dot.online').waitFor({ timeout: 5000 });
  const input = page.locator('.remote-pane textarea[data-pane-input]');
  await input.click(); await input.fill('are you back');
  await page.locator('.remote-pane button.chat-send:not(.chat-stop):not([disabled])').click({ timeout: 20000 });
  await until(async () => /are you back/.test(await page.locator('.remote-pane').innerText()) && !(await input.inputValue()), 20000, 'the message to go');
  await setLayout(mine.api, kept);
}, { timeout: 150000 });
