// Scrolling up a long conversation just opened: its messages have not been
// seen yet, and none of them nudges what is read, or the scrollbar's thumb,
// as it comes into view. With a wheel, a flick, the scrollbar and the keys, on
// a desktop and on a phone. Measuring them moves nothing either.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, before, test } from 'node:test';
import { createSession, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

const TURNS = 24;
let gateway, desktop, phone;
before(async () => {
  gateway = await startGateway();
  // With scrollbars, which headless Chrome hides: one is dragged below.
  desktop = await openBrowser(gateway, { width: 1200, height: 820 }, { launch: { ignoreDefaultArgs: ['--hide-scrollbars'] } });
  phone = await openBrowser(gateway, { width: 390, height: 844 }, { context: { hasTouch: true, isMobile: true } });
  const { api } = desktop, workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const session = await createSession(api, workspace.id, { provider: 'claude_code', title: 'long', interaction_mode: 'structured' });
  for (let turn = 1; turn <= TURNS; turn++) {
    const id = randomUUID();
    // Every other question is long, and in Chinese: a height no rule of thumb gets right.
    const content = turn % 2 ? 'seed' : `第 ${turn} 个问题：${'这一段比较长，用来看没有见过的消息会不会把正在读的内容顶动。\n\n'.repeat((turn % 5) + 2)}`;
    await api(`/sessions/${session.id}/conversation/message`, { id, content, configuration_revision: 0 });
    await until(async () => (await api(`/sessions/${session.id}/conversation`)).events.some(event => event.type === 'turn' && event.id === id && event.status === 'completed'), 20000, `turn ${turn}`);
  }
  await setLayout(api, paneFor('chat', session));
});
after(async () => { await desktop?.close(); await phone?.close(); await gateway?.stop(); });

async function open(browser) {
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const timeline = page.locator('.chat-timeline');
  await timeline.locator(`.chat-row`).first().waitFor();
  await until(() => timeline.evaluate(el => el.scrollTop > 0 && el.scrollHeight - el.scrollTop - el.clientHeight < 2), 10000, 'the newest message');
  return { page, timeline, box: await timeline.boundingBox() };
}
/** Nothing has been added to the conversation, seen or not, for a second. */
const settled = timeline => timeline.evaluate(el => new Promise(done => {
  let timer;
  const again = () => { clearTimeout(timer); timer = setTimeout(() => { seen.disconnect(); done(); }, 1200); };
  const seen = new MutationObserver(again);
  seen.observe(el, { childList: true, subtree: true });
  again();
}));
/** After each frame: the scroll position, and where every row in the page is. */
const record = timeline => timeline.evaluate(el => {
  const log = [], channel = new MessageChannel();
  window.recorded = { log, on: true };
  channel.port1.onmessage = () => {
    const top = el.getBoundingClientRect().top, rows = {};
    for (const row of el.querySelectorAll('.chat-row')) rows[row.dataset.index] = row.getBoundingClientRect().top - top;
    log.push({ at: el.scrollTop, rows, height: el.clientHeight });
    if (window.recorded.on) requestAnimationFrame(() => channel.port2.postMessage(0));
  };
  requestAnimationFrame(() => channel.port2.postMessage(0));
});
/** How far what is read went, and each frame in which it and the scroll position went different ways. */
async function played(page) {
  const log = await page.evaluate(() => { window.recorded.on = false; return window.recorded.log; });
  const nudges = [];
  let travel = 0;
  for (let i = 1; i < log.length; i++) {
    const { rows, at, height } = log[i], last = log[i - 1];
    const moves = Object.keys(rows).filter(index => index in last.rows && rows[index] < height).map(index => rows[index] - last.rows[index]);
    if (!moves.length) { nudges.push(`frame ${i}: no row stayed`); continue; }
    const moved = moves.at(-1), scrolled = last.at - at;
    travel += moved;
    if (Math.abs(moved - scrolled) > 1.5) nudges.push(`frame ${i}: the view went ${Math.round(moved)}px, the scroll position ${Math.round(scrolled)}px`);
    if (Math.max(...moves) - Math.min(...moves) > 1.5) nudges.push(`frame ${i}: rows moved apart`);
  }
  return { travel, nudges };
}

const wait = ms => new Promise(done => setTimeout(done, ms));
const flick = async ({ page, box }) => {
  const cdp = await page.context().newCDPSession(page);
  for (let i = 0; i < 4; i++)
    await cdp.send('Input.synthesizeScrollGesture', { x: box.x + box.width / 2, y: box.y + 150, yDistance: 420, speed: 3000, preventFling: false, gestureSourceType: 'touch' });
};
const WAYS = [
  ['a wheel', () => desktop, async ({ page }) => { for (let i = 0; i < 70; i++) { await page.mouse.wheel(0, -60); await wait(16); } }],
  ['PageUp', () => desktop, async ({ page, timeline }) => { await timeline.focus(); for (let i = 0; i < 7; i++) { await page.keyboard.press('PageUp'); await wait(300); } }],
  ['the scrollbar', () => desktop, async ({ page, box }) => {
    const x = box.x + box.width - 5, y = box.y + box.height - 40;
    await page.mouse.move(x, y); await page.mouse.down();
    for (let i = 1; i <= 50; i++) { await page.mouse.move(x, y - i * 4); await wait(20); }
    await page.mouse.up();
  }],
  ['a flick on a phone', () => phone, flick],
];
for (const [name, browser, scroll] of WAYS)
  test(`${name} up a conversation just opened moves it by just that much`, async t => {
    const view = await open(browser());
    t.after(() => view.page.close());
    await settled(view.timeline);
    await view.page.mouse.move(view.box.x + view.box.width / 2, view.box.y + 150);
    await record(view.timeline);
    await scroll(view);
    await wait(500);
    const { travel, nudges } = await played(view.page);
    assert.ok(travel > 1200, `went up ${travel}px`);
    assert.deepEqual(nudges, []);
  });

test('messages measured before they are seen move nothing that is', async t => {
  const { page, timeline } = await open(desktop);
  t.after(() => page.close());
  // Read further up, with everything around it still unseen.
  await timeline.hover();
  await page.mouse.wheel(0, -4000);
  await wait(100);
  await record(timeline);
  await settled(timeline);
  const { log } = await page.evaluate(() => { window.recorded.on = false; return window.recorded; });
  const last = log.at(-1).rows, first = log.find(({ rows }) => Object.keys(rows).some(index => index in last)).rows;
  const shown = Object.keys(last).filter(index => index in first && last[index] > -200 && last[index] < 820);
  assert.ok(shown.length, 'the same rows are shown');
  for (const index of shown) assert.ok(Math.abs(last[index] - first[index]) < 2, `row ${index} went from ${first[index]} to ${last[index]}`);
  assert.ok(await page.locator('.chat-latest').isVisible(), 'and the view does not follow the newest again');
  assert.equal(await page.locator('.chat-gauge').count(), 0, 'and nothing of it stays in the page');
  assert.deepEqual(desktop.errors, []);
});
