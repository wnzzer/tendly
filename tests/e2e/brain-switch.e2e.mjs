import assert from 'node:assert/strict';
import { test } from 'node:test';
import { openBrowser, row, sendMessage, setLayout, startGateway, until } from './harness.mjs';

// Switching a super agent's client goes through the ordinary endpoint menu:
// in place, between turns, never interrupting, on the same session.
test('a super agent switches client from the ordinary endpoint menu, only when idle', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  t.diagnostic(`Isolated gateway ${gateway.base}`);
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api } = browser;
  const env = { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } };
  const claude = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: env });
  const codex = await api('/endpoint-profiles', { name: 'Codex fixture', provider: 'codex', environment: env });
  const workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const ordinary = await api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: 'ordinary', interaction_mode: 'structured', endpoint_profile_id: claude.id });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const sessionCount = async () => (await api('/orchestrator/brains')).brains?.length ?? 0;
  const requirementsBefore = JSON.stringify((await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? []);
  await setLayout(api, row(
    { type: 'pane', id: 'chat', kind: 'agent_chat', title: 'ordinary', metadata: { workspace_id: ordinary.workspace_id, session_id: ordinary.id } },
    { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } },
  ));
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const ordinaryPane = page.locator('[data-pane-id="chat"]');
  const brainPane = page.locator('.orch-chat');
  await brainPane.locator('textarea[data-pane-input]').waitFor();

  // The ordinary session still hands over to a NEW session.
  await ordinaryPane.locator('.chat-endpoint > summary').click();
  await ordinaryPane.locator('.chat-handoff-choice').filter({ hasText: 'Codex' }).first().waitFor();
  assert.match(await ordinaryPane.locator('.chat-menu-section').innerText(), /新开一个会话/);
  await page.keyboard.press('Escape');

  // A turn is running when the person opens the menu.
  await sendMessage(page, 'orchestrator', 'hold');
  await brainPane.locator('button.chat-stop').waitFor();

  // The super agent offers the same menu, with the in-place wording.
  const menu = brainPane.locator('.chat-endpoint');
  await menu.locator('summary').click();
  assert.match(await menu.locator('.chat-menu-section').innerText(), /保留当前会话、工单/);
  const choices = menu.locator('.chat-handoff-choice');
  assert.equal(await choices.count(), 1, 'only the other coordinating client, on its usable endpoint');
  await choices.filter({ hasText: 'Codex' }).click();
  const confirm = brainPane.locator('.chat-handoff-confirm');
  assert.match(await confirm.innerText(), /切到 Codex/);

  // Busy: the confirmation is refused and nothing is interrupted.
  assert.equal(await confirm.locator('button').first().isDisabled(), true);
  assert.match(await confirm.innerText(), /不会替你中断/);
  await assert.rejects(
    api(`/orchestrator/brains/${brain.id}/client`, { provider: 'codex', endpoint_profile_id: codex.id, confirmed: true }, 'PUT'),
    /409/,
  );
  assert.equal((await api(`/sessions/${brain.id}`)).provider, 'claude_code');

  // Stopped by the person, the same confirmation goes through, in place.
  await brainPane.locator('button.chat-stop').click();
  await until(async () => !(await confirm.locator('button').first().isDisabled()), 10000, 'the confirm to enable when idle');
  await confirm.locator('button').first().click();
  await until(async () => (await api(`/sessions/${brain.id}`)).provider === 'codex', 10000, 'the brain to move to Codex');
  const moved = await api(`/sessions/${brain.id}`);
  assert.equal(moved.id, brain.id, 'the same session');
  assert.equal(moved.endpoint_profile_id, codex.id);
  await brainPane.locator('.chat-boundary').filter({ hasText: 'Codex' }).first().waitFor();
  await menu.locator('summary').filter({ hasText: 'Codex fixture' }).waitFor();
  assert.equal(await page.locator('.orch-client-chip').count(), 0);
  await page.locator('.orch-more > button').click();
  await page.getByRole('menuitem', { name: '客户端变更记录…' }).click();
  await page.getByRole('dialog', { name: '客户端变更记录' }).locator('.client-history-line').filter({ hasText: /Claude Code.*Codex/ }).waitFor();
  assert.equal(await page.locator('[data-pane-id="orchestrator"]').count(), 1, 'the pane did not route to a new session');
  const { switches } = await api(`/orchestrator/brains/${brain.id}/client-switches`);
  assert.equal(switches.length, 1);
  assert.equal(switches[0].to_provider, 'codex');
  assert.equal(JSON.stringify((await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? []), requirementsBefore);
  assert.equal(await sessionCount(), 1, 'still one super agent');
  assert.deepEqual(browser.errors.filter(error => !/409|endpoint-profiles\/[^/]+\/models/.test(error)), []);
});
