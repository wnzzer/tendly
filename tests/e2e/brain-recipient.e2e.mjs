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

// A message is taken back, or sent to the super agent instead, while the next
// one is being written: that one stays as it is.
const REDIRECT = '改发给超级 Agent', WITHDRAW = '撤回';
/** What is written in the box, without the hint an empty one shows. */
const boxText = input => input.evaluate(box => { const copy = box.cloneNode(true); copy.querySelectorAll('.cm-placeholder').forEach(hint => hint.remove()); return copy.innerText.trim(); });
const attach = async (view, name) => {
  const choose = view.page.waitForEvent('filechooser');
  await view.pane.locator('.chat-attach').click();
  await (await choose).setFiles({ name, mimeType: 'text/plain', buffer: Buffer.from(name) });
  await view.pane.locator('.chat-attachments li').filter({ hasText: name.split('.')[0] }).waitFor();
};
/** A message left with a ticket that has no worker yet; the answers after it are the server's own again, when `real`. */
async function parked(text, { file } = {}) {
  const view = await open(), { page, pane, input, sends, answers, pick, write } = view;
  answers(route => route.continue());
  await pick('First ticket');
  if (file) await attach(view, file);
  await write(text);
  await page.keyboard.press('Enter');
  const row = pane.locator('.chat-message.user').filter({ hasText: text });
  await row.getByRole('button', { name: REDIRECT }).waitFor();
  await until(async () => await boxText(input) === '', 3000, 'the box to be empty');
  sends.length = 0;
  // The answer to a withdrawal is held until `gate` opens.
  const gate = Promise.withResolvers();
  let asked = 0;
  const holding = () => page.route(/\/withdraw$/, async route => { asked++; const response = await route.fetch(); await gate.promise; await route.fulfill({ response }); });
  return { ...view, row, gate, holding, asked: () => asked, files: pane.locator('.chat-attachments li') };
}
const inConversation = async text => (await browser.api(`/sessions/${brain.id}/conversation`)).events.filter(event => event.type === 'message' && event.role === 'user' && event.text.includes(text));

test('sent to the super agent instead, a message takes nothing of the next one with it', async () => {
  const view = await parked('meant for the super agent', { file: 'its-own.txt' });
  const { pane, sends, row, pick, holds, write, files, shot } = view;
  await pick('Second ticket');
  await attach(view, 'next-one.txt');
  await row.getByRole('button', { name: REDIRECT }).click();
  await until(() => sends.length === 1, 5000, 'the message to go');
  await until(async () => (await inConversation('meant for the super agent')).length === 1, 10000, 'the super agent to have it');
  assert.equal(sends[0].to, '');
  assert.match(sends[0].content, /^Attached file in this working directory:\n- \S*its-own\S*\n\nmeant for the super agent$/);
  assert.equal(await files.count(), 1, 'the next message keeps its file');
  assert.match(await files.innerText(), /next-one/);
  await write('and its words');
  await holds('and its words', /Second ticket/, 'the next message, after the redirect');
  await shot('redirected');
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  assert.equal(sends.length, 1);
  // Gone, the choice made for it ends as any other once the super agent speaks.
  view.answers(route => route.fulfill({ json: { accepted: true, delivery: 'queued' } }));
  await view.input.click();
  await view.page.keyboard.press('Enter');
  await until(() => sends.length === 2, 5000, 'the next message to go');
  assert.equal(sends[1].to, `ticket:${(await ticketOf('TWO')).id}`);
  assert.match(sends[1].content, /next-one[^]*and its words$/);
  await browser.api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), target_ref: { kind: 'session', id: brain.id }, content: 'Say something' });
  await until(async () => /超级 Agent/.test(await view.chip.innerText()), 10000, 'the choice to lapse');
});

test('what is typed while a message is being taken back stays in the box', async () => {
  const { page, input, sends, row, gate, holding, asked, holds, pick, write } = await parked('slow to come back');
  await holding();
  await pick('Second ticket');
  await write('already here, ');
  await row.getByRole('button', { name: REDIRECT }).click();
  await until(() => asked() === 1, 5000, 'the withdrawal');
  await input.click();
  await page.keyboard.press('End');
  await page.keyboard.type('and typed meanwhile');
  // Not while the other one is on its way.
  await page.keyboard.press('Enter');
  assert.deepEqual(sends, []);
  gate.resolve();
  await until(() => sends.length === 1, 5000, 'the message to go');
  assert.deepEqual(sends, [{ content: 'slow to come back', to: '' }]);
  await holds('already here, and typed meanwhile', /Second ticket/, 'after the answer');
  await until(async () => (await inConversation('slow to come back')).length === 1, 10000, 'the super agent to have it');
  assert.equal(sends.length, 1);
});

test('taken back, a message is put in the box only when nothing is there', async () => {
  const first = await parked('back with its file', { file: 'its-own.txt' });
  await first.row.getByRole('button', { name: WITHDRAW }).click();
  await first.holds('back with its file', /First ticket/, 'taken back');
  assert.doesNotMatch(await first.input.innerText(), /Attached file/);
  assert.match(await first.files.innerText(), /its-own/);
  await browser.reset();

  const second = await parked('stays where it is');
  await second.holding();
  await second.pick('Second ticket');
  await second.row.getByRole('button', { name: WITHDRAW }).click();
  await until(() => second.asked() === 1, 5000, 'the withdrawal');
  await attach(second, 'next-one.txt');
  second.gate.resolve();
  await second.row.getByText('已撤回').waitFor();
  await second.page.waitForTimeout(300);
  assert.equal(await boxText(second.input), '', 'nothing joins the next message');
  assert.equal(await second.files.count(), 1);
  assert.match(await second.chip.innerText(), /Second ticket/);
});

test('a redirect that does not go through leaves the box alone and can be tried again', async () => {
  const { page, input, sends, row, answers, holds, pick, write } = await parked('refused on the way');
  await pick('Second ticket');
  await write('the next one');
  // The worker had it by then: nothing is sent on.
  await page.route(/\/withdraw$/, route => route.fulfill({ json: { withdrawn: false, delivery: 'uncertain' } }), { times: 1 });
  await row.getByRole('button', { name: REDIRECT }).click();
  await page.getByText('worker 已经收到').first().waitFor();
  assert.deepEqual(sends, []);
  await holds('the next one', /Second ticket/, 'not taken back');
  await browser.reset();

  const again = await parked('refused once');
  await again.pick('Second ticket');
  await again.write('the next one');
  again.answers(route => route.fulfill({ status: 400, json: { error: 'Refused by the test' } }));
  await again.row.getByRole('button', { name: REDIRECT }).click();
  await until(() => again.sends.length === 1, 5000, 'the refused try');
  await again.page.getByText('Refused by the test').first().waitFor();
  await again.holds('the next one', /Second ticket/, 'refused');
  assert.doesNotMatch(await again.input.innerText(), /refused once/);
  assert.equal(again.sends.length, 1, 'not sent again by itself');
  again.answers(route => route.continue());
  await again.row.getByRole('button', { name: REDIRECT }).click();
  await until(async () => (await inConversation('refused once')).length === 1, 10000, 'the super agent to have it');
  await again.holds('the next one', /Second ticket/, 'sent on');
  assert.deepEqual(again.sends.map(({ to }) => to), ['', '']);
  assert.equal(await again.row.getByRole('button', { name: REDIRECT }).count(), 0, 'nothing left to send on');
});

const toBrain = (content, how = 'message') => browser.api(`/sessions/${brain.id}/conversation/${how}`, { id: randomUUID(), target_ref: { kind: 'session', id: brain.id }, content });
/** `hold` keeps the super agent working until it is told to `join`: then it answers. */
async function redirected() {
  const view = await parked('hold');
  await view.row.getByRole('button', { name: REDIRECT }).click();
  await view.pane.locator('.chat-stop').waitFor();
  return { ...view, async answered() { await toBrain('join', 'steer'); await view.pane.locator('.chat-stop').waitFor({ state: 'detached' }); } };
}

for (const [when, reload] of [['before', false], ['after', false], ['before', true], ['after', true]])
  test(`a recipient chosen ${when} writing, while a redirect is answered, outlives that answer${reload ? ' and a reload' : ''}, and no other`, async () => {
    const view = await redirected(), { page, pane, input, sends, pick, write, holds, answered, answers } = view;
    if (when === 'after') await write('only for the second');
    await pick('Second ticket');
    if (when === 'before') await write('only for the second');
    if (reload) { await page.reload(); await holds('only for the second', /Second ticket/, 'reloaded while it works'); }
    await answered();
    await holds('only for the second', /Second ticket/, 'answered');
    if (reload) { await page.reload(); await holds('only for the second', /Second ticket/, 'reloaded once answered'); }
    assert.equal(await pane.getByText('超级 Agent 刚回复过').count(), 0);
    answers(route => route.fulfill({ json: { accepted: true, delivery: 'queued' } }));
    await input.click();
    await page.keyboard.press('Enter');
    await until(() => sends.length === 2, 5000, 'the message to go');
    assert.deepEqual(sends[1], { content: 'only for the second', to: `ticket:${(await ticketOf('TWO')).id}` });
    assert.equal((await inConversation('only for the second')).length, 0);
    // What the super agent says after that ends the choice, as ever, and says so.
    await write('a second one');
    await toBrain('Say something else');
    await until(async () => /超级 Agent/.test(await view.chip.innerText()), 10000, 'the choice to lapse');
    await pane.getByText('超级 Agent 刚回复过').waitFor();
  });

for (const away of [false, true])
  test(`what the super agent says of an earlier message while a redirect waits its turn ends the choice${away ? ', also when both answers are read back at once' : ''}`, async () => {
    const view = await parked('hold'), { page, pane, input, sends, row, pick, write, holds } = view;
    const path = `/sessions/${brain.id}/conversation`, asked = async () => (await browser.api(path)).events.filter(event => event.type === 'approval');
    const before = (await asked()).length, sentOn = (await inConversation('hold')).length;
    // The turn before waits for an approval, so the redirect waits for that turn.
    await toBrain('write');
    await until(async () => (await asked()).length > before, 10000, 'the approval');
    const answer = page.waitForResponse(response => response.url().endsWith('/conversation/steer'));
    await row.getByRole('button', { name: REDIRECT }).click();
    assert.equal((await (await answer).json()).delivery, 'queued');
    await pick('Second ticket');
    await write('words for the second');
    await holds('words for the second', /Second ticket/, 'nothing said yet');
    // Away meanwhile, the page reads both answers back together.
    if (away) await page.goto('about:blank');
    await browser.api(`${path}/approval`, { request_id: (await asked()).at(-1).id, decision: 'decline' });
    await until(async () => (await inConversation('hold')).length > sentOn, 10000, 'the redirect to have its turn');
    if (away) {
      await toBrain('join', 'steer');
      await until(async () => (await browser.api(path)).events.findLast(event => event.type === 'turn').status === 'completed', 10000, 'the redirect to be answered');
      await page.goto(gateway.base);
    }
    await holds('words for the second', /超级 Agent/, 'the earlier message answered');
    await pane.getByText('超级 Agent 刚回复过').waitFor();
    view.answers(route => route.fulfill({ json: { accepted: true, delivery: 'queued' } }));
    await input.click();
    await page.keyboard.press('Enter');
    await until(() => sends.length === 2, 5000, 'the message to go');
    assert.deepEqual(sends[1], { content: 'words for the second', to: '' });
    if (!away) await toBrain('join', 'steer');
  });

// The latest page of a conversation holds 1000 events. What decides whether the
// choice stands may be further back; however it is read, the outcome is the same.
const history = () => browser.api(`/sessions/${brain.id}/conversation`);
const turnOver = () => until(async () => (await history()).events.findLast(event => event.type === 'turn').status === 'completed', 60000, 'the turn to end');
/** Reads the conversation again the way `how` says, and waits until it is there. */
async function readAgain({ page, input }, how) {
  if (how === 'reloaded') await page.reload();
  if (how === 'back from another tab') {
    await page.locator('[data-pane-tab-id="other"]').click();
    await page.locator('[data-pane-id="other"] textarea[data-pane-input]').waitFor();
    await page.locator('[data-pane-tab-id="brain"]').click();
  }
  await input.waitFor();
}
/** Enter sends the words to `to`, and to no one else. */
async function sentTo({ page, input, sends, answers }, content, to) {
  answers(route => route.fulfill({ json: { accepted: true, delivery: 'queued' } }));
  const before = sends.length;
  await input.click();
  await page.keyboard.press('Enter');
  await until(() => sends.length > before, 5000, 'the message to go');
  assert.deepEqual(sends.slice(before), [{ content, to }]);
}
/** The earlier message is answered, then the redirect, at more than a page's length. `away` runs before either. */
async function answeredAtLength(view, away = () => {}) {
  const { page, row, pick, write, holds } = view, path = `/sessions/${brain.id}/conversation`;
  const asked = async () => (await history()).events.filter(event => event.type === 'approval');
  const before = (await asked()).at(-1)?.seq ?? 0, sentOn = (await inConversation('hold')).at(-1)?.seq ?? 0;
  await toBrain('write');
  await until(async () => (await asked()).at(-1)?.seq > before, 10000, 'the approval');
  const answer = page.waitForResponse(response => response.url().endsWith('/conversation/steer'));
  await row.getByRole('button', { name: REDIRECT }).click();
  assert.equal((await (await answer).json()).delivery, 'queued');
  await pick('Second ticket');
  await write('words for the second');
  await holds('words for the second', /Second ticket/, 'nothing said yet');
  await away();
  await browser.api(`${path}/approval`, { request_id: (await asked()).at(-1).id, decision: 'decline' });
  await until(async () => (await inConversation('hold')).at(-1)?.seq > sentOn, 10000, 'the redirect to have its turn');
  const from = (await inConversation('hold')).at(-1).seq;
  await toBrain('join-updates', 'steer');
  await turnOver();
  assert.ok((await history()).older > from, 'the latest page begins inside the reply');
}

for (const how of ['as it is said', 'reloaded', 'read back at once'])
  test(`an answer from before the latest page ends the choice, ${how}`, async () => {
    const view = await parked('hold'), { page, pane, holds } = view;
    await answeredAtLength(view, how === 'read back at once' ? () => page.goto('about:blank') : undefined);
    if (how === 'read back at once') await page.goto(gateway.base);
    else await readAgain(view, how);
    await holds('words for the second', /超级 Agent/, how);
    await pane.getByText('超级 Agent 刚回复过').waitFor();
    await sentTo(view, 'words for the second', '');
  });

/** The redirect goes into a turn that began before it, and is answered more than a page later. */
async function joinedAtLength() {
  const view = await parked('join-steps'), { pane, row, sends, answers, pick, write, holds } = view;
  await toBrain('hold');
  await pane.locator('.chat-stop').waitFor();
  const gate = Promise.withResolvers();
  answers(async route => { await gate.promise; await route.continue(); });
  await row.getByRole('button', { name: REDIRECT }).click();
  await until(() => sends.length === 1, 5000, 'the redirect');
  await pick('Second ticket');
  await write('words for the second');
  await holds('words for the second', /Second ticket/, 'on its way');
  gate.resolve();
  await turnOver();
  assert.equal((await inConversation('join-steps')).length, 0, 'the latest page begins after the redirect');
  return view;
}

for (const how of ['as it is said', 'reloaded', 'back from another tab'])
  test(`a redirect read into a turn from before the latest page leaves the choice alone, ${how}`, async () => {
    const view = await joinedAtLength(), { pane, holds } = view;
    await readAgain(view, how);
    await holds('words for the second', /Second ticket/, how);
    assert.equal(await pane.getByText('超级 Agent 刚回复过').count(), 0);
    await sentTo(view, 'words for the second', `ticket:${(await ticketOf('TWO')).id}`);
  });

test('while the history that decides it is missing, nothing goes to anyone, and the box says so', async () => {
  const view = await joinedAtLength(), { page, pane, input, sends, strip, holds, shot } = view;
  const older = /\/conversation\?before=/, slow = Promise.withResolvers();
  let reads = 0;
  // Slow at first: Enter waits for the answer. Then it fails: Enter is let go of.
  await page.route(older, async route => { reads++; await slow.promise; await route.abort('connectionfailed'); });
  await page.reload();
  await until(() => reads > 0, 10000, 'the page before to be asked for');
  await strip.getByText('正在确认').waitFor();
  await input.click();
  await page.keyboard.press('Enter');
  await page.waitForTimeout(400);
  assert.equal(sends.length, 1, 'nothing goes while it is not known');
  slow.resolve();
  const doubt = strip.filter({ hasText: '没能读回' });
  await doubt.waitFor();
  assert.match(await doubt.innerText(), /Second ticket/);
  await input.click();
  await page.keyboard.press('Enter');
  await holds('words for the second', /Second ticket/, 'not decided');
  assert.equal(sends.length, 1, 'nothing goes by itself');
  await shot('doubt');
  await page.unroute(older);
  await doubt.getByRole('button', { name: '重试' }).click();
  await doubt.waitFor({ state: 'detached' });
  await page.waitForTimeout(400);
  assert.equal(sends.length, 1, 'what Enter was pressed on before is not sent now');
  await holds('words for the second', /Second ticket/, 'read after all');
  await sentTo(view, 'words for the second', `ticket:${(await ticketOf('TWO')).id}`);
});

test('put back after a redirect that lost its connection, a message has its file and what it names', async () => {
  const view = await open(), { page, pane, input, sends, answers, pick, write, files = pane.locator('.chat-attachments li') } = view;
  answers(route => route.continue());
  await pick('First ticket');
  await attach(view, 'named.txt');
  await write('concerning #TWO');
  await pane.locator('.chat-ref-picker').getByText('Second ticket').first().click();
  await page.keyboard.type(' as agreed');
  await page.keyboard.press('Enter');
  const row = pane.locator('.chat-message.user').filter({ hasText: 'concerning' });
  await row.getByRole('button', { name: REDIRECT }).waitFor();
  answers(route => route.abort('connectionfailed'));
  await row.getByRole('button', { name: REDIRECT }).click();
  const lost = pane.locator('.chat-outgoing.is-unknown');
  await lost.waitFor();
  await page.reload();
  await lost.getByRole('button', { name: '放回输入框' }).click();
  await until(async () => (await boxText(input)).includes('concerning'), 5000, 'the words to be back');
  assert.equal(await input.locator('.chat-inline-reference').count(), 1, 'and what they name');
  assert.match(await files.innerText(), /named/);
  assert.equal(sends.length, 2, 'nothing is sent by itself');
  assert.equal((await inConversation('concerning')).length, 0);
  answers(route => route.continue());
  await input.click();
  await page.keyboard.press('Enter');
  await until(async () => (await inConversation('concerning')).length === 1, 10000, 'the super agent to have it, once');
  assert.equal(sends.length, 3);
  assert.equal(sends[2].to, '');
});
