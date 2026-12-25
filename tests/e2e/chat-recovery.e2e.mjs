// What becomes of a message when the answer to it is lost, when it is refused,
// and when the page is reloaded meanwhile. Three things hold throughout: the
// conversation never gets it twice, its words are never lost, and what may
// have arrived is never sent again by the page itself.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, openBrowser, paneFor, sendMessage, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const PHONE = { width: 390, height: 844 };
let gateway, browser, workspace, profile;
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1200, height: 820 });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  profile = await browser.api('/endpoint-profiles', { name: 'brain', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
});
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const SEND = /\/conversation\/(message|steer)$/;
const wait = ms => new Promise(done => setTimeout(done, ms));
const mine = (pane, text) => pane.locator('.chat-message.user').filter({ hasText: text });
const events = async session => (await browser.api(`/sessions/${session.id}/conversation`)).events;
const said = async (session, text) => (await events(session)).filter(event => event.type === 'message' && event.role === 'user' && event.text.includes(text));
/** Answered, and the turn over: what is written before that would be steered into it. */
const answered = async (pane, nth = 0) => {
  await pane.locator('.chat-message.assistant').nth(nth).waitFor();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
};
const refuse = (route, status = 400) => route.fulfill({ status, json: { error: 'Refused by the test' } });
const kept = page => page.evaluate(() => Object.keys(sessionStorage).filter(key => key.startsWith('tendly.chat')).map(key => sessionStorage[key]).join('\n'));
const unknown = (pane, text) => mine(pane, text).locator('.chat-outgoing.is-unknown');
const retry = (pane, text) => unknown(pane, text).getByRole('button', { name: '手动重试同一消息请求' });
const dismiss = (pane, text) => unknown(pane, text).getByRole('button', { name: '不用管它了' });
const aside = (pane, text) => mine(pane, text).locator('.chat-outgoing.is-aside');
const putBack = (pane, text) => mine(pane, text).getByRole('button', { name: '放回输入框' });
const queued = (pane, text) => pane.locator('.chat-queued').filter({ hasText: text });

/** The page as it is, and as a phone shows it. */
async function shot(page, name) {
  if (!SHOTS) return;
  await page.screenshot({ path: join(SHOTS, `${name}.png`) });
  const size = page.viewportSize();
  await page.setViewportSize(PHONE);
  await wait(400);
  await page.screenshot({ path: join(SHOTS, `${name}-390.png`) });
  await page.setViewportSize(size);
  await wait(200);
}

/** Every send the page makes, answered by `answer`; the rest of the conversation is real. */
async function watchSends(page) {
  const sends = { list: [], answer: route => route.continue() };
  sends.of = text => sends.list.filter(sent => sent.content.includes(text));
  await page.route(SEND, async route => {
    const body = route.request().postDataJSON();
    sends.list.push({ id: body.id, content: body.content, to: route.request().url().split('/').pop() });
    await sends.answer(route, body);
  });
  return sends;
}
/** The server has it, and the page never hears so. */
const loseAnswer = async route => { await route.fetch(); await wait(300); await route.abort('connectionreset').catch(() => {}); };
/** It never gets there. */
const loseMessage = route => route.abort('connectionfailed');

async function open(more = {}) {
  const session = await createSession(browser.api, workspace.id, { provider: 'claude_code', title: 'recovery', interaction_mode: 'structured', ...more });
  await setLayout(browser.api, paneFor('chat', session));
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('[data-pane-id="chat"]'), input = pane.locator('textarea[data-pane-input]');
  await input.waitFor();
  return { session, page, pane, input, sends: await watchSends(page) };
}
const hold = async (page, pane) => { await sendMessage(page, 'chat', 'hold'); await pane.locator('.chat-stop').waitFor(); };
const enter = async (input, text, key = 'Enter') => { await input.fill(text); await input.press(key); };
const reload = async (page, pane) => { await page.reload(); await pane.locator('[data-pane-input]').waitFor(); await pane.locator('.chat-message.assistant, .chat-message.user, .chat-welcome').first().waitFor(); await wait(700); };

/** Keeps from the page what the server says of `text`, asked or not, so that it cannot know better; `show()` ends it. With `stall` the stream says nothing more from there on, until it is attached again. */
async function hideEvent(page, input, text, stall = false) {
  let hidden = true;
  await page.routeWebSocket(/\/chat\/ws/, socket => {
    const server = socket.connectToServer();
    let stalled = false;
    server.onMessage(message => {
      const hides = hidden && String(message).includes(`"text":"${text}"`);
      stalled ||= hides && stall;
      if (!hides && !stalled) socket.send(message);
    });
  });
  await page.route(/\/conversation\/message\/[^/]+$/, route => hidden ? route.abort('connectionfailed') : route.fallback());
  await page.reload();
  await input.waitFor();
  return { show: () => { hidden = false; } };
}

test('a steer that arrived while its answer was lost is there once, and nothing sends it again', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = loseAnswer;
  await enter(input, 'join');
  await until(async () => (await said(session, 'join')).length === 1, 5000, 'the server to have it');
  sends.answer = route => route.continue();
  await pane.locator('.chat-working').waitFor({ state: 'detached' });
  await wait(1500);
  assert.equal(sends.of('join').length, 1);
  assert.equal((await said(session, 'join')).length, 1);
  assert.equal(await mine(pane, 'join').count(), 1);
  assert.equal(await pane.locator('.chat-outgoing, .chat-queued').count(), 0);
  assert.equal(await input.inputValue(), '');
});

test('a steer retried by hand after its turn has ended is the same message', async () => {
  const { session, page, pane, sends, input } = await open();
  const { show } = await hideEvent(page, input, 'join');
  await hold(page, pane);
  sends.answer = loseAnswer;
  await enter(input, 'join');
  await unknown(pane, 'join').waitFor();
  assert.match(await unknown(pane, 'join').innerText(), /可能已发出/);
  await shot(page, 'steer-unknown');
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await wait(1200);
  assert.equal(sends.of('join').length, 1, 'the end of the turn does not send it');
  sends.answer = route => route.continue();
  show();
  await retry(pane, 'join').click();
  await unknown(pane, 'join').waitFor({ state: 'detached' });
  await wait(800);
  const tries = sends.of('join');
  assert.equal(tries.length, 2);
  assert.equal(tries[0].id, tries[1].id);
  assert.deepEqual((await said(session, 'join')).map(event => event.id), [tries[0].id]);
  assert.equal(await mine(pane, 'join').count(), 1);
  assert.equal((await events(session)).filter(event => event.type === 'turn' && event.status === 'completed').length, 1, 'and starts no turn');
});

test('a steer that never arrived waits beside itself for the person, through the end of the turn', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = loseMessage;
  await enter(input, 'and this too');
  await unknown(pane, 'and this too').waitFor();
  assert.equal(await pane.locator('.chat-queued').count(), 0, 'it is not in the queue as well');
  sends.answer = route => route.continue();
  await pane.locator('.chat-stop').click();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await wait(1200);
  assert.equal(sends.of('and this too').length, 1);
  await retry(pane, 'and this too').click();
  await until(async () => (await said(session, 'and this too')).length === 1, 8000, 'the retried message');
  await unknown(pane, 'and this too').waitFor({ state: 'detached' });
  const tries = sends.of('and this too');
  assert.deepEqual([tries.length, new Set(tries.map(one => one.id)).size], [2, 1]);
  assert.equal(await mine(pane, 'and this too').count(), 1);
});

test('a queued message that is refused stops at the head, says why, and holds the rest', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = (route, body) => body.content.startsWith('no ') ? refuse(route) : route.continue();
  await enter(input, 'no thanks', 'Alt+Enter');
  await enter(input, 'the next one', 'Alt+Enter');
  await queued(pane, 'the next one').waitFor();
  await enter(input, 'join');
  const held = pane.locator('.chat-queued.is-held');
  await held.waitFor();
  await wait(2500);
  assert.equal(sends.of('no thanks').length, 1, 'sent once, not over and over');
  assert.equal(sends.of('the next one').length, 0, 'nothing goes past it');
  assert.match(await held.innerText(), /没有发出：Refused by the test/);
  assert.equal(await page.getByText('Refused by the test').count(), 1);
  await shot(page, 'queue-refused');

  // Retried by hand, still refused: once more, under the same id, and it stops again.
  await held.getByRole('button', { name: '重试' }).click();
  await until(() => sends.of('no thanks').length === 2, 5000, 'the retry');
  await held.waitFor();
  await wait(1200);
  assert.equal(sends.of('no thanks').length, 2);
  assert.equal(new Set(sends.of('no thanks').map(one => one.id)).size, 1);

  // Accepted at last: the next one follows.
  sends.answer = route => route.continue();
  await held.getByRole('button', { name: '重试' }).click();
  await until(async () => (await said(session, 'the next one')).length === 1, 10000, 'the rest of the queue');
  assert.equal((await said(session, 'no thanks')).length, 1);
  assert.equal(await pane.locator('.chat-queued').count(), 0);
});

test('a refused message at the head of the queue can be edited or removed instead', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = (route, body) => body.content.startsWith('no ') ? refuse(route) : route.continue();
  for (const text of ['no edit', 'no remove', 'goes on']) await enter(input, text, 'Alt+Enter');
  await enter(input, 'join');
  await queued(pane, 'no edit').and(pane.locator('.is-held')).waitFor();
  await queued(pane, 'no edit').getByRole('button', { name: '编辑' }).click();
  assert.equal(await input.inputValue(), 'no edit');
  await queued(pane, 'no remove').and(pane.locator('.is-held')).waitFor();
  await queued(pane, 'no remove').getByRole('button', { name: '移出队列' }).click();
  await until(async () => (await said(session, 'goes on')).length === 1, 10000, 'the one behind them');
  assert.equal(await input.inputValue(), 'no edit');
  assert.deepEqual([sends.of('no edit').length, sends.of('no remove').length], [1, 1]);
});

test('told the turn is still going, a queued message waits for it to end and goes once more', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  // Someone else's turn begins as the queued message goes out: the server's own refusal.
  let first = true;
  sends.answer = async (route, body) => {
    if (body.content === 'in good time' && first) {
      first = false;
      await browser.api(`/sessions/${session.id}/conversation/message`, { id: randomUUID(), content: 'hold' });
    }
    await route.continue();
  };
  await enter(input, 'in good time', 'Alt+Enter');
  await enter(input, 'join');
  await until(async () => (await said(session, 'hold')).length === 2, 8000, 'the other turn');
  await queued(pane, 'in good time').and(pane.locator('.is-held')).waitFor();
  assert.match(await queued(pane, 'in good time').innerText(), /这一轮/);
  await wait(2500);
  assert.equal(sends.of('in good time').length, 1, 'not tried again while that turn runs');
  await shot(page, 'queue-busy');
  await browser.api(`/sessions/${session.id}/conversation/steer`, { id: randomUUID(), content: 'join' });
  await until(async () => (await said(session, 'in good time')).length === 1, 10000, 'the queued message');
  await wait(500);
  assert.deepEqual([sends.of('in good time').length, new Set(sends.of('in good time').map(one => one.id)).size], [2, 1]);
  assert.equal(await pane.locator('.chat-queued').count(), 0);
});

test('a queued message whose answer is lost holds the queue until the person decides', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = (route, body) => body.content === 'who knows' ? loseMessage(route) : route.continue();
  await enter(input, 'who knows', 'Alt+Enter');
  await enter(input, 'behind it', 'Alt+Enter');
  await enter(input, 'join');
  await unknown(pane, 'who knows').waitFor();
  await wait(1500);
  assert.deepEqual([sends.of('who knows').length, sends.of('behind it').length], [1, 0]);
  assert.match(await pane.locator('.chat-queue').innerText(), /先处理/);
  // Neither deletes nor sends: it is set aside, and what waited goes on.
  await dismiss(pane, 'who knows').click();
  await until(async () => (await said(session, 'behind it')).length === 1, 8000, 'the queue to go on');
  assert.equal(sends.of('who knows').length, 1);
  assert.equal((await said(session, 'who knows')).length, 0);
  await aside(pane, 'who knows').waitFor();
  // The next one is on its way until the page has its event.
  await mine(pane, 'behind it').locator('.chat-outgoing').waitFor({ state: 'detached' });
  assert.equal(await mine(pane, 'behind it').count(), 1);
});

test('cut off before the server and reloaded: the words are there, nothing is sent, and it can be put back once that is certain', async () => {
  const { session, page, pane, sends, input } = await open();
  await sendMessage(page, 'chat', 'hi');
  await answered(pane);
  sends.answer = loseMessage;
  await enter(input, 'offline-check');
  await unknown(pane, 'offline-check').waitFor();
  sends.answer = route => route.continue();
  await reload(page, pane);
  assert.equal(await input.inputValue(), '', 'its words are beside it, not in the box to go as another message');
  await unknown(pane, 'offline-check').waitFor();
  assert.match(await unknown(pane, 'offline-check').innerText(), /可能已发出/);
  await wait(1200);
  await enter(input, 'something else');
  await wait(500);
  assert.equal(sends.list.length, 2, 'neither the reload nor Enter sends anything');
  assert.match(await pane.innerText(), /先处理/);
  await input.fill('');
  assert.equal((await said(session, 'offline-check')).length, 0);
  await shot(page, 'reload-unknown');

  await putBack(pane, 'offline-check').click();
  await until(async () => await input.inputValue() === 'offline-check', 5000, 'the words in the box');
  assert.equal(await pane.locator('.chat-outgoing').count(), 0);
  assert.equal(await mine(pane, 'offline-check').count(), 0);
  assert.equal(sends.of('offline-check').length, 1);
  await input.press('Enter');
  await until(async () => (await said(session, 'offline-check')).length === 1, 8000, 'it, sent by hand');
  await answered(pane, 1);
  await wait(600);
  assert.equal(await mine(pane, 'offline-check').count(), 1);
  assert.doesNotMatch(await kept(page), /offline-check/, 'nothing of it is kept once sent');
});

test('cut off before the server, reloaded and retried: the same request, once', async () => {
  const { session, page, pane, sends, input } = await open();
  await sendMessage(page, 'chat', 'hi');
  await answered(pane);
  sends.answer = loseMessage;
  await enter(input, 'again please');
  await unknown(pane, 'again please').waitFor();
  sends.answer = route => route.continue();
  await reload(page, pane);
  await until(() => retry(pane, 'again please').isEnabled(), 5000, 'the page to be connected');
  await retry(pane, 'again please').click();
  await until(async () => (await said(session, 'again please')).length === 1, 8000, 'the retried message');
  await answered(pane, 1);
  const tries = sends.of('again please');
  assert.deepEqual([tries.length, new Set(tries.map(one => one.id)).size], [2, 1]);
  assert.equal(await input.inputValue(), '');
  assert.equal(await mine(pane, 'again please').count(), 1);
  assert.equal(await pane.locator('.chat-outgoing').count(), 0);
});

test('arrived, its answer lost, and reloaded: it is simply there', async () => {
  const { session, page, pane, sends, input } = await open();
  sends.answer = async route => { await route.fetch(); await wait(4000); await route.abort().catch(() => {}); };
  await enter(input, 'made it');
  await until(async () => (await said(session, 'made it')).length === 1, 5000, 'the server to have it');
  await reload(page, pane);
  await answered(pane);
  await pane.locator('.chat-outgoing').waitFor({ state: 'detached' });
  assert.equal(await input.inputValue(), '');
  assert.equal(await mine(pane, 'made it').count(), 1);
  assert.equal((await said(session, 'made it')).length, 1);
  assert.equal(sends.of('made it').length, 1);
  assert.doesNotMatch(await kept(page), /made it/);
});

test('a steer in flight when the page is reloaded is not sent again, whether it arrived or not', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  sends.answer = async (route, body) => { if (body.content === 'late') await route.fetch(); await wait(4000); await route.abort().catch(() => {}); };
  await enter(input, 'lost on the way');
  await mine(pane, 'lost on the way').locator('.is-sending').waitFor();
  await reload(page, pane);
  await unknown(pane, 'lost on the way').waitFor();
  assert.equal((await said(session, 'lost on the way')).length, 0);
  await dismiss(pane, 'lost on the way').click();
  await aside(pane, 'lost on the way').waitFor();
  await enter(input, 'late');
  await until(async () => (await said(session, 'late')).length === 1, 5000, 'the server to have it');
  await reload(page, pane);
  await wait(500);
  assert.equal(await pane.locator('.chat-outgoing:not(.is-aside)').count(), 0);
  assert.equal(await mine(pane, 'late').count(), 1);
  assert.deepEqual([sends.of('lost on the way').length, sends.of('late').length, (await said(session, 'late')).length], [1, 1, 1]);
});

test('the queue is paused by a reload until the person has it go on', async () => {
  const { session, page, pane, sends, input } = await open();
  await hold(page, pane);
  await enter(input, 'first in line', 'Alt+Enter');
  await enter(input, 'second in line', 'Alt+Enter');
  await input.fill('half a thought');
  await reload(page, pane);
  assert.equal(await input.inputValue(), 'half a thought');
  assert.equal(await pane.locator('.chat-queued').count(), 2);
  assert.match(await pane.locator('.chat-queue').innerText(), /刷新后已暂停/);
  await browser.api(`/sessions/${session.id}/conversation/steer`, { id: randomUUID(), content: 'join' });
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await wait(1500);
  assert.equal(sends.of('in line').length, 0, 'the turn ending does not let them go');
  await shot(page, 'queue-paused');
  await pane.locator('.chat-queue-paused').getByRole('button', { name: '继续' }).click();
  await until(async () => (await said(session, 'in line')).length === 2, 10000, 'both of them');
  assert.deepEqual((await said(session, 'in line')).map(event => event.text), ['first in line', 'second in line']);
  assert.equal(sends.of('in line').length, 2);
  assert.equal(await input.inputValue(), 'half a thought');
  await wait(600);
  assert.doesNotMatch(await kept(page), /in line/);
});

test('attached files stay with the words through a reload, and go once', async () => {
  const { session, page, pane, sends, input } = await open();
  const file = join(gateway.home, 'dot.png');
  await writeFile(file, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64'));
  await pane.locator('input[type=file]').setInputFiles(file);
  await pane.locator('.chat-attachments li').waitFor();
  sends.answer = loseMessage;
  await enter(input, 'with a picture');
  await unknown(pane, 'with a picture').waitFor();
  sends.answer = route => route.continue();
  await reload(page, pane);
  assert.equal(await pane.locator('.chat-attachments li').count(), 0);
  assert.equal(await input.inputValue(), '');
  assert.equal(await mine(pane, 'with a picture').locator('.chat-attached-images img').count(), 1);
  await shot(page, 'reload-attachment');
  await until(() => retry(pane, 'with a picture').isEnabled(), 5000, 'the page to be connected');
  await retry(pane, 'with a picture').click();
  await until(async () => (await said(session, 'with a picture')).length === 1, 8000, 'the message');
  await answered(pane);
  assert.equal(await pane.locator('.chat-attachments li').count(), 0);
  assert.equal(await input.inputValue(), '');
  assert.equal(await mine(pane, 'with a picture').count(), 1);
});

test('a deleted session leaves nothing kept, and a browser that keeps nothing still sends', async () => {
  const { session, page, pane, input } = await open({ ephemeral: true });
  await enter(input, 'hello');
  await answered(pane);
  await input.fill('never sent');
  await until(async () => /never sent/.test(await kept(page)), 3000, 'the words to be kept');
  await page.locator(`[data-pane-tab-id="chat"] .dock-tab-close`).click();
  const asks = page.locator('.confirmation-bar button.danger, .confirmation-bar .danger-button');
  await until(async () => await asks.count() || !(await browser.api('/sessions')).some(item => item.id === session.id), 5000, 'the close');
  if (await asks.count()) await asks.first().click();
  await until(async () => !(await browser.api('/sessions')).some(item => item.id === session.id), 5000, 'the session to be gone');
  await wait(600);
  assert.equal(await kept(page), '');

  // A private window, or a full store: each write throws.
  const other = await open();
  await other.page.addInitScript(() => { Storage.prototype.setItem = () => { throw new DOMException('full', 'QuotaExceededError'); }; });
  await other.page.reload();
  await other.input.waitFor();
  await enter(other.input, 'without a store');
  await until(async () => (await said(other.session, 'without a store')).length === 1, 8000, 'the message');
  assert.deepEqual(browser.errors.filter(error => /Quota|full/.test(error)), []);
});

/** The super agent on the canvas, with two tickets planned. One brain, and one plan, do for the file. */
let brain;
async function planned() {
  if (!brain) {
    brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
    const ticket = { task: 'Do it', provider: 'claude_code', endpoint_id: profile.id, deliverable: 'conclusion', workspace: 'E2E' };
    const plan = { action: 'plan', title: 'Recovery', tickets: [{ ...ticket, key: 'REC', title: 'Keep the words' }, { ...ticket, key: 'LED', title: 'Ask the ledger' }] };
    await browser.api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), target_ref: { kind: 'session', id: brain.id }, content: `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: plan })}` });
    await until(async () => (await browser.api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.length === 1, 20000, 'the plan');
  }
  await setLayout(browser.api, { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  return brain;
}

test('the super agent\'s box keeps words and references, and a lost answer is settled by the ledger', async () => {
  const brain = await planned();
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('.orch-chat'), input = pane.locator('[data-pane-input]');
  const sends = await watchSends(page);
  await answered(pane);
  await input.click();
  await page.keyboard.type('about #REC');
  await pane.locator('.chat-ref-picker').getByText('Keep the words').first().click();
  await pane.locator('.chat-inline-reference').waitFor();
  await page.keyboard.type(' please');
  sends.answer = loseMessage;
  await page.keyboard.press('Enter');
  await unknown(pane, 'please').waitFor();
  sends.answer = route => route.continue();
  await reload(page, pane);
  await unknown(pane, 'please').waitFor();
  assert.doesNotMatch(await input.innerText(), /about/);
  assert.equal(await input.locator('.chat-inline-reference').count(), 0);
  assert.equal(await mine(pane, 'please').locator('.chat-ref').count(), 1);
  assert.equal(sends.of('please').length, 1);
  await shot(page, 'super-agent-reload');
  await until(() => retry(pane, 'please').isEnabled(), 5000, 'the page to be connected');
  await retry(pane, 'please').click();
  await until(async () => (await said(brain, 'please')).length === 1, 8000, 'the message');
  await unknown(pane, 'please').waitFor({ state: 'detached' });
  await wait(600);
  assert.equal(await input.locator('.chat-inline-reference').count(), 0);
  assert.equal(await mine(pane, 'please').count(), 1);
  assert.equal((await said(brain, 'please'))[0].mentions?.length, 1);

  // Arrived, the answer lost, reloaded.
  await answered(pane, 1);
  sends.answer = async route => { await route.fetch(); await wait(4000); await route.abort().catch(() => {}); };
  await input.click();
  await page.keyboard.type('heard you');
  await page.keyboard.press('Enter');
  await until(async () => (await said(brain, 'heard you')).length === 1, 8000, 'the server to have it');
  await reload(page, pane);
  await pane.locator('.chat-outgoing').waitFor({ state: 'detached' });
  assert.doesNotMatch(await input.innerText(), /heard you/);
  assert.equal(await mine(pane, 'heard you').count(), 1);
  assert.equal((await said(brain, 'heard you')).length, 1);
});

test('a message to a ticket whose answer was lost is settled by the ledger after a reload', async () => {
  await planned();
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('.orch-chat'), input = pane.locator('[data-pane-input]');
  const sends = await watchSends(page);
  await answered(pane);
  await pane.locator('.brain-target summary').click();
  await pane.locator('.brain-target button').filter({ hasText: 'Ask the ledger' }).first().click();
  await input.click();
  await page.keyboard.type('for the ticket');
  sends.answer = loseAnswer;
  await page.keyboard.press('Enter');
  await unknown(pane, 'for the ticket').waitFor();
  assert.doesNotMatch(await input.innerText(), /for the ticket/);
  await page.reload();
  await input.waitFor();
  await unknown(pane, 'for the ticket').waitFor({ state: 'detached' });
  await wait(800);
  assert.equal(sends.of('for the ticket').length, 1);
  assert.doesNotMatch(await kept(page), /for the ticket/);
});

test('one that arrived long ago is found in the older history', async () => {
  const { session, page, pane, sends, input } = await open();
  sends.answer = async route => { await route.fetch(); await wait(8000); await route.abort().catch(() => {}); };
  await enter(input, 'long ago');
  await until(async () => (await said(session, 'long ago')).length === 1, 8000, 'the server to have it');
  await page.goto('about:blank');
  // Enough turns that the latest page (1000 events) no longer holds it.
  const status = id => events(session).then(list => list.some(event => event.type === 'turn' && event.id === id && event.status === 'completed'));
  await wait(500);
  for (let turn = 0; turn < 80; turn++) {
    const id = randomUUID();
    await browser.api(`/sessions/${session.id}/conversation/message`, { id, content: 'seed', configuration_revision: 0 });
    await until(() => status(id), 10000, `turn ${turn}`);
  }
  assert.equal((await said(session, 'long ago')).length, 0, 'it is on an older page');
  await page.goto(gateway.base);
  await input.waitFor();
  await until(async () => await input.inputValue() === '' && !/long ago/.test(await kept(page)), 10000, 'it to be found');
  assert.equal(await pane.locator('.chat-outgoing').count(), 0);
  assert.equal(sends.of('long ago').length, 1);
});

// ---- A result that is not known stays so until the server's record says.

/** `text` sent in one of the ways there are, up to where nobody knows what became of it. `join` is what a turn of the fixture takes. */
const WAYS = {
  steered: async ({ page, pane, input }, text) => { await hold(page, pane); await enter(input, text); },
  direct: async ({ page, pane, input }, text) => { await sendMessage(page, 'chat', 'hi'); await answered(pane); await enter(input, text); },
  queued: async ({ page, pane, input, session }, text) => {
    await hold(page, pane);
    await enter(input, text, 'Alt+Enter');
    await queued(pane, text).waitFor();
    await browser.api(`/sessions/${session.id}/conversation/steer`, { id: randomUUID(), content: 'join' });
  },
};
const endTurn = async ({ pane, session }) => {
  if (await pane.locator('.chat-stop').count()) await browser.api(`/sessions/${session.id}/conversation/interrupt`, {});
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
};
const tooMany = route => route.fulfill({ status: 429, json: { error: 'Too many requests' } });

for (const way of Object.keys(WAYS)) {
  const text = `kept-${way}`;
  test(`${way}, arrived without an answer and refused when tried again: it may still have been sent, and is there once`, async () => {
    const chat = await open(), { session, page, pane, sends, input } = chat;
    const { show } = await hideEvent(page, input, text, way === 'direct');
    sends.answer = (route, body) => body.content === text ? loseAnswer(route) : route.continue();
    await WAYS[way](chat, text);
    await unknown(pane, text).waitFor();
    await endTurn(chat);
    await until(() => retry(pane, text).isEnabled(), 5000, 'the retry');
    sends.answer = tooMany;
    await retry(pane, text).click();
    await until(() => sends.of(text).length === 2, 5000, 'the retry to go');
    await until(async () => /Too many requests/.test(await unknown(pane, text).innerText()), 5000, 'what the retry came to');
    assert.match(await unknown(pane, text).innerText(), /可能已发出/);
    assert.equal(await pane.locator('.chat-queued').count(), 0);
    assert.equal(await input.inputValue(), '');
    if (way === 'steered') await shot(page, 'refused-after-unknown');
    // To write it again it has to be known not to be there: it is, so it is simply shown as sent.
    sends.answer = route => route.continue();
    show();
    await putBack(pane, text).click();
    await page.locator('.toast-message', { hasText: '这条消息已经发出' }).waitFor();
    await pane.locator('.chat-outgoing').waitFor({ state: 'detached' });
    if (way === 'direct') {
      // The page reads on from where its stream stopped, and has the message.
      await mine(pane, text).waitFor();
      await wait(400);
      await shot(page, 'put-back-already-sent');
    }
    assert.equal(await input.inputValue(), '');
    await reload(page, pane);
    assert.equal(await mine(pane, text).count(), 1);
    assert.equal(await pane.locator('.chat-outgoing').count(), 0);
    assert.equal((await said(session, text)).length, 1);
    assert.equal(new Set(sends.of(text).map(one => one.id)).size, 1);
    assert.doesNotMatch(await kept(page), new RegExp(text));
  });

  test(`${way}, never arrived and refused when tried again: put back once that is certain, and there once`, async () => {
    const chat = await open(), { session, page, pane, sends, input } = chat;
    sends.answer = (route, body) => body.content === text ? loseMessage(route) : route.continue();
    await WAYS[way](chat, text);
    await unknown(pane, text).waitFor();
    await endTurn(chat);
    await until(() => retry(pane, text).isEnabled(), 5000, 'the retry');
    sends.answer = tooMany;
    await retry(pane, text).click();
    await until(async () => /Too many requests/.test(await unknown(pane, text).innerText()), 5000, 'what the retry came to');
    // Nobody to ask: nothing changes, and it says so.
    const release = /\/conversation\/message\/[^/]+\/release$/;
    await input.fill('half a thought');
    for (const answer of [route => route.abort('connectionfailed'), route => route.fulfill({ status: 500, json: { error: 'Broken by the test' } })]) {
      await page.route(release, answer, { times: 1 });
      await putBack(pane, text).click();
      await until(async () => /没能核对/.test(await unknown(pane, text).innerText()) && await putBack(pane, text).isEnabled(), 5000, 'why not');
      assert.equal(await input.inputValue(), 'half a thought');
      assert.match(await kept(page), new RegExp(text));
    }
    if (way === 'direct') await shot(page, 'could-not-check');
    // It is not there: the words go below what is being written.
    sends.answer = route => route.continue();
    await putBack(pane, text).click();
    await until(async () => await input.inputValue() === `half a thought\n${text}`, 5000, 'the words in the box');
    assert.equal(await pane.locator('.chat-outgoing').count(), 0);
    await input.press('Enter');
    await until(async () => (await said(session, text)).length === 1, 8000, 'it, as a new message');
    // The first request gets through after all, much later: it is refused.
    const late = await browser.context.request.post(`${gateway.base}/api/sessions/${session.id}/conversation/message`, { headers: { 'X-Tendly-Client': 'web' }, data: { id: sends.of(text)[0].id, content: text } });
    assert.equal(late.status(), 409);
    await wait(500);
    assert.equal((await said(session, text)).length, 1);
  });

  test(`${way}, set aside: its words outlive a reload, never overwrite the box, and go only when told to`, async () => {
    const chat = await open(), { session, page, pane, sends, input } = chat;
    sends.answer = (route, body) => body.content === text ? loseMessage(route) : route.continue();
    await WAYS[way](chat, text);
    await unknown(pane, text).waitFor();
    await dismiss(pane, text).click();
    await aside(pane, text).waitFor();
    await endTurn(chat);
    await wait(600);
    if (way === 'direct') {
      // Nothing waits for it, and it stays above what comes after.
      await enter(input, 'the next one');
      await until(async () => (await said(session, 'the next one')).length === 1, 8000, 'the next one');
      const texts = await pane.locator('.chat-message.user').allInnerTexts();
      assert.ok(texts.findIndex(one => one.includes(text)) < texts.findIndex(one => one.includes('the next one')), texts.join(' | '));
      await answered(pane, 1);
      await shot(page, 'set-aside');
    }
    await reload(page, pane);
    await aside(pane, text).waitFor();
    assert.match(await kept(page), new RegExp(text));
    assert.equal((await said(session, text)).length, 0);
    await input.fill('half a thought');
    await putBack(pane, text).click();
    await until(async () => await input.inputValue() === `half a thought\n${text}`, 5000, 'the words in the box');
    assert.equal(await mine(pane, text).count(), 0);
    assert.equal(sends.of(text).length, 1);

    // Another one, which the person removes.
    await input.fill('');
    sends.answer = loseMessage;
    await enter(input, 'for the bin');
    await dismiss(pane, 'for the bin').click();
    await aside(pane, 'for the bin').getByRole('button', { name: '移除' }).click();
    assert.equal(await mine(pane, 'for the bin').count(), 0);
    await until(async () => !/for the bin/.test(await kept(page)), 3000, 'it to be gone from the page');
    await reload(page, pane);
    assert.equal(await mine(pane, 'for the bin').count(), 0);
  });
}

test('set aside, a message that did arrive is not put back, and leaves for its own row', async () => {
  const chat = await open(), { session, page, pane, sends, input } = chat;
  const texts = ['arrived one', 'arrived two'];
  let show;
  for (const text of texts) {
    ({ show } = await hideEvent(page, input, text));
    sends.answer = loseAnswer;
    await enter(input, text);
    await unknown(pane, text).waitFor();
    await dismiss(pane, text).click();
    await aside(pane, text).waitFor();
    sends.answer = route => route.continue();
    if (text === texts[0]) {
      await putBack(pane, text).click();
      await page.locator('.toast-message', { hasText: '这条消息已经发出' }).waitFor();
      show();
    } else {
      show();
      await reload(page, pane);
      await mine(pane, text).waitFor();
    }
    await until(async () => !new RegExp(text).test(await kept(page)), 5000, 'nothing of it to be kept');
    assert.equal(await pane.locator('.chat-outgoing').count(), 0);
    assert.equal(await input.inputValue(), '');
    assert.equal((await said(session, text)).length, 1);
  }
});

test('set aside with a file, a message has it back after a reload', async () => {
  const { session, page, pane, sends, input } = await open();
  const file = join(gateway.home, 'note.txt');
  await writeFile(file, 'words');
  await pane.locator('input[type=file]').setInputFiles(file);
  await pane.locator('.chat-attachments li').waitFor();
  sends.answer = loseMessage;
  await enter(input, 'with a note');
  await dismiss(pane, 'with a note').click();
  await reload(page, pane);
  sends.answer = route => route.continue();
  await putBack(pane, 'with a note').click();
  await pane.locator('.chat-attachments li').waitFor();
  assert.equal(await input.inputValue(), 'with a note');
  assert.match(await pane.locator('.chat-attachments li').innerText(), /note/);
  await input.press('Enter');
  await until(async () => (await said(session, 'with a note')).length === 1, 8000, 'the message');
  assert.match((await said(session, 'with a note'))[0].text, /note-\w+\.txt/);
});

// ---- Only ever to the endpoint it was written for.

/** Two endpoints the fixture tells apart, a session on the first, and what each was given. */
async function twoEndpoints() {
  const { endpoint_url } = await browser.api('/endpoint-profiles').then(list => list.find(one => one.endpoint_url));
  const make = name => browser.api('/endpoint-profiles', { name, provider: 'claude_code', endpoint_url, environment: { FIXTURE_NAMED: { kind: 'literal', value: name } } });
  const tag = randomUUID().slice(0, 8), [first, second] = [await make(`A-${tag}`), await make(`B-${tag}`)];
  const chat = await open({ endpoint_profile_id: first.id });
  const got = async (profile, text) => (await readFile(join(gateway.home, 'clients.log'), 'utf8')).split('\n').filter(Boolean).map(line => JSON.parse(line))
    .filter(line => line.event === 'received' && line.endpoint === profile.name && line.text.split('\n').at(-1) === text).length;
  const change = () => browser.api(`/sessions/${chat.session.id}/configuration`, { endpoint_profile_id: second.id, confirmed: true }, 'PATCH');
  return { ...chat, first, second, got, change };
}
const post = (session, path, content) => browser.api(`/sessions/${session.id}/conversation/${path}`, { id: randomUUID(), content });
const idle = session => until(async () => { const turns = (await events(session)).filter(event => event.type === 'turn'); return turns.at(-1)?.status !== 'running' && turns.at(-1)?.status !== 'started'; }, 8000, 'the turn to end');

for (const busy of [false, true])
  test(`a steer retried while the endpoint changes goes to neither, with the session ${busy ? 'busy' : 'idle'}`, async () => {
    const { session, page, pane, sends, input, first, second, got, change } = await twoEndpoints();
    await hold(page, pane);
    sends.answer = loseMessage;
    await enter(input, 'meant for A');
    await unknown(pane, 'meant for A').waitFor();
    await post(session, 'steer', 'join');
    await pane.locator('.chat-stop').waitFor({ state: 'detached' });
    await until(() => retry(pane, 'meant for A').isEnabled(), 5000, 'the retry');
    let revision;
    sends.answer = async (route, body) => {
      revision = body.configuration_revision;
      await change();
      if (busy) {
        await post(session, 'message', 'warm up');
        await idle(session);
        await post(session, 'message', 'hold');
        await wait(500);
      }
      await route.continue();
    };
    await retry(pane, 'meant for A').click();
    await until(async () => /换了端点/.test(await unknown(pane, 'meant for A').innerText()), 15000, 'why not');
    assert.equal(revision, 0);
    assert.equal((await browser.api('/sessions')).find(one => one.id === session.id).endpoint_profile_id, second.id);
    await wait(1000);
    assert.equal((await said(session, 'meant for A')).length, 0);
    assert.deepEqual([await got(first, 'meant for A'), await got(second, 'meant for A')], [0, 0]);
    assert.equal(sends.of('meant for A').length, 2);
    await shot(page, `endpoint-changed-${busy ? 'busy' : 'idle'}`);
    // The person decides: back in the box, and sent to the one in use now.
    sends.answer = route => route.continue();
    await putBack(pane, 'meant for A').click();
    await until(async () => await input.inputValue() === 'meant for A', 5000, 'the words in the box');
    await until(async () => { if ((await said(session, 'meant for A')).length) return true; await input.press('Enter'); await wait(400); return false; }, 10000, 'it, sent by hand');
    await wait(500);
    assert.equal((await said(session, 'meant for A')).length, 1);
    assert.equal(await got(first, 'meant for A'), 0);
    assert.equal(await got(second, 'meant for A'), 1);
  });

test('a steer that arrived is known by its id after the endpoint changed, and goes no further', async () => {
  const { session, page, pane, sends, input, first, second, got, change } = await twoEndpoints();
  const { show } = await hideEvent(page, input, 'join');
  await hold(page, pane);
  sends.answer = loseAnswer;
  await enter(input, 'join');
  await unknown(pane, 'join').waitFor();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await until(() => retry(pane, 'join').isEnabled(), 5000, 'the retry');
  let answer;
  sends.answer = async route => { await change(); const response = await route.fetch(); answer = await response.json(); show(); await route.fulfill({ response }); };
  await retry(pane, 'join').click();
  await until(() => answer, 10000, 'the answer');
  await pane.locator('.chat-outgoing').waitFor({ state: 'detached' });
  assert.equal(answer.duplicate, true);
  assert.equal((await said(session, 'join')).length, 1);
  assert.deepEqual([await got(first, 'join'), await got(second, 'join')], [1, 0]);
});

test('what is queued for one endpoint is not sent to another until the person says so', async () => {
  const { session, page, pane, sends, input, first, second, got, change } = await twoEndpoints();
  await hold(page, pane);
  await enter(input, 'queued for A', 'Alt+Enter');
  await enter(input, 'also for A', 'Alt+Enter');
  await queued(pane, 'also for A').waitFor();
  // The change comes while the first is on its way, before the page has heard of it.
  let changed = false;
  sends.answer = async route => { if (!changed) { changed = true; await change(); } await route.continue(); };
  await post(session, 'steer', 'join');
  const held = queued(pane, 'queued for A').and(pane.locator('.is-held'));
  await held.waitFor();
  assert.match(await held.innerText(), /换了端点/);
  await wait(1500);
  assert.equal((await said(session, 'for A')).length, 0);
  await shot(page, 'queue-endpoint-changed');
  await until(async () => { if ((await said(session, 'queued for A')).length) return true; if (await held.count()) await held.getByRole('button', { name: '重试' }).click(); await wait(500); return false; }, 10000, 'it, by hand');
  await queued(pane, 'also for A').and(pane.locator('.is-held')).waitFor();
  assert.equal((await said(session, 'also for A')).length, 0);
  assert.deepEqual([await got(first, 'queued for A'), await got(second, 'queued for A')], [0, 1]);
});

test('an answer that comes after the session was deleted brings none of its words back', async () => {
  for (const way of ['queued', 'direct']) {
    const chat = await open({ ephemeral: true }), { session, page, sends } = chat;
    const text = `deleted-${way}`, gate = Promise.withResolvers();
    sends.answer = async (route, body) => {
      if (body.content !== text) return route.continue();
      await gate.promise;
      const response = await route.fetch();
      await route.fulfill({ response });
    };
    await WAYS[way](chat, text);
    await until(() => sends.of(text).length === 1, 8000, 'it to be on its way');
    await page.locator('[data-pane-tab-id="chat"] .dock-tab-close').click();
    const asks = page.locator('.confirmation-bar button.danger, .confirmation-bar .danger-button');
    const gone = async () => !(await browser.api('/sessions')).some(item => item.id === session.id);
    await until(async () => await asks.count() || await gone(), 5000, 'the close');
    if (await asks.count()) await asks.first().click();
    await until(gone, 5000, 'the session to be gone');
    await wait(600);
    assert.equal(await kept(page), '');
    gate.resolve();
    await wait(1000);
    assert.equal(await kept(page), '', way);
    await page.reload();
    await wait(800);
    assert.equal(await kept(page), '', way);
  }
});

test('a ticket\'s message the server has is not made another one by an answer that says it was closed', async () => {
  const brain = await planned();
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('.orch-chat'), input = pane.locator('[data-pane-input]');
  const sends = await watchSends(page);
  await answered(pane);
  const toTicket = async text => {
    await pane.locator('.brain-target summary').click();
    await pane.locator('.brain-target button').filter({ hasText: 'Ask the ledger' }).first().click();
    await input.click();
    await page.keyboard.type(text);
    await page.keyboard.press('Enter');
  };
  sends.answer = loseAnswer;
  await toTicket('ledger has it');
  await unknown(pane, 'ledger has it').waitFor();
  await until(() => retry(pane, 'ledger has it').isEnabled(), 5000, 'the retry');
  sends.answer = (route, body) => route.fulfill({ json: { accepted: true, id: body.id, delivery: 'closed', reason: 'Closed by the test' } });
  await retry(pane, 'ledger has it').click();
  await pane.locator('.chat-outgoing').waitFor({ state: 'detached' });
  await wait(500);
  assert.doesNotMatch(await input.innerText(), /ledger has it/);
  assert.equal(new Set(sends.of('ledger has it').map(one => one.id)).size, 1);
  assert.doesNotMatch(await kept(page), /ledger has it/);

  // One the ledger never had, set aside: with its recipient, after a reload.
  sends.answer = loseMessage;
  await toTicket('ledger has not');
  await dismiss(pane, 'ledger has not').click();
  await aside(pane, 'ledger has not').waitFor();
  await reload(page, pane);
  sends.answer = route => route.continue();
  await putBack(pane, 'ledger has not').click();
  await until(async () => /ledger has not/.test(await input.innerText()), 5000, 'the words in the box');
  assert.match(await pane.locator('.chat-target-strip').innerText(), /Ask the ledger/);
  await shot(page, 'super-agent-put-back');
  assert.equal((await said(brain, 'ledger has')).length, 0);
});
