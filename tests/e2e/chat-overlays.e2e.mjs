// What floats over a conversation: a menu is where it belongs in the first
// frame it is painted in, and the search box covers none of the matches it
// finds, those at the very top of a short conversation included.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { after, before, test } from 'node:test';
import { createSession, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

let gateway, desktop, phone;
before(async () => {
  gateway = await startGateway();
  // Without the few pixels a phone's menu slides in by.
  const reducedMotion = 'reduce';
  desktop = await openBrowser(gateway, { width: 1200, height: 820 }, { context: { reducedMotion } });
  phone = await openBrowser(gateway, { width: 390, height: 844 }, { context: { reducedMotion, hasTouch: true, isMobile: true } });
  const { api } = desktop, workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const session = await createSession(api, workspace.id, { provider: 'claude_code', title: 'short', interaction_mode: 'structured' });
  for (const content of ['needle at the very top', 'seed']) {
    const id = randomUUID();
    await api(`/sessions/${session.id}/conversation/message`, { id, content, configuration_revision: 0 });
    await until(async () => (await api(`/sessions/${session.id}/conversation`)).events.some(event => event.type === 'turn' && event.id === id && event.status === 'completed'), 20000, 'the turn to end');
  }
  await setLayout(api, paneFor('chat', session));
});
after(async () => { await desktop?.close(); await phone?.close(); await gateway?.stop(); });

for (const [name, browser] of [['desktop', () => desktop], ['phone', () => phone]]) {
  async function open(t) {
    const page = await browser().newPage();
    t.after(() => page.close());
    await page.goto(gateway.base);
    await page.locator('.chat-timeline').getByText('That is all for turn').waitFor();
    return page;
  }
  test(`${name}: the model menu opens where it stays`, async t => {
    const page = await open(t);
    const { first, last } = await page.locator('.chat-composer .chat-model').evaluate(menu => new Promise(done => {
      const panel = menu.querySelector('.chip-menu-panel');
      const foot = () => Math.round(panel.getBoundingClientRect().bottom);
      let first;
      // Told of its new size after the frame is laid out and before it is painted: what is seen first.
      new ResizeObserver(() => { if (menu.open) first ??= foot(); }).observe(panel);
      requestAnimationFrame(() => menu.querySelector('summary').click());
      setTimeout(() => done({ first, last: foot() }), 800);
    }));
    assert.ok(first, 'shown');
    assert.ok(Math.abs(first - last) <= 1, `its foot was painted at ${first}, then moved to ${last}`);
  });
  test(`${name}: the search box covers no match at the top`, async t => {
    const page = await open(t);
    const timeline = page.locator('.chat-timeline'), row = timeline.locator('.chat-row').last();
    const place = () => row.evaluate(element => element.getBoundingClientRect().bottom);
    await timeline.focus();
    const before = await place();
    await page.keyboard.press('ControlOrMeta+f');
    const box = page.locator('.chat-search');
    await box.waitFor();
    await page.waitForTimeout(200);
    assert.ok(Math.abs((await place()) - before) < 2, 'what is read stays where it is as the box opens');
    await box.locator('input').fill('needle');
    await box.locator('.chat-search-count').waitFor();
    await page.waitForTimeout(600);
    const words = await timeline.getByText('needle at the very top').first().boundingBox(), over = await box.boundingBox();
    assert.ok(words.y >= over.y + over.height + 4, `the match is at ${words.y}, the box ends at ${over.y + over.height}`);
    if (process.env.TENDLY_E2E_SHOTS) await page.screenshot({ path: `${process.env.TENDLY_E2E_SHOTS}/search-${name}.png` });
    await box.getByLabel('关闭搜索').click();
    await box.waitFor({ state: 'hidden' });
    // Back where a conversation starts, not under the room the box had.
    assert.ok((await timeline.getByText('needle at the very top').first().boundingBox()).y < words.y);
    assert.deepEqual(browser().errors, []);
  });
}
