// The shared motion as a page plays it (docs/ui-design.md, "动效"), on the
// motion preview's fixtures: no gateway. What a press, a slow answer and a new
// figure do, and that nothing moves for someone who asked for less motion.
import assert from 'node:assert/strict';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';
import { startPreview } from './motion-preview.mjs';

let preview, browser;
before(async () => {
  preview = await startPreview();
  const executablePath = process.env.TENDLY_E2E_CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  browser = await chromium.launch({ headless: true, executablePath });
});
after(async () => { await browser?.close(); await preview?.close(); });

async function open(t, search, options = {}) {
  const context = await browser.newContext({ viewport: { width: 1280, height: 820 }, locale: 'zh-CN', ...options });
  t.after(() => context.close());
  const page = await context.newPage();
  await page.goto(`${preview.base}/ui-motion.html?${search}`);
  return page;
}
/** Names of the animations playing now, besides the marks of something at work. */
const playing = page => page.evaluate(() => document.getAnimations().filter(item => item.playState === 'running').map(item => item.animationName ?? item.transitionProperty));

test('an accept button answers at once, keeps its width, and two presses are one', async t => {
  const page = await open(t, 'scene=meters&bare');
  const button = page.locator('.motion-block .primary-button');
  const { width } = await button.boundingBox();
  await button.evaluate(element => { element.click(); element.click(); });
  await page.locator('.motion-block .primary-button[aria-busy="true"] .spinner').waitFor({ timeout: 500 });
  assert.equal(await button.isDisabled(), true);
  assert.equal((await button.textContent()).trim(), '正在验收…');
  assert.ok(Math.abs((await button.boundingBox()).width - width) < 0.5, 'the width does not jump');
  await button.locator('.action-tick').waitFor();
  assert.equal(await button.isEnabled(), true, 'the tick holds nothing back');
  await page.getByText('已执行 1 次').waitFor();
  await button.locator('.action-tick').waitFor({ state: 'detached' });
  assert.ok(Math.abs((await button.boundingBox()).width - width) < 0.5);
});

test('a failed action shows no tick, and the button is free again', async t => {
  const page = await open(t, 'scene=meters&fail&bare');
  const button = page.locator('.motion-block .primary-button');
  await button.click();
  await page.getByText('「验收」失败').waitFor();
  assert.equal(await button.locator('.action-tick').count(), 0);
  assert.equal(await button.isEnabled(), true);
});

test('a slow first load holds its place with a skeleton; a refresh keeps what is there', async t => {
  const page = await open(t, 'scene=usage&delay=900&bare');
  await page.locator('.skeleton.shown').first().waitFor();
  await page.locator('.usage .tiles').waitFor();
  assert.equal(await page.locator('.skeleton').count(), 0);
  assert.equal(await page.locator('.action-tick').count(), 0, 'nobody pressed refresh: no tick');
  await page.getByRole('button', { name: '刷新' }).first().click();
  await page.waitForTimeout(400);
  assert.equal(await page.locator('.usage .tiles').isVisible(), true, 'the figures stay while new ones are fetched');
  assert.equal(await page.locator('.skeleton').count(), 0);
});

test('a quick answer shows no skeleton', async t => {
  const page = await open(t, 'scene=usage&bare');
  await page.locator('.usage .tiles').waitFor();
  // Watched from here on, over a reload of the whole view.
  await page.evaluate(() => {
    window.seen = 0;
    new MutationObserver(() => { window.seen += document.querySelectorAll('.skeleton.shown').length; }).observe(document.body, { subtree: true, childList: true, attributes: true });
    window.motion.again();
  });
  await page.waitForTimeout(500);
  await page.locator('.usage .tiles').waitFor();
  assert.equal(await page.evaluate(() => window.seen), 0);
});

test('a bar slides to its new figure by transform alone, and grows in only once', async t => {
  const page = await open(t, 'scene=meters&bare');
  const bar = page.locator('.motion-wide .progress-bar').first();
  await page.waitForTimeout(500);
  assert.equal(await bar.evaluate(element => element.classList.contains('entering')), false, 'the entrance is over');
  await page.evaluate(() => window.motion.advance());
  const moving = await bar.locator('i').evaluate(element => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(element.getAnimations().map(item => item.transitionProperty))))));
  assert.deepEqual(moving, ['transform']);
  await page.waitForTimeout(400);
  assert.equal(await bar.locator('i').evaluate(element => element.style.transform), 'scaleX(0.68)');
});

test('with reduced motion nothing moves, and the state is still told', async t => {
  const page = await open(t, 'scene=meters&bare', { reducedMotion: 'reduce' });
  await page.locator('.motion-block').first().waitFor();
  const button = page.locator('.motion-block .primary-button');
  await button.click();
  await page.evaluate(() => window.motion.advance());
  assert.deepEqual(await playing(page), []);
  assert.equal(await button.getAttribute('aria-busy'), 'true');
  assert.equal((await button.textContent()).trim(), '正在验收…');
  assert.equal(await button.locator('.spinner').isVisible(), true, 'the ring stands still, but stands');
  assert.equal(await page.locator('.progress-bar.unknown').getAttribute('aria-valuenow'), null);
});

test('a ticket added to a list comes in alone, and the first list does not', async t => {
  const page = await open(t, 'scene=tickets&bare');
  const first = page.locator('.tr-line').filter({ visible: true }).first();
  await page.evaluate(() => {
    window.came = [];
    document.addEventListener('animationstart', event => { if (event.animationName === 'reveal') window.came.push(event.target.textContent); });
  });
  await first.waitFor();
  await page.waitForTimeout(600);
  assert.deepEqual(await page.evaluate(() => window.came), []);
  await page.evaluate(() => window.motion.add());
  await page.waitForFunction(() => window.came.length > 0, undefined, { timeout: 30000 });
  await page.waitForTimeout(500);
  const came = await page.evaluate(() => window.came);
  assert.equal(came.length, 1);
  assert.match(came[0], /刚加进来的工单/);
});

for (const [what, opener, layers] of [['picture', '打开图片', ['.lightbox']], ['sheet', '打开面板', ['.sheet-backdrop', '.bottom-sheet']]])
  test(`a ${what} that was closed takes no clicks while it goes`, async t => {
    const page = await open(t, 'scene=covers&bare');
    const under = page.getByRole('button', { name: '下面的按钮' }), { x, y, width, height } = await under.boundingBox();
    const cover = page.locator(layers[0]);
    const settled = () => page.waitForFunction(layers => layers.every(layer => { const at = document.querySelector(layer); return at && !/enter/.test(at.className); }), layers);
    // Open, it is what a click beside its content closes, and nothing under it is pressed.
    await page.getByRole('button', { name: opener }).click();
    await settled();
    const away = await page.evaluate(() => document.elementFromPoint(innerWidth / 2, 20).className);
    assert.equal(away, layers[0].slice(1));
    await page.mouse.click(640, 20);
    await cover.waitFor({ state: 'detached' });
    assert.equal(await page.getByText('点到 0 次').count(), 1);
    // Closed with Escape: where a click would land, asked as it sets out. Vue takes
    // it away soon after, whatever holds the animation, so a click from here could come late.
    await page.getByRole('button', { name: opener }).click();
    await settled();
    const point = [x + width / 2, y + height / 2];
    assert.equal(await page.evaluate(([x, y]) => !!document.elementFromPoint(x, y).closest('.motion-under'), point), false, 'open, it covers the button');
    await page.evaluate(({ layers, point }) => {
      new MutationObserver((_, watching) => {
        const leaving = layers.map(layer => document.querySelector(layer));
        if (!leaving.every(layer => layer && /leave-active/.test(layer.className))) return;
        watching.disconnect();
        window.went = { hit: document.elementFromPoint(...point).textContent.trim(), fades: getComputedStyle(leaving[0]).transitionProperty };
      }).observe(document.body, { subtree: true, attributes: true, attributeFilter: ['class'] });
    }, { layers, point });
    await page.keyboard.press('Escape');
    await cover.waitFor({ state: 'detached' });
    assert.deepEqual(await page.evaluate(() => window.went), { hit: '下面的按钮', fades: 'opacity' });
  });
