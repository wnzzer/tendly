// A session's row in the sidebar opens it wherever it is clicked: only its two
// buttons do something else. Clicks go to a point on the page, as a hand's do,
// so whatever lies over the row gets them.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of the pointed-at row.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, openBrowser, paneFor, seed, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const TITLE = '会话标题长到会被行尾的时间和按钮盖住一截的那一种';
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
let gateway, browser, workspace, sessions;
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway(); browser = await openBrowser(gateway, { width: 1280, height: 860 });
  ({ workspace, sessions } = await seed(browser.api, gateway, ['claude_code', 'claude_code', 'claude_code']));
  for (const [index, session] of sessions.entries()) await browser.api(`/sessions/${session.id}`, { title: `${index} ${TITLE}` }, 'PATCH');
});
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

const rowOf = (page, id) => page.locator(`.workspace-groups [data-sidebar-session-id="${id}"]`);
/** The page on session 0, with the rows where they will stay. */
async function openApp(page) {
  await setLayout(browser.api, paneFor('one', sessions[0]));
  await page.goto(gateway.base);
  if (page.viewportSize().width < 600) await page.locator('.mobile-menu').first().tap();
  await rowOf(page, sessions[1].id).waitFor();
  await page.locator('section.workspace-group').getByText('main').first().waitFor({ timeout: 5000 }).catch(() => {});
  // A phone's drawer slides in: a row waiting off the screen is still too, but not there yet.
  await until(async () => (await rowOf(page, sessions[1].id).boundingBox())?.x >= 0, 10000, 'the sidebar to be on the screen');
  await still(rowOf(page, sessions[1].id));
}
/** Waits until `locator` has stopped moving. */
async function still(locator) {
  let last;
  await until(async () => { const now = JSON.stringify(await locator.boundingBox()), same = now === last; last = now; return same; }, 10000, 'the row to stay put');
}
const isOpen = async (page, id) => await rowOf(page, id).locator('.workspace-session[aria-current="true"]').count() === 1;
const archivedAt = async id => (await browser.api('/sessions')).find(session => session.id === id)?.archived_at;
const pointed = (page, id) => rowOf(page, id).evaluate(row => getComputedStyle(row.querySelector('.sidebar-session-actions')).opacity === '1');

test('a click anywhere along a pointed-at row opens the session', async () => {
  const missed = [], { id } = sessions[1];
  for (const part of [0.1, 0.5, 0.7]) {
    // A page of its own each time: opening a session may move its row for a moment.
    const page = await browser.newPage();
    await openApp(page);
    assert.equal(await isOpen(page, id), false, 'another session is open first');
    const box = await rowOf(page, id).boundingBox();
    await page.mouse.move(box.x + box.width * part, box.y + box.height / 2);
    await until(() => pointed(page, id), 5000, 'the row to show its buttons');
    if (SHOTS) await page.screenshot({ path: join(SHOTS, `row-${part * 100}.png`), clip: { x: 0, y: box.y - 60, width: box.x + box.width + 20, height: 150 } });
    await page.mouse.down(); await page.mouse.up();
    // A miss is counted, not thrown, so every place is tried.
    await until(() => isOpen(page, id), 5000, 'the session to open').catch(() => missed.push(`${part * 100}%`));
    // Closed before the layout is set again: it would still be saving its own.
    await page.close();
  }
  assert.deepEqual(missed, [], 'places along the row that did nothing');
  // Nothing but the two buttons is in the way, at any point of the row.
  const page = await browser.newPage();
  await openApp(page);
  const blocked = await rowOf(page, sessions[2].id).evaluate(async row => {
    row.querySelector('.workspace-session').focus();
    const box = row.getBoundingClientRect(), found = new Set();
    for (let x = box.left + 1; x < box.right - 1; x += 2) {
      const hit = document.elementFromPoint(x, box.top + box.height / 2);
      if (!hit?.closest('.workspace-session, .session-archive-quick, .session-more-button')) found.add(hit?.className ?? 'nothing');
    }
    return [...found];
  });
  assert.deepEqual(blocked, []);
  assert.deepEqual(browser.errors, []);
});

test('the buttons, a right-click, a drag and the keys do what they did', async () => {
  const page = await browser.newPage();
  await openApp(page);
  const row = rowOf(page, sessions[1].id);

  await row.click({ button: 'right', position: { x: 120, y: 12 } });
  await page.locator('.context-menu [data-action="rename"]').waitFor();
  await page.keyboard.press('Escape');
  await page.locator('.context-menu').waitFor({ state: 'detached' });

  await row.hover(); await row.locator('.session-more-button').click();
  await page.locator('.context-menu [data-action="rename"]').waitFor();
  await page.keyboard.press('Escape');
  await page.locator('.context-menu').waitFor({ state: 'detached' });
  assert.equal(await isOpen(page, sessions[1].id), false, 'neither menu opened the session');

  // Dragged by the part the time and buttons lie over.
  await page.evaluate(() => document.addEventListener('dragstart', event => { window.dragged = event.dataTransfer.getData('application/tendly-pane'); }));
  const box = await row.boundingBox();
  await page.mouse.move(box.x + box.width * 0.6, box.y + box.height / 2);
  await page.mouse.down(); await page.mouse.move(box.x + box.width * 0.6 + 30, box.y + 40, { steps: 5 });
  await until(() => page.evaluate(() => !!window.dragged), 5000, 'the drag');
  await page.keyboard.press('Escape'); await page.mouse.up();
  assert.ok((await page.evaluate(() => window.dragged)).includes(sessions[1].id));
  assert.equal(await isOpen(page, sessions[1].id), false, 'a drag is not a click');

  await rowOf(page, sessions[0].id).locator('.workspace-session').focus();
  const order = await page.locator('.workspace-groups [data-sidebar-session-id]').evaluateAll(rows => rows.map(item => item.dataset.sidebarSessionId));
  const at = order.indexOf(sessions[0].id), key = at + 1 < order.length ? 'ArrowDown' : 'ArrowUp', next = order[at + (key === 'ArrowDown' ? 1 : -1)];
  await page.keyboard.press(key);
  assert.equal(await page.evaluate(() => document.activeElement?.closest('[data-sidebar-session-id]')?.dataset.sidebarSessionId), next);
  await page.keyboard.press('Enter');
  await until(() => isOpen(page, next), 5000, 'Enter to open the row');

  // Archive only archives: the session does not open on its way out.
  const spare = await createSession(browser.api, workspace.id, { provider: 'claude_code', title: '只归档', interaction_mode: 'structured' });
  const spareRow = rowOf(page, spare.id);
  await page.reload(); await spareRow.waitFor(); await still(spareRow);
  await spareRow.hover(); await spareRow.locator('.session-archive-quick').click();
  await until(() => archivedAt(spare.id), 5000, 'the session to be archived');
  await spareRow.waitFor({ state: 'detached' });
  assert.equal(await page.locator(`[data-pane-tab-id]`).filter({ hasText: '只归档' }).count(), 0, 'archiving did not open it');
  assert.deepEqual(browser.errors, []);
});

test('phone: a tap anywhere but on "more" opens the session', async () => {
  const context = await browser.browser.newContext({ locale: 'zh-CN', ...PHONE });
  try {
    await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
    const page = await context.newPage();
    await openApp(page);
    const row = rowOf(page, sessions[1].id);
    if (SHOTS) await page.screenshot({ path: join(SHOTS, 'phone.png') });
    const blocked = await row.evaluate(element => {
      const box = element.getBoundingClientRect(), found = new Set();
      for (let x = box.left + 2; x < box.right - 2; x += 4)
        for (let y = box.top + 2; y < box.bottom - 2; y += 4) {
          const hit = document.elementFromPoint(x, y);
          if (!hit?.closest('.workspace-session, .session-more-button')) found.add(`${hit?.className} at ${Math.round(x - box.left)},${Math.round(y - box.top)} of ${Math.round(box.width)}x${Math.round(box.height)}`);
        }
      return [...found];
    });
    assert.deepEqual(blocked, []);
    const more = await row.locator('.session-more-button').boundingBox();
    assert.ok(more.height >= 40, `"more" is ${more.height}px high`);
    await row.locator('.session-more-button').tap();
    await page.locator('.context-menu [data-action="rename"]').waitFor();
    await page.keyboard.press('Escape');
    await page.locator('.context-menu [data-action="rename"]').waitFor({ state: 'detached' });
    const box = await row.boundingBox();
    await page.touchscreen.tap(box.x + box.width * 0.7, box.y + box.height / 2);
    await until(() => isOpen(page, sessions[1].id), 5000, 'a tap to open the session');
  } finally { await context.close(); }
});
