// Reading back while a reply streams: however the person scrolls up (wheel,
// a trackpad's single pixels, PageUp, the scrollbar, a finger), the view stops
// following at once and stays where they left it while the reply grows; back
// at the bottom, by hand or by the button, it follows again. In a plain
// conversation and in the super agent's. One that fits is shown whole.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, afterEach, before, test } from 'node:test';
import { openBrowser, paneFor, sendMessage, setLayout, startGateway, until } from './harness.mjs';

let gateway, browser, workspace, profile;
const started = [];
before(async () => {
  gateway = await startGateway();
  // With scrollbars, which headless Chrome hides: one is dragged below.
  browser = await openBrowser(gateway, { width: 1400, height: 900 }, { launch: { ignoreDefaultArgs: ['--hide-scrollbars'] } });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  profile = await browser.api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  // No network: the page is told there are no models to list.
  await browser.context.route(`**/api/endpoint-profiles/${profile.id}/models`, route => route.fulfill({ json: { models: [] } }));
});
afterEach(async () => {
  await browser.reset();
  // A reply still streaming would slow the next test down.
  for (const session of started.splice(0)) await browser.api(`/sessions/${session.id}/stop`, {}).catch(() => {});
});
after(async () => { await browser?.close(); await gateway?.stop(); });

const wait = ms => new Promise(done => setTimeout(done, ms));
const newSession = () => browser.api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: 'scroll e2e', interaction_mode: 'structured', endpoint_profile_id: profile.id });
async function say(session, content) {
  if (!started.includes(session)) started.push(session);
  const id = randomUUID();
  await browser.api(`/sessions/${session.id}/conversation/message`, { id, content, configuration_revision: 0 });
  return id;
}
async function turnDone(session, id) {
  await until(async () => (await browser.api(`/sessions/${session.id}/conversation`)).events.some(event => event.type === 'turn' && event.id === id && event.status === 'completed'), 15000, 'the turn to end');
}
/** Where the view stands: whether it follows, and where the row at its top sits (rows above may be re-measured, which moves scrollTop but not what is read). */
const look = timeline => timeline.evaluate(element => {
  const top = element.getBoundingClientRect().top;
  const row = [...element.querySelectorAll('.chat-row')].find(item => item.getBoundingClientRect().bottom > top + 1);
  return {
    gap: element.scrollHeight - element.scrollTop - element.clientHeight,
    height: element.scrollHeight,
    row: row?.dataset.index,
    at: row ? row.getBoundingClientRect().top - top : 0,
    follows: !element.closest('.chat-pane').querySelector('.chat-latest'),
  };
});

/** Scrolls up in every way while the reply streaming in `pane` grows, and says what went wrong. */
async function readBack(page, pane) {
  const timeline = pane.locator('.chat-timeline'), box = await timeline.boundingBox();
  const cdp = await browser.context.newCDPSession(page);
  const x = box.x + box.width / 2, y = box.y + 150;
  const following = () => until(async () => { const now = await look(timeline); return now.follows && now.gap < 60; }, 3000, 'the view to follow');
  const steps = async (count, delta) => { for (let i = 0; i < count; i++) { await page.mouse.wheel(0, delta); await wait(16); } };
  const ways = {
    wheel: () => page.mouse.wheel(0, -300),
    'wheel again': () => page.mouse.wheel(0, -120),
    'trackpad, a pixel at a time': () => steps(20, -1),
    PageUp: async () => { await page.mouse.click(x, y); await page.keyboard.press('PageUp'); },
    'Shift+Space': async () => { await page.mouse.click(x, y); await page.keyboard.press('Shift+Space'); },
    scrollbar: async () => {
      const at = box.x + box.width - 5, from = box.y + box.height - 25;
      await page.mouse.move(at, from); await page.mouse.down();
      await wait(700); // held a while before it is moved
      for (let i = 1; i <= 8; i++) { await page.mouse.move(at, from - i * 5); await wait(30); }
      await page.mouse.up();
    },
    touch: () => cdp.send('Input.synthesizeScrollGesture', { x, y, yDistance: 150, speed: 600, gestureSourceType: 'touch' }),
  };
  const wrong = [];
  let byHand = false;
  for (const [name, scrollUp] of Object.entries(ways)) {
    await following();
    await page.mouse.move(x, y);
    await scrollUp();
    await wait(300); // a key's scroll is animated
    const left = await look(timeline);
    await until(async () => (await look(timeline)).height >= left.height + 40, 5000, `the reply to grow (${name})`);
    const later = await look(timeline);
    if (left.follows || later.follows) wrong.push(`${name}: pulled back to the bottom`);
    else if (left.row !== later.row || Math.abs(left.at - later.at) > 2) wrong.push(`${name}: moved from row ${left.row} at ${left.at} to ${later.row} at ${later.at}`);
    if (later.follows) continue;
    // Back to the bottom: with the wheel one time, with the button the next.
    byHand = !byHand;
    if (byHand) { await page.mouse.move(x, y); await page.mouse.wheel(0, 5000); }
    else await pane.locator('.chat-latest').click();
  }
  await following();
  const settled = await look(timeline);
  await until(async () => (await look(timeline)).height >= settled.height + 40, 5000, 'the reply to grow');
  await following();
  return wrong;
}

test('scrolling up while a reply streams keeps the place, and the bottom follows again', async () => {
  const session = await newSession();
  await setLayout(browser.api, paneFor('chat', session));
  await turnDone(session, await say(session, 'seed'));
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('[data-pane-id="chat"]');
  await pane.getByText('That is all for turn 1').waitFor();
  await say(session, 'stream:4000');
  await pane.getByText('word200 ').first().waitFor();
  assert.deepEqual(await readBack(page, pane), []);
  assert.deepEqual(browser.errors, []);
});

test("the super agent's conversation keeps the place too", async () => {
  const brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
  await turnDone(brain, await say(brain, 'seed'));
  await setLayout(browser.api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('[data-pane-id="orchestrator"]');
  await pane.getByText('That is all for turn 1').waitFor();
  await say(brain, 'stream:4000');
  await pane.getByText('word200 ').first().waitFor();
  assert.deepEqual(await readBack(page, pane), []);
  assert.deepEqual(browser.errors, []);
});

test('earlier history read in while a reply streams leaves the view where it was', async () => {
  const session = await newSession();
  // Enough turns that the latest page (1000 events) no longer holds the first.
  for (let turn = 0; turn < 80; turn++) await turnDone(session, await say(session, 'seed'));
  await setLayout(browser.api, paneFor('chat', session));
  const page = await browser.newPage();
  // The older page is held back until the view is at rest.
  let asked = 0, release;
  const held = new Promise(done => { release = done; });
  await page.route(/\/conversation\?before=/, async route => { asked++; await held; await route.continue(); });
  await page.goto(gateway.base);
  const timeline = page.locator('[data-pane-id="chat"] .chat-timeline'), box = await timeline.boundingBox();
  await timeline.getByText('That is all for turn 80').waitFor();
  await say(session, 'stream:4000');
  await page.mouse.move(box.x + box.width / 2, box.y + 150);
  await until(async () => { if (!asked) await page.mouse.wheel(0, -4000); return asked > 0; }, 30000, 'the older page to be asked for');
  await wait(500);
  const place = () => timeline.evaluate(element => {
    const top = element.getBoundingClientRect().top;
    return [...element.querySelectorAll('h2')].map(item => ({ text: item.textContent, at: item.getBoundingClientRect().top - top })).filter(item => item.at > -600 && item.at < 1200);
  });
  const before = await place(), { height } = await look(timeline);
  assert.ok(before.length, 'a heading is near the view');
  release();
  await until(async () => (await look(timeline)).height > height + 2000, 10000, 'the older page to be shown');
  await wait(300);
  const now = (await place()).find(item => item.text === before[0].text);
  // The line that says more is loading goes with the last page: its 28px may show.
  assert.ok(now && Math.abs(now.at - before[0].at) <= 30, `${JSON.stringify(before[0])} is now at ${now?.at}`);
  assert.equal((await look(timeline)).follows, false);
  assert.deepEqual(browser.errors, []);
});

test('a conversation that fits on the screen shows its first message, though nothing ever scrolls', async () => {
  const session = await newSession();
  await setLayout(browser.api, paneFor('chat', session));
  const page = await browser.newPage();
  await page.setViewportSize({ width: 1400, height: 1800 });
  await page.goto(gateway.base);
  const asked = page.locator('[data-pane-id="chat"] article.chat-message.user');
  const failures = page.locator('[data-pane-id="chat"] .chat-timeline .chat-failure');
  for (let turn = 1; turn <= 6; turn++) {
    await sendMessage(page, 'chat', 'fail-401');
    await failures.nth(turn - 1).waitFor({ timeout: 8000 });
    assert.equal(await asked.count(), turn, `every message, after turn ${turn}`);
  }
  await page.reload();
  await failures.nth(5).waitFor({ timeout: 8000 });
  assert.equal(await asked.count(), 6, 'and after a reload');
});
