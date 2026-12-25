// A worker's question answered in one click, or none: quick replies under its
// ticket row, a command to copy, and a read-only check Tendly runs itself that
// answers the question once the work is done. The workers are the Claude
// fixture, which calls Tendly's tools when told `tendly-call {…}`.
//
// TENDLY_E2E_SHOTS=1 also writes docs/assets/ui-refresh/answer-ux-*.png.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS ? resolve(import.meta.dirname, '../../docs/assets/ui-refresh') : '';
const TAG = 'v9.9.9-answer-ux';

test('quick replies, a copied command and an automatic check answer a worker', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api, context } = browser;
  await context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: gateway.base });
  // An answered worker goes on working, as a real one does: one that ended its turn there
  // without a report would be held up as unreported, and that report replaces the question.
  const works = { kind: 'literal', value: '^B$|Tendly detected it automatically' };
  const claude = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' }, FIXTURE_WORKS_ON: works } });
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const say = (session, content, target = { kind: 'session', id: session }) =>
    api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;

  // The brain plans two tickets; the person approves.
  const spec = (key, title) => ({ key, title, task: 'Release step', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'conclusion', workspace: 'E2E' });
  await say(brain.id, call('tendly_ticket', { action: 'plan', title: '发布 0.9.9', tickets: [spec('A', '推送发布 tag'), spec('B', '选择发布渠道')] }));
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan').catch(async error => {
    t.diagnostic(JSON.stringify((await api(`/sessions/${brain.id}/conversation`)).events?.filter(e => e.text).map(e => [e.role, e.text.slice(0, 600)])));
    throw error;
  });
  const id = requirement.requirement?.id ?? requirement.id;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  const tickets = async () => (await api(`/orchestrator/requirements/${id}`)).tickets;
  await until(async () => (await tickets()).every(ticket => ticket.session_id && ticket.activity === 'idle'), 30000, 'both workers to start and finish their first turn');
  const [a, b] = (await tickets()).sort((x, y) => x.key.localeCompare(y.key));

  // Each worker asks: A to push a tag (with the command and a check), B to choose.
  const command = `git push origin refs/tags/${TAG}`;
  await say(a.session_id, call('tendly_report', {
    state: 'waiting', summary: '等你推送 tag', question: `请在普通终端推送 tag ${TAG}，推完我会自动继续`,
    options: ['已推送'], command, check: { run: `git rev-parse --verify refs/tags/${TAG}`, every_seconds: 30, timeout_minutes: 10 },
  }), { kind: 'ticket', id: a.id });
  await say(b.session_id, call('tendly_report', {
    state: 'waiting', summary: '等你选渠道', question: '发布到哪个渠道？A：npm latest；B：npm next', options: ['A', 'B'],
  }), { kind: 'ticket', id: b.id });
  const ask = async ticket => (await tickets()).find(item => item.id === ticket.id)?.last_report?.ask;
  await until(async () => (await ask(a))?.check?.runs >= 1 && (await ask(b)), 20000, 'both questions, and the first run of the check');

  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const rowOf = ticket => page.locator(`[data-ticket="${ticket.id}"]`);
  const askOf = ticket => rowOf(ticket).locator('xpath=following-sibling::div[contains(concat(" ",@class," ")," ask ")][1]');
  await askOf(a).locator('.ask-auto').filter({ hasText: '完成后会自动继续' }).waitFor();
  await askOf(a).locator('code').filter({ hasText: command }).waitFor();
  await askOf(b).getByRole('button', { name: 'B', exact: true }).waitFor();
  if (SHOTS) await page.locator('.orch-drawer, [data-pane-id="orchestrator"]').first().screenshot({ path: join(SHOTS, 'answer-ux-waiting-desktop-light.png') });

  // Copy: the exact command, on the clipboard.
  await askOf(a).getByRole('button', { name: '复制命令' }).click();
  await askOf(a).getByText('已复制').waitFor();
  assert.equal(await page.evaluate(() => navigator.clipboard.readText()), command);

  // One click answers B: its worker gets "B", and the row says the person answered.
  await askOf(b).getByRole('button', { name: 'B', exact: true }).click();
  await until(async () => (await ask(b))?.answer?.by === 'person', 10000, 'B answered by the person');
  assert.equal((await ask(b)).answer.text, 'B');
  await askOf(b).locator('.ask-answered').filter({ hasText: '你已回答' }).waitFor();

  // The person pushes the tag outside; the check sees it and A goes on by itself.
  execFileSync('git', ['tag', TAG], { cwd: gateway.workspace });
  await until(async () => (await ask(a))?.answer?.by === 'auto', 60000, 'the check to answer A');
  assert.equal((await ask(a)).check.status, 'met');
  await askOf(a).locator('.ask-answered').filter({ hasText: '已自动检测到完成' }).waitFor();
  const told = await api(`/sessions/${a.session_id}/conversation`);
  assert.match(JSON.stringify(told), /Tendly detected it automatically/);
  if (SHOTS) await page.locator('.orch-drawer, [data-pane-id="orchestrator"]').first().screenshot({ path: join(SHOTS, 'answer-ux-answered-desktop-light.png') });
  // The fixture endpoint lists no models; the model menu asking is not this test.
  assert.deepEqual(browser.errors.filter(error => !/endpoint-profiles\/[^/]+\/models/.test(error)), []);

  // The other looks, of the answered and the waiting state, when screenshots are asked for.
  if (!SHOTS) return;
  await api(`/sessions/${b.session_id}/conversation/interrupt`, {});
  await say(b.session_id, call('tendly_report', {
    state: 'waiting', summary: '等你确认', question: '变更日志已写好，可以发布吗？', options: ['可以发布', '先别发'],
    command: 'gh release view v0.9.9 --repo example/tendly',
  }), { kind: 'ticket', id: b.id });
  await until(async () => (await ask(b))?.options?.includes('可以发布'), 20000, 'a new question for B');
  for (const scheme of ['light', 'dark']) {
    for (const phone of [false, true]) {
            const look = await browser.browser.newContext({
        viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
        ...(phone ? { isMobile: true, hasTouch: true, deviceScaleFactor: 2 } : {}),
        locale: 'zh-CN', colorScheme: scheme,
      });
      t.after(() => look.close());
      await look.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
      const shot = await look.newPage();
      await shot.goto(gateway.base);
      // The "waiting for you" list opened, as it is while the panel is shut: the same replies, command and status as under the rows.
      if (!phone) await shot.locator('.dh-close').click();
      await shot.locator('.att-toggle').first().click();
      await shot.locator('.att-row').first().waitFor();
      await shot.getByRole('button', { name: '可以发布' }).first().waitFor();
      await shot.waitForTimeout(800);
      const pane = shot.locator('[data-pane-id="orchestrator"]');
      await (phone ? shot : pane).screenshot({ path: join(SHOTS, `answer-ux-${phone ? 'mobile' : 'desktop'}-${scheme}.png`) });
    }
  }
});
