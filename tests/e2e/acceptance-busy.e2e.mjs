// What waits for acceptance stays usable while the server is slow: a
// requirement's condition whose answer never comes holds only itself, and is
// said to be unanswered with a way on; an answer that got lost is found by
// asking how things stand; a refused tick goes back with its reason beside it.
// Closing what a row opened gives the focus back to that row, or to the one beside it.
// On a desktop window and on one 390 pixels wide, at the same time.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';
import { focusLost, instrument, small } from './interaction.mjs';

const TICK = '**/api/orchestrator/requirements/*/acceptance/*';
const TICKET_TICK = '**/api/orchestrator/tickets/*/acceptance/*';
const ACCEPT = '**/api/orchestrator/tickets/*/accept';
const LIST = '**/api/orchestrator/requirements?*';
/** The page asks after 10 seconds without an answer. */
const ASKED = 20_000;
const SHOTS = process.env.TENDLY_E2E_SHOTS;

test('a slow answer holds only what it is about, and is not waited for in silence', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  const { api } = browser;
  const claude = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const say = (session, content, target = { kind: 'session', id: session }) =>
    api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
  const spec = key => ({
    key, title: `Conclusion ${key}`, task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id,
    deliverable: 'conclusion', workspace: 'E2E', acceptance: [{ label: 'Read by the person', kind: 'person' }],
  });
  const all = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? [];

  /** One requirement in review for each window: neither changes what the other shows. */
  const plan = async name => {
    const acceptance = ['Read as a whole', 'The team was told'].map(label => ({ label, kind: 'person' }));
    await say(brain.id, call('tendly_ticket', { action: 'plan', title: name, acceptance, tickets: ['A', 'B', 'C'].map(key => spec(`${name}-${key}`)) }));
    let id;
    await until(async () => (id = (await all()).find(view => view.requirement.title === name)?.requirement.id), 20000, `the plan ${name}`);
    await api(`/orchestrator/requirements/${id}/approve`, null);
    return id;
  };
  const wide = await plan('Wide'), narrow = await plan('Narrow');
  const read = id => api(`/orchestrator/requirements/${id}`);
  const ready = new Set();
  await until(async () => {
    const tickets = (await Promise.all([wide, narrow].map(read))).flatMap(view => view.tickets);
    for (const ticket of tickets)
      if (!ready.has(ticket.id) && ticket.stage === 'running' && ticket.session_id && ticket.activity === 'idle') {
        ready.add(ticket.id);
        await say(ticket.session_id, call('tendly_report', { state: 'ready', summary: `${ticket.key} is done` }), { kind: 'ticket', id: ticket.id });
      }
    return tickets.every(ticket => ticket.stage === 'review');
  }, 90000, 'every ticket to wait for acceptance');
  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  const run = async (name, id, options) => {
    const [a, b, c] = (await read(id)).tickets.sort((x, y) => x.key.localeCompare(y.key));
    const stage = async ticket => (await read(id)).tickets.find(item => item.id === ticket.id).stage;
    const met = async index => (await read(id)).requirement.acceptance[index].met;
    const context = await browser.browser.newContext({ locale: 'zh-CN', ...options });
    t.after(() => context.close());
    await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
    const page = await context.newPage();
    const shot = async what => SHOTS && page.screenshot({ path: `${SHOTS}/${name}-${what}.png` });
    await page.goto(gateway.base);
    // On a phone the tickets are behind a button.
    if (options.isMobile) await page.locator('button', { hasText: /^工单/ }).first().click();
    const row = ticket => page.locator(`.tr-line[data-ticket="${ticket.id}"]`);
    await row(a).waitFor();
    assert.equal(await page.evaluate(() => innerWidth), options.viewport.width);
    const dialog = page.locator('dialog[open]');
    const button = label => dialog.getByRole('button', { name: label, exact: true });
    const close = async () => { await page.keyboard.press('Escape'); await dialog.waitFor({ state: 'hidden' }); };
    const openTicket = async ticket => { await row(ticket).locator('.tr').click(); await dialog.waitFor(); };
    /** The row that has the focus: the ticket's ID, the requirement's heading, or nothing. */
    const focusedRow = () => page.evaluate(() => {
      const at = document.activeElement?.closest('[data-menu-row]');
      return at && (at.dataset.ticket ?? at.closest('[data-requirement]')?.dataset.requirement ?? 'another row');
    });
    const openRequirement = async () => {
      const group = page.locator('.gh-info');
      const own = await group.count() === 1 ? group : group.nth(await page.evaluate(ticket => {
        const line = document.querySelector(`.tr-line[data-ticket="${ticket}"]`);
        const heads = [...document.querySelectorAll('.gh-info')];
        // The last heading before the ticket's row is its requirement's.
        return heads.findLastIndex(head => head.compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING);
      }, a.id));
      await own.click();
      await dialog.locator('.ac-check').first().waitFor();
    };
    const condition = index => dialog.locator('.ac-item').filter({ has: page.locator('.ac-check') }).nth(index);
    const spinning = () => page.evaluate(() =>
      [...document.querySelectorAll('.tr-line')].filter(line => line.querySelector('.spinner')).map(line => line.dataset.ticket));

    // Held for good, refused, answered nowhere, or let through. The routes stay
    // to the end: taking one away lets go of the requests it held.
    const hold = () => {}, pass = route => route.continue();
    const answer = { tick: hold, ticket: pass, accept: pass, list: pass }, sent = { tick: 0, ticket: 0, accept: 0, list: 0 };
    for (const [what, pattern] of Object.entries({ tick: TICK, ticket: TICKET_TICK, accept: ACCEPT, list: LIST }))
      await page.route(pattern, route => (sent[what]++, answer[what](route)));

    // 1. The first condition is ticked and nobody answers. It says so in the first frames.
    await openRequirement();
    const named = await page.evaluate(() => new Promise(done => {
      const box = document.querySelector('dialog[open] .ac-check');
      const item = box.closest('.ac-item');
      const start = performance.now();
      let frames = 0;
      box.click();
      const frame = () => (frames++, item.querySelector('.spinner') ? done({ frames, ms: performance.now() - start }) : requestAnimationFrame(frame));
      requestAnimationFrame(frame);
    }));
    t.diagnostic(`${name}: the tick said so after ${named.frames} frame(s), ${Math.round(named.ms)} ms`);
    assert.ok(named.frames <= 2, `${name}: it said so after ${named.frames} frames`);
    const askedAt = Date.now();
    await shot('1-tick-held');
    assert.equal(await condition(1).locator('.ac-check').isEnabled(), true, 'the other condition can be ticked');
    await close();
    assert.equal(await focusedRow(), id, `${name}: closing the requirement gives its row the focus`);
    // No ticket turns or is held for it, and one is accepted meanwhile.
    assert.deepEqual(await spinning(), []);
    assert.equal(await page.locator('.tr-line :is(button, .tr-pill):disabled').count(), 0);
    // A row only leads to it, and says so: accepting is the page's.
    const pill = row(a).locator('[data-action="accept"]');
    assert.equal((await pill.innerText()).trim(), '去验收');
    assert.equal(await pill.locator('svg').count(), 0, 'no tick on what has not been accepted');
    await row(a).locator('.tr').click({ button: 'right', position: { x: 30, y: 8 } });
    await page.getByRole('menuitem', { name: '去验收', exact: true }).click();
    await dialog.waitFor();
    assert.equal(sent.accept, 0, 'opening it accepts nothing');
    await close();
    assert.equal(await focusedRow(), a.id, `${name}: opened from its menu, the row has the focus again`);
    await pill.click();
    await dialog.waitFor();
    await button('验收').click();
    await until(async () => await stage(a) === 'delivered', 5000, `${name}: A delivered while the tick waits`);
    await button('正在验收…').waitFor({ state: 'hidden' });
    await shot('2-other-accepted');
    await close();
    assert.equal(await focusedRow(), a.id, `${name}: what opened it is gone, its row is not`);
    assert.ok(Date.now() - askedAt < 10_000, 'all that happened while the tick was still being waited for');

    // 2. It does not turn for ever: it says what it waits for, and can be sent again.
    await openRequirement();
    const wait = dialog.locator('[data-wait="not_done"]');
    await wait.waitFor({ timeout: ASKED });
    assert.equal(await condition(0).locator('.ac-check').isChecked(), false, 'nothing is claimed');
    assert.equal(await dialog.locator('.ac-item .spinner').count(), 0);
    await shot('3-tick-unanswered');
    assert.equal(sent.tick, 1, 'nothing was sent twice by itself');
    answer.tick = pass;
    await wait.getByRole('button', { name: '重试', exact: true }).click();
    await until(() => met(0), 5000, `${name}: the condition met`);
    await wait.waitFor({ state: 'hidden' });
    await until(() => condition(0).locator('.ac-check').isChecked(), 5000, `${name}: the box ticked`);

    // 3. Refused, the tick goes back, says why beside it, and can be tried again.
    answer.tick = route => route.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"The requirement is being checked"}' });
    await condition(1).locator('.ac-tick').click();
    const reason = condition(1).getByRole('alert');
    await reason.waitFor();
    assert.match(await reason.innerText(), /The requirement is being checked/);
    assert.equal(await condition(1).locator('.ac-check').isChecked(), false);
    assert.equal(await condition(1).locator('.ac-check').isEnabled(), true);
    assert.equal(await condition(0).getByRole('alert').count(), 0);
    await shot('4-tick-refused');
    answer.tick = pass;
    await reason.getByRole('button').click();
    await until(() => met(1), 5000, `${name}: the second condition met`);
    await reason.waitFor({ state: 'hidden' });
    await close();

    // On a ticket's page as well, and nothing behind the page says it again.
    answer.ticket = route => route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":"disk is full"}' });
    await openTicket(c);
    await condition(0).locator('.ac-tick').click();
    const failed = condition(0).getByRole('alert');
    await failed.waitFor();
    assert.match(await failed.innerText(), /没有保存，已恢复原状：disk is full\s*重试/);
    assert.equal(await condition(0).locator('.ac-check').isChecked(), false);
    assert.equal(await page.getByText('disk is full').count(), 1, `${name}: said once`);
    await shot('4-ticket-tick-failed');
    // A failed acceptance too says what did not happen, once.
    answer.accept = answer.ticket;
    await button('验收').click();
    await dialog.getByText('「验收」没有完成：disk is full').waitFor();
    assert.equal(await page.getByText('disk is full').count(), 1, `${name}: the failed acceptance is said once`);
    assert.equal(await button('验收').isEnabled(), true);
    await shot('4-accept-failed');
    await close();
    assert.equal(await focusedRow(), c.id);
    answer.accept = answer.ticket = pass;

    // 4. Accepted, but the answer is lost: how things stand is asked, not the acceptance again.
    const before = sent.accept;
    answer.accept = route => route.fetch();
    await openTicket(b);
    await button('验收').click();
    await until(() => stage(b).then(now => now === 'delivered'), 5000, `${name}: B delivered`);
    await close();
    await until(async () => !(await spinning()).includes(b.id), ASKED, `${name}: B stops turning`);
    await row(b).locator('[data-action="accept"]').waitFor({ state: 'hidden' });
    assert.equal(sent.accept, before + 1);

    // 5. Never answered and given up: nothing is left held. And an answer ends it
    // by itself, with the list that is read behind it still on its way.
    answer.accept = hold;
    await openTicket(c);
    await button('验收').click();
    await dialog.locator('[data-wait="not_done"]').waitFor({ timeout: ASKED });
    await shot('5-accept-unanswered');
    await close();
    assert.deepEqual(await spinning(), [], 'nothing turns once nothing is known to go on');
    await openTicket(c);
    await dialog.getByRole('button', { name: '不再等待', exact: true }).click();
    await button('验收').waitFor();
    assert.equal(await button('验收').isEnabled(), true);
    answer.accept = pass;
    answer.list = hold;
    await button('验收').click();
    await until(async () => await stage(c) === 'delivered', 5000, `${name}: C delivered`);
    await button('正在验收…').waitFor({ state: 'hidden', timeout: 5000 });

    // 6. It was the last one: its row leaves the list, and the focus goes to a row that is still there.
    answer.list = pass;
    await row(c).waitFor({ state: 'detached', timeout: ASKED });
    await close();
    assert.ok(await focusedRow(), `${name}: the focus is on no row after closing`);
  };
  await Promise.all([
    run('desktop', wide, { viewport: { width: 1440, height: 900 } }),
    run('390', narrow, { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 }),
  ]);
});

const SETTLE = '结算为已完成';
/** Tickets handed over whose one check failed, and windows to look at them in. */
async function failedChecks(t, KEYS) {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  const { api } = browser;
  const claude = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const say = (session, content, target = { kind: 'session', id: session }) =>
    api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
  await say(brain.id, call('tendly_ticket', { action: 'plan', title: 'Totals', tickets: KEYS.map(key => ({
    key, title: `Total ${key}`, task: 'Correct the total', provider: 'claude_code', endpoint_id: claude.id,
    deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'total.txt exists', kind: 'file', path: 'total.txt' }],
  })) }));
  const first = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0];
  await until(first, 20000, 'the plan');
  const { id } = (await first()).requirement;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const read = async key => (await api(`/orchestrator/requirements/${id}`)).tickets.find(ticket => ticket.key === key);
  const told = new Set();
  await until(async () => {
    const { tickets } = await api(`/orchestrator/requirements/${id}`);
    for (const ticket of tickets)
      if (!told.has(ticket.id) && ticket.stage === 'running' && ticket.session_id && ticket.activity === 'idle') {
        told.add(ticket.id);
        await say(ticket.session_id, call('tendly_report', { state: 'ready', summary: `${ticket.key} is done` }), { kind: 'ticket', id: ticket.id });
      }
    return tickets.every(ticket => ticket.stage === 'review' && ticket.acceptance[0].status === 'failed' && ticket.activity === 'idle');
  }, 90000, 'every check to fail');
  for (const risk of KEYS.filter(key => /^R\d$/.test(key)))
    await browser.context.request.put(`${gateway.base}/api/orchestrator/tickets/${(await read(risk)).id}/risk`, { headers: { 'X-Tendly-Client': 'web' }, data: { risk, reason: 'For the test' } });
  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  const open = async options => {
    const context = await browser.browser.newContext({ locale: 'zh-CN', ...options });
    t.after(() => context.close());
    await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
    await context.route(/\/api\/endpoint-profiles\/[^/]+\/(models|ticket-options)/, route => route.fulfill({ json: { models: [] } }));
    const page = await context.newPage(), sent = [];
    await instrument(page);
    page.on('request', request => {
      const what = request.url().match(/\/tickets\/[^/]+\/(accept|settle)$/)?.[1];
      if (what) sent.push({ what, ...request.postDataJSON() });
    });
    await page.goto(gateway.base);
    const details = page.locator('dialog.ticket-details[open]'), asked = details.locator('.td-ask');
    const shot = async name => {
      if (!SHOTS) return;
      for (const colorScheme of ['light', 'dark']) {
        await page.emulateMedia({ colorScheme });
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${SHOTS}/${name}-${colorScheme}.png` });
      }
    };
    return {
      page, sent, details, asked, shot,
      yes: asked.getByRole('button', { name: '仍然验收', exact: true }), settle: asked.getByRole('button', { name: '结算为已完成', exact: true }), no: asked.getByRole('button', { name: '返回' }),
      /** What a row's menu offers. */
      async menu(row) {
        await row.hover();
        await row.locator('.tr-more-btn').click();
        const menu = page.locator('.context-menu');
        await menu.waitFor();
        return menu;
      },
      /** The same from the open details. */
      async own(label) {
        await details.getByRole('button', { name: '更多操作' }).click();
        await details.getByRole('menuitem', { name: label, exact: true }).click();
      },
      /** "Accept anyway" (or another) in a list: the details open on the question, and nothing has been sent. */
      async force(row, key, label = '仍然验收') {
        await (await this.menu(row)).getByText(label, { exact: true }).click();
        await asked.waitFor({ timeout: 5000 }).catch(() => assert.fail(`no question in the details of ${key}; sent ${JSON.stringify(sent)}`));
        assert.match(await details.innerText(), new RegExp(`${key}[^]*total\\.txt exists[^]*失败`));
        assert.match(await asked.innerText(), /total\.txt exists/);
        assert.ok(await asked.evaluate(box => { const { top, bottom } = box.getBoundingClientRect(); return top >= 0 && bottom <= innerHeight && box.contains(document.activeElement); }), 'the question is in view and has the focus');
        await page.waitForTimeout(300);
        assert.deepEqual(sent, []);
        assert.equal((await read(key)).stage, 'review');
      },
    };
  };
  const delivered = key => until(async () => (await read(key)).stage === 'delivered', 10000, `${key} to be delivered`);
  const inPanel = async (view, key) => view.page.locator(`.orch-drawer .tr-line[data-ticket="${(await read(key)).id}"]`);
  return { open, read, delivered, inPanel };
}

// A check failed: "accept anyway" in a list opens the ticket, where what failed
// is to be read, and only the answer to its question there delivers it.
test('no list or menu accepts a ticket whose check failed: its details ask first', async t => {
  const { open, delivered, inPanel } = await failedChecks(t, ['ROW', 'TOP', 'PHONE', 'R2', 'R3']);
  const desk = await open({ viewport: { width: 1600, height: 1000 } });
  const row = await inPanel(desk, 'ROW');
  await row.waitFor();
  // Back leaves everything as it was, and so does closing the page.
  await desk.force(row, 'ROW');
  await desk.shot('force-desktop');
  await desk.no.click();
  await desk.asked.waitFor({ state: 'detached' });
  assert.ok(await desk.details.evaluate(dialog => dialog.contains(document.activeElement)), 'the focus stays in the details');
  // The details' own menu asks as well.
  await desk.details.getByRole('button', { name: '更多操作' }).click();
  await desk.details.getByRole('menuitem', { name: '仍然验收' }).click();
  await desk.asked.waitFor();
  assert.deepEqual(desk.sent, []);
  await desk.page.keyboard.press('Escape');
  await desk.details.waitFor({ state: 'detached' });
  await row.locator('.tr').click();
  await desk.details.waitFor();
  assert.equal(await desk.asked.count(), 0, 'opened by itself, the page asks nothing');
  await desk.page.keyboard.press('Escape');
  await desk.force(row, 'ROW');
  await desk.yes.click();
  await delivered('ROW');
  assert.deepEqual(desk.sent.map(({ force }) => force), [true]);
  await desk.page.keyboard.press('Escape');

  // R2 still takes a reason, and R3 is not offered it at all.
  desk.sent.length = 0;
  await desk.force(await inPanel(desk, 'R2'), 'R2');
  await desk.yes.click();
  const reason = desk.page.locator('dialog[open]').filter({ has: desk.page.locator('textarea') }).last();
  await reason.locator('textarea').fill('The file is made later');
  assert.deepEqual(desk.sent, []);
  await reason.getByRole('button', { name: '仍然验收' }).click();
  await delivered('R2');
  assert.deepEqual(desk.sent.map(({ force, reason }) => ({ force, reason })), [{ force: true, reason: 'The file is made later' }]);
  // Delivered there before the page has its answer: until then Escape is for the question on top.
  await desk.page.locator('dialog[open]:not(.ticket-details)').waitFor({ state: 'detached' });
  await desk.page.keyboard.press('Escape');
  await desk.details.waitFor({ state: 'detached' });
  assert.equal(await (await desk.menu(await inPanel(desk, 'R3'))).getByText('仍然验收').count(), 0);
  await desk.page.keyboard.press('Escape');

  // The list above the conversation, with the panel shut; then a phone's.
  desk.sent.length = 0;
  await desk.page.locator('.dh-close').click();
  if (!await desk.page.locator('.orch-att').count()) await desk.page.locator('.att-toggle').click();
  await desk.force(desk.page.locator('.orch-att .att-row').filter({ hasText: 'Total TOP' }), 'TOP');
  await desk.yes.click();
  await delivered('TOP');
  assert.equal(desk.sent.length, 1);

  const phone = await open({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true });
  await phone.page.locator('button', { hasText: /^工单/ }).first().click();
  await phone.force(await inPanel(phone, 'PHONE'), 'PHONE');
  await phone.shot('force-phone');
  assert.deepEqual((await small(phone.page, { within: '.td-ask' })).wrong, []);
  await phone.yes.click();
  await delivered('PHONE');
  assert.equal(phone.sent.length, 1);
});

// Settling delivers it whatever its checks say, so it asks in the same place,
// from the row's menu, the list at the top and the details' own menu.
test('no list or menu settles a ticket: its details ask first', async t => {
  const { open, read, delivered, inPanel } = await failedChecks(t, ['ROW', 'TOP', 'PAGE', 'R2', 'R3']);
  const desk = await open({ viewport: { width: 1600, height: 1000 } });
  const { page, details, asked, sent } = desk;
  const row = await inPanel(desk, 'ROW');
  await row.waitFor();
  const gone = () => asked.waitFor({ state: 'detached' });
  const inDetails = () => details.evaluate(dialog => dialog.contains(document.activeElement));
  const close = async () => { await page.keyboard.press('Escape'); await details.waitFor({ state: 'detached' }); };
  const post = '**/api/orchestrator/tickets/*/settle';

  // The row's menu. Back sends nothing; closed, the page does not ask again by itself.
  await desk.force(row, 'ROW', SETTLE);
  assert.match(await asked.innerText(), /还没满足/);
  assert.doesNotMatch(await asked.innerText(), /复审/);
  await desk.shot('settle-desktop');
  await desk.no.click();
  await gone();
  assert.ok(await inDetails(), 'the focus stays in the details');
  // One question at a time, whichever was asked last.
  await desk.own(SETTLE);
  await desk.settle.waitFor();
  await desk.own('仍然验收');
  await desk.yes.waitFor();
  assert.equal(await desk.settle.count(), 0);
  await desk.own(SETTLE);
  await desk.settle.waitFor();
  assert.equal(await asked.count(), 1);
  assert.equal(await desk.yes.count(), 0);
  await close();
  await row.locator('.tr').click();
  await details.waitFor();
  assert.equal(await asked.count(), 0, 'opened by itself, the page asks nothing');
  await close();
  await (await inPanel(desk, 'PAGE')).locator('.tr').click();
  await details.waitFor();
  assert.equal(await asked.count(), 0, 'nor does the page of another ticket');
  await close();
  assert.deepEqual(sent, []);

  // Refused: the details say why, and it can be pressed again. On its way: once only.
  await desk.force(row, 'ROW', SETTLE);
  await page.route(post, route => route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":"disk is full"}' }));
  await desk.settle.click();
  await details.getByText('「结算为已完成」没有完成：disk is full').waitFor();
  assert.equal(await page.getByText('disk is full').count(), 1, 'said once');
  assert.equal(await desk.settle.isEnabled(), true);
  assert.equal(await focusLost(page), false);
  assert.ok(await inDetails(), 'the focus stays in the details once it is refused');
  await page.unroute(post);
  let release;
  const held = new Promise(done => { release = done; });
  await page.route(post, async route => { await held; await route.continue(); });
  sent.length = 0;
  await desk.settle.evaluate(button => { button.click(); button.click(); });
  const busy = asked.locator('button[aria-busy=true]');
  await busy.waitFor();
  assert.equal((await busy.textContent()).trim(), '正在结算…');
  assert.equal(await busy.isDisabled(), true);
  await busy.evaluate(button => button.click());
  release();
  await delivered('ROW');
  await gone();
  assert.deepEqual(sent, [{ what: 'settle' }]);
  assert.equal(await focusLost(page), false);
  assert.ok(await inDetails(), 'the focus stays in the details once it is settled');
  await desk.shot('settle-desktop-done');
  await page.unroute(post);
  await close();

  // The details' own menu.
  sent.length = 0;
  await (await inPanel(desk, 'PAGE')).locator('.tr').click();
  await details.waitFor();
  await desk.own(SETTLE);
  await asked.waitFor();
  await page.waitForTimeout(300);
  assert.deepEqual(sent, []);
  await desk.settle.click();
  await delivered('PAGE');
  assert.deepEqual(sent, [{ what: 'settle' }]);
  await close();

  // R2 and R3 take a reason, and are not asked twice.
  for (const key of ['R2', 'R3']) {
    sent.length = 0;
    await (await desk.menu(await inPanel(desk, key))).getByText(SETTLE, { exact: true }).click();
    const reason = page.locator('dialog[open], .dialog').filter({ has: page.locator('textarea') }).last();
    await reason.locator('textarea').fill('The file is made later');
    assert.equal(await asked.count(), 0);
    assert.deepEqual(sent, []);
    await reason.getByRole('button', { name: SETTLE }).click();
    await delivered(key);
    assert.deepEqual(sent.map(({ what, reason }) => ({ what, reason })), [{ what: 'settle', reason: 'The file is made later' }]);
    await reason.waitFor({ state: 'detached' });
  }

  // The list above the conversation, with the panel shut.
  sent.length = 0;
  await page.locator('.dh-close').click();
  if (!await page.locator('.orch-att').count()) await page.locator('.att-toggle').click();
  await desk.force(page.locator('.orch-att .att-row').filter({ hasText: 'Total TOP' }), 'TOP', SETTLE);
  await desk.settle.click();
  await delivered('TOP');
  assert.deepEqual(sent, [{ what: 'settle' }]);
});

test('the question before settling says what holds now, goes when it no longer does, and fits a phone', async t => {
  const { open, read, delivered, inPanel } = await failedChecks(t, ['GONE', 'ENDS', 'PHONE']);
  const desk = await open({ viewport: { width: 1600, height: 1000 } });
  const { page, details, asked, sent } = desk;
  const gone = () => asked.waitFor({ state: 'detached' });
  const close = async () => { await page.keyboard.press('Escape'); await details.waitFor({ state: 'detached' }); };

  // What the list says of a ticket, changed on its way to the page.
  const LISTS = /\/api\/orchestrator\/requirements(\?|\/[^/]+$)/;
  let change = {};
  await page.route(LISTS, async route => {
    if (route.request().method() !== 'GET') return route.fallback();
    const response = await route.fetch(), body = await response.json();
    for (const view of body.requirements ?? [body])
      view.tickets = view.tickets?.map(ticket => ({ ...ticket, ...change[ticket.key] }));
    await route.fulfill({ response, json: body });
  });
  const shows = async next => { change = next; await page.reload(); await (await inPanel(desk, 'GONE')).waitFor(); };
  const { acceptance: [check] } = await read('GONE');
  const met = { ...check, met: true, status: 'passed' }, review = { label: 'Cross-review', kind: 'review', met: false, status: 'running' };
  sent.length = 0;
  // Everything met: asked all the same, and nothing is said to be unmet.
  await shows({ GONE: { acceptance: [met] } });
  await (await inPanel(desk, 'GONE')).locator('.tr').click();
  await details.waitFor();
  await desk.own(SETTLE);
  await asked.waitFor();
  assert.match(await asked.innerText(), /条件都已满足/);
  assert.doesNotMatch(await asked.innerText(), /没满足|复审|total\.txt/);
  // None at all: there is still a place to ask in.
  await shows({ GONE: { acceptance: [], activity: 'working' } });
  await (await desk.menu(await inPanel(desk, 'GONE'))).getByText(SETTLE, { exact: true }).click();
  await asked.waitFor();
  assert.doesNotMatch(await asked.innerText(), /满足/);
  // A review going on ends with it; many conditions are counted.
  const many = [1, 2, 3, 4].map(n => ({ ...check, label: `Check ${n}` }));
  await shows({ GONE: { acceptance: [review, ...many] } });
  await (await desk.menu(await inPanel(desk, 'GONE'))).getByText(SETTLE, { exact: true }).click();
  await asked.waitFor();
  assert.match(await asked.innerText(), /Check 1、Check 2、Check 3\s+还有 2 个 · 仍在进行的复审会一起结束/);
  // It went back to its worker meanwhile: the question goes, and does not come back with it.
  const reread = async (next, stage) => {
    change = { GONE: next };
    await page.waitForResponse(response => LISTS.test(response.url()), { timeout: 30_000 });
    await details.locator('.td-st', { hasText: stage }).waitFor({ timeout: 30_000 });
  };
  await reread({ stage: 'running', settle: null }, /^(?!.*验收)/);
  await gone();
  await reread({}, '等你验收');
  await page.waitForTimeout(300);
  assert.equal(await asked.count(), 0, 'it does not ask again by itself');
  assert.deepEqual(sent, []);
  await close();

  // Delivered with a review still open: "End review" is still one press.
  await shows({ ENDS: { stage: 'delivered', settle: { action: 'end_review', confirm: false } } });
  const ended = page.waitForRequest('**/api/orchestrator/tickets/end-review');
  await page.route('**/api/orchestrator/tickets/end-review', route => route.fulfill({ json: { ended: [], skipped: [] } }));
  await (await inPanel(desk, 'ENDS')).locator('[data-action="end_review"]').click();
  await ended;
  assert.equal(await details.count(), 0);
  // Its reads are not answered from here any more: the gateway is about to stop.
  await page.unrouteAll({ behavior: 'ignoreErrors' });

  for (const width of [320, 390]) {
    const phone = await open({ viewport: { width, height: 844 }, isMobile: true, hasTouch: true });
    // The longest question there is: names that do not fit, and a review.
    await phone.page.route(LISTS, async route => {
      const response = await route.fetch(), body = await response.json();
      for (const view of body.requirements ?? [body])
        for (const ticket of view.tickets ?? [])
          if (ticket.key === 'PHONE' && ticket.stage === 'review') ticket.acceptance.push(review, ...many.map(item => ({ ...item, label: `${item.label} ${'with a long name '.repeat(4)}` })));
      await route.fulfill({ response, json: body });
    });
    await phone.page.locator('button', { hasText: /^工单/ }).first().click();
    await phone.force(await inPanel(phone, 'PHONE'), 'PHONE', SETTLE);
    await phone.shot(`settle-${width}`);
    assert.deepEqual((await small(phone.page, { within: '.td-ask' })).wrong, []);
    const { height } = await phone.asked.boundingBox();
    assert.ok(height <= 200, `${width}: the question is ${height}px high`);
    if (width === 390) {
      await phone.settle.click();
      await delivered('PHONE');
      assert.deepEqual(phone.sent, [{ what: 'settle' }]);
    } else await phone.no.click();
    await phone.page.unrouteAll({ behavior: 'ignoreErrors' });
  }
});
