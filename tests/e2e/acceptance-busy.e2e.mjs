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
import { instrument, small } from './interaction.mjs';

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

// A check failed: "accept anyway" in a list opens the ticket, where what failed
// is to be read, and only the answer to its question there delivers it.
test('no list or menu accepts a ticket whose check failed: its details ask first', async t => {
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
  const KEYS = ['ROW', 'TOP', 'PHONE', 'R2', 'R3'];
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
  for (const risk of ['R2', 'R3'])
    await browser.context.request.put(`${gateway.base}/api/orchestrator/tickets/${(await read(risk)).id}/risk`, { headers: { 'X-Tendly-Client': 'web' }, data: { risk, reason: 'For the test' } });
  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  const open = async options => {
    const context = await browser.browser.newContext({ locale: 'zh-CN', ...options });
    t.after(() => context.close());
    await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
    await context.route(/\/api\/endpoint-profiles\/[^/]+\/(models|ticket-options)/, route => route.fulfill({ json: { models: [] } }));
    const page = await context.newPage(), sent = [];
    await instrument(page);
    page.on('request', request => { if (request.url().endsWith('/accept')) sent.push(request.postDataJSON()); });
    await page.goto(gateway.base);
    const details = page.locator('dialog.ticket-details[open]'), asked = details.locator('.td-ask');
    const shot = async name => {
      if (!SHOTS) return;
      for (const colorScheme of ['light', 'dark']) {
        await page.emulateMedia({ colorScheme });
        await page.waitForTimeout(300);
        await page.screenshot({ path: `${SHOTS}/force-${name}-${colorScheme}.png` });
      }
    };
    return {
      page, sent, details, asked, shot,
      yes: asked.getByRole('button', { name: '仍然验收', exact: true }), no: asked.getByRole('button', { name: '返回' }),
      /** What a row's menu offers. */
      async menu(row) {
        await row.hover();
        await row.locator('.tr-more-btn').click();
        const menu = page.locator('.context-menu');
        await menu.waitFor();
        return menu;
      },
      /** "Accept anyway" in a list: the details open on the question, and nothing has been sent. */
      async force(row, key) {
        await (await this.menu(row)).getByText('仍然验收', { exact: true }).click();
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

  const desk = await open({ viewport: { width: 1600, height: 1000 } });
  const row = await inPanel(desk, 'ROW');
  await row.waitFor();
  // Back leaves everything as it was, and so does closing the page.
  await desk.force(row, 'ROW');
  await desk.shot('desktop');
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
  await phone.shot('phone');
  assert.deepEqual((await small(phone.page, { within: '.td-ask' })).wrong, []);
  await phone.yes.click();
  await delivered('PHONE');
  assert.equal(phone.sent.length, 1);
});
