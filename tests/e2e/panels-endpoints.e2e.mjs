// What opens by itself: the endpoints page on the first endpoint.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { openBrowser, startGateway } from './harness.mjs';

let gateway, browser;
before(async () => { gateway = await startGateway(); browser = await openBrowser(gateway); });
after(async () => { await browser?.close(); await gateway?.stop(); });
afterEach(() => browser.reset());

// The literal makes it a configured endpoint, one a super agent may use.
const endpoint = name => browser.api('/endpoint-profiles', {
  name, provider: 'claude_code', model: 'claude-sonnet-5-fixture', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } },
});

test('a reload of the endpoints page opens the first endpoint, but never over a draft', async () => {
  await endpoint('端点甲'); await endpoint('端点乙');
  const [first] = await browser.api('/endpoint-profiles');
  const page = await browser.newPage();
  // Held back, so the page is always up before the endpoints are.
  let release = Promise.withResolvers();
  await page.route('**/api/endpoint-profiles', async route => { await release.promise; await route.continue().catch(() => {}); });
  const title = page.locator('.profile-hero h3'), name = page.locator('.profile-form input[maxlength="120"]').first();
  await page.goto(gateway.base + '/settings/endpoints');
  await title.filter({ hasText: '创建配置' }).waitFor();
  release.resolve();
  await title.filter({ hasText: first.name }).waitFor();
  assert.equal(await page.locator('.profile-card.selected strong').innerText(), first.name);
  assert.equal(await page.locator('.confirmation-bar').count(), 0, 'no unsaved-changes question');
  await page.locator('.profiles-list > .secondary-button').click();
  await title.filter({ hasText: '创建配置' }).waitFor();

  release = Promise.withResolvers();
  await page.reload();
  await name.fill('写到一半');
  await page.locator('.profile-hero').click();
  release.resolve();
  await page.locator('.profile-card').first().waitFor();
  assert.equal(await name.inputValue(), '写到一半');
  assert.equal(await title.innerText(), '创建配置');
  assert.equal(browser.errors.join('\n'), '');
});
