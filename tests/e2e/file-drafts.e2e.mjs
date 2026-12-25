// Files closed with changes not saved: nothing is asked, one notice opens them
// again, the file tree marks them until they are saved or given up, and no
// draft ends up in another file. TENDLY_E2E_SHOTS=dir keeps pictures.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { openBrowser, row, setLayout, startGateway, until } from './harness.mjs';

const { TENDLY_E2E_SHOTS: SHOTS } = process.env;
let gateway, browser;
before(async () => { gateway = await startGateway(); browser = await openBrowser(gateway, { width: 1600, height: 900 }); });
afterEach(async () => {
  // Reads made slow or held may still be on their way.
  for (const page of browser.context.pages()) await page.unrouteAll({ behavior: 'ignoreErrors' });
  await browser.reset();
});
after(async () => { await browser?.close(); await gateway?.stop(); });

const LONG = Array.from({ length: 300 }, (_, index) => `line ${index + 1}\n`).join('');
let count = 0;
async function folder(files) {
  const root = join(gateway.home, `files-${++count}`);
  for (const [path, content] of Object.entries(files)) { await mkdir(dirname(join(root, path)), { recursive: true }); await writeFile(join(root, path), content); }
  execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: root });
  return { root, workspace: await browser.api('/workspaces', { name: `Files ${count}`, root_path: root }) };
}
const file = (workspace, path) => ({ type: 'pane', id: `file-${workspace.id}:${encodeURIComponent(path)}`, kind: 'editor', title: path.split('/').pop(), metadata: { workspace_id: workspace.id, path } });
const stack = (id, ...panes) => ({ type: 'stack', kind: 'stack', id, panes, activePaneId: panes[0].id });
async function open(root) {
  await setLayout(browser.api, root);
  const page = await browser.newPage(); page.setDefaultTimeout(8000);
  await page.goto(gateway.base);
  await page.locator('.dock-pane, .dock-compact-content').first().waitFor();
  return page;
}
const tab = (page, name) => page.locator(`.dock-tab:has(.dock-tab-title:text-is("${name}"))`);
const tabs = page => page.locator('.dock-tab-title').allInnerTexts();
const editor = (page, path) => page.locator(`textarea.code-editor[aria-label="编辑 ${path}"]`);
const treeRow = (page, path) => page.locator(`.explorer-panel .tree-row[title="${path}"]`);
const dot = (page, path) => treeRow(page, path).locator('.tree-unsaved');
const toast = page => page.locator('.toast');
/** Types at the end of a file, once its tab is in front. */
async function edit(page, path, text = 'mine') {
  await tab(page, path.split('/').pop()).click();
  await editor(page, path).click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type(text);
}
async function tabAction(page, name, action) {
  await tab(page, name).click({ button: 'right' });
  await page.getByRole('menuitem', { name: '关闭此标签页' }).hover();
  await page.getByRole('menuitem', { name: action, exact: true }).click();
}
const gone = (locator, what) => until(async () => await locator.count() === 0, 5000, what);
const focused = page => page.evaluate(() => { const at = document.activeElement; return at?.dataset.paneTabId ? `tab ${at.querySelector('.dock-tab-title').textContent}` : at?.getAttribute('aria-label') ?? at?.tagName; });
async function shot(page, name) {
  if (!SHOTS) return;
  await mkdir(SHOTS, { recursive: true });
  for (const colorScheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme });
    await page.waitForTimeout(300);
    await page.screenshot({ path: join(SHOTS, `${name}-${colorScheme}.png`) });
  }
  await page.emulateMedia({ colorScheme: 'light' });
}

test('a file closed unsaved says so, comes back where it was, and is marked until it is saved', async () => {
  const { root, workspace } = await folder({ 'README.md': '# Read me\n', 'long.txt': LONG, 'plain.txt': 'plain\n' });
  const page = await open(stack('s', file(workspace, 'README.md'), file(workspace, 'long.txt'), file(workspace, 'plain.txt')));
  // Nothing to say about a file that was not changed.
  await tab(page, 'plain.txt').click();
  await editor(page, 'plain.txt').waitFor();
  await tab(page, 'plain.txt').locator('.dock-tab-close').click();
  await gone(tab(page, 'plain.txt'), 'plain.txt to close');
  await tab(page, 'long.txt').click();
  await editor(page, 'long.txt').click();
  // Line 200, with its line shown in the middle.
  const caret = LONG.indexOf('line 200\n');
  await editor(page, 'long.txt').evaluate((input, at) => { input.setSelectionRange(at, at); input.scrollTop = 3600; }, caret);
  await page.keyboard.type('mine ');
  const before = await editor(page, 'long.txt').evaluate(input => [input.selectionStart, input.selectionEnd, input.scrollTop]);
  assert.ok(before[2] > 1000, 'scrolled well into the file');
  await dot(page, 'long.txt').waitFor();
  assert.equal(await toast(page).count(), 0);
  await tab(page, 'long.txt').locator('.dock-tab-close').click();
  await gone(tab(page, 'long.txt'), 'long.txt to close without a question');
  await toast(page).waitFor();
  assert.match(await toast(page).innerText(), /long\.txt 有未保存的修改，已保留\s+重新打开/);
  assert.equal(await focused(page), 'tab README.md');
  assert.equal(await dot(page, 'long.txt').count(), 1);
  assert.equal(await dot(page, 'README.md').count(), 0);
  await shot(page, 'desktop-closed-one');
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await editor(page, 'long.txt').waitFor();
  assert.equal(await editor(page, 'long.txt').inputValue(), LONG.replace('line 200\n', 'mine line 200\n'));
  await until(async () => await focused(page) === '编辑 long.txt', 5000, 'the editor to have the focus');
  assert.deepEqual(await editor(page, 'long.txt').evaluate(input => [input.selectionStart, input.selectionEnd, input.scrollTop]), before);
  await shot(page, 'desktop-reopened');
  await page.keyboard.press('ControlOrMeta+s');
  await gone(dot(page, 'long.txt'), 'the dot to go once saved');
  assert.match(await readFile(join(root, 'long.txt'), 'utf8'), /mine line 200\n/);
  assert.deepEqual(browser.errors, []);
});

test('closing the others or all of them is one notice that opens them all again', async () => {
  const { workspace } = await folder({ 'a.txt': 'a\n', 'src/deep/b.txt': 'b\n', 'c.txt': 'c\n', 'd.txt': 'd\n' });
  const paths = ['a.txt', 'src/deep/b.txt', 'c.txt', 'd.txt'];
  const page = await open(stack('s', ...paths.map(path => file(workspace, path))));
  for (const path of paths.slice(0, 3)) await edit(page, path);
  // The folder says it for what is folded inside, and leaves it to the rows once open.
  await dot(page, 'src').waitFor();
  await treeRow(page, 'src').click();
  await dot(page, 'src/deep').waitFor();
  assert.equal(await dot(page, 'src').count(), 0);
  await treeRow(page, 'src/deep').click();
  await dot(page, 'src/deep/b.txt').waitFor();
  await treeRow(page, 'src').click();
  await dot(page, 'src').waitFor();

  await tabAction(page, 'd.txt', '关闭其他标签页');
  await until(async () => (await tabs(page)).join() === 'd.txt', 5000, 'the others to close');
  await toast(page).first().waitFor();
  assert.equal(await toast(page).count(), 1);
  assert.match(await toast(page).innerText(), /^3 个文件有未保存的修改，已保留/);
  await until(async () => await focused(page) === 'tab d.txt', 5000, 'the focus on the tab left');
  await shot(page, 'desktop-closed-others');
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await until(async () => (await tabs(page)).length === 4, 5000, 'all three to open again');
  assert.deepEqual((await tabs(page)).sort(), ['a.txt', 'b.txt', 'c.txt', 'd.txt']);

  await gone(toast(page), 'the first notice to go');
  await tabAction(page, 'c.txt', '关闭全部标签页');
  await page.locator('.dock-empty').waitFor();
  await toast(page).first().waitFor();
  assert.equal(await toast(page).count(), 1);
  assert.match(await toast(page).innerText(), /^3 个文件有未保存的修改，已保留/);
  assert.notEqual(await focused(page), 'BODY');
  await shot(page, 'desktop-closed-all');
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await until(async () => (await tabs(page)).length === 3, 5000, 'the three unsaved to open again');
  for (const path of paths.slice(0, 3)) {
    await tab(page, path.split('/').pop()).click();
    assert.equal(await editor(page, path).inputValue(), `${path.split('/').pop()[0]}\nmine`);
  }
  // Given up: the file is read again, and nothing marks it.
  await page.getByRole('button', { name: '重新加载宿主机文件' }).click();
  await page.getByRole('button', { name: '丢弃草稿并重新加载' }).click();
  await gone(dot(page, 'c.txt'), 'the dot to go with the draft');
  assert.equal(await dot(page, 'a.txt').count(), 1);
  assert.deepEqual(browser.errors, []);
});

test('a file changed on disk while closed comes back with the draft and the warning, and is not overwritten', async () => {
  const { root, workspace } = await folder({ 'a.txt': 'a\n', 'b.txt': 'b\n' });
  const page = await open(stack('s', file(workspace, 'a.txt'), file(workspace, 'b.txt')));
  await edit(page, 'a.txt');
  await tab(page, 'a.txt').locator('.dock-tab-close').click();
  await toast(page).waitFor();
  await writeFile(join(root, 'a.txt'), 'theirs\n');
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await page.locator('.file-pane .inline-error', { hasText: '宿主机上的文件已被修改' }).waitFor();
  assert.equal(await editor(page, 'a.txt').inputValue(), 'a\nmine');
  await shot(page, 'desktop-reopened-conflict');
  await editor(page, 'a.txt').press('ControlOrMeta+s');
  await until(() => browser.errors.some(error => error.startsWith('409 PUT')), 5000, 'the save to be refused');
  assert.equal(await readFile(join(root, 'a.txt'), 'utf8'), 'theirs\n');
  assert.equal(await dot(page, 'a.txt').count(), 1);
  assert.deepEqual(browser.errors.filter(error => !error.startsWith('409 PUT')), []);
});

test('the same name in two workspaces, and one file in two panes, keep to their own', async () => {
  const one = await folder({ 'README.md': 'one\n', 'other.txt': 'other\n' }), two = await folder({ 'README.md': 'two\n' });
  await browser.context.addInitScript(() => { try { localStorage.setItem('tendly.markdown-mode.v1', 'source'); } catch { /* A sandboxed page has none. */ } });
  const second = { ...file(one.workspace, 'other.txt'), id: 'second-view' };
  const page = await open(row(stack('left', file(one.workspace, 'other.txt'), file(one.workspace, 'README.md')), stack('right', file(two.workspace, 'README.md'), second)));
  const left = page.locator('.dock-pane').nth(0), right = page.locator('.dock-pane').nth(1);
  const input = side => side.locator('textarea.code-editor');
  const write = async (side, text) => { await input(side).click(); await page.keyboard.press('ControlOrMeta+End'); await page.keyboard.type(text); };
  await tab(left, 'README.md').click();
  await write(left, 'mine');
  await dot(page, 'README.md').waitFor();
  // The other workspace's tree has a README.md too, and it is not the one changed.
  await input(right).click();
  await page.locator('.explorer-panel', { hasNotText: 'other.txt' }).locator('.tree-row').first().waitFor();
  assert.equal(await dot(page, 'README.md').count(), 0);
  assert.equal(await input(right).inputValue(), 'two\n');
  await tab(left, 'README.md').locator('.dock-tab-close').click();
  await toast(page).waitFor();
  await input(right).click();
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await until(async () => (await tabs(left)).includes('README.md'), 5000, 'it to open where it was');
  assert.deepEqual([await input(left).inputValue(), await input(right).inputValue()], ['one\nmine', 'two\n']);
  await gone(toast(page), 'the notice to go');

  // One file in two panes is one draft: closing one of them leaves it on screen.
  await tab(left, 'other.txt').click();
  await tab(right, 'other.txt').click();
  await write(left, 'both');
  assert.equal(await input(right).inputValue(), 'other\nboth');
  await tab(right, 'other.txt').locator('.dock-tab-close').click();
  await gone(tab(right, 'other.txt'), 'the second view to close');
  await page.waitForTimeout(300);
  assert.equal(await toast(page).count(), 0, 'it is still open beside');
  await tab(left, 'other.txt').locator('.dock-tab-close').click();
  await toast(page).waitFor();
  assert.match(await toast(page).innerText(), /^other\.txt 有未保存的修改/);
  assert.deepEqual(browser.errors, []);
});

test('the notice opens the file again from a page over the canvas, and an unsaved web page as its source', async () => {
  const { workspace } = await folder({ 'page.html': '<p>saved</p>\n', 'b.txt': 'b\n' });
  const page = await open(stack('s', file(workspace, 'page.html'), file(workspace, 'b.txt')));
  await page.getByRole('button', { name: '源码', exact: true }).click();
  await edit(page, 'page.html', '<p>mine</p>');
  await tab(page, 'page.html').locator('.dock-tab-close').click();
  await toast(page).waitFor();
  await toast(page).hover();
  await page.getByRole('button', { name: '设置', exact: true }).first().click();
  await page.locator('.settings-layout').waitFor();
  await toast(page).getByRole('button', { name: '重新打开' }).click();
  await editor(page, 'page.html').waitFor();
  assert.equal(await editor(page, 'page.html').inputValue(), '<p>saved</p>\n<p>mine</p>');
  assert.deepEqual(browser.errors, []);
});

test('on a phone, closing from the list of views says so and opens it again', async () => {
  const { workspace } = await folder({ 'docs/a.txt': 'a\n', 'b.txt': 'b\n' });
  const phone = await openBrowser(gateway, { width: 390, height: 844 }, { context: { hasTouch: true, isMobile: true } });
  try {
    await setLayout(phone.api, stack('s', file(workspace, 'docs/a.txt'), file(workspace, 'b.txt')));
    const page = await phone.newPage(); page.setDefaultTimeout(8000);
    await page.goto(gateway.base);
    await editor(page, 'docs/a.txt').fill('a\nmine');
    await page.locator('.mobile-title').tap();
    await page.locator('.switcher-list').waitFor();
    await page.locator('.switcher-item', { hasText: 'a.txt' }).locator('.switcher-close').tap();
    await toast(page).waitFor();
    assert.match(await toast(page).innerText(), /^a\.txt 有未保存的修改，已保留/);
    await shot(page, 'phone-closed-one');
    await toast(page).getByRole('button', { name: '重新打开' }).tap();
    await page.locator('.switcher-list').waitFor({ state: 'detached' });
    await editor(page, 'docs/a.txt').waitFor();
    assert.equal(await editor(page, 'docs/a.txt').inputValue(), 'a\nmine');
    await page.locator('.mobile-title').tap();
    await page.locator('.sheet-row', { hasText: '文件' }).last().tap();
    await dot(page, 'docs').waitFor();
    await shot(page, 'phone-tree');
    assert.deepEqual(phone.errors, []);
  } finally { await phone.close(); }
});

/**
 * Holds the next `method` request for `path`: handled by the host, its answer
 * not yet heard by the page. `meanwhile` runs on the host first, `after` once it answered.
 */
async function hold(page, method, { meanwhile, after } = {}) {
  let release, arrived, taken = false;
  const wait = new Promise(done => { release = done; }), ready = new Promise(done => { arrived = done; });
  const matching = url => url.pathname.endsWith('/file') && url.searchParams.get('path') === 'same.txt';
  await page.route(matching, async route => {
    if (taken || route.request().method() !== method) return route.fallback();
    taken = true;
    await meanwhile?.();
    const response = await route.fetch();
    await after?.();
    arrived();
    const how = await wait;
    // Given up by the page meanwhile, there is nobody left to answer.
    await (how === 'answer' ? route.fulfill({ response }) : how === 'offline' ? route.abort('internetdisconnected') : route.fulfill({ status: 500, json: { error: 'the disk is on fire' } })).catch(() => {});
  });
  return { ready, async release(how = 'answer') { release(how); await page.waitForTimeout(300); } };
}
/** One file in two panes, with another tab beside each to step away to. */
async function twoPanes() {
  const { root, workspace } = await folder({ 'same.txt': 'before\n', 'other.txt': 'other\n' });
  const beside = side => ({ ...file(workspace, 'other.txt'), id: `other-${side}` });
  const page = await open(row(stack('left', file(workspace, 'same.txt'), beside('left')), stack('right', { ...file(workspace, 'same.txt'), id: 'second' }, beside('right'))));
  const left = page.locator('.dock-pane').nth(0), right = page.locator('.dock-pane').nth(1);
  await editor(left, 'same.txt').waitFor(); await editor(right, 'same.txt').waitFor();
  return { root, path: join(root, 'same.txt'), page, left, right, reload: left.getByRole('button', { name: '重新加载宿主机文件' }), discard: left.getByRole('button', { name: '丢弃草稿并重新加载' }) };
}
const value = pane => editor(pane, 'same.txt').inputValue();
const locked = pane => editor(pane, 'same.txt').evaluate(input => input.readOnly);
const saying = pane => pane.locator('.content-footer', { hasText: '正在重新加载…' });
/** Real keys, at the end of the text. */
async function type(page, pane, text) {
  await editor(pane, 'same.txt').click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type(text);
}
const marks = async (left, right) => [await left.locator('.dirty-indicator').count(), await right.locator('.dirty-indicator').count()];
const both = (left, right, text, what) => until(async () => await value(left) === text && await value(right) === text, 5000, what);
/** Both panes take typing again, and a save goes through. */
async function writable({ page, path, left, right }) {
  await until(async () => !await locked(left) && !await locked(right), 5000, 'both panes to take typing again');
  assert.equal(await saying(page).count(), 0);
  await type(page, right, '!');
  const text = await value(right);
  assert.match(text, /!$/);
  assert.equal(await value(left), text);
  await page.keyboard.press('ControlOrMeta+s');
  await gone(dot(page, 'same.txt'), 'the save');
  assert.equal(await readFile(path, 'utf8'), text);
}

// The two that were still lost before typing was held back (RVUX2, third
// round). Whatever the page let in must be there in the end, or be asked about.
for (const text of ['x', 'y']) test(`typed ${text} beside a reload that read a text the host had for a moment only: not lost`, async () => {
  const { path, page, left, right, reload } = await twoPanes();
  const held = await hold(page, 'GET', { meanwhile: () => writeFile(path, 'before\nx'), after: () => writeFile(path, 'other\n') });
  // The looks that follow wait too, so that the held answer comes first.
  let unblock, looks = 0; const checks = new Promise(done => { unblock = done; });
  await page.route(url => url.pathname.endsWith('/file'), async route => { if (looks++ && route.request().method() === 'GET') await checks; await route.fallback(); });
  await reload.click(); await held.ready;
  await type(page, right, text);
  const taken = await value(right);
  await held.release();
  unblock();
  await page.waitForTimeout(1200);
  if (taken !== 'before\n') assert.equal(await value(right), taken, 'what was typed is still there');
  await both(left, right, 'other\n', 'the text the host has');
  assert.deepEqual(await marks(left, right), [0, 0]);
  assert.deepEqual(browser.errors, []);
});

for (const text of ['e', 'x']) test(`typed ${text} where an e was deleted, that deletion saved and given up before either answer: not lost`, async () => {
  const at = await twoPanes(), { path, page, left, right, reload, discard } = at;
  const keys = async (...all) => { for (const key of all) await page.keyboard.press(key); };
  await editor(right, 'same.txt').click(); await keys('ControlOrMeta+End', 'ArrowLeft', 'Backspace');
  const save = await hold(page, 'PUT');
  await keys('ControlOrMeta+s'); await save.ready;
  assert.equal(await readFile(path, 'utf8'), 'befor\n');
  const read = await hold(page, 'GET');
  await reload.click(); await discard.click();
  // The file is not read before the save is over.
  const order = await Promise.race([read.ready.then(() => 'read'), page.waitForTimeout(700).then(() => 'waits')]);
  await editor(right, 'same.txt').click(); await keys('ControlOrMeta+End', 'ArrowLeft', text);
  const taken = await value(right);
  if (order === 'read') await read.release();
  await save.release(); await read.ready; await read.release();
  await page.waitForTimeout(700);
  if (taken !== 'befor\n') assert.equal(await value(right), taken, 'what was typed is still there');
  assert.equal(order, 'waits');
  await both(left, right, 'befor\n', 'the text the host has');
  await editor(right, 'same.txt').click();
  await keys('ControlOrMeta+End', 'ArrowLeft', text);
  assert.equal(await value(left), `befor${text}\n`);
  assert.deepEqual(await marks(left, right), [1, 1]);
  await writable(at);
  assert.deepEqual(browser.errors, []);
});

test('a reload holds typing and saving back in both panes, says so if it takes a moment, and ends with the answer', async () => {
  const at = await twoPanes(), { path, page, left, right, reload, discard } = at;
  await type(page, right, 'mine');
  await writeFile(path, 'theirs\n');
  await left.locator('.inline-error', { hasText: '宿主机上的文件已被修改' }).waitFor();
  const held = await hold(page, 'GET');
  await reload.click();
  assert.equal(await locked(right), false, 'not while it is only asked about');
  await discard.click(); await held.ready;
  await saying(left).waitFor(); await saying(right).waitFor();
  assert.deepEqual([await locked(left), await locked(right)], [true, true]);
  for (const pane of [left, right]) {
    await type(page, pane, 'no'); await page.keyboard.press('Backspace'); await page.keyboard.press('ControlOrMeta+z');
    assert.equal(await pane.locator('.small-button.primary').isDisabled(), true);
    await page.keyboard.press('ControlOrMeta+s');
  }
  assert.deepEqual([await value(left), await value(right)], ['before\nmine', 'before\nmine']);
  await shot(page, 'desktop-reloading');
  await held.release();
  await both(left, right, 'theirs\n', 'the host version in both');
  assert.deepEqual(await marks(left, right), [0, 0]);
  assert.equal(await left.locator('.inline-error').count(), 0);
  assert.equal(await discard.count(), 0, 'not asked about again');
  await writable(at);
  assert.deepEqual(browser.errors, []);
});

for (const [how, said, error] of [['offline', /无法连接/, /ERR_INTERNET/], ['refused', /disk is on fire/, /^500 GET/]]) test(`a reload that ends ${how} keeps the draft and takes typing again`, async () => {
  const at = await twoPanes(), { page, left, right, reload, discard } = at;
  await type(page, right, 'mine');
  const held = await hold(page, 'GET');
  await reload.click(); await discard.click(); await held.ready;
  await held.release(how);
  await left.locator('.inline-error', { hasText: said }).waitFor();
  assert.deepEqual([await value(left), await value(right)], ['before\nmine', 'before\nmine']);
  assert.deepEqual(await marks(left, right), [1, 1]);
  await writable(at);
  assert.deepEqual(browser.errors.filter(text => !error.test(text)), []);
});

test('a file deleted while it is reloaded: the draft stays, it is said, and typing goes on', async () => {
  const { path, page, left, right, reload, discard } = await twoPanes();
  await type(page, right, 'mine');
  const held = await hold(page, 'GET', { meanwhile: () => rm(path) });
  await reload.click(); await discard.click(); await held.ready; await held.release();
  for (const pane of [left, right]) await pane.locator('.inline-error').waitFor();
  await until(async () => !await locked(left) && !await locked(right), 5000, 'both panes to take typing again');
  await type(page, right, '!');
  assert.deepEqual([await value(left), await value(right)], ['before\nmine!', 'before\nmine!']);
  assert.deepEqual(browser.errors.filter(text => !text.startsWith('404 GET')), []);
});

test('no answer for 10 seconds: the reload is given up, said, and nothing changed', async () => {
  const at = await twoPanes(), { page, left, right, reload, discard } = at;
  await type(page, right, 'mine');
  const held = await hold(page, 'GET');
  await reload.click(); await discard.click(); await held.ready;
  await page.waitForTimeout(8000);
  assert.equal(await locked(right), true, 'not given up early');
  await left.locator('.inline-error', { hasText: '10 秒内没能重新加载' }).waitFor({ timeout: 5000 });
  assert.deepEqual([await value(left), await value(right)], ['before\nmine', 'before\nmine']);
  await writable(at);
  await held.release();
  assert.equal(await value(right), 'before\nmine!', 'an answer after that counts for nothing');
  assert.deepEqual(browser.errors, []);
});

for (const [how, leave] of [['stepped away from', ({ left }) => tab(left, 'other.txt').click()], ['closed', ({ left }) => tab(left, 'same.txt').locator('.dock-tab-close').click()]])
  test(`the pane that asked is ${how} before the answer: the draft is given up all the same, and the other takes typing`, async () => {
    const at = await twoPanes(), { path, page, left, right, reload, discard } = at;
    await type(page, right, 'mine');
    const held = await hold(page, 'GET');
    await reload.click(); await discard.click(); await held.ready;
    await leave(at);
    await editor(left, 'other.txt').waitFor();
    assert.equal(await locked(right), true);
    await held.release();
    await until(async () => await value(right) === 'before\n' && !await locked(right), 5000, 'the draft to be gone');
    await gone(dot(page, 'same.txt'), 'the mark to go');
    await type(page, right, '!');
    await page.keyboard.press('ControlOrMeta+s');
    await gone(dot(page, 'same.txt'), 'the save');
    assert.equal(await readFile(path, 'utf8'), 'before\n!');
    assert.deepEqual(browser.errors, []);
  });

test('an input method composing beside a reload finishes first, and what it typed is asked about', async () => {
  const at = await twoPanes(), { page, left, right, reload, discard } = at;
  const keys = await page.context().newCDPSession(page);
  const compose = async text => {
    await editor(right, 'same.txt').click(); await page.keyboard.press('ControlOrMeta+End');
    await keys.send('Input.imeSetComposition', { text, selectionStart: text.length, selectionEnd: text.length });
  };
  // A click would end the composition: the button is pressed without taking the focus.
  const press = button => button.evaluate(element => element.click());
  let reads = 0;
  await compose('ni');
  page.on('request', request => { if (request.method() === 'GET' && request.url().includes('path=same.txt')) reads++; });
  await press(reload);
  await saying(left).waitFor();
  assert.deepEqual([await locked(left), await locked(right)], [true, false], 'all but the one composing');
  assert.equal(reads, 0, 'not read yet');
  await keys.send('Input.insertText', { text: '你' });
  await discard.waitFor();
  assert.deepEqual([await value(left), await value(right)], ['before\n你', 'before\n你']);
  assert.deepEqual(await marks(left, right), [1, 1]);
  // Given up on purpose while the next word is composed: that word was not part of it.
  await compose('hao');
  await press(discard);
  await saying(left).waitFor();
  await keys.send('Input.insertText', { text: '好' });
  await discard.waitFor();
  assert.deepEqual([await value(left), await value(right)], ['before\n你好', 'before\n你好']);
  await discard.click();
  await both(left, right, 'before\n', 'the draft to be gone');
  await writable(at);
  assert.deepEqual(browser.errors, []);
});

test('at its usual speed a reload is not seen: no message, no blank, the caret where it was', async () => {
  const { page, left, right, reload } = await twoPanes();
  await editor(left, 'same.txt').evaluate(input => { input.focus(); input.setSelectionRange(3, 3); });
  // Every change to either pane, however short.
  await page.evaluate(() => {
    window.seen = [];
    const note = () => { for (const pane of document.querySelectorAll('.file-pane')) { window.seen.push(pane.querySelector('.content-footer').innerText, pane.querySelector('textarea') ? 'editor' : 'blank', `reload ${pane.querySelector('[aria-label="重新加载宿主机文件"]').disabled}`); } };
    note(); new MutationObserver(note).observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true });
  });
  for (let i = 0; i < 5; i++) {
    const answer = page.waitForResponse(response => response.url().includes('path=same.txt'));
    await reload.click(); await (await answer).finished();
    await until(async () => !await locked(left), 5000, 'the end of it');
  }
  const seen = [...new Set(await page.evaluate(() => window.seen))];
  assert.equal(seen.length, 3, seen.join(' | '));
  assert.ok(seen.includes('editor') && seen.includes('reload false') && !seen.some(text => text.includes('正在')), seen.join(' | '));
  assert.equal(await editor(left, 'same.txt').evaluate(input => input.selectionStart), 3);
  assert.equal(await value(right), 'before\n');
  assert.deepEqual(browser.errors, []);
});

test('reloading a rendered web page draws it anew, though its own text is the same', async () => {
  const { root, workspace } = await folder({ 'page.html': '<link rel="stylesheet" href="page.css"><p>text</p>\n', 'page.css': 'p { color: rgb(1, 2, 3) }\n' });
  const page = await open(stack('s', file(workspace, 'page.html')));
  const color = () => page.frameLocator('.html-page-frame').locator('p').evaluate(element => getComputedStyle(element).color);
  await until(async () => await color() === 'rgb(1, 2, 3)', 5000, 'the page');
  await writeFile(join(root, 'page.css'), 'p { color: rgb(4, 5, 6) }\n');
  await page.getByRole('button', { name: '重新加载宿主机文件' }).click();
  await until(async () => await color().catch(() => '') === 'rgb(4, 5, 6)', 5000, 'the page drawn anew');
  assert.deepEqual(browser.errors, []);
});

test('a look at the file nobody asked for holds nothing back, and does not count once something was typed or saved', async () => {
  const { path, page, left, right } = await twoPanes();
  // The host has "x" for a moment, then something else; the same x is typed before the answer comes.
  await tab(right, 'other.txt').click(); await editor(right, 'other.txt').waitFor();
  let held = await hold(page, 'GET', { meanwhile: () => writeFile(path, 'before\nx'), after: () => writeFile(path, 'other\n') });
  await tab(right, 'same.txt').click(); await held.ready;
  assert.deepEqual([await locked(left), await locked(right)], [false, false]);
  await type(page, left, 'x');
  await held.release();
  await left.locator('.inline-error', { hasText: '宿主机上的文件已被修改' }).waitFor();
  assert.deepEqual([await value(left), await value(right)], ['before\nx', 'before\nx']);
  assert.deepEqual(await marks(left, right), [1, 1]);
  await left.getByRole('button', { name: '重新加载宿主机文件' }).click();
  await left.getByRole('button', { name: '丢弃草稿并重新加载' }).click();
  await both(left, right, 'other\n', 'the host version in both');

  // An answer from before a save does not bring the old text back.
  await tab(right, 'other.txt').click(); await editor(right, 'other.txt').waitFor();
  held = await hold(page, 'GET');
  await tab(right, 'same.txt').click(); await held.ready;
  await editor(right, 'same.txt').fill('saved\n');
  await editor(right, 'same.txt').press('ControlOrMeta+s');
  await gone(dot(page, 'same.txt'), 'the save');
  await held.release();
  assert.deepEqual([await value(left), await value(right)], ['saved\n', 'saved\n']);
  assert.equal(await page.locator('.file-pane .inline-error').count(), 0);
  assert.equal(await readFile(path, 'utf8'), 'saved\n');
  assert.deepEqual(browser.errors, []);
});
