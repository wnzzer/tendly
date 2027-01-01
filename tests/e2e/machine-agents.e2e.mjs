// The super agents of paired machines, listed under this one's and opened in
// their own machine's window. `here` has one of its own; `box` has two, one at
// work; `plain` has none; `nas` has one and is switched off. Each is a gateway
// of its own, with its own state and port.
//
// TENDLY_E2E_SHOTS=/some/dir also saves pictures, desktop and phone.
// TENDLY_E2E_OLD_SERVER names a program from before super agents were marked
// (0.1.178 or older) for the last test; without it the marks are taken out of
// what `box` says.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { endpointFor, openBrowser, seed, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS, OLD = process.env.TENDLY_E2E_OLD_SERVER;
const SIZES = {
  desktop: [{ width: 1280, height: 860 }],
  phone: [{ width: 390, height: 844 }, { context: { isMobile: true, hasTouch: true, deviceScaleFactor: 2 } }],
};
const machines = {}, browsers = [];
let planner;

async function machine(name, { host = 'localhost', ...options } = {}) {
  // Everything it would ever log is looked through below.
  const gateway = await startGateway({ host, env: base => ({ TENDLY_INSTANCE_LABEL: name, TENDLY_PUBLIC_URL: `${base}/`, RUST_LOG: 'debug', ...options.env }), server: options.server });
  const browser = await openBrowser(gateway);
  browsers.push(browser);
  machines[name] = { gateway, browser, api: browser.api };
  return machines[name];
}
async function agent({ api }, title) {
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: (await endpointFor(api, 'claude_code')).id, title });
  return brain.id;
}
async function pair(other, grant) {
  const { code } = await other.api('/peers/invite', { grant, origin: other.gateway.base });
  return machines.here.api('/peers', { address: other.gateway.base, code, grant: 'view' });
}
const grantOn = async ({ api }, grant) => api(`/peers/${(await api('/peers')).peers[0].id}`, { grant }, 'PUT');

before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  await Promise.all([machine('here', { host: '127.0.0.1' }), machine('box'), machine('plain'), machine('nas')]);
  const { here, box, plain, nas } = machines;
  await Promise.all([here, box, plain].map(({ api, gateway }) => seed(api, gateway, ['claude_code'])));
  await agent(here, '本机调度');
  planner = await agent(box, '订单系统');
  await agent(box, '官网改版');
  await agent(nas, '家庭备份');
  await box.api(`/sessions/${planner}/start`, {});
  await box.api(`/sessions/${planner}/conversation/message`, { id: randomUUID(), target_ref: { kind: 'session', id: planner }, content: 'hold' });
  // One at a time: they all write to `here`.
  for (const other of [box, plain, nas]) await pair(other, 'control');
});
afterEach(async () => { for (const browser of browsers) await browser.reset(); });
after(async () => {
  for (const browser of browsers) await browser.close();
  for (const { gateway } of Object.values(machines)) await gateway.stop();
});

const row = (page, text) => page.locator('.sa-elsewhere', { hasText: text });
const toast = page => page.locator('.toast').first();
/** This machine's page with its sidebar in view, in a browser that may have been here before. */
async function sidebar(browser, size, ready = () => {}) {
  const page = await browser.newPage();
  await ready(page);
  await page.goto(machines.here.gateway.base);
  await page.locator('.sa').waitFor({ state: 'attached' });
  if (size === 'phone') await page.locator('.mobile-menu').click();
  return page;
}
/** Once what was on its way in has come: a phone's drawer, a toast. */
const shot = async (page, name) => { if (SHOTS) { await page.waitForTimeout(700); await page.screenshot({ path: join(SHOTS, `${name}.png`) }); } };
async function visitor(size) {
  const browser = await openBrowser(machines.here.gateway, ...SIZES[size]);
  browsers.push(browser);
  return browser;
}
/** What went wrong on the pages. A machine refuses another site's page even its health, which is an answer all the same. */
const problems = browser => browser.errors.filter(error => error !== '403 GET /api/health');
const openPages = browser => browser.context.pages().length;

for (const size of Object.keys(SIZES))
  test(`${size}: each machine's super agents are listed, and a click opens one in its own window`, async () => {
    const { box, here } = machines, browser = await visitor(size);
    const page = await sidebar(browser, size);
    await row(page, '订单系统').waitFor();
    // By machine; `plain` has none and takes no room.
    assert.deepEqual(await page.locator('.sa-elsewhere').evaluateAll(rows => rows.map(one => one.dataset.machine)).then(names => [...new Set(names)].sort()), ['box', 'nas']);
    assert.equal(await page.locator('.sa-elsewhere').count(), 3);
    assert.equal(await row(page, '订单系统').getAttribute('aria-label'), '订单系统 · box · 工作中');
    assert.equal(await row(page, '订单系统').locator('.sa-running').count(), 1);
    assert.equal(await row(page, '官网改版').locator('.sa-running').count(), 0);
    await shot(page, `${size}-list`);

    const answered = page.waitForResponse(/\/api\/peers\/[^/]+\/open$/);
    const [popup] = await Promise.all([browser.context.waitForEvent('page'), row(page, '订单系统').click()]);
    const { url } = await (await answered).json(), ticket = url.split('#tendly-ticket=')[1];
    assert.equal(url.split('#')[0], `${box.gateway.base}/session/${planner}?orchestrator=1`);
    // Signed in there, on that super agent, with nothing of the ticket left in the address.
    await popup.locator('section.orch').first().waitFor({ timeout: 20000 });
    await until(() => new URL(popup.url()).pathname === '/' && !new URL(popup.url()).hash, 10000, 'the link to be spent');
    assert.equal(new URL(popup.url()).origin, box.gateway.base);
    await until(async () => JSON.stringify((await box.api('/canvas/layout')).layout).includes(planner), 10000, "the super agent's pane to be kept");
    await shot(popup, `${size}-opened`);

    // Good once: the same link signs nobody in again.
    const again = await browser.context.request.post(box.gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { ticket } });
    assert.equal(again.status(), 401);
    for (const { gateway } of [box, here]) assert.ok(!gateway.output.join('').includes(ticket), 'the ticket is in no log');
    assert.deepEqual(problems(browser), []);
  });

test('a machine that is away says so at once, and keeps nothing here waiting', async () => {
  const { nas } = machines;
  const [desktop, phone] = [await visitor('desktop'), await visitor('phone')];
  for (const [size, browser] of [['desktop', desktop], ['phone', phone]]) await row(await sidebar(browser, size), '家庭备份').waitFor();
  await nas.gateway.down();
  for (const [size, browser] of [['desktop', desktop], ['phone', phone]]) {
    await browser.reset();
    // The machines answer late: the rows here, and last time's of theirs, do not wait for them.
    let answer; const held = new Promise(done => (answer = done));
    const page = await sidebar(browser, size, p => p.route(/\/api\/peers\/sessions$/, async route => { await held; await route.continue(); }));
    await page.locator('.sa-brain', { hasText: '本机调度' }).waitFor();
    await page.locator('.workspace-group-label').waitFor();
    await row(page, '家庭备份').waitFor();
    assert.equal(await page.locator('.sa-away').count(), 0, 'not known yet, and not said');
    answer();
    await row(page, '家庭备份').locator('.sa-away').waitFor();
    const before = openPages(browser);
    // Marked as not to be used, and still says why when it is pressed.
    await row(page, '家庭备份').click({ force: true });
    await toast(page).waitFor();
    assert.match(await toast(page).innerText(), /联系不上 nas/);
    assert.equal(openPages(browser), before, 'no tab is opened');
    await shot(page, `${size}-offline`);
    assert.deepEqual(problems(browser), []);
  }
  // A browser that never saw it has its name, and that it is away.
  const fresh = await sidebar(await visitor('desktop'), 'desktop');
  await row(fresh, 'nas').locator('.sa-away').waitFor();
});

test('without full control nothing opens, also when it was taken back a moment ago', async () => {
  const { box } = machines, browser = await visitor('desktop');
  const page = await sidebar(browser, 'desktop');
  await row(page, '订单系统').waitFor();
  await grantOn(box, 'spawn');
  try {
    // The page still believes it may: that machine says no, and the tab goes again.
    const before = openPages(browser);
    await row(page, '订单系统').click();
    await toast(page).waitFor();
    assert.match(await toast(page).innerText(), /box 的「设置 → 机器」里给本机「完全控制」/);
    await until(() => openPages(browser) === before, 5000, 'the tab to be closed');
    await until(async () => (await row(page, '订单系统').getAttribute('aria-disabled')) === 'true', 10000, 'the row to know');
    await shot(page, 'desktop-not-allowed');
    assert.deepEqual(problems(browser).filter(error => !/^403 POST \/api\/peers\/.*\/open$/.test(error)), []);
  } finally { await grantOn(box, 'control'); }
});

test('a browser that does not get to the machine is told, and may try anyway', async () => {
  const { box } = machines, browser = await visitor('desktop');
  // Only the look beforehand is cut: the machine itself is there.
  await browser.context.route(`${box.gateway.base}/api/health`, route => (route.request().frame().page().url().startsWith(box.gateway.base) ? route.continue() : route.abort()));
  const page = await sidebar(browser, 'desktop');
  await row(page, '订单系统').waitFor();
  const before = openPages(browser);
  await row(page, '订单系统').click();
  await toast(page).waitFor();
  assert.match(await toast(page).innerText(), /这个浏览器连不到 box/);
  assert.equal(openPages(browser), before);
  await shot(page, 'desktop-browser-cannot');
  const [popup] = await Promise.all([browser.context.waitForEvent('page'), toast(page).getByRole('button', { name: '仍然打开' }).click()]);
  await popup.waitForURL(url => url.origin === box.gateway.base, { timeout: 15000 });
});

test('a machine of an older version is opened at its first page', async t => {
  let old = machines.box;
  if (OLD) {
    old = await machine('older', { server: OLD, env: { TENDLY_WEB_DIR: undefined } });
    await seed(old.api, old.gateway, ['claude_code']);
    await agent(old, '旧版调度');
    await pair(old, 'control');
  } else t.diagnostic('the marks are taken out of what box says');
  const name = OLD ? 'older' : 'box', browser = await visitor('desktop');
  const page = await sidebar(browser, 'desktop', p => OLD || p.route(/\/api\/peers\/sessions$/, async route => {
    const response = await route.fetch(), body = await response.json();
    for (const one of body.machines) for (const session of one.sessions) delete session.role;
    await route.fulfill({ response, json: body });
  }));
  const only = page.locator(`.sa-elsewhere[data-machine="${name}"]`);
  await only.waitFor();
  assert.equal(await only.count(), 1);
  assert.match(await only.innerText(), /打开它的窗口/);
  await shot(page, 'desktop-older');
  const [popup] = await Promise.all([browser.context.waitForEvent('page'), only.click()]);
  await popup.waitForURL(url => url.origin === old.gateway.base && url.pathname === '/' && !url.hash, { timeout: 15000 });
  assert.equal(await popup.evaluate(() => fetch('/api/workspaces').then(response => response.status)), 200, 'signed in');
});
