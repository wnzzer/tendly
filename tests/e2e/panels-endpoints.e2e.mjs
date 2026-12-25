// What opens by itself: the endpoints page on the first endpoint, and the file
// panel beside a session but not beside a super agent, unless it was opened there.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { openBrowser, paneFor, row, seed, setLayout, startGateway, until } from './harness.mjs';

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
  // Held back, so the page is always up before the endpoints are; `none` answers as if there were none yet.
  let release = Promise.withResolvers(), none = false;
  await page.route('**/api/endpoint-profiles', async route => {
    if (none) return route.fulfill({ json: [] });
    await release.promise; await route.continue().catch(() => {});
  });
  const title = page.locator('.profile-hero h3'), name = page.locator('.profile-form input[maxlength="120"]').first();
  await page.goto(gateway.base + '/settings/endpoints');
  // Until they are here their place is held, rather than showing a blank form that is then replaced.
  await page.locator('.profile-details .skeleton').first().waitFor();
  assert.equal(await title.count(), 0, 'no form before the endpoints are known');
  release.resolve();
  await title.filter({ hasText: first.name }).waitFor();
  assert.equal(await page.locator('.profile-card.selected strong').innerText(), first.name);
  assert.equal(await page.locator('.confirmation-bar').count(), 0, 'no unsaved-changes question');
  await page.locator('.profiles-list > .secondary-button').click();
  await title.filter({ hasText: '创建配置' }).waitFor();

  // With no endpoint yet the blank form is what opens. One that turns up later, made in
  // another window, is found by the poll (every half minute) and leaves the draft alone.
  none = true;
  await page.clock.install();
  await page.reload();
  await name.fill('写到一半');
  await page.locator('.profile-hero').click();
  assert.equal(await page.locator('.profile-card').count(), 0);
  none = false;
  await page.clock.fastForward(40_000);
  await page.locator('.profile-card').first().waitFor();
  assert.equal(await name.inputValue(), '写到一半');
  assert.equal(await title.innerText(), '创建配置');

  // A blank form that was asked for stays, though nothing has been typed in it.
  release = Promise.withResolvers();
  await page.reload();
  await page.locator('.profiles-list > .secondary-button').click();
  release.resolve();
  await page.locator('.profile-card').first().waitFor();
  assert.equal(await title.innerText(), '创建配置');
  assert.equal(await name.inputValue(), '');
  assert.equal(await page.locator('.profile-card.selected').count(), 0);
  assert.equal(browser.errors.join('\n'), '');
});

test('the file panel stays closed beside a super agent until it is opened there, and is remembered apart', async () => {
  const { sessions: [shell] } = await seed(browser.api, gateway, ['terminal']);
  const profile = await endpoint('大脑端点');
  const brain = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
  await setLayout(browser.api, row(
    { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } },
    paneFor('shell', shell),
  ));
  const page = await browser.newPage();
  // The fixture endpoint has no model catalog to ask.
  await page.route('**/api/endpoint-profiles/*/models', route => route.fulfill({ json: { models: [] } }));
  const panel = page.locator('.explorer-panel'), toggle = page.locator('.topbar button[aria-pressed]').last();
  const shown = async (expected, what) => until(async () => (await panel.count() > 0) === expected, 5000, what);
  const focus = id => page.locator(`[data-pane-tab-id="${id}"]`).click();
  await page.goto(gateway.base);
  await focus('brain'); await shown(false, 'closed beside the super agent');

  // Its menu is drawn over the tab, measured while the pane was still sliding in.
  const menu = page.locator('[data-session-menu-pane="brain"] > summary'), slot = page.locator('#session-actions-brain');
  await until(async () => {
    const [a, b] = [await menu.boundingBox(), await slot.boundingBox()];
    return a && b && Math.abs(a.y + a.height / 2 - b.y - b.height / 2) < 1;
  }, 5000, 'the menu is level with its tab');

  await focus('shell'); await shown(true, 'open beside a session');
  await focus('brain'); await shown(false, 'closed again');
  await toggle.click(); await shown(true, 'opened by hand');
  await focus('shell'); await toggle.click(); await shown(false, 'closed beside the session');
  await focus('brain'); await shown(true, 'still open beside the super agent');
  await page.reload();
  await focus('brain'); await shown(true, 'remembered over a reload');
  await focus('shell'); await shown(false, 'and so is the other');

  // Opening a file moves the focus to its pane, which is not the super agent's: the panel stays.
  await writeFile(join(gateway.workspace, 'notes.txt'), 'notes\n');
  await focus('brain'); await shown(true, 'open beside the super agent');
  for (const file of ['README.md', 'notes.txt']) {
    await panel.locator('.tree-row').filter({ hasText: file }).click();
    await page.locator('[data-pane-tab-id][aria-selected="true"]').filter({ hasText: file }).waitFor();
    assert.equal(await panel.count(), 1, `still open after opening ${file}`);
  }
  // Without rewriting what was chosen beside a session.
  await focus('shell'); await shown(false, 'still closed beside the session');
  await page.reload();
  await focus('shell'); await shown(false, 'and saved that way');

  // As an overlay it still makes way for the file it opened.
  await page.setViewportSize({ width: 1000, height: 900 });
  await toggle.click(); await shown(true, 'opened as an overlay');
  await panel.locator('.tree-row').filter({ hasText: 'README.md' }).click();
  await shown(false, 'closed by opening a file');
  // Nor does a reload draw it over the page, though it was left open.
  await toggle.click(); await shown(true, 'opened as an overlay again');
  await page.reload();
  await page.locator('[data-pane-tab-id]').first().waitFor();
  await page.waitForTimeout(500);
  await shown(false, 'closed after a reload');
  assert.equal(browser.errors.join('\n'), '');
});
