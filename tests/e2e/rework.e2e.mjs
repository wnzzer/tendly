// A ticket that waits for acceptance after a failed check, whose worker has
// stopped: "Have it fixed", then "Restart and deliver" starts one new worker
// in the same worktree and hands it the message once.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

test('have a handed-over ticket fixed after its worker has stopped', async t => {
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

  await say(brain.id, call('tendly_ticket', { action: 'plan', title: '修正合计', tickets: [{
    key: 'A', title: '修正合计', task: 'Correct the total', provider: 'claude_code', endpoint_id: claude.id,
    deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'total.txt exists', kind: 'file', path: 'total.txt' }],
  }] }));
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan');
  const id = requirement.requirement?.id ?? requirement.id;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const ticket = async () => (await api(`/orchestrator/requirements/${id}`)).tickets[0];
  await until(async () => { const now = await ticket(); return now.session_id && now.activity === 'idle'; }, 30000, 'the worker');
  const first = await ticket();
  await say(first.session_id, call('tendly_report', { state: 'ready', summary: '合计已修正' }), { kind: 'ticket', id: first.id });
  await until(async () => { const now = await ticket(); return now.stage === 'review' && now.acceptance[0].status === 'failed' && now.activity === 'idle'; }, 20000, 'the failed check');
  await api(`/sessions/${first.session_id}/stop`, {});
  await until(async () => (await ticket()).activity === 'stopped', 10000, 'the worker to stop');

  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  // This synthetic Claude has no model catalog. Keep the page from asking a real one.
  await browser.context.route(/\/api\/endpoint-profiles\/[^/]+\/(models|ticket-options)/, route => route.fulfill({ json: { models: [] } }));
  const page = await browser.newPage();
  await page.goto(`${gateway.base}/session/${brain.id}?orchestrator=1&requirement=${id}&ticket=${first.id}`);
  // The notice opens the requirement's page; its ticket shows what failed.
  await page.locator('dialog').getByRole('button', { name: '看失败', exact: true }).click();
  await page.getByRole('button', { name: '让它修', exact: true }).click();
  const line = page.locator('form.orch-fix');
  await line.getByRole('textbox').fill('请补上 total.txt');

  // A refusal says why in Chinese, and keeps the message for the next try.
  const restart = `**/api/orchestrator/tickets/${first.id}/restart`;
  await page.route(restart, route => route.fulfill({ status: 409, json: { error: 'The ticket changed while restarting' } }));
  await line.getByRole('button', { name: '重启并送达' }).click();
  await line.getByText('worker 没有重启，消息已保留。重启期间工单有变化，请再试一次。').waitFor();
  assert.equal((await ticket()).stage, 'review');
  await page.unroute(restart);
  if (process.env.TENDLY_E2E_SHOTS) await page.screenshot({ path: join(process.env.TENDLY_E2E_SHOTS, 'rework-refused.png') });

  await line.getByRole('button', { name: '重启并送达' }).dblclick();
  await line.waitFor({ state: 'detached' });
  const after = await ticket();
  assert.equal(after.stage, 'running');
  assert.notEqual(after.session_id, first.session_id);
  assert.deepEqual([after.checkout_path, after.checkout_branch], [first.checkout_path, first.checkout_branch]);
  assert.equal(after.restarts.length, 1);
  const got = async () => (await api(`/sessions/${after.session_id}/conversation`)).events.filter(e => e.role === 'user' && e.text?.includes('请补上 total.txt')).length;
  await until(async () => (await got()) > 0, 20000, 'the message at the new worker');
  await until(async () => (await ticket()).activity === 'idle', 20000, 'its turn to end');
  assert.equal(await got(), 1);
  assert.equal((await ticket()).session_id, after.session_id);
  if (process.env.TENDLY_E2E_SHOTS) await page.screenshot({ path: join(process.env.TENDLY_E2E_SHOTS, 'rework-running.png') });
});
