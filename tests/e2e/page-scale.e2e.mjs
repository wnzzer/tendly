// No gesture zooms the page: a trackpad's pinch, Ctrl with the wheel, two
// fingers on a phone. The type stays the size it was too. Everything that
// scrolls goes on scrolling, and the browser's own zoom keys are left to it.
// The gestures are the browser's own (CDP), not events made up in the page.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, before, test } from 'node:test';
import { openBrowser, paneFor, row, setLayout, startGateway, until } from './harness.mjs';

let gateway, browser, chat;
before(async () => {
  gateway = await startGateway({ env: () => ({ TENDLY_SHELL: '/bin/sh' }) });
  browser = await openBrowser(gateway, { width: 1440, height: 900 });
  const { api } = browser;
  const workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const profile = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  chat = await api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: 'Chat', interaction_mode: 'structured', endpoint_profile_id: profile.id });
  const terminal = await api(`/workspaces/${workspace.id}/sessions`, { provider: 'terminal', title: 'Shell' });
  await api(`/sessions/${terminal.id}/start`, {});
  for (let turn = 0; turn < 25; turn++) {
    const id = randomUUID();
    await api(`/sessions/${chat.id}/conversation/message`, { id, content: 'seed', configuration_revision: 0 });
    await until(async () => (await api(`/sessions/${chat.id}/conversation`)).events.some(event => event.type === 'turn' && event.id === id && event.status === 'completed'), 15000, 'a turn to end');
  }
  await setLayout(api, row(paneFor('chat', chat), paneFor('shell', terminal)));
});
after(async () => { await browser?.close(); await gateway?.stop(); });

const look = page => page.evaluate(() => ({
  scale: visualViewport.scale, ratio: devicePixelRatio, width: innerWidth,
  text: getComputedStyle(document.documentElement).getPropertyValue('--text-scale').trim(),
  stored: localStorage.getItem('tendly.text-scale'),
}));
// A phone shows its one pane without the canvas around it.
const timelineOf = page => page.locator('.chat-timeline');
const middle = async locator => { const box = await locator.boundingBox(); return { x: Math.round(box.x + box.width / 2), y: Math.round(box.y + box.height / 2) }; };
const top = locator => locator.evaluate(element => element.scrollTop);
// Where the last message is on the screen. Not the scroll offset: rows above the
// view are measured while the page idles, and it changes with nothing moving.
const seen = locator => locator.locator('.chat-row').last().evaluate(element => Math.round(element.getBoundingClientRect().bottom));
const longChat = page => until(() => timelineOf(page).evaluate(element => element.scrollHeight > element.clientHeight * 1.5 && element.scrollTop > 0), 15000, 'a conversation longer than its pane');

test('a trackpad pinch and Ctrl with the wheel leave the page as it is, and the wheel scrolls', async () => {
  const page = await browser.newPage();
  await page.goto(gateway.base);
  await longChat(page);
  const cdp = await browser.context.newCDPSession(page);
  const timeline = timelineOf(page), shell = page.locator('[data-pane-id="shell"] .terminal-host');
  await until(async () => /[$#%]/.test(await shell.innerText()), 15000, 'the shell');
  const before = await look(page);
  assert.equal(before.scale, 1);

  for (const [what, target] of Object.entries({ chat: timeline, terminal: shell, sidebar: page.locator('aside').first() })) {
    const { x, y } = await middle(target);
    // It follows its end by small steps at first; what a pinch does is told only once it rests.
    if (what === 'chat') {
      let last;
      await until(async () => { const now = await seen(timeline), rests = now === last; last = now; await page.waitForTimeout(rests ? 0 : 400); return rests; }, 10000, 'the conversation to rest');
    }
    const held = what === 'chat' ? await seen(timeline) : undefined;
    // Looked at after each: one out and one in would end where they began.
    for (const gestureSourceType of ['mouse', 'touch']) for (const scaleFactor of [2, 0.5]) {
      await cdp.send('Input.synthesizePinchGesture', { x, y, scaleFactor, gestureSourceType });
      assert.deepEqual(await look(page), before, `${gestureSourceType} pinch by ${scaleFactor} over the ${what}`);
    }
    await page.mouse.move(x, y);
    await page.keyboard.down('Control');
    for (const delta of [-120, -120, 120]) await page.mouse.wheel(0, delta);
    await page.keyboard.up('Control');
    await page.waitForTimeout(200);
    assert.deepEqual(await look(page), before, `over the ${what}`);
    if (held !== undefined) {
      assert.equal(await seen(timeline), held, 'a pinch does not scroll');
      assert.equal(await page.locator('[data-pane-id="chat"] .chat-latest').count(), 0, 'nor does it stop the view following');
    }
  }

  // The wheel: up the conversation, which stops following; back down, it follows.
  await page.mouse.move(...Object.values(await middle(timeline)));
  const end = await top(timeline);
  await page.mouse.wheel(0, -600);
  await until(async () => await top(timeline) < end - 300, 3000, 'the conversation to scroll');
  await page.locator('[data-pane-id="chat"] .chat-latest').waitFor();
  await page.mouse.wheel(0, 5000);
  await page.locator('[data-pane-id="chat"] .chat-latest').waitFor({ state: 'hidden' });
  // Sideways, in something wide.
  await timeline.evaluate(element => {
    const wide = Object.assign(document.createElement('div'), { id: 'wide' });
    wide.style.cssText = 'position:absolute;z-index:9;top:40px;left:0;width:200px;height:60px;overflow-x:auto';
    wide.innerHTML = '<div style="width:2000px;height:40px"></div>';
    element.parentElement.append(wide);
  });
  await page.mouse.move(...Object.values(await middle(page.locator('#wide'))));
  await page.mouse.wheel(300, 0);
  await until(() => page.locator('#wide').evaluate(element => element.scrollLeft >= 200), 3000, 'the wide block to scroll sideways');
  // The terminal's scrollback.
  await shell.click();
  await page.keyboard.type('seq 1 400'); await page.keyboard.press('Enter');
  await until(async () => /\b400\b/.test(await shell.innerText()), 10000, 'the numbers');
  const scrollback = shell.locator('.has-scrollback');
  const last = await top(scrollback);
  await page.mouse.wheel(0, -2000);
  await until(async () => await top(scrollback) < last - 1000, 3000, 'the terminal to scroll back');

  // The browser's zoom keys reach it: nobody refuses them.
  await page.mouse.click(...Object.values(await middle(timeline)));
  await page.evaluate(() => { window.refused = []; window.addEventListener('keydown', event => setTimeout(() => event.defaultPrevented && refused.push(event.key))); });
  for (const modifier of ['Control', 'Meta']) for (const key of ['Equal', 'Minus', 'Digit0']) await page.keyboard.press(`${modifier}+${key}`);
  await page.waitForTimeout(50);
  assert.deepEqual(await page.evaluate(() => refused), []);
});

test('two fingers on a phone change neither the scale nor the text size, and one scrolls', async () => {
  // A phone shows one pane: the conversation.
  await setLayout(browser.api, paneFor('chat', chat));
  const context = await browser.browser.newContext({ viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2, locale: 'zh-CN' });
  try {
    await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
    const page = await context.newPage();
    await page.goto(gateway.base);
    await longChat(page);
    const cdp = await context.newCDPSession(page);
    const before = await look(page);
    assert.deepEqual([before.scale, before.width], [1, 390]);
    const { x, y } = await middle(timelineOf(page));
    for (const scaleFactor of [2.5, 0.4]) {
      await cdp.send('Input.synthesizePinchGesture', { x, y, scaleFactor, gestureSourceType: 'touch' });
      assert.deepEqual(await look(page), before, `a pinch by ${scaleFactor}`);
    }
    // And by hand: the fingers down one after the other, as they land.
    const touch = (type, ...points) => cdp.send('Input.dispatchTouchEvent', { type, touchPoints: points.map(([dx, id]) => ({ x: x + dx, y, id })) });
    await touch('touchStart', [-30, 0]);
    await touch('touchStart', [-30, 0], [30, 1]);
    for (let spread = 40; spread <= 160; spread += 20) await touch('touchMove', [-spread, 0], [spread, 1]);
    await touch('touchEnd');
    await page.waitForTimeout(300);
    assert.deepEqual(await look(page), before);
    assert.equal(await page.locator('.chat-latest').count(), 0, 'a pinch does not stop the view following');

    const end = await top(timelineOf(page));
    await cdp.send('Input.synthesizeScrollGesture', { x, y, yDistance: 300, gestureSourceType: 'touch' });
    await until(async () => await top(timelineOf(page)) < end - 150, 3000, 'one finger to scroll the conversation');

    // Text size in Settings still works, and is the one thing that changes it.
    await page.evaluate(() => localStorage.setItem('tendly.text-scale', 'large'));
    await page.reload();
    await until(async () => (await look(page)).text === '1.08', 5000, 'the chosen text size');
  } finally { await context.close(); }
});
