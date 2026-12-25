// Whom a draft in the super agent's box is for stays with its words: through
// a change of width (the box is mounted again), another tab, a reload and
// being put back. When it cannot be written to any more, the box says so and
// sends nothing, rather than sending it to the super agent.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { after, afterEach, before, test } from 'node:test';
import { createSession, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const DESKTOP = { width: 1200, height: 820 }, PHONE = { width: 390, height: 844 };
let gateway, browser, profile, other, brain;
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway, DESKTOP);
  const workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  profile = await browser.api('/endpoint-profiles', { name: 'brain', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  // No network: the page is told there are no models to list.
  await browser.context.route('**/api/endpoint-profiles/*/models', route => route.fulfill({ json: { models: [] } }));
  other = await createSession(browser.api, workspace.id, { provider: 'claude_code', title: 'other', interaction_mode: 'structured' });
  brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
  const ticket = (key, title) => ({ key, title, task: 'Do it', provider: 'claude_code', endpoint_id: profile.id, deliverable: 'conclusion', workspace: 'E2E' });
  const plan = { action: 'plan', title: 'Recipients', tickets: [ticket('ONE', 'First ticket'), ticket('TWO', 'Second ticket'), ticket('END', 'Soon closed')] };
  await browser.api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), target_ref: { kind: 'session', id: brain.id }, content: `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: plan })}` });
  await until(async () => (await browser.api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.length === 1, 20000, 'the plan');
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
});
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const ticketOf = async key => {
  const { requirements } = await browser.api(`/orchestrator/requirements?brain_session_id=${brain.id}`);
  return (await browser.api(`/orchestrator/requirements/${requirements[0].requirement.id}`)).tickets.find(ticket => ticket.key === key);
};
async function open({ before = () => {} } = {}) {
  await setLayout(browser.api, { type: 'stack', kind: 'stack', id: 'tabs', activePaneId: 'brain', panes: [
    { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } },
    paneFor('other', other),
  ] });
  const page = await browser.newPage(), sends = [];
  let answer = route => route.fulfill({ json: { accepted: true, delivery: 'queued' } });
  // What the page sends, and to whom; answered here, so no ticket's worker is started.
  await page.route(/\/conversation\/(message|steer)$/, route => {
    const { content, target_ref: to } = route.request().postDataJSON();
    sends.push({ content, to: to ? `${to.kind}:${to.id}` : '' });
    return answer(route);
  });
  await before(page);
  await page.goto(gateway.base);
  const pane = page.locator('.orch-chat'), input = pane.locator('[data-pane-input]');
  await pane.locator('.chat-message.assistant').first().waitFor();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  const view = {
    page, pane, input, sends,
    answers: next => { answer = next; },
    chip: pane.locator('.brain-target .chip-menu-label'),
    strip: pane.locator('.chat-target-strip'),
    async pick(name) {
      await pane.locator('.brain-target summary').click();
      await pane.locator('.brain-target nav button').filter({ hasText: name }).first().click();
    },
    async write(text) { await input.click(); await page.keyboard.type(text); },
    /** The words are in the box, for `name`. */
    async holds(text, name, when) {
      await input.waitFor();
      await until(async () => (await input.innerText()).includes(text), 5000, `the words (${when})`);
      // Long enough for the conversation to be read and to settle.
      await page.waitForTimeout(700);
      assert.match(await view.chip.innerText(), name, when);
      assert.ok((await input.innerText()).includes(text), when);
    },
    async shot(name) {
      if (!SHOTS) return;
      for (const scheme of ['light', 'dark']) {
        await page.emulateMedia({ colorScheme: scheme });
        await page.screenshot({ path: `${SHOTS}/recipient-${name}-${page.viewportSize().width}-${scheme}.png` });
      }
    },
  };
  return view;
}

test('a ticket chosen for a draft stays chosen across widths, tabs and a reload', async () => {
  const { page, pane, input, sends, pick, write, holds, shot } = await open();
  await pick('First ticket');
  await write('only for the first ticket');
  await holds('only for the first ticket', /First ticket/, 'written');
  await page.setViewportSize(PHONE);
  await holds('only for the first ticket', /First ticket/, 'on a phone');
  await shot('kept');
  await page.setViewportSize(DESKTOP);
  await holds('only for the first ticket', /First ticket/, 'back on a desktop');
  await shot('kept');
  await page.locator('[data-pane-tab-id="other"]').click();
  await page.locator('[data-pane-id="other"] textarea[data-pane-input]').waitFor();
  await page.locator('[data-pane-tab-id="brain"]').click();
  await holds('only for the first ticket', /First ticket/, 'after another tab');
  await page.reload();
  await holds('only for the first ticket', /First ticket/, 'after a reload');
  await input.click();
  await page.keyboard.press('Enter');
  await until(() => sends.length === 1, 5000, 'the message to go');
  assert.deepEqual(sends, [{ content: 'only for the first ticket', to: `ticket:${(await ticketOf('ONE')).id}` }]);
  await pane.locator('.chat-target-strip').getByRole('button', { name: '改发给超级 Agent' }).click();
  assert.deepEqual(browser.errors, []);
});

test('put back in the box, a message is for whom it was, or says that it is not', async () => {
  const { page, pane, input, sends, strip, answers, pick, write, holds, shot } = await open();
  answers(route => route.abort('connectionfailed'));
  await pick('First ticket');
  await write('lost on the way');
  await page.keyboard.press('Enter');
  const back = pane.locator('.chat-message.user').filter({ hasText: 'lost on the way' }).getByRole('button', { name: '放回输入框' });
  await back.waitFor();
  // The next message is for someone else, until the box is empty again.
  await pick('Second ticket');
  await back.click();
  await holds('lost on the way', /First ticket/, 'put back alone');

  await page.keyboard.press('Enter');
  await back.waitFor();
  await pick('Second ticket');
  await write('for the second');
  await back.click();
  await holds('lost on the way', /Second ticket/, 'put back below other words');
  const said = strip.filter({ hasText: '其中一部分' });
  assert.match(await said.innerText(), /First ticket.*Second ticket/s);
  await shot('joined');
  await page.reload();
  await holds('lost on the way', /Second ticket/, 'after a reload');
  await said.getByRole('button').first().click();
  await holds('for the second', /First ticket/, 'sent on to the first');
  await said.waitFor({ state: 'detached' });

  // Refused outright, its words come back by themselves, and so does the ticket.
  await input.click();
  await page.keyboard.press('ControlOrMeta+a');
  await page.keyboard.press('Backspace');
  answers(async route => { await new Promise(done => setTimeout(done, 1500)); await route.fulfill({ status: 400, json: { error: 'Refused by the test' } }); });
  await write('turned down');
  await page.keyboard.press('Enter');
  await until(async () => !(await input.innerText()).includes('turned down'), 3000, 'the message to leave the box');
  await pick('超级 Agent');
  await holds('turned down', /First ticket/, 'refused');
  assert.ok(sends.every(({ to }) => to.startsWith('ticket:')), JSON.stringify(sends));
});

test('a ticket closed meanwhile is named, and nothing goes to the super agent by itself', async () => {
  const { page, pane, input, sends, strip, pick, write, holds, shot } = await open();
  await pick('Soon closed');
  await write('too late for this one');
  const { id } = await ticketOf('END');
  await browser.api(`/orchestrator/tickets/${id}/cancel`, {});
  const gone = strip.filter({ hasText: '已关闭，不能再收消息' });
  await gone.waitFor({ timeout: 15000 });
  assert.match(await gone.innerText(), /Soon closed/);
  for (const viewport of [PHONE, DESKTOP]) {
    await page.setViewportSize(viewport);
    await holds('too late for this one', /Soon closed/, `closed, ${viewport.width} wide`);
    await gone.waitFor();
    await shot('closed');
  }
  await page.reload();
  await holds('too late for this one', /Soon closed/, 'closed, after a reload');
  await gone.waitFor();
  await input.click();
  await page.keyboard.press('Enter');
  await page.waitForTimeout(500);
  assert.deepEqual(sends, []);
  assert.ok(await pane.locator('button.chat-send').isDisabled());
  // Only by hand does it go to someone else.
  await gone.getByRole('button', { name: '改发给超级 Agent' }).click();
  await gone.waitFor({ state: 'detached' });
  await holds('too late for this one', /超级 Agent/, 'sent on by hand');
  await input.click();
  await page.keyboard.press('Enter');
  await until(() => sends.length === 1, 5000, 'the message to go');
  assert.deepEqual(sends, [{ content: 'too late for this one', to: '' }]);
});

test('a draft kept by an earlier version is still read', async () => {
  const key = `tendly.chat.draft.${brain.id}`;
  const { holds } = await open({
    before: page => page.addInitScript(([name, value]) => sessionStorage.setItem(name, value), [key, JSON.stringify({ version: 1, value: { text: 'from before' } })]),
  });
  await holds('from before', /超级 Agent/, 'the old draft');
});
