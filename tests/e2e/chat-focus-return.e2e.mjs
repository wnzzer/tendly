// What the keyboard does after an action that takes away the control it was
// done with: stopping a turn, answering a request, closing the search. The
// next words typed go to the composer, or the focus to the next request; a
// person who went somewhere else meanwhile is left there, and a phone's
// keyboard stays down.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, openBrowser, paneFor, sendMessage, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
let gateway, browser, phone, workspace;
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1200, height: 820 });
  phone = await openBrowser(gateway, { width: 390, height: 800 }, { context: { isMobile: true, hasTouch: true } });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
});
afterEach(async () => { await browser.reset(); await phone.reset(); });
after(async () => { await browser?.close(); await phone?.close(); await gateway?.stop(); });

async function open(on = browser, prepare = async () => {}) {
  const session = await createSession(browser.api, workspace.id, { provider: 'claude_code', title: 'focus', interaction_mode: 'structured' });
  await setLayout(browser.api, paneFor('chat', session));
  const page = await on.newPage();
  await prepare(page);
  await page.goto(gateway.base);
  // A phone shows one pane at a time, outside the canvas.
  const pane = page.locator(on === phone ? 'body' : '[data-pane-id="chat"]'), input = pane.locator('textarea[data-pane-input]');
  await input.waitFor();
  return { session, page, pane, input };
}
/** What has the focus, in a word. */
const focusOn = page => page.evaluate(() => {
  const active = document.activeElement;
  if (!active || active === document.body) return 'nothing';
  if (active.matches('[data-pane-input]')) return 'composer';
  if (active.matches('.chat-approval')) return 'request';
  if (active.matches('.chat-approval-dock')) return 'requests';
  if (active.matches('.chat-timeline')) return 'conversation';
  return active.tagName.toLowerCase() + '.' + active.className;
});
const shot = (page, name) => SHOTS && page.screenshot({ path: join(SHOTS, name + '.png') });
/** Types without clicking anywhere first, and says what the composer holds. */
async function typed(page, input, text) {
  await page.keyboard.type(text);
  return input.inputValue();
}
const dockOf = pane => pane.locator('.chat-approval-dock');

test('after stopping a turn the next words go to the composer, by mouse and by keyboard', async () => {
  const { page, pane, input } = await open();
  for (const press of [stop => stop.click(), async stop => { await stop.focus(); await page.keyboard.press('Enter'); }, async stop => { await stop.focus(); await page.keyboard.press('Space'); }]) {
    await sendMessage(page, 'chat', 'hold');
    const stop = pane.locator('.chat-stop');
    await stop.waitFor();
    await press(stop);
    await stop.waitFor({ state: 'detached' });
    await shot(page, 'ux4-stop');
    assert.equal(await focusOn(page), 'composer');
    assert.equal(await typed(page, input, 'and then'), 'and then');
    await input.fill('');
  }
  assert.deepEqual(browser.errors, []);
});

test('after allowing or declining the last request the next words go to the composer', async () => {
  const { page, pane, input } = await open();
  for (const answer of ['allow', 'deny']) {
    await sendMessage(page, 'chat', 'approve');
    await dockOf(pane).locator('button.' + answer).click();
    // At once: what is typed while the answer is on its way is kept too.
    await page.keyboard.type('thanks');
    await dockOf(pane).waitFor({ state: 'detached' });
    await shot(page, 'ux4-' + answer);
    assert.equal(await focusOn(page), 'composer');
    assert.equal(await input.inputValue(), 'thanks');
    await pane.locator('.chat-working').waitFor({ state: 'detached' });
    await input.fill('');
  }
  assert.deepEqual(browser.errors, []);
});

/** Two requests at once, which the synthetic client never makes: added to what the server says. */
async function twoRequests(page) {
  let socket;
  const answers = [], said = [];
  // Numbered like the server's own, and part of every greeting: the page connects again after each answer.
  const say = event => { said.push({ ...event, seq: 1_000_000 + said.length }); socket.send(JSON.stringify(said.at(-1))); };
  // The server knows nothing of those numbers: every connection asks it for the whole conversation.
  await page.addInitScript(() => {
    window.WebSocket = class extends window.WebSocket {
      constructor(url, ...rest) { const whole = new URL(url); whole.searchParams.delete('after'); super(whole.href, ...rest); }
    };
  });
  await page.routeWebSocket(/\/chat\/ws/, ws => {
    const server = ws.connectToServer();
    socket = ws;
    server.onMessage(raw => {
      const message = JSON.parse(raw);
      if (message.type === 'snapshot') message.events.push(...said);
      ws.send(JSON.stringify(message));
    });
  });
  await page.route(/\/conversation\/approval$/, async route => {
    const { request_id: id } = route.request().postDataJSON();
    answers.push({ id, done: async () => { say({ type: 'approval_resolved', id }); await route.fulfill({ status: 202, json: { accepted: true } }); } });
  });
  return {
    answers,
    ask: () => { for (const id of ['one', 'two']) say({ type: 'approval', id, title: `Request ${id}`, text: 'Run it?', choices: ['accept', 'decline'], questions: [] }); },
    withdraw: id => say({ type: 'approval_resolved', id }),
  };
}

test('with another request waiting the focus goes to that one, and answers nothing by itself', async () => {
  let requests;
  const { page, pane, input } = await open(browser, async page => { requests = await twoRequests(page); });
  await sendMessage(page, 'chat', 'hold');
  await pane.locator('.chat-stop').waitFor();
  requests.ask();
  await dockOf(pane).getByText('Request one').waitFor();
  await dockOf(pane).locator('button.allow').focus();
  await page.keyboard.press('Enter');
  await until(() => requests.answers.length === 1, 5000, 'the first answer');
  await requests.answers[0].done();
  await dockOf(pane).getByText('Request two').waitFor();
  await until(async () => (await focusOn(page)) === 'request', 3000, 'the focus on the next request');
  await shot(page, 'ux4-next-request');
  // Tab reaches its controls; a key pressed on the card itself grants nothing.
  await page.keyboard.press('Space');
  assert.equal(requests.answers.length, 1);
  await page.keyboard.press('Tab');
  assert.equal(await dockOf(pane).evaluate(dock => dock.contains(document.activeElement)), true);
  await dockOf(pane).locator('button.deny').click();
  await until(() => requests.answers.length === 2, 5000, 'the second answer');
  await requests.answers[1].done();
  await dockOf(pane).waitFor({ state: 'detached' });
  assert.equal(await focusOn(page), 'composer');
  assert.equal(await typed(page, input, 'go on'), 'go on');
  assert.deepEqual(browser.errors, []);
});

test('a request answered elsewhere hands its focus on, and one that is not looked at takes none', async () => {
  let requests;
  const { page, pane, input } = await open(browser, async page => { requests = await twoRequests(page); });
  await sendMessage(page, 'chat', 'hold');
  await pane.locator('.chat-stop').waitFor();
  requests.ask();
  await dockOf(pane).getByText('Request one').waitFor();
  await dockOf(pane).locator('button.allow').focus();
  requests.withdraw('one');
  await until(async () => (await focusOn(page)) === 'request', 3000, 'the focus on the next request');
  requests.withdraw('two');
  await dockOf(pane).waitFor({ state: 'detached' });
  await until(async () => (await focusOn(page)) === 'composer', 3000, 'the focus in the composer');

  await pane.locator('.chat-timeline').click({ position: { x: 5, y: 5 } });
  requests.ask();
  await dockOf(pane).waitFor();
  requests.withdraw('one'); requests.withdraw('two');
  await dockOf(pane).waitFor({ state: 'detached' });
  assert.equal(await focusOn(page), 'conversation');
  assert.equal(await input.inputValue(), '');
  assert.deepEqual(browser.errors, []);
});

test('a person who went somewhere else while the answer was on its way is left there', async () => {
  let requests;
  const { page, pane } = await open(browser, async page => { requests = await twoRequests(page); });
  await sendMessage(page, 'chat', 'hold');
  await pane.locator('.chat-stop').waitFor();
  requests.ask();
  await dockOf(pane).getByText('Request one').waitFor();
  for (const [index, next] of [[0, async () => dockOf(pane).getByText('Request two').waitFor()], [1, async () => dockOf(pane).waitFor({ state: 'detached' })]]) {
    await dockOf(pane).locator('button.allow').click();
    await until(() => requests.answers.length === index + 1, 5000, 'the answer');
    await pane.locator('.chat-timeline').click({ position: { x: 5, y: 5 } });
    await requests.answers[index].done();
    await next();
    await page.waitForTimeout(200);
    assert.equal(await focusOn(page), 'conversation');
  }
  // The same for stopping: it answers late, and the search is open by then.
  await page.route(/\/conversation\/interrupt$/, async route => { await page.waitForTimeout(700); await route.continue(); });
  await pane.locator('.chat-stop').click();
  await page.keyboard.press('ControlOrMeta+f');
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  await page.waitForTimeout(200);
  assert.match(await focusOn(page), /chat-search-input/);
  assert.deepEqual(browser.errors, []);
});

test('closing the search goes back to the composer, without starting a stopped client', async () => {
  const { session, page, pane, input } = await open();
  await sendMessage(page, 'chat', 'hi');
  await pane.locator('.chat-message.assistant').waitFor();
  const search = pane.locator('.chat-search');
  const find = async () => { await pane.locator('.chat-timeline').press('ControlOrMeta+f'); await search.locator('input').fill('Hello'); };
  await find();
  await page.keyboard.press('Escape');
  await search.waitFor({ state: 'detached' });
  assert.equal(await focusOn(page), 'composer');
  assert.equal(await typed(page, input, 'found'), 'found');
  await input.fill('');

  await browser.api(`/sessions/${session.id}/stop`, {});
  await page.reload();
  await pane.locator('.chat-message.assistant').waitFor();
  await find();
  await search.locator('.chat-search-button').last().click();
  await search.waitFor({ state: 'detached' });
  await shot(page, 'ux4-search');
  assert.equal(await focusOn(page), 'composer');
  await page.waitForTimeout(500);
  assert.equal((await browser.api(`/sessions/${session.id}`)).status, 'stopped', 'reading back starts nothing');
  assert.equal(await typed(page, input, 'more'), 'more');
  await until(async () => (await browser.api(`/sessions/${session.id}/conversation`)).running, 10000, 'the client to start once something is written');
  assert.deepEqual(browser.errors, []);
});

test('on a phone none of them brings the keyboard up', async () => {
  const { page, pane, input } = await open(phone);
  const editing = () => page.evaluate(() => document.activeElement?.matches('input, textarea, [contenteditable="true"]') ?? false);
  const say = async text => { await input.fill(text); await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').tap(); await input.evaluate(node => node.blur()); };
  await input.tap();
  await say('hold');
  await pane.locator('.chat-stop').tap();
  await pane.locator('.chat-stop').waitFor({ state: 'detached' });
  assert.equal(await editing(), false, 'after stopping');
  await shot(page, 'ux4-phone');
  await say('approve');
  await dockOf(pane).locator('button.allow').tap();
  await dockOf(pane).waitFor({ state: 'detached' });
  assert.equal(await editing(), false, 'after allowing');
  assert.deepEqual(phone.errors, []);
});
