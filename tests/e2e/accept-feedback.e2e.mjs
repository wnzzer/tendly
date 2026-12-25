// Accepting a ticket says so at once, holds only that ticket, sends one
// request however often it is clicked, never claims "delivered" before the
// server does, and a refusal puts the ticket back with its reason. The answers
// to /accept are held back here, as a slow gateway would.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const ACCEPT = '**/api/orchestrator/tickets/*/accept';

test('accepting a ticket answers at once and holds back only that ticket', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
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
  await say(brain.id, call('tendly_ticket', { action: 'plan', title: 'Three conclusions', tickets: [spec('A'), spec('B'), spec('C')] }));
  let id;
  await until(async () => (id = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]?.requirement.id), 20000, 'the plan');
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const tickets = async () => (await api(`/orchestrator/requirements/${id}`)).tickets.sort((x, y) => x.key.localeCompare(y.key));
  await until(async () => (await tickets()).every(ticket => ticket.session_id && ticket.activity === 'idle'), 40000, 'the workers to finish their first turn');
  for (const ticket of await tickets())
    await say(ticket.session_id, call('tendly_report', { state: 'ready', summary: `${ticket.key} is done` }), { kind: 'ticket', id: ticket.id });
  await until(async () => (await tickets()).every(ticket => ticket.stage === 'review'), 30000, 'all three to wait for acceptance');
  const [a, b, c] = await tickets();

  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await browser.newPage();
  const held = new Map(), sent = [];
  await page.route(ACCEPT, async route => {
    const ticket = route.request().url().split('/').at(-2);
    sent.push(ticket);
    await new Promise(release => held.set(ticket, release));
    await route.continue();
  });
  await page.goto(gateway.base);
  const row = ticket => page.locator(`.tr-line[data-ticket="${ticket.id}"]`);
  const dialog = page.locator('dialog[open]');
  const button = name => dialog.getByRole('button', { name, exact: true });
  const open = async ticket => { await row(ticket).locator('.tr').click(); await dialog.waitFor(); };
  const close = async () => { await page.keyboard.press('Escape'); await dialog.waitFor({ state: 'hidden' }); };

  // Named in the first frames after the click, however many clicks, with one request.
  // Frames, not milliseconds: a busy machine draws them late, the page must not.
  await open(a);
  await button('验收').waitFor();
  const named = await page.evaluate(() => new Promise(done => {
    const target = [...document.querySelectorAll('dialog button')].find(item => item.textContent.trim() === '验收');
    const start = performance.now();
    let frames = 0;
    target.click(); target.click(); target.click();
    const frame = () => (frames++, target.textContent.trim() === '正在验收…' ? done({ frames, ms: performance.now() - start }) : requestAnimationFrame(frame));
    requestAnimationFrame(frame);
  }));
  t.diagnostic(`named after ${named.frames} frame(s), ${Math.round(named.ms)} ms`);
  assert.ok(named.frames <= 2, `the button said so after ${named.frames} frames`);
  await until(() => held.has(a.id), 5000, 'the request');
  await close();
  await row(a).getByText('正在验收…').waitFor();

  // Nothing is claimed while it is on its way, polls included.
  await page.waitForTimeout(3500);
  assert.equal((await tickets())[0].stage, 'review');
  await row(a).getByText('正在验收…').waitFor();
  assert.deepEqual(sent, [a.id]);

  // B is accepted, and shown delivered, while A still waits.
  await open(b);
  await button('验收').click();
  await until(() => held.has(b.id), 5000, 'the second request');
  held.get(b.id)();
  await until(async () => (await tickets())[1].stage === 'delivered', 5000, 'B delivered');
  await button('正在验收…').waitFor({ state: 'hidden' });
  await close();
  await row(b).locator('[data-action="accept"]').waitFor({ state: 'hidden' });
  await row(a).getByText('正在验收…').waitFor();
  held.get(a.id)();
  await row(a).getByText('正在验收…').waitFor({ state: 'hidden' });
  assert.equal((await tickets())[0].stage, 'delivered');
  await row(a).locator('[data-action="accept"]').waitFor({ state: 'hidden' });
  assert.deepEqual(sent, [a.id, b.id]);
  // The fixture endpoint lists no models; the ticket's page asking for them is not this test.
  assert.deepEqual(browser.errors.filter(error => !/endpoint-profiles\/[^/]+\/(models|ticket-options)/.test(error)), []);

  // C is accepted on a report that is not its latest: the server refuses, and the page says why.
  await page.unroute(ACCEPT);
  await page.route(ACCEPT, route => route.continue({ postData: JSON.stringify({ report_id: 1 }) }));
  await open(c);
  await button('验收').click();
  const reason = dialog.locator('.inline-error');
  await reason.waitFor();
  t.diagnostic(`refused: ${(await reason.innerText()).trim()}`);
  await button('验收').waitFor();
  assert.equal((await tickets())[2].stage, 'review');
  // The reason outlasts the panel's poll, and stays on the page once the ticket is closed.
  await page.waitForTimeout(3500);
  await reason.waitFor();
  await close();
  await page.locator('.orch-error').filter({ hasText: 'C' }).waitFor();
  // Tried again it goes through, and the reason goes away.
  await page.unroute(ACCEPT);
  await open(c);
  await button('验收').click();
  await until(async () => (await tickets())[2].stage === 'delivered', 5000, 'C delivered');
  await close();
  await page.locator('.orch-error').waitFor({ state: 'hidden' });
});
