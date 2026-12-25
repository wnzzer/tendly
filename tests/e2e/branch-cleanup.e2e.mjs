// Deleting merged branches from the branch menu, on a repository made for it:
// 32 merged branches, two of them held by worktrees with work in them, four
// that are not merged and two whose remote is gone. The server's answers are
// held back, so what the menu does meanwhile can be seen.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each step.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const DEVICES = {
  desktop: { viewport: { width: 1280, height: 860 } },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 },
};
const MERGED = 32, KEPT = ['done/02', 'done/05'], GONE = ['gone/a', 'gone/b'], OPEN = ['wip/1', 'wip/2', 'wip/3', 'wip/4'];
/** Git checks and deletes 30 branches one by one: on a busy machine that is not quick. */
const GIT = { timeout: 40000 };
const SHOTS = process.env.TENDLY_E2E_SHOTS;

let gateway, browser, repos = 0;
const contexts = [];
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway);
});
afterEach(async () => { for (const context of contexts.splice(0)) await context.close(); });
after(async () => { await browser?.close(); await gateway?.stop(); });

const number = index => String(index).padStart(2, '0');
/** A repository of its own under the gateway's temporary home, never one that was there. */
async function repository({ merged = MERGED, kept = KEPT } = {}) {
  const root = join(gateway.home, `branches-${++repos}`);
  await mkdir(root);
  let at = 1_780_000_000;
  const git = (...args) => execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', ...args], {
    cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
    env: { ...process.env, GIT_AUTHOR_DATE: `${at} +0000`, GIT_COMMITTER_DATE: `${at++} +0000` },
  }).trim();
  git('init', '-q', '-b', 'main');
  await writeFile(join(root, '.gitignore'), '.env\n'); await writeFile(join(root, 'README.md'), '# Branches\n');
  git('add', '.'); git('commit', '-qm', 'Initial');
  // Work that is on main: each branch is a commit main has gone past.
  for (let index = merged; index > 0; index--) { git('commit', '-q', '--allow-empty', '-m', `Work ${index}`); git('branch', `done/${number(index)}`); }
  git('commit', '-q', '--allow-empty', '-m', 'Next');
  for (const name of [...OPEN, ...GONE]) {
    git('checkout', '-q', '-b', name, 'main~3');
    await writeFile(join(root, 'work.txt'), name); git('add', '.'); git('commit', '-qm', name);
    git('checkout', '-q', 'main');
  }
  for (const name of GONE) { git('config', `branch.${name}.remote`, 'origin'); git('config', `branch.${name}.merge`, `refs/heads/${name}`); }
  if (GONE.length) git('config', 'remote.origin.fetch', '+refs/heads/*:refs/remotes/origin/*'); // no URL: nothing is fetched
  for (const [index, name] of kept.entries()) {
    const tree = join(gateway.home, `tree-${repos}-${index}`);
    git('worktree', 'add', '-q', tree, name);
    await writeFile(join(tree, index ? 'README.md' : '.env'), 'only here\n');
  }
  const workspace = await browser.api('/workspaces', { name: `Branches ${repos}`, root_path: root });
  await setLayout(browser.api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
  return { root, workspace, git, branches: () => git('for-each-ref', '--format=%(refname:short)', 'refs/heads').split('\n') };
}
/** A page of its own whose clean-up requests wait for `release`. */
async function open(device, { motion = 'no-preference' } = {}) {
  const context = await browser.browser.newContext({ locale: 'zh-CN', reducedMotion: motion, ...DEVICES[device] });
  contexts.push(context);
  await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  const errors = [], posts = [], gates = {};
  page.on('pageerror', error => errors.push(error.message));
  /** Holds one kind of request back until it is let go. */
  const gate = kind => { let release; const wait = new Promise(done => { release = done; }); gates[kind] = wait; return release; };
  await page.route(/\/git\/(branches\/(cleanup|delete)|push)$/, async route => {
    const request = route.request(), kind = `${request.method()} ${request.url().split('/git/')[1]}`;
    if (request.method() === 'POST') posts.push({ kind, body: request.postDataJSON() });
    await gates[kind];
    await route.continue().catch(() => {});
  });
  await page.goto(gateway.base);
  await page.locator('.git-pane .ws-branch').waitFor();
  const panel = page.locator('.ws-branch-panel');
  return {
    page, panel, errors, posts, gate,
    show: async () => { await page.locator('.git-pane .ws-branch').click(); await panel.locator('.ws-row').first().waitFor(); },
    shot: async name => { if (SHOTS) await page.screenshot({ path: join(SHOTS, `${device}-${name}.png`) }); },
  };
}
/** Where every row and button of the menu is. */
const places = panel => panel.evaluate(element => Object.fromEntries(
  [...element.querySelectorAll('[data-ref], .ws-clean, .ws-section-toggle:not(.ws-clean-toggle)')].map(item => {
    const { x, y, height } = item.getBoundingClientRect();
    return [item.dataset.ref ? `${item.dataset.group}:${item.dataset.ref}` : `${item.className}:${item.classList.contains('ws-clean') ? '' : item.textContent.trim()}`, [x, y, height].map(Math.round).join()];
  }),
));
const focusInMenu = page => page.evaluate(() => { const at = document.activeElement; return !!at?.closest('.ws-branch-panel') && at !== document.querySelector('.ws-branch-panel'); });
const row = (panel, group, name) => panel.locator('.ws-row', { has: panel.page().locator(`[data-group="${group}"][data-ref="${name}"]`) });

for (const device of Object.keys(DEVICES)) {
  test(`${device}: what can be cleaned up arrives late as one line, and moves nothing`, async () => {
    await repository();
    const { page, panel, show, shot, gate, errors } = await open(device);
    const release = gate('GET branches/cleanup');
    await show();
    await page.waitForTimeout(400); // the list has settled; only the clean-up is out
    assert.match(await panel.locator('.ws-clean').innerText(), /正在检查/);
    const was = await places(panel);
    assert.ok(Object.keys(was).length >= 9, 'rows on show');
    await shot('1-checking');
    release();
    await panel.getByText('32 个已合并分支可清理').waitFor();
    assert.deepEqual(await places(panel), was, 'every row is where it was');
    await shot('2-opened');
    assert.equal(await panel.locator('.ws-row').count(), Object.keys(was).filter(key => key.includes(':') && !key.startsWith('ws-')).length);
    assert.equal(await panel.locator('[data-group="merged"]').count(), 0, 'folded');

    await panel.locator('.ws-clean-toggle').click();
    assert.equal(await panel.locator('[data-group="merged"]').count(), 5, 'only the first few');
    assert.deepEqual(await panel.locator('[data-group="gone"]').evaluateAll(rows => rows.map(item => item.dataset.ref).sort()), GONE);
    assert.match(await panel.locator('.ws-group-head', { hasText: '远程已删' }).innerText(), /不会一起清理/);
    await shot('3-unfolded');
    await panel.locator('.ws-show-all', { hasText: '32' }).click();
    assert.equal(await panel.locator('[data-group="merged"]').count(), MERGED);

    await panel.locator('.ws-filter').fill('done/17');
    assert.equal(await panel.locator('.ws-row').count(), 1, 'found without opening the line');
    await panel.locator('.ws-filter').fill('gone/');
    assert.match(await panel.locator('.ws-row').first().innerText(), /远程已删 · 未合并/);
    assert.deepEqual(errors, []);
  });

  test(`${device}: cleaning up says what goes, answers the press at once, and keeps what it could not delete with the reason`, async () => {
    const { branches } = await repository();
    const { page, panel, show, shot, gate, posts, errors } = await open(device);
    await show();
    await panel.locator('.ws-clean-toggle[aria-expanded]').click();
    await panel.locator('.ws-sweep').click();
    const bar = panel.locator('.ws-clean-confirm');
    await bar.waitFor();
    assert.match(await bar.innerText(), /删除 32 个/);
    assert.match(await bar.innerText(), /独立目录会一起删除/);
    assert.equal(await bar.locator('li').count(), MERGED);
    assert.ok(!(await bar.locator('ul').innerText()).match(/gone|wip/), 'only merged ones');
    assert.ok(await bar.locator('[data-cancel]').evaluate(button => button === document.activeElement), 'on Cancel to begin with');
    await page.waitForTimeout(250);
    await shot('4-confirm');
    await page.keyboard.press('Escape');
    await bar.waitFor({ state: 'detached' });
    assert.ok(await panel.locator('.ws-sweep').evaluate(button => button === document.activeElement), 'Esc hands the focus back');

    await panel.locator('.ws-sweep').click();
    const release = gate('POST branches/cleanup');
    const press = bar.locator('.danger');
    const width = (await press.boundingBox()).width;
    await press.evaluate(button => { button.click(); button.click(); });
    await until(async () => (await press.getAttribute('aria-busy')) === 'true', 500, 'the button to say it is at work');
    assert.ok(await press.locator('.spinner').isVisible());
    assert.ok(Math.abs((await press.boundingBox()).width - width) < 0.5, 'its width stays');
    assert.ok(await press.isDisabled());
    assert.match(await bar.innerText(), /正在清理 32 个/);
    assert.ok((await panel.locator('[data-group="merged"] .ws-working').count()) >= 5, 'the rows say so too');
    await page.keyboard.press('Escape');
    await page.keyboard.press('Enter');
    assert.ok(await bar.isVisible(), 'Esc does not walk away from it');
    await until(() => posts.length > 0, 2000, 'the request');
    assert.equal(posts.length, 1, 'asked once');
    await shot('5-running');
    release();
    await panel.getByText('已清理 30 个，2 个保留').waitFor(GIT);
    await until(async () => (await panel.locator('[data-leaving]').count()) === 0, 1500, 'the rows to have left, together');
    for (const [name, why] of [[KEPT[0], /\.env/], [KEPT[1], /未提交的改动/]]) assert.match(await row(panel, 'merged', name).innerText(), why, name);
    assert.equal(await panel.locator('[data-group="merged"]').count(), 2);
    assert.ok(await focusInMenu(page), 'the focus is on something in the menu');
    await shot('6-partly');
    assert.deepEqual(branches().sort(), ['main', ...OPEN, ...GONE, ...KEPT].sort(), 'nothing unmerged or refused was deleted');
    assert.deepEqual(errors, []);
  });

  test(`${device}: with everything cleaned up the line says so, then goes`, async () => {
    const { git, branches } = await repository({ merged: 30, kept: [] });
    git('branch', '-D', ...GONE);
    const { page, panel, show, shot, errors } = await open(device);
    await show();
    await panel.locator('.ws-sweep').click();
    await panel.locator('.ws-clean-confirm .danger').click();
    await panel.getByText('已清理 30 个分支').waitFor(GIT);
    assert.ok(await focusInMenu(page));
    await shot('7-done');
    if (device === 'desktop') {
      await panel.locator('.ws-head').hover();
      await page.waitForTimeout(4300);
      assert.equal(await panel.locator('.ws-clean').count(), 1, 'not from under the pointer');
      await page.mouse.move(2, 2);
    }
    await until(async () => (await panel.locator('.ws-clean').count()) === 0, 9500, 'the line to go');
    assert.ok(await focusInMenu(page));
    assert.deepEqual(branches().sort(), ['main', ...OPEN].sort());
    assert.deepEqual(errors, []);
  });

  test(`${device}: one branch is deleted from its row, and a refusal is written on it`, async () => {
    const { branches } = await repository({ merged: 6, kept: [] });
    const { page, panel, show, shot, gate, posts, errors } = await open(device);
    await show();
    await panel.getByText('6 个已合并分支可清理').waitFor();
    const ask = async name => {
      await row(panel, 'recent', name).locator('.ws-more').click();
      await page.getByRole('menuitem', { name: /删除分支/ }).click();
    };
    await ask('done/01');
    const one = row(panel, 'recent', 'done/01'), release = gate('POST branches/delete');
    await one.locator('.ws-confirm .danger').click();
    await until(async () => (await one.locator('.ws-working').count()) === 1, 500, 'the row to say it is at work');
    assert.ok(await one.locator('.ws-confirm .danger').isDisabled());
    await shot('8-one-running');
    release();
    await one.waitFor({ state: 'detached' });
    await until(() => focusInMenu(page), 1000, 'the focus on a row');
    assert.equal(posts.length, 1);
    assert.ok(!branches().includes('done/01'));

    // Not merged: asked a second time, and nothing goes on the first.
    await ask('wip/1');
    await row(panel, 'recent', 'wip/1').locator('.ws-confirm .danger').click();
    await panel.getByRole('button', { name: '仍然删除' }).waitFor();
    await until(() => panel.locator('.ws-confirm [data-cancel]').evaluate(button => button === document.activeElement), 1000, 'the focus on Cancel again');
    await page.keyboard.press('Escape');
    assert.ok(branches().includes('wip/1'));

    await page.route(/\/git\/branches\/delete$/, route => route.fulfill({ status: 409, json: { error: 'cannot lock ref' } }));
    await ask('done/02');
    await row(panel, 'recent', 'done/02').locator('.ws-confirm .danger').click();
    await row(panel, 'recent', 'done/02').locator('.ws-problem', { hasText: 'cannot lock ref' }).waitFor();
    await until(() => focusInMenu(page), 1000, 'the focus on the row');
    assert.ok(branches().includes('done/02'));
    assert.deepEqual(errors, []);
  });
}

test('with motion reduced nothing is drawn leaving', async () => {
  await repository({ merged: 30, kept: [] });
  const { panel, show, errors } = await open('desktop', { motion: 'reduce' });
  await show();
  await panel.locator('.ws-clean-toggle[aria-expanded]').click();
  await panel.evaluate(element => { window.left = 0; new MutationObserver(() => { window.left += element.querySelectorAll('[data-leaving]').length; }).observe(element, { subtree: true, childList: true, attributes: true }); });
  await panel.locator('.ws-sweep').click();
  await panel.locator('.ws-clean-confirm .danger').click();
  await panel.getByText('已清理 30 个分支').waitFor(GIT);
  assert.equal(await panel.page().evaluate(() => window.left), 0);
  assert.deepEqual(errors, []);
});
