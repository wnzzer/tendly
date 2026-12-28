// Handed-over work whose automated checks still run and need nobody: it says
// so, is not among what waits for the person, and offers no button that would
// do nothing. One that also needs their word keeps its button until it is given.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;

test('work that only waits for its running checks is not said to wait for the person', async t => {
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
  /** Checks that run until the test lets go of them. */
  const held = (key, label) => ({ label, kind: 'command', run: `while [ ! -e ${key}-go ]; do sleep 0.1; done` });
  const spec = (key, title, acceptance) => ({
    key, title, task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'conclusion', workspace: 'E2E', acceptance,
  });
  await say(brain.id, call('tendly_ticket', { action: 'plan', title: 'Checks', tickets: [
    spec('AUTO', '只剩自动检查', [held('AUTO', '单元测试通过'), held('AUTO', '类型检查通过'), held('AUTO', '报告已写好')]),
    spec('MIX', '还要人确认', [{ label: '看过界面', kind: 'person' }, held('MIX', '单元测试通过')]),
  ] }));
  const first = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0];
  await until(first, 20000, 'the plan');
  const { id } = (await first()).requirement;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const tickets = async () => (await api(`/orchestrator/requirements/${id}`)).tickets;
  const read = async key => (await tickets()).find(ticket => ticket.key === key);
  const told = new Set();
  await until(async () => {
    const now = await tickets();
    for (const ticket of now)
      if (!told.has(ticket.id) && ticket.stage === 'running' && ticket.session_id && ticket.activity === 'idle') {
        told.add(ticket.id);
        await say(ticket.session_id, call('tendly_report', { state: 'ready', summary: `${ticket.key} is done` }), { kind: 'ticket', id: ticket.id });
      }
    return now.every(ticket => ticket.stage === 'review' && ticket.activity === 'idle' && ticket.acceptance.at(-1).status === 'running');
  }, 60000, 'the checks to run');
  const counted = async () => (await api('/orchestrator/brains')).brains[0].waiting;
  assert.equal(await counted(), 1, 'the sidebar counts the one that needs a person');

  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const context = await browser.browser.newContext({ locale: 'zh-CN', viewport: { width: 1600, height: 1000 } });
  t.after(() => context.close());
  await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
  const page = await context.newPage();
  await page.goto(gateway.base);
  const shot = async name => SHOTS && page.screenshot({ path: `${SHOTS}/${name}.png` });
  const details = page.locator('dialog.ticket-details[open]');
  const row = async key => page.locator(`.orch-drawer .tr-line[data-ticket="${(await read(key)).id}"]`);
  const accept = details.getByRole('button', { name: '验收', exact: true });
  const close = async () => { await page.keyboard.press('Escape'); await details.waitFor({ state: 'detached' }); };

  // Only checks are left: its row, its mark and its page all say so.
  const auto = await row('AUTO'), mix = await row('MIX');
  await auto.waitFor();
  assert.match(await auto.innerText(), /正在检查/);
  assert.doesNotMatch(await auto.innerText(), /等你验收|去验收/);
  assert.match(await auto.locator('.ticket-state').getAttribute('title'), /正在检查/);
  assert.match(await mix.innerText(), /等你验收/);
  await auto.locator('.tr').click();
  await details.waitFor();
  assert.equal(await details.locator('.td-st').innerText(), '正在检查');
  await details.getByText('检查通过后自动交付', { exact: true }).waitFor();
  assert.equal(await accept.count(), 0);
  assert.equal(await details.getByText('检查中…', { exact: true }).count(), 3, 'each check says how it stands');
  await shot('auto-only');
  await details.getByRole('button', { name: '更多操作' }).click();
  for (const name of ['仍然验收', '重新检查']) await details.getByRole('menuitem', { name, exact: true }).waitFor();
  await page.keyboard.press('Escape');
  if (await details.count()) await close();

  // Their word is still open: the button is there, and once given it says what is left.
  await mix.locator('.tr').click();
  await details.waitFor();
  assert.match(await details.locator('.td-st').innerText(), /等你验收/);
  await accept.waitFor();
  await shot('person-left');
  await accept.click();
  await details.getByText('已验收 · 检查通过后自动交付', { exact: true }).waitFor();
  assert.equal(await details.locator('.td-st').innerText(), '正在检查');
  assert.equal(await accept.count(), 0);
  await shot('person-accepted');
  assert.equal(await counted(), 0);
  await page.locator('.att-toggle').waitFor({ state: 'detached' });

  // The checks pass, and both are delivered without another press.
  for (const key of ['AUTO', 'MIX']) await writeFile(join(gateway.workspace, `${key}-go`), '');
  await until(async () => (await tickets()).every(ticket => ticket.stage === 'delivered'), 20000, 'both to be delivered');
});
