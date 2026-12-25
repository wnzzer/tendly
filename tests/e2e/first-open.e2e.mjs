// The first time Tendly is opened: nothing is drawn and taken back, every empty
// place offers the next step, and the steps lead to a first message.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each step.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { endpointFor, openBrowser, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const SIZES = {
  desktop: { viewport: { width: 1280, height: 860 } },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 },
};
let empty;
async function start() {
  const gateway = await startGateway();
  return { gateway, browser: await openBrowser(gateway), async stop() { await this.browser.close(); await gateway.stop(); } };
}
before(async () => { if (SHOTS) await mkdir(SHOTS, { recursive: true }); empty = await start(); });
after(() => empty?.stop());

/** A browser that has never been here. */
async function visitor(on, size, { colorScheme = 'light', signedIn = true } = {}) {
  const context = await on.browser.browser.newContext({ locale: 'zh-CN', colorScheme, ...SIZES[size] });
  if (signedIn) await context.request.post(on.gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: on.gateway.token } });
  return context;
}
/** Every button on show, frame by frame: those that came and were gone again while the page loaded. */
const watchButtons = context => context.addInitScript(() => {
  window.seen = new Set(); window.gone = new Set();
  const look = () => {
    const now = new Set([...document.querySelectorAll('button, summary')]
      .filter(button => button.getClientRects().length && getComputedStyle(button).visibility === 'visible' && !button.closest('[role=dialog]')
        // The machine's name and its latest reading, which changes all the time.
        && !button.matches('.host-card'))
      .map(button => button.getAttribute('aria-label') || button.textContent.trim()));
    for (const name of window.seen) if (!now.has(name)) window.gone.add(name);
    for (const name of now) window.seen.add(name);
    requestAnimationFrame(look);
  };
  look();
});
const slowly = page => page.route(/\/api\//, async route => { await new Promise(done => setTimeout(done, 500)); await route.continue().catch(() => {}); });

for (const size of Object.keys(SIZES)) for (const signedIn of [true, false])
  test(`${size}, ${signedIn ? 'signed in' : 'through the sign-in'}: an empty instance shows no button it then takes back`, async () => {
    const context = await visitor(empty, size, { signedIn });
    try {
      await watchButtons(context);
      const page = await context.newPage();
      await slowly(page);
      await page.goto(empty.gateway.base);
      if (!signedIn) {
        await page.locator('[role=dialog] input[type=password]').fill(empty.gateway.token);
        await page.keyboard.press('Enter');
        await page.locator('[role=dialog]').waitFor({ state: 'detached' });
      }
      await page.locator('.welcome-screen .primary-button:enabled').waitFor();
      await page.waitForTimeout(700);
      assert.deepEqual(await page.evaluate(() => [...window.gone]), []);
      assert.ok(await page.locator('.topbar-search').isVisible());
    } finally { await context.close(); }
  });

test('all sessions, still loading, does not say there are none', async () => {
  const context = await visitor(empty, 'desktop');
  try {
    const page = await context.newPage();
    let release; const held = new Promise(done => { release = done; });
    await page.route(/\/api\/workspaces$/, async route => { await held; await route.continue().catch(() => {}); });
    let lists = 0;
    page.on('response', response => { if (response.url().endsWith('/api/sessions')) lists++; });
    await page.goto(empty.gateway.base + '/sessions');
    await page.locator('.sessions-table').waitFor();
    // The page's own, and a poll's, which asks for the sessions alone.
    await until(() => lists >= 2, 15000, 'a poll');
    await page.waitForTimeout(300);
    assert.equal(await page.locator('.sessions-empty').count(), 0);
    release();
    const button = page.locator('.sessions-empty button');
    await button.waitFor();
    // The next poll leaves the button, and the focus on it, alone.
    await button.focus();
    await page.waitForResponse(/\/api\/sessions$/);
    await page.waitForTimeout(300);
    assert.ok(await button.evaluate(element => element === document.activeElement));
  } finally { await context.close(); }
});

for (const size of Object.keys(SIZES)) for (const colorScheme of ['light', 'dark'])
  test(`${size}, ${colorScheme}: from an empty instance to the first message`, async () => {
    const on = await start();
    const context = await visitor(on, size, { colorScheme });
    try {
      const page = await context.newPage(), errors = [];
      page.on('pageerror', error => errors.push(error.message));
      const shot = async name => { if (SHOTS) { await page.waitForTimeout(500); await page.screenshot({ path: join(SHOTS, `${size}-${colorScheme}-${name}.png`) }); } };
      await page.goto(on.gateway.base);
      await page.locator('.welcome-screen .primary-button:enabled').waitFor();
      await shot('1-welcome');

      // The palette offers it before anything is typed, first.
      await page.locator('.topbar-search').click();
      const option = page.locator('.palette-item').first();
      await option.waitFor();
      await shot('2-palette');
      assert.equal((await option.innerText()).trim(), '添加工作区');
      await page.keyboard.press('Enter');
      const form = page.locator('.workspace-form');
      await form.waitFor();
      await form.locator('.dialog-actions .secondary-button').click();
      await form.waitFor({ state: 'detached' });

      // So does the page of all sessions.
      await page.goto(on.gateway.base + '/sessions');
      const next = page.locator('.sessions-empty button');
      await next.waitFor();
      await shot('3-sessions-no-workspace');
      assert.equal((await next.innerText()).trim(), '添加工作区');
      await next.click();
      await form.locator('.advanced-directory summary').click();
      await form.locator('.advanced-directory input').fill(on.gateway.workspace);
      await form.locator('.dialog-actions .primary-button').click();
      await form.waitFor({ state: 'detached' });
      await until(async () => (await next.innerText()).trim() === '新建会话', 5000, 'the next step');
      await shot('4-sessions-no-session');
      assert.ok(await next.evaluate(button => button === document.activeElement), 'the focus is on the step that follows');

      // Filtered to nothing, it offers to clear the filters instead.
      await page.locator('input[type=search]').fill('没有这个');
      assert.equal((await next.innerText()).trim(), '清除会话筛选');
      await next.click();
      assert.equal(await page.locator('input[type=search]').inputValue(), '');
      assert.equal((await next.innerText()).trim(), '新建会话');
      assert.ok(await next.evaluate(button => button === document.activeElement), 'and keeps the focus');

      // Without an endpoint the dialog says so, and where to get one.
      const dialog = page.getByRole('dialog', { name: '新建会话' }), input = page.locator('textarea[aria-label="向 Agent 发送消息"]');
      await next.click();
      await dialog.getByRole('button', { name: '打开端点配置' }).waitFor();
      await shot('5-no-endpoint');
      // A client's own account is not something a test has: its endpoint is made here.
      await endpointFor(on.browser.api, 'claude_code');
      await page.goto(on.gateway.base + '/sessions');
      await next.click();
      await dialog.locator('.endpoint-picker label').first().click();
      assert.equal(await dialog.locator('.endpoint-picker input[type=radio]').first().isChecked(), true);
      await shot('6-new-session');
      await dialog.locator('.dialog-actions .primary-button').click();
      await input.waitFor();
      assert.equal(new URL(page.url()).pathname, '/');
      await input.fill('你好');
      await page.locator('button.chat-send:not(.chat-stop):not([disabled])').click();
      await page.locator('.chat-message.assistant', { hasText: 'Hello' }).waitFor({ timeout: 20000 });
      await shot('7-first-message');
      assert.deepEqual(errors, []);
    } finally { await context.close(); await on.stop(); }
  });
