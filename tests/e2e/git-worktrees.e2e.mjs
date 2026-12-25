// The Git pane's worktrees: seen, opened and deleted from their own list, one
// at a time or all that is safe, by pointer and by keyboard, at every width.
// `/worktrees/cleanup` is answered by git-preview.mjs; opening, deleting and
// forcing go to the real gateway, on its throwaway repository.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { startGitPreview } from './git-preview.mjs';
import { openBrowser, setLayout, until } from './harness.mjs';

let preview, browser;
before(async () => { preview = await startGitPreview(); browser = await openBrowser(preview, { width: 1440, height: 900 }); });
afterEach(async () => { preview.state.cleanup = true; preview.state.refuse = undefined; preview.state.drop = undefined; preview.state.calls.length = 0; await browser.reset(); });
after(async () => { await browser?.close(); await preview?.stop(); });

const pathOf = branch => preview.trees.find(tree => tree.branch === branch).path;
const hasBranch = branch => preview.git('branch', '--list', branch).trim() !== '';
const rowOf = (page, branch) => page.locator('.git-tree-row', { hasText: branch });
const dialog = (page, title) => page.locator(`section.dialog[aria-label="${title}"]`);
const focusedRow = page => page.evaluate(() => document.activeElement?.closest('.git-tree-row')?.getAttribute('aria-label') ?? null);
const changes = () => ({ type: 'pane', id: `changes-${preview.workspace.id}`, kind: 'git_diff', title: 'git', metadata: { workspace_id: preview.workspace.id } });

/** A menu's items in order, without why one is greyed; `|` for a line. */
const labels = menu => menu.evaluate(element => [...element.querySelectorAll('hr, [role=menuitem]')].map(item => {
  if (item.tagName === 'HR') return '|';
  const copy = item.cloneNode(true);
  copy.querySelector('small')?.remove();
  return copy.textContent.trim();
}));

async function openTrees(from = browser, layout = changes()) {
  await setLayout(from.api, layout);
  const page = await from.newPage();
  page.setDefaultTimeout(8000);
  await page.goto(preview.base);
  await page.getByRole('tab', { name: /工作树/ }).click();
  await page.locator('.git-tree-row').first().waitFor();
  // The names come first; whose each is and what can become of it a moment later, where the server says so.
  await page.waitForFunction(() => document.querySelector('.git-tree-status') || !document.querySelector('.git-trees-sum'));
  return page;
}
/** What sticks out of the Git pane, its popover, its menu or its dialog, or out of the button it is in. */
const overflowing = page => page.evaluate(() => {
  const clipped = (element, root) => { for (let node = element.parentElement; node && node !== root; node = node.parentElement) if (getComputedStyle(node).overflowX !== 'visible') return true; return false; };
  const bad = [];
  for (const root of document.querySelectorAll('.git-pane, .ws-branch-panel, .context-menu, .dialog')) {
    const outer = root.getBoundingClientRect();
    if (outer.left < -1 || outer.right > innerWidth + 1 || outer.top < -1 || outer.bottom > innerHeight + 1) bad.push(`${root.className} leaves the window`);
    for (const element of root.querySelectorAll('button, svg, span, small, strong, p, input, li')) {
      const box = element.getBoundingClientRect(), label = `${element.tagName}.${element.getAttribute('class') ?? ''}`;
      if (!box.width) continue;
      if ((box.right > outer.right + 1 || box.left < outer.left - 1) && !clipped(element, root)) bad.push(`${label} leaves ${root.className}`);
      const button = element.tagName === 'svg' && element.closest('button')?.getBoundingClientRect();
      if (button && (box.left < button.left - 1 || box.right > button.right + 1 || box.top < button.top - 1 || box.bottom > button.bottom + 1)) bad.push(`${label} leaves its button`);
    }
  }
  return [...new Set(bad)];
});

test('every worktree says whose it is and what can become of it, and can be searched and filtered', async () => {
  const page = await openTrees();
  assert.equal(await page.locator('.git-tree-row').count(), preview.trees.length);
  assert.match(await page.locator('.git-trees-sum').innerText(), /可释放 [\d.]+ GB/);
  const ignored = await rowOf(page, 'fix/env-kept').textContent();
  assert.match(ignored, /需要你决定/);
  assert.match(ignored, /被 Git 忽略的文件：\.env, \.env\.local, certs\/dev\.pem 等 5 个/);
  const search = page.getByLabel('搜索工作树');
  await search.fill('REL170');
  assert.deepEqual((await page.locator('.git-tree-title strong').allTextContents()).map(text => text.trim()), ['tendly/rel170']);
  // An Esc that ends a composition is the input method's.
  await search.evaluate(input => input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true, cancelable: true })));
  assert.equal(await search.inputValue(), 'REL170');
  await search.press('Escape');
  assert.equal(await search.inputValue(), '');
  await page.locator('.git-tree-statuses button', { hasText: '需要你决定' }).click();
  assert.equal(await page.locator('.git-tree-row').count(), 3);
  assert.deepEqual(browser.errors, []);
});

test('one worktree is deleted after asking; its branch stays, and unsaved work asks again', async () => {
  const page = await openTrees();
  const done = rowOf(page, 'tendly/done-01');
  await done.getByRole('button', { name: /^删除/ }).click();
  const ask = dialog(page, '删除这个工作树？');
  assert.match(await ask.innerText(), /目录会删除.*分支.*保留|目录会.*删除/);
  await page.keyboard.press('Escape');
  await ask.waitFor({ state: 'detached' });
  assert.ok(existsSync(pathOf('tendly/done-01')));
  assert.equal(await focusedRow(page), 'tendly/done-01');
  await done.getByRole('button', { name: /^删除/ }).click();
  await ask.locator('.primary-button').click();
  await done.waitFor({ state: 'detached' });
  assert.ok(!existsSync(pathOf('tendly/done-01')));
  assert.ok(hasBranch('tendly/done-01'));
  await page.locator('.toast', { hasText: 'tendly/done-01' }).waitFor();
  assert.ok(await focusedRow(page), 'the focus moved to a row that is still there');

  // Work saved nowhere: refused first, then only by saying so.
  const long = preview.trees[2].branch, dirty = rowOf(page, long);
  const again = dialog(page, '丢弃未提交的改动？');
  await dirty.getByRole('button', { name: /^删除/ }).click();
  await ask.locator('.primary-button').click();
  await again.waitFor();
  await again.locator('[data-cancel]').click();
  await again.waitFor({ state: 'detached' });
  assert.ok(existsSync(pathOf(long)));
  await dirty.getByRole('button', { name: /^删除/ }).click();
  await ask.locator('.primary-button').click();
  await again.locator('.primary-button').click();
  await dirty.waitFor({ state: 'detached' });
  assert.ok(!existsSync(pathOf(long)));
  assert.ok(hasBranch(long));
  assert.deepEqual(browser.errors.filter(error => !error.endsWith('/git/worktrees/remove')), []);
});

test('one a session runs in cannot be deleted, and says why', async () => {
  const page = await openTrees();
  const running = rowOf(page, 'tendly/gitui-git');
  const button = running.getByRole('button', { name: /^删除/ });
  assert.ok(await button.isDisabled());
  assert.match(await button.getAttribute('title'), /会话/);
  await running.click({ button: 'right' });
  const menu = page.locator('.context-menu');
  assert.ok(await menu.locator('.danger').isDisabled());
  assert.match(await menu.locator('.danger small').innerText(), /会话/);
  assert.ok(await menu.getByRole('menuitem', { name: '打开会话“重做 Git 界面”' }).isEnabled());
  assert.match(await menu.getByRole('menuitem', { name: /只清除构建产物/ }).locator('small').innerText(), /会话/);
});

test('the right-click menu, "⋯" and the keyboard open the same menu, which gives the focus back', async () => {
  const page = await openTrees();
  const row = rowOf(page, 'spike/local-only'), menu = page.locator('.context-menu');
  await row.locator('strong').click({ button: 'right', position: { x: 20, y: 8 } });
  const items = await labels(menu);
  assert.deepEqual(items, ['打开变更', '打开会话', '在文件面板打开目录', '复制分支名', '复制路径', '重命名分支…', '只清除构建产物…', '|', '删除工作树…']);
  assert.match(await row.getAttribute('class'), /has-menu/);
  await page.keyboard.press('Escape');
  await menu.waitFor({ state: 'detached' });
  assert.equal(await focusedRow(page), 'spike/local-only');
  assert.doesNotMatch(await row.getAttribute('class'), /has-menu/);
  await page.keyboard.press('Shift+F10');
  assert.deepEqual(await labels(menu), items);
  await page.keyboard.press('ArrowDown');
  assert.equal(await page.evaluate(() => document.activeElement.getAttribute('role')), 'menuitem');
  await page.keyboard.press('Escape');
  await row.getByRole('button', { name: /更多操作$/ }).click();
  assert.deepEqual(await labels(menu), items);
  await page.keyboard.press('Escape');
  // By keyboard alone: the arrows walk the rows, and the menu's Delete asks like the button does.
  await row.focus();
  await page.keyboard.press('ArrowDown');
  assert.notEqual(await focusedRow(page), 'spike/local-only');
  await page.keyboard.press('ArrowUp');
  assert.equal(await focusedRow(page), 'spike/local-only');
  // They are in the order of their paths, as the server lists them.
  await page.keyboard.press('ArrowUp');
  assert.equal(await focusedRow(page), 'fix/env-kept');
  await page.keyboard.press('Shift+F10');
  await menu.locator('.danger').press('Enter');
  // Git would delete ignored files without a word, so every one is named.
  assert.match(await dialog(page, '删除这个工作树？').innerText(), /会一起删掉[\s\S]*config\/secrets\.json[\s\S]*notes\.local\.md/);
  await page.keyboard.press('Escape');
  await until(async () => await focusedRow(page) === 'fix/env-kept', 3000, 'the focus back on the row');
  assert.ok(existsSync(pathOf('fix/env-kept')));
});

test('only the build output of a worktree can be cleared, and its directory opened', async () => {
  const page = await openTrees();
  const row = rowOf(page, 'tendly/scrollfix'), menu = page.locator('.context-menu');
  await row.click({ button: 'right' });
  await menu.getByRole('menuitem', { name: /只清除构建产物/ }).click();
  const ask = dialog(page, '清除构建产物？');
  await page.keyboard.press('Escape');
  await ask.waitFor({ state: 'detached' });
  await until(async () => await focusedRow(page) === 'tendly/scrollfix', 3000, 'the focus back on the row');
  assert.equal(preview.state.calls.length, 0);
  await row.click({ button: 'right' });
  await menu.getByRole('menuitem', { name: /只清除构建产物/ }).click();
  await ask.locator('.primary-button').click();
  await page.locator('.toast', { hasText: '释放了' }).waitFor();
  assert.deepEqual(preview.state.calls, [{ mode: 'artifacts', paths: [pathOf('tendly/scrollfix')] }]);
  assert.ok(existsSync(pathOf('tendly/scrollfix')));
  await row.click({ button: 'right' });
  await menu.getByRole('menuitem', { name: '在文件面板打开目录' }).click();
  await page.getByText('tendly-scrollfix', { exact: true }).waitFor();
  await page.getByText('独立目录', { exact: true }).waitFor();
  assert.deepEqual(browser.errors, []);
});

test('files, commits, stashes and branches have their menu on the right button, "⋯" and Shift+F10', async () => {
  const page = await openTrees(), menu = page.locator('.context-menu');
  const same = async (row, focused, expected) => {
    await row.click({ button: 'right' });
    const items = await labels(menu);
    assert.deepEqual(items, expected);
    assert.match(await row.getAttribute('class'), /has-menu/);
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
    assert.ok(await focused.evaluate(element => element === document.activeElement), 'the focus is back on the row');
    await page.keyboard.press('Shift+F10');
    assert.deepEqual(await labels(menu), items);
    await page.keyboard.press('Escape');
    await row.hover();
    await row.getByRole('button', { name: /更多操作$/ }).click();
    assert.deepEqual(await labels(menu), items);
    await page.keyboard.press('Escape');
    await menu.waitFor({ state: 'detached' });
  };
  await page.getByRole('tab', { name: /变更/ }).click();
  const file = page.locator('.git-file', { hasText: 'README.md' });
  await same(file, file.locator('.git-file-open'), ['查看差异', '在编辑器中打开变更文件', '查看文件历史', '复制路径', '暂存', '储藏此文件…', '|', '丢弃更改…']);
  await page.getByRole('tab', { name: /历史/ }).click();
  const commit = page.locator('.git-log-row', { hasText: 'Step 3' });
  await same(commit, commit, ['查看变更', '复制哈希', '复制消息', '检出此提交…', '在此创建分支…', '在此创建标签…', '拣选到当前分支', '还原此提交…', '|', '将当前分支重置到这里…']);
  preview.git('stash', 'push', '-q', '-m', 'kept for later', '--', 'README.md');
  await page.getByRole('tab', { name: /储藏/ }).click();
  const stash = page.locator('.git-stash-row', { hasText: 'kept for later' });
  await stash.waitFor();
  await same(stash, stash, ['查看变更', '复制消息', '应用 · 保留储藏', '弹出 · 应用并删除', '|', '删除…']);
  preview.git('stash', 'pop', '-q');
  await page.locator('.git-pane .ws-branch').click();
  const branch = page.locator('.ws-branch-panel .ws-row', { hasText: 'feature/topic-1' }).first();
  await branch.click({ button: 'right' });
  const items = await labels(menu);
  assert.equal(items.at(-2), '|');
  assert.match(items.at(-1), /删除/);
  assert.ok(items.indexOf('复制分支名') > 0 && items.indexOf('复制分支名') < items.findIndex(item => /重命名/.test(item)));
  assert.deepEqual(browser.errors, []);
});

test("a text field keeps the system's menu", async () => {
  const page = await openTrees();
  await page.getByLabel('搜索工作树').click({ button: 'right' });
  assert.equal(await page.locator('.context-menu').count(), 0);
});

test('a clean-up cut off half-way says how many were done, failed and were not run', async () => {
  const page = await openTrees();
  preview.state.drop = 1;
  await page.locator('.git-trees-free button').click();
  const clean = dialog(page, '清理工作树');
  await clean.waitFor();
  // Those the next test is about stay.
  for (const key of ['02', '03', '04']) await clean.locator('label', { hasText: `tendly/done-${key}` }).locator('input').uncheck();
  const total = await clean.locator('label input:checked').count();
  assert.ok(total > 2);
  await clean.locator('.primary-button').click();
  await clean.waitFor({ state: 'detached' });
  await page.locator('.toast', { hasText: `已完成 1 个 · 失败 1 个 · 未执行 ${total - 2} 个` }).waitFor();
  assert.equal(preview.state.calls.length, 1);
});

test('cleaning up lists what goes and what stays, never forces, and says what was left', async () => {
  const page = await openTrees();
  await page.locator('.git-trees-free button').click();
  const clean = dialog(page, '清理工作树');
  await clean.waitFor();
  const actions = await clean.locator('.git-clean-actions').boundingBox(), box = await clean.boundingBox();
  assert.ok(box.y + box.height - actions.y - actions.height < 30, 'the buttons are at the foot of the dialog');
  await clean.locator('summary').click();
  assert.match(await clean.locator('details').innerText(), /tendly\/gitui-git/);
  await page.keyboard.press('Escape');
  await clean.waitFor({ state: 'detached' });
  assert.equal(preview.state.calls.length, 0);

  await page.locator('.git-trees-free button').click();
  await clean.locator('label', { hasText: 'tendly/done-02' }).locator('input').uncheck();
  preview.state.refuse = 'tendly/done-03';
  await clean.locator('.primary-button').click();
  await clean.waitFor({ state: 'detached' });
  await page.locator('.git-trees-left', { hasText: 'tendly/done-03' }).waitFor();
  await page.locator('.toast', { hasText: /已释放|释放/ }).waitFor();
  // One request for each, so that how far it is shows and it can be stopped.
  const calls = preview.state.calls;
  assert.ok(calls.every(call => call.paths.length === 1), 'one worktree at a time');
  assert.deepEqual([...new Set(calls.map(call => call.mode))], ['worktree', 'artifacts']);
  // From before Tendly kept a record: listed, and only for the person to pick.
  assert.ok(!calls.some(call => call.paths.includes(pathOf('tendly/done-17'))));
  assert.ok(!preview.state.calls.some(call => call.paths.includes(pathOf('tendly/done-02')) || 'force' in call));
  for (const kept of ['tendly/done-02', 'tendly/done-03', 'tendly/rel170', 'tendly/gitui-git', 'spike/local-only']) assert.ok(existsSync(pathOf(kept)), kept);
  assert.ok(!existsSync(pathOf('tendly/done-04')));
  assert.ok(hasBranch('tendly/done-04'));
  assert.deepEqual(browser.errors, []);
});

test('one that would lose its directory instead of its build output is no longer ticked, and that is said', async () => {
  const page = await openTrees();
  let changed, now = false;
  await page.route(/\/worktrees\/cleanup$/, async route => {
    if (route.request().method() !== 'GET') return route.fallback();
    const listing = await (await route.fetch()).json();
    listing.measuring = true; // so it is read again every little while
    const tree = listing.worktrees.find(entry => entry.status === 'artifacts_only' && !entry.reasons.includes('legacy'));
    changed = tree.branch;
    tree.reclaimable_bytes = 5e6; // an earlier test may have cleared it
    if (now) tree.status = 'removable';
    await route.fulfill({ json: listing });
  });
  await page.reload();
  await page.getByRole('tab', { name: /工作树/ }).click();
  await until(() => !!changed, 8000, 'the listing');
  await page.locator('.git-trees-free button').click();
  const clean = dialog(page, '清理工作树');
  const box = group => clean.locator(`section[data-group="${group}"] label`, { hasText: changed }).locator('input');
  assert.ok(await box('artifacts').isChecked());
  now = true;
  await box('worktree').waitFor({ timeout: 20000 });
  assert.equal(await box('worktree').isChecked(), false);
  await clean.locator('[role=alert]', { hasText: '重新确认' }).waitFor();
  assert.equal(preview.state.calls.length, 0);
});

test('sizes still being measured do not hold the list back', async () => {
  preview.state.started = Infinity;
  const page = await openTrees();
  // Said once, above the list; a row only holds the place of its size.
  assert.match(await page.locator('.git-trees-sum').textContent(), /计算中/);
  assert.equal(await rowOf(page, 'tendly/rel170').locator('.git-tree-unmeasured').count(), 1);
  preview.state.started = 0;
  await until(async () => /[MG]B/.test(await rowOf(page, 'tendly/rel170').locator('.git-tree-size').textContent()), 10000, 'the size to arrive');
});

test('a server without the clean-up listing still lists worktrees, and one that asks for a confirmation keeps them', async () => {
  preview.state.cleanup = false;
  const page = await openTrees();
  assert.equal(await page.locator('.git-trees-free').count(), 0);
  assert.equal(await page.locator('.git-pane .inline-error, .toast.error').count(), 0);
  assert.ok(await rowOf(page, 'tendly/gitui-git').getByRole('button', { name: /^删除/ }).isDisabled());
  const row = rowOf(page, 'tendly/done-02');
  await row.getByRole('button', { name: /^删除/ }).click();
  await dialog(page, '删除这个工作树？').locator('.primary-button').click();
  await page.locator('.git-pane .inline-error', { hasText: '内容变了，请重新确认' }).waitFor();
  assert.ok(existsSync(pathOf('tendly/done-02')));
  assert.deepEqual(browser.errors.filter(error => !/\/worktrees\/(cleanup|remove)$/.test(error)), []);
});

test('the branch popover leads to the worktrees, and Esc closes only what is on top', async () => {
  const page = await openTrees();
  await page.getByRole('tab', { name: /变更/ }).click();
  await page.locator('.git-pane .ws-branch').click();
  const panel = page.locator('.ws-branch-panel'), menu = page.locator('.context-menu');
  await panel.locator('.ws-row', { hasText: /feature|done/ }).first().click({ button: 'right' });
  await menu.waitFor();
  await page.keyboard.press('Escape');
  await menu.waitFor({ state: 'detached' });
  assert.ok(await panel.isVisible());
  await panel.locator('.ws-worktrees').click();
  await panel.waitFor({ state: 'detached' });
  await page.locator('.git-tree-row').first().waitFor();
  assert.deepEqual(browser.errors, []);
});

test('a worktree opens as its own Git pane, which will not delete what it shows', async () => {
  const page = await openTrees();
  await rowOf(page, 'spike/local-only').getByRole('button', { name: /^打开/ }).click();
  const pane = page.locator('.git-pane:visible');
  await pane.getByText('spike/local-only', { exact: true }).first().waitFor();
  await pane.getByRole('tab', { name: /工作树/ }).click();
  const button = pane.locator('.git-tree-row', { hasText: 'spike/local-only' }).getByRole('button', { name: /^删除/ });
  await button.waitFor();
  assert.ok(await button.isDisabled());
  assert.match(await button.getAttribute('title'), /窗格/);
  assert.deepEqual(browser.errors, []);
});

for (const [name, viewport, options, split] of [
  ['a narrow pane', { width: 1000, height: 800 }, {}, true],
  ['a phone', { width: 390, height: 844 }, { hasTouch: true, isMobile: true }, false],
]) test(`nothing sticks out in ${name}`, async () => {
  const small = await openBrowser(preview, viewport, { context: options });
  try {
    const editor = { type: 'pane', id: 'readme', kind: 'editor', title: 'README.md', metadata: { workspace_id: preview.workspace.id, path: 'README.md' } };
    const page = await openTrees(small, split ? { type: 'split', id: 's', direction: 'horizontal', ratio: 0.6, first: editor, second: changes() } : changes());
    // Measured once nothing slides any more: on a busy machine a dialog is still on its way in after the pause.
    const still = () => page.waitForFunction(() => !document.getAnimations().some(({ playState, effect }) => playState === 'running' && effect?.getComputedTiming().iterations !== Infinity));
    const check = async what => { await page.waitForTimeout(350); await still(); assert.deepEqual(await overflowing(page), [], what); };
    await check('the list');
    const last = page.locator('.git-tree-row').last();
    await last.scrollIntoViewIfNeeded();
    const more = last.getByRole('button', { name: /更多操作$/ });
    assert.ok(await more.isVisible());
    await more.click();
    await check('a menu by the edge');
    await page.keyboard.press('Escape');
    await last.getByRole('button', { name: /更多操作$/ }).click();
    await page.locator('.context-menu .danger').click();
    await dialog(page, '删除这个工作树？').waitFor();
    await check('the question');
    await page.keyboard.press('Escape');
    await page.locator('.git-trees-free button').click();
    await check('the clean-up');
    await page.keyboard.press('Escape');
    for (const tab of [/变更/, /历史/, /储藏/]) { await page.getByRole('tab', { name: tab }).click(); await check(String(tab)); }
    await page.locator('.git-pane .ws-branch').click();
    await page.locator('.ws-branch-panel .ws-row').first().waitFor();
    await check('the branches');
    assert.deepEqual(small.errors, []);
  } finally { await small.close(); }
});
