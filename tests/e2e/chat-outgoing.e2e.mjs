// A message the person sends is in the conversation at once, marked as on its
// way, and stays the same one row until the server's own takes its place.
// What goes wrong is said beside it, and only there; the words are back in
// the composer; and one that may have been sent is never sent again by itself.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, openBrowser, paneFor, sendMessage, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
let gateway, browser, workspace;
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1200, height: 820 });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
});
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const SEND = /\/conversation\/(message|steer)$/;
const newSession = title => createSession(browser.api, workspace.id, { provider: 'claude_code', title, interaction_mode: 'structured' });
async function open(title = 'outgoing') {
  const session = await newSession(title);
  await setLayout(browser.api, paneFor('chat', session));
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('[data-pane-id="chat"]'), input = pane.locator('textarea[data-pane-input]');
  await input.waitFor();
  return { session, page, pane, input };
}
const shot = (page, name) => SHOTS && page.screenshot({ path: join(SHOTS, name + '.png') });
const wait = ms => new Promise(done => setTimeout(done, ms));
const mine = (pane, text) => pane.locator('.chat-message.user').filter({ hasText: text });
const stored = async (session, text) => (await browser.api(`/sessions/${session.id}/conversation`)).events.filter(event => event.type === 'message' && event.role === 'user' && event.text === text).length;
const answered = (pane, nth = 0) => pane.locator('.chat-message.assistant').nth(nth).waitFor();
/** The page's own errors: the refusals a test asks for are not. */
const unexpected = () => browser.errors.filter(error => !/^\d+ POST .*\/conversation\/(message|steer)$/.test(error));
/** Said once: in no banner above the conversation, nor in a line under it. */
const banners = pane => pane.locator('.chat-alert, .chat-delivery').count();

/** Watches, frame by frame, how often `text` is among the person's messages, from the Enter that sends it. */
const watchRows = (page, text) => page.evaluate(text => {
  const seen = { counts: [], first: undefined, frame: undefined };
  let frame = 0;
  window.__rows = seen;
  addEventListener('keydown', event => {
    if (event.key !== 'Enter') return;
    const from = performance.now();
    const look = () => {
      const count = [...document.querySelectorAll('.chat-message.user .chat-markdown')].filter(node => node.textContent.trim() === text).length;
      if (count && seen.first === undefined) { seen.first = performance.now() - from; seen.frame = frame; }
      frame++;
      if (seen.counts.at(-1) !== count) seen.counts.push(count);
      requestAnimationFrame(look);
    };
    look();
  }, { capture: true, once: true });
}, text);
const rowsSeen = page => page.evaluate(() => window.__rows);

test('a slow send shows the message at once, and it stays one and the same row', async () => {
  const { session, page, pane, input } = await open();
  await sendMessage(page, 'chat', 'hi');
  await answered(pane);
  await page.route(SEND, async route => { await wait(1500); await route.continue(); });
  const times = [];
  for (const [turn, text] of ['slow one', 'slow two', 'slow three'].entries()) {
    const message = mine(pane, text);
    await input.fill(text);
    await watchRows(page, text);
    await input.press('Enter');
    await message.locator('.chat-outgoing.is-sending').waitFor();
    assert.match(await message.innerText(), /发送中/);
    if (!turn) await shot(page, 'ux5-sending');
    await message.evaluate(node => { node.dataset.same = 'yes'; });
    const before = await message.boundingBox();
    assert.equal(await input.inputValue(), '');
    assert.equal(await banners(pane), 0);
    await answered(pane, turn + 1);
    await pane.locator('.chat-working').waitFor({ state: 'detached' });
    assert.equal(await message.locator('.chat-outgoing').count(), 0);
    assert.equal(await message.getAttribute('data-same'), 'yes', 'the row was not replaced by another');
    // The same height is not always measured the same to the last digit.
    assert.ok(Math.abs((await message.boundingBox()).height - before.height) < 0.1, 'nor changed its height');
    const { counts, first, frame } = await rowsSeen(page);
    assert.deepEqual(counts.filter((count, index) => index || count), [1], 'never gone, never twice');
    assert.ok(frame <= 2, `shown in frame ${frame}`);
    times.push(Math.round(first));
    assert.equal(await stored(session, text), 1);
  }
  // Another program on the machine only ever adds to a time: the fastest is the page's own.
  assert.ok(Math.min(...times) < 100, `shown after ${times.join(', ')} ms`);
  assert.deepEqual(unexpected(), []);
});

test('the first message of a conversation takes the place of the welcome', async () => {
  const { page, pane, input } = await open();
  await page.route(SEND, async route => { await wait(1000); await route.continue(); });
  await sendMessage(page, 'chat', 'first words');
  await mine(pane, 'first words').waitFor({ timeout: 800 });
  assert.equal(await pane.locator('.chat-welcome').count(), 0);
  assert.equal(await input.evaluate(node => node === document.activeElement), true);
  await answered(pane);
});

test('on a phone, in either language, the mark fits beside the widest message', async () => {
  const session = await newSession('phone');
  await setLayout(browser.api, paneFor('chat', session));
  for (const [locale, words] of [['zh-CN', /发送中/], ['en', /Sending…/]]) {
    const context = await browser.browser.newContext({ viewport: { width: 360, height: 740 }, isMobile: true, hasTouch: true });
    try {
      await context.addCookies(await browser.context.cookies());
      await context.addInitScript(locale => localStorage.setItem('tendly.locale', locale), locale);
      const page = await context.newPage();
      await page.goto(gateway.base);
      await page.route(SEND, route => wait(700).then(() => route.fulfill({ status: 400, json: { error: 'Refused by the test' } })));
      await page.locator('textarea[data-pane-input]').fill('A message long enough to take all the width that a phone has for one, and more');
      await page.locator('button.chat-send:not([disabled])').tap();
      const mark = page.locator('.chat-outgoing.is-sending');
      await mark.waitFor();
      assert.match(await mark.innerText(), words);
      const [{ left, right }, room, bubble] = await mark.evaluate(node => [node, node.closest('.chat-row'), node.closest('.chat-message')].map(part => part.getBoundingClientRect().toJSON()));
      assert.ok(left >= room.left && right <= bubble.left + 1, `${left}–${right} between ${room.left} and ${bubble.left}`);
      await shot(page, `ux5-phone-${locale}`);
      await page.locator('.chat-outgoing.is-failed').waitFor();
      await shot(page, `ux5-phone-${locale}-400`);
    } finally { await context.close(); }
  }
});

test('a refused message says so beside itself, once, and its words are back in the box', async () => {
  const { session, page, pane, input } = await open();
  await page.route(SEND, route => route.fulfill({ status: 400, json: { error: 'Refused by the test' } }), { times: 1 });
  await sendMessage(page, 'chat', 'try this');
  const failed = mine(pane, 'try this').locator('.chat-outgoing.is-failed');
  await failed.waitFor();
  assert.match(await failed.innerText(), /没有发出：Refused by the test/);
  assert.equal(await page.getByText('Refused by the test').count(), 1);
  assert.equal(await banners(pane), 0);
  assert.equal(await input.inputValue(), 'try this');
  await shot(page, 'ux5-400');
  await input.press('Enter');
  await answered(pane);
  assert.equal(await mine(pane, 'try this').count(), 1);
  assert.equal(await failed.count(), 0);
  assert.equal(await stored(session, 'try this'), 1);

  // One that is given up on can be put away.
  await page.route(SEND, route => route.fulfill({ status: 400, json: { error: 'Refused by the test' } }), { times: 1 });
  await sendMessage(page, 'chat', 'never mind');
  await mine(pane, 'never mind').locator('.chat-outgoing-dismiss').click();
  assert.equal(await mine(pane, 'never mind').count(), 0);
  assert.equal(await input.inputValue(), 'never mind');
  assert.deepEqual(unexpected(), []);
});

for (const [name, refuse] of [
  ['a server error', route => route.fulfill({ status: 500, json: { error: 'Broken by the test' } })],
  ['a lost connection', route => route.abort('connectionfailed')],
]) {
  test(`${name}: the message may have been sent, says so, and is not sent again by itself`, async () => {
    const { session, page, pane, input } = await open();
    let tries = 0, broken = true;
    await page.route(SEND, route => { tries++; return broken ? refuse(route) : route.continue(); });
    await sendMessage(page, 'chat', 'perhaps');
    const unknown = mine(pane, 'perhaps').locator('.chat-outgoing.is-unknown');
    await unknown.waitFor();
    assert.match(await unknown.innerText(), /可能已发出/);
    assert.equal(await banners(pane), 0);
    assert.equal(await input.inputValue(), '', 'its words stay with it: from the box they would go as another message');
    await shot(page, name === 'a server error' ? 'ux5-500' : 'ux5-offline');
    // Neither Enter, time nor a refresh sends it once more.
    await input.press('Enter');
    await unknown.locator('button').first().click();
    await wait(1500);
    assert.equal(tries, 1);
    assert.equal(await mine(pane, 'perhaps').count(), 1);
    assert.equal(await stored(session, 'perhaps'), 0);
    // By hand it is the same request.
    broken = false;
    await unknown.locator('button').nth(1).click();
    await answered(pane);
    assert.equal(tries, 2);
    assert.equal(await mine(pane, 'perhaps').count(), 1);
    assert.equal(await pane.locator('.chat-outgoing').count(), 0);
    assert.equal(await input.inputValue(), '');
    assert.equal(await stored(session, 'perhaps'), 1);
    assert.deepEqual(unexpected().filter(error => !/ERR_/.test(error)), []);
  });
}

test('a message that did arrive, whatever the answer said, is simply sent', async () => {
  const { session, page, pane, input } = await open();
  await page.route(SEND, async route => { await route.fetch(); await wait(300); await route.fulfill({ status: 500, json: { error: 'Broken by the test' } }); }, { times: 1 });
  await sendMessage(page, 'chat', 'got there');
  await answered(pane);
  await wait(500);
  assert.equal(await mine(pane, 'got there').count(), 1);
  assert.equal(await pane.locator('.chat-outgoing').count(), 0);
  assert.equal(await banners(pane), 0);
  assert.equal(await input.inputValue(), '');
  assert.equal(await stored(session, 'got there'), 1);
});

test('going to another conversation and back, or reloading, shows what is true by then', async () => {
  const [one, two] = [await newSession('first'), await newSession('second')];
  await setLayout(browser.api, { type: 'stack', kind: 'stack', id: 'tabs', panes: [paneFor('one', one), paneFor('two', two)], activePaneId: 'one' });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const first = page.locator('[data-pane-id="one"]'), second = page.locator('[data-pane-id="two"]');
  const show = async (id, pane) => { await page.locator(`[data-pane-tab-id="${id}"]`).click(); await pane.locator('textarea[data-pane-input]').waitFor(); };
  let answer;
  await page.route(SEND, route => answer(route));

  // Sent while it was away.
  answer = async route => { await wait(1200); await route.continue(); };
  await sendMessage(page, 'one', 'on its way');
  await mine(first, 'on its way').locator('.is-sending').waitFor();
  await show('two', second);
  await show('one', first);
  assert.equal(await mine(first, 'on its way').count(), 1, 'still shown');
  await show('two', second);
  await wait(1500);
  await show('one', first);
  await answered(first);
  assert.equal(await mine(first, 'on its way').count(), 1);
  assert.equal(await first.locator('.chat-outgoing').count(), 0);

  // Refused while it was away: said on coming back.
  answer = async route => { await wait(800); await route.fulfill({ status: 400, json: { error: 'Refused by the test' } }); };
  await sendMessage(page, 'one', 'turned down');
  await show('two', second);
  await wait(1200);
  assert.equal(await page.getByText('Refused by the test').count(), 0);
  await show('one', first);
  await mine(first, 'turned down').locator('.is-failed').waitFor();
  assert.equal(await first.locator('textarea[data-pane-input]').inputValue(), 'turned down');

  // Reloaded: only what the server has.
  await page.reload();
  // The tab shown last is saved a moment after it is chosen.
  await show('one', first);
  await answered(first);
  assert.equal(await mine(first, 'on its way').count(), 1);
  assert.equal(await mine(first, 'turned down').count(), 0);
  // Reloaded while it is being sent, and received all the same.
  answer = async route => { await route.fetch(); await wait(3000); await route.abort().catch(() => {}); };
  await sendMessage(page, 'one', 'reloaded');
  await until(async () => (await stored(one, 'reloaded')) === 1, 5000, 'the server to have it');
  await page.reload();
  await show('one', first);
  await mine(first, 'reloaded').waitFor();
  await answered(first, 1);
  assert.equal(await mine(first, 'reloaded').count(), 1);
  assert.equal(await first.locator('.chat-outgoing').count(), 0);
});

test('a file goes with the message from the start, and comes back with it', async () => {
  const { session, page, pane, input } = await open();
  const file = join(gateway.home, 'dot.png');
  await writeFile(file, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64'));
  await pane.locator('input[type=file]').setInputFiles(file);
  await pane.locator('.chat-attachments li').waitFor();
  let refuse = true;
  await page.route(SEND, async route => { await wait(700); if (refuse) await route.fulfill({ status: 400, json: { error: 'Refused by the test' } }); else await route.continue(); });
  await sendMessage(page, 'chat', 'look at this');
  await mine(pane, 'look at this').locator('.is-sending').waitFor();
  assert.equal(await mine(pane, 'look at this').locator('.chat-attached-images img').count(), 1);
  assert.equal(await pane.locator('.chat-attachments li').count(), 0);
  await mine(pane, 'look at this').locator('.is-failed').waitFor();
  assert.equal(await pane.locator('.chat-attachments li').count(), 1);
  assert.equal(await input.inputValue(), 'look at this');
  refuse = false;
  await input.press('Enter');
  await answered(pane);
  assert.equal(await mine(pane, 'look at this').count(), 1);
  assert.equal(await mine(pane, 'look at this').locator('.chat-attached-images img').count(), 1);
  assert.equal((await browser.api(`/sessions/${session.id}/conversation`)).events.filter(event => event.type === 'message' && event.role === 'user').length, 1);
});

test('steering shows at once and a refused steer waits in the queue; a queued message shows as it goes out', async () => {
  const { session, page, pane, input } = await open();
  await sendMessage(page, 'chat', 'hold');
  await pane.locator('.chat-stop').waitFor();
  let answer = async route => { await wait(500); await route.fulfill({ status: 409, json: { error: 'Refused by the test' } }); };
  await page.route(SEND, route => answer(route));
  await input.fill('later on');
  await input.press('Enter');
  await mine(pane, 'later on').locator('.is-sending').waitFor();
  await pane.locator('.chat-queued').filter({ hasText: 'later on' }).waitFor();
  assert.equal(await mine(pane, 'later on').count(), 0, 'it is in the queue, not in both');

  answer = async route => { await wait(700); await route.continue(); };
  await watchRows(page, 'join');
  await input.fill('join');
  await input.press('Enter');
  await mine(pane, 'join').locator('.is-sending').waitFor();
  // The turn takes it in and ends, which lets the queue go.
  await mine(pane, 'later on').locator('.is-sending').waitFor({ timeout: 10000 });
  assert.equal(await pane.locator('.chat-queued').count(), 0);
  await until(async () => (await stored(session, 'later on')) === 1, 10000, 'the queued message');
  await until(async () => (await pane.locator('.chat-outgoing').count()) === 0, 5000, 'nothing left on its way');
  for (const text of ['join', 'later on']) assert.equal(await mine(pane, text).count(), 1, text);
  assert.deepEqual((await rowsSeen(page)).counts.filter((count, index) => index || count), [1]);
});

test('a message the server holds for later says so beside itself', async () => {
  const { page, pane } = await open();
  await page.route(SEND, route => route.fulfill({ status: 202, json: { accepted: true, id: route.request().postDataJSON().id, delivery: 'queued' } }));
  await sendMessage(page, 'chat', 'when you can');
  await mine(pane, 'when you can').getByText('已排队，将在下一轮发送。').waitFor();
  assert.equal(await banners(pane), 0);
});

test('in the super agent\'s pane it shows at once too, and its receipts are what they were', async () => {
  const profile = await browser.api('/endpoint-profiles', { name: 'brain', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  const brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
  await setLayout(browser.api, { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('.orch-chat'), input = pane.locator('[data-pane-input]');
  let answer = async route => { await wait(1000); await route.continue(); };
  await page.route(SEND, route => answer(route));
  const say = async text => { await input.click(); await page.keyboard.type(text); await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').waitFor(); await page.keyboard.press('Enter'); };
  await say('plan it');
  await mine(pane, 'plan it').locator('.is-sending').waitFor({ timeout: 900 });
  await shot(page, 'ux5-super-agent');
  await answered(pane);
  await mine(pane, 'plan it').locator('.chat-sent-state.is-delivered, .chat-sent-state.is-steered').waitFor();
  assert.equal(await mine(pane, 'plan it').count(), 1);
  assert.equal(await pane.locator('.chat-outgoing').count(), 0);
  // Refused, it does not stay in the conversation: the toast says why (docs/super-agent.md).
  answer = route => route.fulfill({ status: 400, json: { error: 'Refused by the test' } });
  await say('refuse it');
  await pane.locator('.chat-delivery-toast').filter({ hasText: 'Refused by the test' }).waitFor();
  assert.equal(await mine(pane, 'refuse it').count(), 0);
  assert.match(await input.innerText(), /refuse it/);
  assert.equal(await banners(pane), 0);
});

test('a long conversation follows its end as before, and sending goes there', async () => {
  const { session, page, pane, input } = await open();
  for (let turn = 0; turn < 6; turn++) { await sendMessage(page, 'chat', 'seed'); await pane.getByText(`That is all for turn ${turn + 1}`).waitFor(); }
  const timeline = pane.locator('.chat-timeline');
  const gap = () => timeline.evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight);
  await page.route(SEND, async route => { await wait(1000); await route.continue(); });
  await until(async () => (await gap()) < 2, 3000, 'the view at its end');
  await sendMessage(page, 'chat', 'at the end');
  await mine(pane, 'at the end').locator('.is-sending').waitFor();
  await until(async () => (await gap()) < 2, 1000, 'the view to follow');
  await pane.locator('.chat-message.assistant').filter({ hasText: 'Hello 🦊' }).waitFor();
  await until(async () => (await gap()) < 2, 3000, 'the view to follow the reply');
  // Reading further up, what the person sends themselves takes them to it.
  await timeline.hover();
  await page.mouse.wheel(0, -2500);
  await until(async () => (await gap()) > 1000, 3000, 'the view further up');
  await input.fill('from up here');
  await input.press('Enter');
  await mine(pane, 'from up here').locator('.is-sending').waitFor();
  await until(async () => (await gap()) < 2, 1000, 'the view at the message');
  // One that goes out from the queue does not: see scroll-follow.e2e.mjs for the reply itself.
  assert.equal(await stored(session, 'at the end'), 1);
  assert.deepEqual(unexpected(), []);
});
