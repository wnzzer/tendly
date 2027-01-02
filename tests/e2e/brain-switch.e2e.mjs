// Use the real client adapters with the harness's isolated Codex and Claude
// protocol fixtures. Both legs stay on the same pane and native history is
// never resumed across a configuration boundary.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

test('switch a super agent to Claude Code and back to Codex in the same chat', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  t.diagnostic(`Isolated gateway ${gateway.base}`);
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api } = browser;
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const profile = provider => api('/endpoint-profiles', {
    name: provider + ' fixture', provider,
    environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } },
  });
  const codex = await profile('codex'), claude = await profile('claude_code');
  // This synthetic Claude has no HTTP catalog. Keep discovery on the fixture.
  await browser.context.route('**/api/endpoint-profiles/' + claude.id + '/models', route => route.fulfill({ json: { models: [] } }));
  const brain = await api('/orchestrator/brains', { provider: 'codex', endpoint_profile_id: codex.id });
  await setLayout(api, {
    type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent',
    metadata: { brain_session_id: brain.id },
  });
  const path = '/sessions/' + brain.id;
  const events = async () => (await api(path + '/conversation')).events;
  const completed = n => until(async () => (await events()).filter(e => e.type === 'turn' && e.status === 'completed').length >= n, 20000, 'completed turns: ' + n);
  const say = (content, revision) => api(path + '/conversation/message', { id: randomUUID(), content, configuration_revision: revision });
  await say('Remember the blue orchard', 0);
  await completed(1);
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const chat = page.locator('.orch-chat');
  const endpoint = chat.locator('.chat-endpoint > summary');
  const pick = async profile => {
    await endpoint.click();
    await chat.locator('.chat-handoff-choice').filter({ hasText: profile.name }).click();
    const confirm = chat.locator('.chat-handoff-confirm');
    await confirm.getByText('新建超级 Agent 并交接…', { exact: true }).waitFor();
    await confirm.getByText('在当前聊天切换', { exact: true }).click();
    await endpoint.filter({ hasText: profile.name }).waitFor();
  };
  const speed = path + '/conversation/speed';
  await api(speed, { fast: true, configuration_revision: 0 }, 'PUT');
  await pick(claude);
  const fast = chat.locator('.chat-effort').getByRole('switch', { name: 'Fast 模式', includeHidden: true });
  await fast.waitFor({ state: 'detached' });
  assert.equal((await api(speed)).supported, false);
  await completed(2);
  await say('Continue on Claude', 1);
  await completed(3);
  await pick(codex);
  await completed(4);
  await fast.waitFor({ state: 'attached' });
  assert.equal((await api(speed)).fast, false);
  await say('Back on Codex', 2);
  await completed(5);
  await page.reload();
  await chat.getByText('Back on Codex', { exact: true }).first().waitFor();
  const listed = (await api('/orchestrator/brains')).brains;
  assert.equal(listed.length, 1);
  const session = listed[0].session;
  assert.equal(session.id, brain.id);
  assert.equal(session.workspace_id, brain.workspace_id);
  assert.equal(session.title, 'Super agent');
  assert.equal(session.provider, 'codex');
  assert.equal(session.configuration_revision, 2);
  const history = await events();
  assert.equal(history.filter(e => e.type === 'configuration').length, 2);
  for (const provider of ['codex', 'claude_code'])
    assert.ok(history.some(e => e.role === 'assistant' && e.provider === provider));
  const log = (await readFile(join(gateway.home, 'clients.log'), 'utf8')).trim().split('\n').map(JSON.parse);
  assert.equal(log.filter(frame => frame.method === 'thread/resume').length, 0);
  const turns = log.filter(frame => frame.method === 'turn/start');
  assert.equal(turns.length, 3);
  assert.ok(turns.every(turn => turn.params.serviceTierForTurn === 'default'));
  assert.match(turns[1].params.input[0].text, /Remember the blue orchard/);
  assert.match(turns[1].params.input[0].text, /Continue on Claude/);
  assert.equal(turns[2].params.input[0].text, 'Back on Codex');
  // A live turn can queue a switch and cancel it from the phone card.
  await page.setViewportSize({ width: 390, height: 844 });
  await say('hold', 2);
  await chat.locator('.chat-stop').first().waitFor();
  await chat.locator('.chat-model > summary').click();
  await chat.locator('.chat-card-handoff > summary').click();
  await chat.locator('.chat-card-handoff button').filter({ hasText: claude.name }).click();
  await chat.getByText('本轮结束后切换', { exact: true }).click();
  await chat.getByText('取消切换', { exact: true }).click();
  const status = () => api('/orchestrator/brains/' + brain.id + '/handoff');
  await until(async () => !(await status()).switch_pending);
  await api(path + '/conversation/interrupt', {});
  await until(async () => (await events()).some(e => e.type === 'turn' && e.status === 'interrupted'));
  assert.equal((await api(path)).configuration_revision, 2);

  // A Codex question is a pending approval even though it is not a tool grant.
  await say('ask', 2);
  await until(async () => (await events()).some(e => e.type === 'approval' && e.questions?.length));
  await assert.rejects(api('/orchestrator/brains/' + brain.id + '/switch', {
    provider: 'claude_code', endpoint_profile_id: claude.id, configuration_revision: 2, confirmed: true,
  }), /409/);
  assert.equal((await status()).switch_pending, null);
  assert.deepEqual(browser.errors, []);
});
