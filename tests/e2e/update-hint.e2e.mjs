// The top bar's update icon. A gateway built here is not an npm install, so
// it never has an update of its own: the page's /api/update is answered by
// the test instead, as a newer release, one installed and waiting for a
// restart, and nothing to do. Nothing is installed and nothing restarts.
//
// TENDLY_E2E_SHOTS=1 also writes the screenshots in docs/assets/ui-refresh.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import { openBrowser, startGateway } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS ? resolve(import.meta.dirname, '../../docs/assets/ui-refresh') : '';
let gateway, browser;
const extra = [];
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway);
  // A workspace and no session: nothing of this machine (a shell prompt, its
  // host name) ends up in the screenshots.
  await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
});
afterEach(async () => {
  for (const context of extra.splice(0)) await context.close();
  await browser.reset();
});
after(async () => { await browser?.close(); await gateway?.stop(); });

const status = (overrides = {}) => ({
  current: '0.1.148', latest: '0.1.149', available: true, installed: null, method: 'npm', writable: true,
  command: 'npm install -g @wnzzer/tendly@latest', restart: 'daemon', running_sessions: 3, running_workers: 2,
  check_error: null, ...overrides,
});
const AVAILABLE = status();
const INSTALLED = status({ available: false, installed: '0.1.149' });
const CURRENT = status({ latest: '0.1.148', available: false, running_sessions: 0, running_workers: 0 });

/** Answers /api/update with `state()`, which the test may change; a POST installs. */
async function fakeUpdate(page, state) {
  const seen = [];
  await page.route('**/api/update**', async route => {
    const request = route.request(), path = new URL(request.url()).pathname;
    seen.push(`${request.method()} ${path}`);
    if (path === '/api/update/restart') return route.fulfill({ status: 500, body: '{"error":"not in a test"}' });
    if (request.method() === 'POST') state.current = INSTALLED;
    await route.fulfill({ contentType: 'application/json', body: JSON.stringify(state.current) });
  });
  return seen;
}

/** Opens the page and waits until it has asked the server about updates. */
async function open(page) {
  const asked = page.waitForResponse(response => new URL(response.url()).pathname === '/api/update');
  await page.goto(gateway.base);
  await page.locator('.topbar .top-actions').waitFor();
  await asked;
}
async function shot(page, name, clip) {
  if (!SHOTS) return;
  await page.screenshot({ path: join(SHOTS, `update-hint-${name}.png`), ...(clip ? { clip } : {}) });
}
/** The top right of the desktop page: the bar and room below it for the popover. */
const corner = page => ({ x: page.viewportSize().width - 860, y: 0, width: 860, height: 340 });

test('no update: the gateway as built shows no icon and leaves no room for one', async () => {
  const page = await browser.newPage();
  await open(page);
  // The real answer, not a fake one: a source build has nothing to update.
  const real = await browser.api('/update');
  assert.equal(real.method, 'manual');
  assert.equal(await page.locator('.update-hint').count(), 0);
  await page.unroute('**/api/update**').catch(() => {});
  const state = { current: CURRENT };
  await fakeUpdate(page, state);
  await open(page);
  assert.equal(await page.locator('.update-hint').count(), 0, 'up to date: nothing in the bar');
  await shot(page, 'none-desktop', corner(page));
  assert.deepEqual(browser.errors, []);
});

test('a newer release stays in the bar across reloads; hover names both versions; install turns it into restart', async () => {
  const page = await browser.newPage();
  const state = { current: AVAILABLE };
  const seen = await fakeUpdate(page, state);
  await open(page);
  const pill = page.locator('.update-hint-trigger');
  await pill.waitFor();
  assert.equal((await pill.innerText()).trim(), '0.1.149');
  assert.equal(await pill.getAttribute('title'), '有新版本：0.1.148 → 0.1.149');
  await shot(page, 'available-desktop', corner(page));

  // A reload is a fresh read of the server, and the icon is still there.
  await page.reload();
  await page.locator('.update-hint-trigger').waitFor();
  assert.equal((await pill.innerText()).trim(), '0.1.149');

  await pill.click();
  const pop = page.locator('.update-pop');
  await pop.waitFor();
  assert.match(await pop.innerText(), /0\.1\.148[\s\S]*0\.1\.149/);
  assert.equal(await pop.getByRole('link', { name: '更新说明' }).getAttribute('href'), 'https://github.com/wnzzer/tendly/releases/tag/v0.1.149');
  // No way to put it away other than updating.
  assert.equal(await pop.getByRole('button', { name: /稍后|忽略/ }).count(), 0);
  await shot(page, 'available-popover-desktop', corner(page));

  await pop.getByRole('button', { name: '立即更新' }).click();
  await page.locator('.update-hint.is-restart').waitFor();
  assert.ok(seen.includes('POST /api/update'), 'installed through the existing endpoint');
  assert.equal((await pill.innerText()).trim(), '重启以完成更新');
  assert.deepEqual(browser.errors, []);
});

test('installed and waiting: restart is asked twice, with how many sessions and workers it stops', async () => {
  const page = await browser.newPage();
  const state = { current: INSTALLED };
  const seen = await fakeUpdate(page, state);
  await open(page);
  const pill = page.locator('.update-hint.is-restart .update-hint-trigger');
  await pill.waitFor();
  assert.equal(await pill.getAttribute('title'), 'Tendly 0.1.148 → 0.1.149 已安装，重启以完成更新');
  await shot(page, 'restart-desktop', corner(page));
  await page.reload();
  await pill.waitFor();

  await pill.click();
  const pop = page.locator('.update-pop');
  await pop.getByRole('button', { name: '重启以完成更新' }).click();
  const warning = pop.locator('.update-pop-warn');
  await warning.waitFor();
  assert.match(await warning.innerText(), /3 个运行中的会话，其中 2 个是工单 worker/);
  await shot(page, 'restart-confirm-desktop', corner(page));
  assert.ok(!seen.includes('POST /api/update/restart'), 'the first click only asks');
  await pop.getByRole('button', { name: '取消' }).click();
  assert.equal(await warning.count(), 0);
  assert.ok(!seen.includes('POST /api/update/restart'));
  await page.keyboard.press('Escape');
  assert.equal(await pop.count(), 0);
  assert.deepEqual(browser.errors, []);
});

for (const scheme of ['light', 'dark']) {
  test(`dark and light, desktop and a 390px phone: ${scheme}`, async () => {
    for (const phone of [false, true]) {
      const context = await browser.browser.newContext({
        viewport: phone ? { width: 390, height: 844 } : { width: 1440, height: 900 },
        ...(phone ? { isMobile: true, hasTouch: true, deviceScaleFactor: 2 } : {}),
        locale: 'zh-CN', colorScheme: scheme,
      });
      extra.push(context);
      const login = await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
      assert.ok(login.ok());
      const page = await context.newPage();
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      for (const [name, value] of [['available', AVAILABLE], ['restart', INSTALLED]]) {
        const state = { current: value };
        await page.unroute('**/api/update**').catch(() => {});
        await fakeUpdate(page, state);
        await open(page);
        const trigger = page.locator('.update-hint-trigger');
        await trigger.waitFor();
        const box = await trigger.boundingBox();
        const width = page.viewportSize().width;
        assert.ok(box.x >= 0 && box.x + box.width <= width, `${name} icon on screen`);
        if (phone) assert.ok(box.width >= 40 && box.height >= 40, 'a phone-sized target');
        await trigger.click();
        const pop = page.locator('.update-pop');
        await pop.waitFor();
        if (name === 'restart') {
          await pop.getByRole('button', { name: '重启以完成更新' }).click();
          await pop.locator('.update-pop-warn').waitFor();
        }
        const panel = await pop.boundingBox();
        assert.ok(panel.x >= 0 && panel.x + panel.width <= width + 0.5, `${name} popover on screen`);
        const target = `${name}-${phone ? 'mobile' : 'desktop'}-${scheme}`;
        if (phone) await shot(page, target, { x: 0, y: 0, width, height: Math.min(844, panel.y + panel.height + 16) });
        else await shot(page, target, corner(page));
      }
      assert.deepEqual(errors, []);
    }
  });
}
