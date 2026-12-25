// Cleaning up worktrees against the real server, on tickets that really ended:
// what one press takes, what it never touches, and what only the person may
// delete. Every deletion is inside the preview's own temporary directory.
// The page's own states and widths are in git-worktrees.e2e.mjs.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, realpathSync } from 'node:fs';
import { mkdir, rename, rm, symlink, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { buildOutput, startCleanupPreview } from './cleanup-preview.mjs';
import { setLayout, until } from './harness.mjs';

let preview, browser, trees;
before(async () => { preview = await startCleanupPreview(); ({ browser, trees } = preview); });
afterEach(async () => { await browser.reset(); });
after(async () => { await preview?.stop(); });

const rowOf = (page, key) => page.locator('.git-tree-row', { has: page.getByText(trees[key].branch, { exact: true }) });
const dialog = (page, title) => page.locator(`section.dialog[aria-label="${title}"]`);
const boxOf = (page, key) => dialog(page, '清理工作树').locator('label', { has: page.getByText(trees[key].branch, { exact: true }) }).locator('input');
const has = (key, ...path) => existsSync(join(trees[key].path, ...path));
const branchOf = key => preview.git('branch', '--list', trees[key].branch).trim() !== '';
const isWorktree = key => preview.git('worktree', 'list', '--porcelain').split('\n').includes(`worktree ${trees[key].path}`);
async function openTrees() {
  const page = await browser.newPage();
  page.setDefaultTimeout(8000);
  await page.goto(preview.gateway.base);
  await page.getByRole('tab', { name: /工作树/ }).click();
  await page.locator('.git-tree-row').first().waitFor();
  return page;
}
const states = async () => {
  const { worktrees } = await preview.listing();
  return Object.fromEntries(Object.keys(trees).flatMap(key => {
    const tree = worktrees.find(item => item.path === trees[key].path);
    return tree ? [[key, [tree.status, ...tree.reasons].join(' ')]] : [];
  }));
};

test('sizes arrive by themselves, and every worktree says what keeps it', async () => {
  const answers = [];
  const page = await browser.newPage();
  page.on('response', async response => { if (response.url().endsWith('/worktrees/cleanup')) answers.push(await response.json().catch(() => undefined)); });
  await page.goto(preview.gateway.base);
  await page.getByRole('tab', { name: /工作树/ }).click();
  await until(async () => /6(\.\d+)? MB/.test(await rowOf(page, 'READ').locator('.git-tree-size').textContent()), 15000, 'the size, without a reload');
  assert.equal(answers[0].measuring, true, 'the first answer did not wait for the sizes');
  assert.ok(answers[0].worktrees.some(tree => tree.size_bytes === null));
  assert.ok(answers.length > 1);
  assert.deepEqual(await states(), {
    READ: 'removable', READ2: 'removable', CODE: 'artifacts_only waiting_period',
    DIRTY: 'needs_decision uncommitted_changes', NEWFILE: 'needs_decision untracked_files',
    LOCAL: 'needs_decision local_commits', ENV: 'needs_decision ignored_files',
    RUN: 'in_use session_running', ACTIVE: 'in_use session_running ticket_active',
    OLD: 'removable legacy', OLD2: 'needs_decision legacy local_commits', HAND: 'needs_decision not_managed',
  });
  assert.match(await rowOf(page, 'ENV').textContent(), /\.env, notes\.local/);
  assert.deepEqual((await preview.api(`/workspaces/${preview.workspace.id}/git/branches`)).worktrees.filter(tree => !tree.main).map(tree => tree.path).sort(), Object.values(trees).map(tree => tree.path).sort(), 'both listings name a worktree by the same path');
  assert.deepEqual(browser.errors, []);
});

test('the cleanup tool is the super agent’s alone', async () => {
  const listed = await preview.call(preview.brain.id, 'tendly_worktree', { action: 'list' });
  assert.match(listed, /worktrees|status/);
  assert.doesNotMatch(listed, /not available/);
  for (const args of [{ action: 'list' }, { action: 'clean', paths: [trees.READ.path], mode: 'worktree' }]) {
    const refused = await preview.call(trees.ACTIVE.session, 'tendly_worktree', args, { kind: 'ticket', id: trees.ACTIVE.id });
    assert.match(refused, /not available to this session/);
  }
  assert.ok(isWorktree('READ'));
});

test('a ticket’s right-click, "⋯" and keyboard open one menu; "⋯" stays under the pointer, and copying copies', async () => {
  await browser.context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: preview.gateway.base });
  const page = await browser.newPage();
  page.setDefaultTimeout(8000);
  const { layout } = await preview.api('/canvas/layout');
  await page.goto(preview.gateway.base);
  await page.locator('.sa-h').first().click();
  const row = page.locator(`[data-ticket="${trees.ACTIVE.id}"][data-menu-row]`), menu = page.locator('.context-menu');
  const items = () => menu.getByRole('menuitem').allTextContents();
  const rightClick = () => row.click({ button: 'right', position: { x: 30, y: 8 } });
  await rightClick();
  const expected = await items();
  assert.ok(expected.includes('去验收') && !expected.includes('验收') && !expected.some(item => /仍然验收/.test(item)), expected.join());
  await page.keyboard.press('Escape');
  await menu.waitFor({ state: 'detached' });
  // The focus is back on the row, which now spells itself out; the press takes the focus away again.
  const more = row.locator('.row-more'), before = await more.boundingBox();
  await more.click();
  await menu.waitFor();
  assert.deepEqual(await items(), expected);
  assert.deepEqual(await more.boundingBox(), before);
  await page.keyboard.press('Escape');
  await page.keyboard.press('Shift+F10');
  assert.deepEqual(await items(), expected);
  await page.keyboard.press('Escape');
  await menu.waitFor({ state: 'detached' });
  await rightClick();
  await menu.getByRole('menuitem', { name: '复制标题' }).click();
  await until(async () => await page.evaluate(() => navigator.clipboard.readText()) === trees.ACTIVE.title, 3000, 'the title on the clipboard');
  assert.deepEqual(browser.errors, []);
  await page.close();
  await setLayout(preview.api, layout.root);
});

test('one press takes what is finished and build output, never work, and says what changed meanwhile', async () => {
  const page = await openTrees();
  await until(async () => !(await preview.listing()).measuring, 15000, 'the sizes');
  await page.reload();
  await page.getByRole('tab', { name: /工作树/ }).click();
  await page.locator('.git-trees-free button').click();
  const clean = dialog(page, '清理工作树'), box = key => boxOf(page, key);
  await clean.waitFor();
  for (const key of ['CODE', 'DIRTY', 'ENV', 'READ', 'READ2']) assert.ok(await box(key).isChecked(), `${key} is ticked to begin with`);
  for (const key of ['OLD', 'OLD2']) assert.equal(await box(key).isChecked(), false, `${key} is for the person to tick`);
  for (const key of ['NEWFILE', 'LOCAL', 'RUN', 'ACTIVE', 'HAND']) assert.equal(await box(key).count(), 0, `${key} is not offered`);
  // Between the look and the press, someone saves a file there.
  await writeFile(join(trees.READ2.path, 'just-now.md'), 'new work\n');
  await clean.locator('.primary-button').click();
  await clean.waitFor({ state: 'detached', timeout: 20000 });
  const left = page.locator('.git-trees-left');
  await left.waitFor();
  assert.match(await left.innerText(), new RegExp(`${trees.READ2.branch} · 有未被 Git 跟踪的文件`));

  assert.ok(!has('READ') && !isWorktree('READ') && branchOf('READ'), 'the directory goes, the branch stays');
  assert.equal(readFileSync(join(trees.READ2.path, 'just-now.md'), 'utf8'), 'new work\n');
  for (const key of ['CODE', 'DIRTY', 'ENV']) assert.ok(isWorktree(key) && !has(key, 'target') && !has(key, 'node_modules'), `${key} lost its build output only`);
  assert.ok(has('CODE', 'code.txt') && has('NEWFILE', 'draft.md') && has('LOCAL', 'local.txt'));
  assert.match(readFileSync(join(trees.DIRTY.path, 'README.md'), 'utf8'), /edited/);
  assert.ok(has('ENV', '.env') && has('ENV', 'notes.local') && has('HAND', '.env'));
  assert.ok(has('OLD', 'target') && has('OLD2', 'target') && isWorktree('RUN') && isWorktree('ACTIVE'));
  assert.deepEqual(browser.errors, []);
});

test('asked for by name, the server still keeps work, what it did not make, and the repository itself', async () => {
  const victim = join(preview.home, 'elsewhere');
  await mkdir(victim); await writeFile(join(victim, 'precious.txt'), 'x\n');
  const link = join(`${preview.root}.worktrees`, 'link');
  await symlink(victim, link);
  const keep = ['DIRTY', 'NEWFILE', 'LOCAL', 'ENV', 'RUN', 'ACTIVE', 'HAND'];
  for (const mode of ['worktree', 'artifacts']) {
    const results = await preview.clean([preview.root, victim, link, join(preview.home, 'nowhere'), ...keep.map(key => trees[key].path)], mode);
    assert.deepEqual(results.filter(result => result.outcome === 'removed'), []);
    const reason = path => results.find(result => result.path === path)?.reason;
    assert.equal(reason(preview.root), 'main_checkout');
    assert.equal(reason(victim), 'not_a_worktree'); assert.equal(reason(link), 'not_a_worktree');
    assert.equal(reason(trees.HAND.path), 'not_managed'); assert.equal(reason(trees.RUN.path), 'session_running');
    // Build output alone may go from one that is kept; a whole one asked for is told why it stays.
    if (mode === 'worktree') assert.ok(results.every(result => result.reason), JSON.stringify(results));
  }
  for (const key of keep) assert.ok(isWorktree(key), key);
  assert.ok(existsSync(join(victim, 'precious.txt')) && existsSync(join(preview.root, '.git')) && has('ENV', '.env') && has('HAND', '.env'));
  // Deleting by hand never takes the repository's own directory either, forced or not.
  for (const force of [false, true]) await assert.rejects(preview.api(`/workspaces/${preview.workspace.id}/git/worktrees/remove`, { path: preview.root, force }));
  assert.ok(existsSync(join(preview.root, 'README.md')));
});

test('a link in a worktree’s place, or in its build output’s, leads nowhere', async () => {
  // The build output is a link to a directory elsewhere: what is there stays.
  const outside = join(preview.home, 'shared-target');
  await mkdir(outside); await writeFile(join(outside, 'cache.bin'), 'x\n');
  await symlink(outside, join(trees.CODE.path, 'target'));
  await preview.clean([trees.CODE.path], 'artifacts');
  assert.ok(existsSync(join(outside, 'cache.bin')));
  await rm(join(trees.CODE.path, 'target'), { force: true });
  // The whole worktree was moved away and its path leads to it.
  const moved = join(preview.home, 'moved-old2');
  await rename(trees.OLD2.path, moved); await symlink(moved, trees.OLD2.path);
  assert.equal(realpathSync(trees.OLD2.path), moved);
  for (const mode of ['worktree', 'artifacts']) {
    const [result] = await preview.clean([trees.OLD2.path], mode);
    assert.equal(result.outcome, 'skipped', JSON.stringify(result));
  }
  assert.ok(existsSync(join(moved, 'old.txt')) && existsSync(join(moved, 'target/debug/blob.bin')));
  await rm(trees.OLD2.path); await rename(moved, trees.OLD2.path);
});

test('the person deletes one after asking, and forces one with unsaved work after asking twice', async () => {
  const page = await openTrees();
  const ask = dialog(page, '删除这个工作树？'), again = dialog(page, '丢弃未提交的改动？');
  const press = key => rowOf(page, key).getByRole('button', { name: /^删除/ }).click();
  await press('LOCAL');
  await ask.locator('.primary-button').click();
  await rowOf(page, 'LOCAL').waitFor({ state: 'detached' });
  assert.ok(!has('LOCAL') && branchOf('LOCAL'));
  assert.match(preview.git('log', '-1', '--format=%s', trees.LOCAL.branch), /Add local\.txt/, 'its commit is on the branch');

  await press('NEWFILE');
  await ask.locator('.primary-button').click();
  await again.waitFor();
  await page.keyboard.press('Escape');
  await again.waitFor({ state: 'detached' });
  assert.ok(has('NEWFILE', 'draft.md'));
  await press('NEWFILE');
  await ask.locator('.primary-button').click();
  await again.locator('.primary-button').click();
  await rowOf(page, 'NEWFILE').waitFor({ state: 'detached' });
  assert.ok(!has('NEWFILE') && branchOf('NEWFILE'));

  await press('ENV');
  assert.match(await ask.innerText(), /\.env[\s\S]*notes\.local/);
  await page.keyboard.press('Escape');
  assert.ok(await rowOf(page, 'RUN').getByRole('button', { name: /^删除/ }).isDisabled());
  assert.deepEqual(browser.errors.filter(error => !error.endsWith('/git/worktrees/remove')), []);
});

test('a deletion confirmed on what has changed since is refused, the list is read again, and nothing is retried', async () => {
  const page = await openTrees(), key = 'READ2', secret = join(trees[key].path, '.env');
  const ask = dialog(page, '删除这个工作树？');
  const sent = [];
  page.on('request', request => { if (request.url().endsWith('/git/worktrees/remove')) sent.push(request.postDataJSON()); });
  const press = () => rowOf(page, key).getByRole('button', { name: /^删除/ }).click();
  await press();
  await writeFile(secret, 'KEY=x\n');
  await ask.locator('.primary-button').click();
  await page.locator('.git-pane .inline-error', { hasText: '内容变了，请重新确认' }).waitFor();
  assert.equal(readFileSync(secret, 'utf8'), 'KEY=x\n');
  assert.equal(sent.length, 1);
  // Asked again, it names the file that came.
  await until(async () => { await press(); const said = await ask.innerText(); await page.keyboard.press('Escape'); return said.includes('.env'); }, 10000, 'the list to be read again');
  // Another checkout inside stops it, and is named.
  const inner = join(trees[key].path, 'target', 'inner');
  preview.git('init', '-q', inner);
  await press();
  await ask.locator('.primary-button').click();
  await page.locator('.git-pane .inline-error', { hasText: inner }).waitFor();
  assert.match(await page.locator('.git-pane .inline-error').innerText(), /没有删除.*另一个 Git 检出/);
  assert.ok(existsSync(join(inner, '.git')) && isWorktree(key));
  await rm(inner, { recursive: true }); await rm(secret);
  assert.deepEqual(browser.errors.filter(error => !error.endsWith('/git/worktrees/remove')), []);
});

test('one from an earlier version goes when the person ticks it', async () => {
  await buildOutput(trees.CODE.path);
  const page = await openTrees();
  await page.locator('.git-trees-free button').click();
  const clean = dialog(page, '清理工作树');
  for (const key of ['CODE', 'READ2', 'DIRTY', 'ENV']) if (await boxOf(page, key).count()) await boxOf(page, key).uncheck();
  await boxOf(page, 'OLD').check();
  await clean.locator('.primary-button').click();
  await clean.waitFor({ state: 'detached', timeout: 20000 });
  await rowOf(page, 'OLD').waitFor({ state: 'detached' });
  assert.ok(!has('OLD') && branchOf('OLD') && has('OLD2', 'target') && has('CODE', 'target'));
  assert.deepEqual(browser.errors, []);
});
