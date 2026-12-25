// Observe the actual argv and environment of the protocol fixtures as well
// as the reading the person sees. No account or external model is involved.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

test('a brain reloads its endpoint on restart and drops overrides on switch and handoff', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api } = browser;
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const literal = value => ({ kind: 'literal', value });
  const environment = probe => ({
    FIXTURE_WINDOW_PROBE: literal(probe),
    FIXTURE_FOLLOW: { kind: 'main_model_context' },
    ...(probe.startsWith('a') ? { FIXTURE_PRIOR: literal('only-a') } : {}),
  });
  const profile = (provider, model, name) =>
    api('/endpoint-profiles', {
      name,
      provider,
      model,
      environment: environment(name),
    });
  const a = await profile('codex', 'gpt-fixture', 'alpha');
  const b = await profile('codex', 'gpt-fixture', 'beta');
  const c = await profile('claude_code', 'opus', 'charlie');
  const setWindow = (p, tokens) =>
    api(
      '/endpoint-profiles/' + p.id + '/context-windows',
      {
        models: tokens ? { [p.model]: { context_window: tokens, auto_compact: p === c } } : {},
      },
      'PUT',
    );
  await setWindow(a, 80000);
  await setWindow(c, 64000);
  const brain = await api('/orchestrator/brains', { provider: 'codex', endpoint_profile_id: a.id });
  const path = '/sessions/' + brain.id;
  const say = content => api(path + '/conversation/message', { id: randomUUID(), content });
  const context = () => api('/models/context?model=gpt-fixture&session=' + brain.id);
  const completed = async (id, n) =>
    until(
      async () => {
        const { events } = await api('/sessions/' + id + '/conversation');
        return events.filter(e => e.type === 'turn' && e.status === 'completed').length >= n;
      },
      20000,
      'completed turns: ' + n,
    );
  const probe = async () => {
    const log = await readFile(join(gateway.home, 'clients.log'), 'utf8');
    return log
      .trim()
      .split('\n')
      .map(JSON.parse)
      .filter(row => row.event === 'window-probe')
      .at(-1);
  };
  await setLayout(api, {
    type: 'pane',
    id: 'orchestrator',
    kind: 'orchestrator',
    title: 'Super agent',
    metadata: { brain_session_id: brain.id },
  });
  await say('First turn');
  await completed(brain.id, 1);
  assert.deepEqual(await probe(), {
    event: 'window-probe',
    probe: 'alpha',
    prior: true,
    follow: '80000',
    window: 'model_context_window=80000',
  });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const meter = page.locator('.orch-chat .context-ring-scale');
  // The panel is narrow: the ring stands alone, its figures kept for the hover and a wider pane.
  await meter.filter({ hasText: '76k' }).waitFor({ state: 'attached' });
  const title = async () =>
    (await page.locator('.orch-chat .context-ring svg').getAttribute('aria-label')).replace(/,/g, '');
  await until(async () => (await title()).includes('80000'), 10000, 'configured window beside the usable budget');
  await setWindow(a, 96000);
  await api('/endpoint-profiles/' + a.id, { environment: environment('after') }, 'PATCH');
  assert.equal((await context()).configured.tokens, 80000);
  assert.deepEqual((await api(path + '/restart', {})).changes, ['environment', 'context_window']);
  await meter.waitFor({ state: 'detached' });
  await say('Resumed turn');
  await completed(brain.id, 2);
  assert.deepEqual(await probe(), {
    event: 'window-probe',
    probe: 'after',
    prior: true,
    follow: '96000',
    window: 'model_context_window=96000',
  });
  assert.equal((await context()).configured.tokens, 96000);
  await meter.filter({ hasText: '92k' }).waitFor({ state: 'attached' });
  await until(async () => (await title()).includes('96000'), 10000, 'refreshed window for the same model');
  await setWindow(a, undefined);
  await api(path + '/restart', {});
  await say('Cleared');
  await completed(brain.id, 3);
  assert.deepEqual(await probe(), { event: 'window-probe', probe: 'after', prior: true });
  await meter.filter({ hasText: '120k' }).waitFor({ state: 'attached' });
  assert.doesNotMatch(await title(), /96000/);
  await setWindow(a, 80000);
  await api(path + '/restart', {});
  await say('Limited again');
  await completed(brain.id, 4);
  // The panel is narrow: the ring stands alone, its figures kept for the hover and a wider pane.
  await meter.filter({ hasText: '76k' }).waitFor({ state: 'attached' });
  const route = '/orchestrator/brains/' + brain.id;
  await api(route + '/switch', {
    provider: 'codex',
    endpoint_profile_id: b.id,
    configuration_revision: 0,
    confirmed: true,
  });
  await completed(brain.id, 5);
  assert.deepEqual(await probe(), { event: 'window-probe', probe: 'beta', prior: false });
  await meter.filter({ hasText: '120k' }).waitFor({ state: 'attached' });
  assert.doesNotMatch(await title(), /80000/);
  const { session } = await api(route + '/handoff', { provider: 'claude_code', endpoint_profile_id: c.id });
  await completed(session.id, 1);
  assert.deepEqual(await probe(), {
    event: 'window-probe',
    probe: 'charlie',
    prior: false,
    follow: '64000',
    window: '64000',
    compact: '64000',
  });
});
