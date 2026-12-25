// Where the toasts are: the plain ones and the tickets' in one stack, above
// the input of the pane in use, off every field and button that is needed, on
// a desktop, in a split, on a phone and over a phone's dialogs. It compares
// rectangles, never milliseconds. `TENDLY_E2E_SHOTS=dir` keeps pictures.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, openBrowser, paneFor, row, sendMessage, setLayout, startGateway, until } from './harness.mjs';
import { toastTrouble } from './toast-trouble.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
let gateway, desktop, phone, workspace, brain;
before(async () => {
  gateway = await startGateway();
  desktop = await openBrowser(gateway, { width: 1280, height: 820 });
  phone = await openBrowser(gateway, { width: 390, height: 844 }, { context: { isMobile: true, hasTouch: true } });
  workspace = await desktop.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const claude = await desktop.api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  brain = await desktop.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
});
afterEach(async () => { await desktop.reset(); await phone.reset(); });
after(async () => { await desktop?.close(); await phone?.close(); await gateway?.stop(); });

const chat = title => createSession(desktop.api, workspace.id, { provider: 'claude_code', title, interaction_mode: 'structured' });
const stack = page => page.locator('.toast, .ticket-toast');

/** The canvas with an approval's toast and a failure's on it: neither goes by itself. */
async function open(on, { split = false, scheme = 'light', failure = true } = {}) {
  const first = await chat('first'), second = split && await chat('second');
  await setLayout(desktop.api, split ? row(paneFor('chat', first), paneFor('side', second)) : paneFor('chat', first));
  const page = await on.newPage();
  await page.emulateMedia({ colorScheme: scheme });
  // The super agent asks for something: the page is told so, with every list it reads.
  const asked = [{ session_id: brain.id, id: 'ask', title: 'Approve native command', text: JSON.stringify({ command: 'git status' }), scope: { command: 'git status' }, choices: ['accept', 'decline'] }];
  await page.route(/\/api\/orchestrator\/brains(\?|$)/, async route => {
    if (route.request().method() !== 'GET') return route.continue();
    const response = await route.fetch(), body = await response.json();
    for (const item of body.brains) if (item.session.id === brain.id) item.approvals = asked;
    await route.fulfill({ response, json: body });
  });
  await page.goto(gateway.base + (failure ? `/session/${randomUUID()}` : ''));
  await page.locator('textarea[data-pane-input]').first().waitFor();
  await page.locator('.ticket-toast').waitFor();
  if (failure) await page.locator('.toast').waitFor();
  return { page, first, second };
}
/** Until what slides or fades in is in place: the toasts, a dialog, a sheet. */
const still = page => until(() => page.evaluate(() => !document.getAnimations().some(({ playState, effect }) => playState === 'running'
  && Number.isFinite(effect?.getComputedTiming().endTime) && effect.target?.closest('.toast-host, .modal-backdrop, .bottom-sheet, .sheet-backdrop'))), 4000, 'the page to be still');
async function clear(page, name) {
  await still(page);
  let found;
  await until(async () => !(found = await toastTrouble(page)).length, 4000, name).catch(() => {});
  if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}.png`) });
  assert.deepEqual(found, [], name);
}
/** How far the lowest toast is above `selector`, and the pane's middle from the toasts'. */
const above = (page, selector) => page.evaluate(selector => {
  const input = document.querySelector(selector).getBoundingClientRect();
  const toasts = [...document.querySelectorAll('.toast, .ticket-toast')].map(toast => toast.getBoundingClientRect());
  return { gap: input.top - Math.max(...toasts.map(box => box.bottom)), aside: Math.abs((input.left + input.right) / 2 - (toasts[0].left + toasts[0].right) / 2) };
}, selector);
async function rests(page, selector, name) {
  let at;
  await until(async () => (at = await above(page, selector), at.gap >= 4 && at.gap <= 24 && at.aside < 12), 4000, name).catch(() => {});
  assert.ok(at.gap >= 4 && at.gap <= 24 && at.aside < 12, `${name}: just above the input, got ${JSON.stringify(at)}`);
}

for (const scheme of ['light', 'dark']) test(`one pane, ${scheme}: above the composer, and with it as it grows`, async () => {
  const { page } = await open(desktop, { scheme });
  await clear(page, `desktop-${scheme}`);
  await rests(page, '.chat-composer', 'at rest');
  const input = page.locator('textarea[data-pane-input]');
  // As its handle does.
  await input.evaluate(field => { field.style.height = '150px'; });
  await clear(page, `desktop-${scheme}-tall`);
  await rests(page, '.chat-composer', 'after it grew');
});

test('a split: in the pane in use, and over to the other with the focus', async () => {
  const { page } = await open(desktop, { split: true });
  for (const [index, pane] of [[1, 'side'], [0, 'chat']]) {
    await page.locator('textarea[data-pane-input]').nth(index).click();
    await clear(page, `split-${pane}`);
    await rests(page, `[data-pane-id="${pane}"] .chat-composer`, pane);
  }
});

test('an approval in the conversation is left clear', async () => {
  const { page } = await open(desktop);
  await sendMessage(page, 'chat', 'approve');
  await page.locator('.chat-approval-dock button.allow').waitFor();
  await clear(page, 'desktop-approval');
  // Pressed for real: nothing lies over it.
  await page.locator('.chat-approval-dock button.allow').click({ timeout: 3000 });
  await page.locator('.chat-approval-dock').waitFor({ state: 'detached' });
  await rests(page, '.chat-composer', 'after the answer');
});

for (const scheme of ['light', 'dark']) test(`a phone, ${scheme}: above the composer, the keyboard, and a sheet`, async () => {
  const { page } = await open(phone, { scheme });
  await clear(page, `phone-${scheme}`);
  await rests(page, '.chat-composer', 'at rest');
  await page.locator('textarea[data-pane-input]').fill('line\n'.repeat(4));
  await clear(page, `phone-${scheme}-tall`);
  await rests(page, '.chat-composer', 'after it grew');
  // The keyboard: the page is told of less to see, as iOS does.
  await page.evaluate(() => {
    const view = window.visualViewport;
    Object.defineProperty(view, 'height', { configurable: true, get: () => 500 });
    view.dispatchEvent(new Event('resize'));
  });
  await clear(page, `phone-${scheme}-keyboard`);
  await page.evaluate(() => { delete window.visualViewport.height; window.visualViewport.dispatchEvent(new Event('resize')); });
  await page.locator('button.mobile-title').click();
  await until(() => page.locator('.bottom-sheet').evaluate(sheet => sheet.getBoundingClientRect().bottom <= innerHeight + 1), 5000, 'the sheet');
  await clear(page, `phone-${scheme}-sheet`);
});

for (const scheme of ['light', 'dark']) test(`a phone's dialog, ${scheme}: off its buttons, and not behind it`, async () => {
  const { page } = await open(phone, { scheme });
  await page.locator('button.mobile-menu').first().click();
  await page.locator('.workspace-group-label button[aria-label="添加工作区"]').click();
  await page.locator('.modal-backdrop > .dialog').waitFor();
  await clear(page, `phone-${scheme}-dialog`);
});

test('Undo outlives what comes after it, waits while pointed at, and the focus is left alone', async () => {
  const { page } = await open(desktop, { failure: false });
  const input = page.locator('textarea[data-pane-input]');
  const sessions = [];
  for (const title of ['one', 'two', 'three', 'four']) sessions.push(await chat(title));
  await page.reload();
  await input.click();
  // What is read aloud: each line once, whatever moves.
  await page.evaluate(() => {
    window.read = [];
    new MutationObserver(list => list.forEach(({ addedNodes }) => addedNodes.forEach(node => {
      if (node.parentElement?.closest('[role=status], [role=alert]')?.closest('.toast-host')) window.read.push(node.textContent);
    }))).observe(document.body, { subtree: true, childList: true });
  });
  const undo = page.locator('.toast .toast-action', { hasText: '撤销' });
  for (const [index, session] of sessions.entries()) {
    const entry = page.locator(`.workspace-groups [data-sidebar-session-id="${session.id}"]`);
    await entry.hover();
    await entry.locator('.session-archive-quick').click();
    await undo.nth(Math.min(index, 2)).waitFor();
    // The pointer on the first toast holds them all from here on.
    if (index === 2) assert.equal(await undo.count(), 3);
  }
  await undo.first().hover();
  await until(async () => (await Promise.all(sessions.map(({ id }) => desktop.api(`/sessions/${id}`)))).every(session => (session.session ?? session).archived_at), 5000, 'all archived');
  assert.equal(await undo.count(), 3, 'three on show, the fourth in line');
  await page.waitForTimeout(8500);
  assert.equal(await undo.count(), 3, 'none went under the pointer');
  await clear(page, 'desktop-undo');
  // The first one is still there to undo.
  await undo.first().click();
  await until(async () => { const answer = await desktop.api(`/sessions/${sessions[0].id}`); return !(answer.session ?? answer).archived_at; }, 5000, 'the first restored');
  await until(async () => await undo.count() === 3, 3000, 'the fourth to have its turn');
  const read = await page.evaluate(() => window.read);
  assert.equal(read.length, 4, `each read once: ${read}`);
});

test('a toast takes no focus when it comes, and gives it back when it is dismissed', async () => {
  const { page } = await open(desktop);
  const input = page.locator('textarea[data-pane-input]');
  const inInput = () => page.evaluate(() => !!document.activeElement?.matches('[data-pane-input]'));
  await input.click();
  await page.locator('.toast .toast-close').focus();
  await page.keyboard.press('Enter');
  await page.locator('.toast').waitFor({ state: 'detached' });
  assert.ok(await inInput(), 'back in the composer');
  await clear(page, 'desktop-approval-toast');
  await page.locator('.ticket-toast-close').click();
  await page.locator('.ticket-toast').waitFor({ state: 'detached' });
  assert.ok(await inInput(), 'still in the composer');
});
