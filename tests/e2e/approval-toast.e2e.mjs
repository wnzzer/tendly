// The toast of a worker's approval request: "Allow" is on it only while the
// whole command is; a cut one opens the full card instead.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';
import { countToastMoves, toastTrouble } from './toast-trouble.mjs';

test('an approval toast allows only a command it shows whole', async t => {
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
  await say(brain.id, `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: '批准', tickets: [{
    key: 'A', title: '跑命令', task: 'Run it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'conclusion', workspace: 'E2E',
  }] } })}`);
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan');
  const id = requirement.requirement?.id ?? requirement.id;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const ticket = async () => (await api(`/orchestrator/requirements/${id}`)).tickets[0];
  await until(async () => { const now = await ticket(); return now.session_id && now.activity === 'idle'; }, 30000, 'the worker');
  const { id: ticketId, session_id: worker } = await ticket();

  // The page is told of the fixture's request with this command in it.
  let command = 'git status';
  const request = () => ({ session_id: worker, id: `r-${command.length}`, title: 'Approve native command', text: JSON.stringify({ command }), scope: { command }, choices: ['accept', 'decline'] });
  await browser.context.route(/\/api\/orchestrator\/(brains|requirements)/, async route => {
    const response = await route.fetch();
    const body = await response.json().catch(() => undefined);
    if (!body) return route.fulfill({ response });
    const visit = value => {
      if (!value || typeof value !== 'object') return;
      if (value.id === ticketId) value.approvals = [request()];
      Object.values(value).forEach(visit);
    };
    visit(body);
    await route.fulfill({ response, json: body });
  });
  const shot = async (page, name) => { if (process.env.TENDLY_E2E_SHOTS) await page.screenshot({ path: join(process.env.TENDLY_E2E_SHOTS, `${name}.png`) }); };
  const open = async (viewport, path = '') => {
    const page = await browser.newPage();
    if (viewport) await page.setViewportSize(viewport);
    await page.goto(gateway.base + path);
    const toast = page.locator('.ticket-toast');
    await toast.waitFor();
    return { page, toast };
  };

  const short = await open();
  await short.toast.getByRole('button', { name: '允许', exact: true }).waitFor();
  assert.equal(await short.toast.getByRole('button', { name: '查看', exact: true }).count(), 0);
  await shot(short.page, 'toast-whole');
  await short.page.close();

  // On a phone the title is one line: a shorter command is cut there too.
  command = `git push origin feature/${'long-name-'.repeat(6)}`;
  const phone = await open({ width: 390, height: 844 });
  await phone.toast.getByRole('button', { name: '查看', exact: true }).waitFor();
  assert.equal(await phone.toast.getByRole('button', { name: '允许', exact: true }).count(), 0);
  const box = await phone.toast.getByRole('button', { name: '查看', exact: true }).boundingBox();
  assert.ok(box.x + box.width <= 390, 'the button is on the screen');
  await shot(phone.page, 'toast-phone');
  await phone.page.close();

  // Its end is what matters, and the toast does not show it.
  command = `echo ${'safe '.repeat(40)}&& rm -rf build`;
  // Beside it, a toast that stays: it goes along onto the card, off its buttons.
  const cut = await open(undefined, `/session/${randomUUID()}`);
  await cut.page.locator('.toast').waitFor();
  await cut.toast.getByRole('button', { name: '查看', exact: true }).waitFor();
  assert.equal(await cut.toast.getByRole('button', { name: '允许', exact: true }).count(), 0);
  await shot(cut.page, 'toast-cut');
  const moves = await countToastMoves(cut.page);
  await cut.toast.getByRole('button', { name: '查看', exact: true }).click();
  const card = cut.page.locator('dialog .permission-request');
  await card.getByText('rm -rf build').first().waitFor();
  await card.getByRole('button', { name: '允许', exact: true }).waitFor();
  await cut.page.locator('dialog .toast').waitFor();
  let trouble;
  await until(async () => !(trouble = await toastTrouble(cut.page)).length, 4000, 'the toast to be clear').catch(() => {});
  assert.deepEqual(trouble, []);
  const moved = await moves();
  assert.ok(moved < 60, `it came to rest, after ${moved} moves`);
  await shot(cut.page, 'toast-card');
  await cut.page.close();
});
