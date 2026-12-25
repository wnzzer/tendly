// Files closed with changes not saved: nothing is asked, one notice opens them
// again, the file tree marks them until they are saved or given up, and no
// draft ends up in another file. TENDLY_E2E_SHOTS=dir keeps pictures.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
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

/** Holds the next read of `path`, answered by the host but not yet heard by the page. */
async function holdRead(page, path) {
  let release, arrived, taken = false;
  const wait = new Promise(done => { release = done; }), ready = new Promise(done => { arrived = done; });
  await page.route(url => url.pathname.endsWith('/file') && url.searchParams.get('path') === path, async route => {
    if (taken || route.request().method() !== 'GET') return route.fallback();
    taken = true;
    const response = await route.fetch();
    arrived();
    await wait;
    await route.fulfill({ response });
  });
  return { ready, async release() { const heard = page.waitForResponse(response => response.url().includes(`path=${path}`) && response.request().method() === 'GET'); release(); await (await heard).finished(); await page.waitForTimeout(200); } };
}
/** One file in two panes, with another tab beside it on the right to step away to. */
async function twoPanes() {
  const { root, workspace } = await folder({ 'same.txt': 'before\n', 'other.txt': 'other\n' });
  const page = await open(row(stack('left', file(workspace, 'same.txt')), stack('right', { ...file(workspace, 'same.txt'), id: 'second' }, file(workspace, 'other.txt'))));
  const left = page.locator('.dock-pane').nth(0), right = page.locator('.dock-pane').nth(1);
  await editor(left, 'same.txt').waitFor(); await editor(right, 'same.txt').waitFor();
  return { root, page, left, right, reload: left.getByRole('button', { name: '重新加载宿主机文件' }), discard: left.getByRole('button', { name: '丢弃草稿并重新加载' }) };
}
const value = pane => editor(pane, 'same.txt').inputValue();

test('typing beside a pane that is reading the file again is kept, and asked about', async () => {
  const { root, page, left, right, reload, discard } = await twoPanes();
  let held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await editor(right, 'same.txt').fill('typed beside');
  await held.release();
  assert.equal(await value(right), 'typed beside');
  await dot(page, 'same.txt').waitFor();
  await discard.waitFor();
  assert.equal(await value(left), 'typed beside');
  await shot(page, 'desktop-reload-kept');

  // Given up on purpose, and typed in again before the file came: asked again.
  held = await holdRead(page, 'same.txt');
  await discard.click(); await held.ready;
  await editor(right, 'same.txt').press('ControlOrMeta+End');
  await page.keyboard.type(' and more');
  await held.release();
  assert.equal(await value(right), 'typed beside and more');
  await discard.waitFor();

  // Changed on the host as well: the warning a conflict has, and no save over it.
  // Both panes look at the file for themselves first, so that the read held is the one asked for.
  const warned = pane => pane.locator('.inline-error', { hasText: '宿主机上的文件已被修改' });
  await writeFile(join(root, 'same.txt'), 'theirs\n');
  await warned(left).waitFor(); await warned(right).waitFor();
  held = await holdRead(page, 'same.txt');
  await discard.click(); await held.ready;
  await editor(right, 'same.txt').press('ControlOrMeta+End');
  await page.keyboard.type('!');
  await held.release();
  assert.equal(await value(right), 'typed beside and more!');
  await warned(left).waitFor();
  assert.equal(await dot(page, 'same.txt').count(), 1);

  // Nothing typed meanwhile: given up it is, in both, and a plain reload follows the host.
  await reload.click(); await discard.click();
  await until(async () => await value(left) === 'theirs\n' && await value(right) === 'theirs\n', 5000, 'the host version in both');
  await gone(dot(page, 'same.txt'), 'the mark to go');
  assert.equal(await left.locator('.inline-error').count(), 0);
  held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await held.release();
  assert.equal(await value(left), 'theirs\n');
  assert.equal(await discard.count(), 0);
  assert.deepEqual(browser.errors, []);
});

test('an answer from before a save beside it does not bring the old text back', async () => {
  const { root, page, left, right, reload } = await twoPanes();
  // Every other read takes a while: the watch on the folder would put a wrong text right again at once.
  await page.route(url => url.pathname.endsWith('/file'), async route => {
    if (route.request().method() === 'GET') await page.waitForTimeout(1500);
    await route.fallback();
  });
  const save = async text => {
    await editor(right, 'same.txt').fill(text);
    await editor(right, 'same.txt').press('ControlOrMeta+s');
    await gone(dot(page, 'same.txt'), 'the save');
    assert.equal(await readFile(join(root, 'same.txt'), 'utf8'), text);
  };
  let held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await save('saved beside\n');
  await held.release();
  assert.equal(await value(right), 'saved beside\n');
  await until(async () => await editor(left, 'same.txt').count() && await value(left) === 'saved beside\n', 8000, 'the saved text on the left');
  assert.equal(await dot(page, 'same.txt').count(), 0);

  // The check a file gets when its tab is shown again is a read like any other.
  await tab(right, 'other.txt').click();
  held = await holdRead(page, 'same.txt');
  await tab(right, 'same.txt').click(); await held.ready;
  await save('saved again\n');
  await held.release();
  assert.deepEqual([await value(left), await value(right)], ['saved again\n', 'saved again\n']);
  assert.equal(await page.locator('.file-pane .inline-error').count(), 0);
  assert.deepEqual(browser.errors, []);
});

/** Real keys, at the end of the text. */
async function type(page, pane, text) {
  await editor(pane, 'same.txt').click();
  await page.keyboard.press('ControlOrMeta+End');
  await page.keyboard.type(text);
}
const marks = async (left, right) => [await left.locator('.dirty-indicator').count(), await right.locator('.dirty-indicator').count()];

test('typed after a save beside a reload still on its way: kept, marked and asked about', async () => {
  const { root, page, left, right, reload, discard } = await twoPanes();
  const held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await type(page, right, 'one');
  await page.keyboard.press('ControlOrMeta+s');
  await gone(dot(page, 'same.txt'), 'the save');
  assert.equal(await readFile(join(root, 'same.txt'), 'utf8'), 'before\none');
  await page.keyboard.type(' two');
  await dot(page, 'same.txt').waitFor();
  await held.release();
  await editor(left, 'same.txt').waitFor();
  await page.waitForTimeout(500);
  assert.deepEqual([await value(left), await value(right)], ['before\none two', 'before\none two']);
  assert.deepEqual(await marks(left, right), [1, 1]);
  assert.equal(await dot(page, 'same.txt').count(), 1);
  await discard.waitFor();
  // The draft is as good as any: it saves over what was saved before it.
  await editor(right, 'same.txt').press('ControlOrMeta+s');
  await gone(dot(page, 'same.txt'), 'the second save');
  assert.equal(await readFile(join(root, 'same.txt'), 'utf8'), 'before\none two');
  assert.deepEqual(await marks(left, right), [0, 0]);
  await gone(discard, 'the question, with nothing left to give up');
  assert.deepEqual(browser.errors, []);
});

test('typed after the file changed on the host beside a reload still on its way: kept, marked and asked about', async () => {
  const { root, page, left, right, reload, discard } = await twoPanes();
  const held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await writeFile(join(root, 'same.txt'), 'theirs\n');
  await until(async () => await value(right) === 'theirs\n', 8000, 'the right to follow the host');
  await type(page, right, 'mine');
  await held.release();
  await editor(left, 'same.txt').waitFor();
  await page.waitForTimeout(500);
  assert.deepEqual([await value(left), await value(right)], ['theirs\nmine', 'theirs\nmine']);
  assert.deepEqual(await marks(left, right), [1, 1]);
  await discard.waitFor();
  assert.equal(await readFile(join(root, 'same.txt'), 'utf8'), 'theirs\n');
  await discard.click();
  await until(async () => await editor(left, 'same.txt').count() && await value(left) === 'theirs\n' && await value(right) === 'theirs\n', 5000, 'the host version in both');
  assert.deepEqual(await marks(left, right), [0, 0]);
  assert.deepEqual(browser.errors, []);
});

test('a draft given up is gone at once, though a tab was shown again or left before the file came', async () => {
  const { page, left, right, reload, discard } = await twoPanes();
  await type(page, right, 'give up');
  let held = await holdRead(page, 'same.txt');
  await reload.click(); await discard.click(); await held.ready;
  // The right steps away and back, and looks at the file for itself meanwhile.
  await tab(right, 'other.txt').click(); await editor(right, 'other.txt').waitFor();
  const looked = page.waitForResponse(response => response.url().includes('path=same.txt'));
  await tab(right, 'same.txt').click();
  await (await looked).finished();
  await held.release();
  await editor(left, 'same.txt').waitFor();
  await until(async () => await value(left) === 'before\n' && await value(right) === 'before\n', 5000, 'the draft to be gone from both');
  assert.deepEqual(await marks(left, right), [0, 0]);
  assert.equal(await dot(page, 'same.txt').count(), 0);
  assert.equal(await discard.count(), 0, 'not asked about again');

  // Given up on the right, which is then left before the answer.
  await type(page, right, 'this too');
  held = await holdRead(page, 'same.txt');
  await right.getByRole('button', { name: '重新加载宿主机文件' }).click();
  await right.getByRole('button', { name: '丢弃草稿并重新加载' }).click(); await held.ready;
  await tab(right, 'other.txt').click(); await editor(right, 'other.txt').waitFor();
  await held.release();
  await until(async () => await value(left) === 'before\n', 5000, 'the draft to be gone');
  await gone(dot(page, 'same.txt'), 'the mark to go');
  assert.deepEqual(browser.errors, []);
});

test('text an input method is still composing counts as typed', async () => {
  const { page, right, reload, discard } = await twoPanes();
  const held = await holdRead(page, 'same.txt');
  await reload.click(); await held.ready;
  await editor(right, 'same.txt').click();
  await page.keyboard.press('ControlOrMeta+End');
  const keys = await page.context().newCDPSession(page);
  await keys.send('Input.imeSetComposition', { text: 'ni', selectionStart: 2, selectionEnd: 2 });
  await held.release();
  await discard.waitFor();
  await keys.send('Input.insertText', { text: '你' });
  assert.equal(await value(right), 'before\n你');
  await dot(page, 'same.txt').waitFor();
  assert.deepEqual(browser.errors, []);
});
