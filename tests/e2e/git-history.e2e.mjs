// History and diffs that stay readable: a commit with many branches and tags
// keeps its subject in view, and the buttons on a hunk cover none of its words.
// Desktop, a pane of 300 pixels and a phone, light and dark. The repositories
// are made here. TENDLY_E2E_SHOTS=dir saves pictures.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const DESKTOP = { viewport: { width: 1440, height: 900 } };
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
const PLACES = [
  { name: 'desktop', device: DESKTOP },
  { name: 'desktop-dark', device: DESKTOP, dark: true },
  { name: 'wide', device: { viewport: { width: 2000, height: 900 } } },
  { name: 'pane-300', device: DESKTOP, width: 300 },
  { name: 'phone', device: PHONE, phone: true },
  { name: 'phone-dark', device: PHONE, phone: true, dark: true },
];
const SUBJECT = 'Keep the order list where it was while the next page loads';
// Git puts what comes after `@@` in the hunk's header: long enough to need the whole line.
const CONTEXT = 'export async function loadTheNextPageOfOrdersWithoutMovingTheList(cursor) {';

let gateway, browser, workspace, root;
const contexts = [];
const git = (...args) => execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', ...args], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
const source = change => [CONTEXT, ...Array.from({ length: 30 }, (_, index) => `  step(${index});`), change ? '  changed(1);' : '  before(1);', `  wide('${'x'.repeat(change ? 260 : 20)}');`, '}', ''].join('\n');
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway);
  root = join(gateway.home, 'orders');
  await mkdir(root);
  git('init', '-q', '-b', 'release/current');
  await writeFile(join(root, 'orders.js'), source(false));
  git('add', '.'); git('commit', '-qm', 'Initial');
  git('commit', '-q', '--allow-empty', '-m', SUBJECT);
  // 28 branches, the current one among them, and three tags.
  for (let index = 1; index <= 27; index++) git('branch', `feature/a-branch-with-quite-a-long-name-${String(index).padStart(2, '0')}`);
  for (const tag of ['v1.0.0', 'v1.0.1', 'v1.0.2']) git('tag', tag);
  await writeFile(join(root, 'orders.js'), source(true));
  workspace = await browser.api('/workspaces', { name: 'Orders', root_path: root });
  await setLayout(browser.api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
});
afterEach(async () => { for (const context of contexts.splice(0)) await context.close(); await browser.reset(); });
after(async () => { await browser?.close(); await gateway?.stop(); });

async function open({ name, device, dark, width }) {
  const context = await browser.browser.newContext({ locale: 'zh-CN', reducedMotion: 'reduce', colorScheme: dark ? 'dark' : 'light', ...device });
  contexts.push(context);
  await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  page.on('pageerror', error => browser.errors.push(error.message));
  await page.goto(gateway.base);
  const pane = page.locator('.git-pane');
  await pane.locator('.git-file').first().waitFor();
  if (width) await pane.evaluate((node, px) => { node.parentElement.style.width = `${px}px`; node.parentElement.style.flex = 'none'; }, width);
  const shot = async what => { if (SHOTS) { await page.waitForTimeout(300); await page.screenshot({ path: join(SHOTS, `${what}-${name}.png`) }); } };
  return { page, pane, shot };
}
/** The part of `locator` that is on show, once everything that cuts it off has. */
const shownWidth = locator => locator.evaluate(node => {
  let { left, right } = node.getBoundingClientRect();
  for (let up = node.parentElement; up; up = up.parentElement) if (getComputedStyle(up).overflowX !== 'visible') {
    const box = up.getBoundingClientRect();
    left = Math.max(left, box.left); right = Math.min(right, box.right);
  }
  return Math.max(0, right - left);
});

for (const place of PLACES) test(`a commit with 28 branches says what it is: ${place.name}`, async () => {
  const { page, pane, shot } = await open(place);
  await pane.getByRole('tab', { name: /历史/ }).click();
  const row = pane.locator('.git-log-row', { hasText: SUBJECT });
  await row.waitFor();
  await shot('history');
  const said = await shownWidth(row.locator('.git-log-subject')), line = await shownWidth(row.locator('.git-log-text'));
  assert.ok(said >= Math.min(line * 0.4, 200), `${said}px of the subject on show, of ${line}`);
  // A line too short for two names has one that can be read.
  const badges = row.locator('.git-ref:not(.more):visible'), names = line > 340 ? 2 : 1;
  assert.equal(await badges.count(), names, 'two names at most');
  assert.equal(await badges.first().innerText(), 'release/current', 'the current branch first');
  const more = row.locator('.git-ref.more:visible');
  assert.equal(await more.innerText(), `+${31 - names}`);
  assert.ok(await shownWidth(badges.first()) >= 60, 'its name can be read');
  assert.ok(await shownWidth(more) >= 20);
  assert.match(await more.getAttribute('title'), /a-long-name-27/, 'the others are named');

  await row.click();
  const head = pane.locator('.git-commit-head');
  await head.locator('h3', { hasText: SUBJECT }).waitFor();
  await shot('detail');
  assert.equal(await head.locator('.git-ref:not(.more)').count(), 2, 'folded in the detail too');
  const toggle = head.locator('button.git-ref.more');
  assert.equal(await toggle.getAttribute('aria-expanded'), 'false');
  if (place.phone) {
    const reach = await toggle.evaluate(node => { const { x, y, width, height } = node.getBoundingClientRect(); return [[x + width / 2, y + height / 2 - 18], [x + width / 2, y + height / 2 + 18]].every(([px, py]) => document.elementFromPoint(px, py) === node); });
    assert.ok(reach, 'a finger can hit it');
    await toggle.tap();
  } else { await toggle.focus(); await page.keyboard.press('Enter'); }
  await until(async () => (await head.locator('.git-ref:not(.more)').count()) === 31, 3000, 'all of them');
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true');
  if (!place.phone) assert.ok(await toggle.evaluate(node => node === document.activeElement), 'the focus stays on it');
  await shot('detail-all');
  if (!place.phone) await page.keyboard.press('Space'); else await toggle.tap();
  await until(async () => (await head.locator('.git-ref:not(.more)').count()) === 2, 3000, 'two again');
  assert.deepEqual(browser.errors, []);
});

test('a commit found by a branch it folded away shows that branch', async () => {
  const { pane } = await open(PLACES[0]);
  await pane.getByRole('tab', { name: /历史/ }).click();
  await pane.locator('.git-search input').fill('long-name-19');
  const row = pane.locator('.git-log-row');
  await until(async () => (await row.count()) === 1, 3000, 'one commit');
  assert.deepEqual(await row.locator('.git-ref:visible').allInnerTexts(), ['release/current', 'feature/a-branch-with-quite-a-long-name-19', '+29']);
});

for (const place of PLACES) test(`the buttons on a hunk cover none of its words: ${place.name}`, async () => {
  const { page, pane, shot } = await open(place);
  if (place.phone) await pane.locator('.git-file-open').first().click();
  const lines = pane.locator('.diff-lines'), hunk = lines.locator('.diff-line.hunk');
  await hunk.locator('button').first().waitFor();
  await page.waitForTimeout(400);
  await hunk.scrollIntoViewIfNeeded();
  await shot('hunk');
  /** Boxes of the header's words, line by line, and of its buttons; and whether the buttons are in view. */
  const look = () => hunk.evaluate(node => {
    const range = document.createRange(); range.selectNodeContents(node.querySelector('code'));
    const plain = ({ left, right, top, bottom }) => ({ left, right, top, bottom });
    const view = node.closest('.diff-lines').getBoundingClientRect();
    return { view: plain(view), words: [...range.getClientRects()].map(plain), buttons: [...node.querySelectorAll('button')].map(button => plain(button.getBoundingClientRect())) };
  });
  // Also with the diff scrolled sideways, where the buttons stay.
  for (const scrolled of [0, 400]) {
    await lines.evaluate((node, left) => { node.scrollLeft = left; }, scrolled);
    const { view, words, buttons } = await look();
    assert.equal(buttons.length, 2);
    for (const button of buttons) {
      assert.ok(button.left >= view.left && button.right <= view.right + 1, `in view, scrolled by ${scrolled}`);
      for (const word of words) assert.ok(word.right <= button.left || word.left >= button.right || word.bottom <= button.top || word.top >= button.bottom, `clear of the words, scrolled by ${scrolled}: ${JSON.stringify({ word, button })}`);
    }
    for (const word of words) assert.ok(word.left >= view.left && word.right <= view.right + 1, `all of the words in view, scrolled by ${scrolled}`);
  }
  await shot('hunk-scrolled');
  if (place.phone) assert.ok(await hunk.locator('button').evaluateAll(nodes => nodes.every(node => { const { x, y, width, height } = node.getBoundingClientRect(); return width >= 40 && [-18, 18].every(by => document.elementFromPoint(x + width / 2, y + height / 2 + by) === node); })), 'a finger can hit them');
  // Discarding still asks first.
  await hunk.getByRole('button', { name: '丢弃', exact: true }).click();
  const dialog = page.getByRole('dialog');
  await dialog.getByText('丢弃这个片段？').waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await dialog.count()) === 0, 3000, 'the question to go');
  assert.equal(await readFile(join(root, 'orders.js'), 'utf8'), source(true), 'nothing discarded');
  assert.deepEqual(browser.errors, []);
});
