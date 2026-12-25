// Deleting merged branches from the branch menu, on a repository made for it:
// 32 merged branches, two of them held by worktrees with work in them, four
// that are not merged and two whose remote is gone. The server's answers are
// held back, so what the menu does meanwhile can be seen.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each step.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { openBrowser, row as split, setLayout, startGateway, until } from './harness.mjs';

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
    if (request.method() === 'POST') posts.push({ kind, url: request.url(), body: request.postDataJSON() });
    await gates[kind];
    await route.continue().catch(() => {});
  });
  await page.goto(gateway.base);
  await page.locator('.git-pane .ws-branch').first().waitFor();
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

/** The branches a confirmation names, in its order. */
const listed = bar => bar.locator('li > span').allInnerTexts();
/** That a request names what was listed, the base, and which of them were said to have a worktree. */
function sentAs({ body }, names, held = []) {
  assert.deepEqual(body.branches, names, 'what was listed is what is sent');
  assert.equal(body.confirmed.base, 'main');
  assert.deepEqual(Object.keys(body.confirmed.worktrees).sort(), [...names].sort());
  for (const [name, path] of Object.entries(body.confirmed.worktrees))
    if (held.includes(name)) assert.ok(path, `${name} with its worktree`); else assert.equal(path, null, name);
}
/** Notes the most rows seen leaving at one time, and whether any of them could still be used. */
const watchLeaving = panel => panel.evaluate(element => {
  window.leaving = { most: 0, usable: 0 };
  new MutationObserver(() => {
    const rows = [...element.querySelectorAll('.ws-row[data-leaving]')];
    window.leaving.most = Math.max(window.leaving.most, rows.length);
    window.leaving.usable += rows.filter(item => !item.inert || getComputedStyle(item).pointerEvents !== 'none').length;
  }).observe(element, { subtree: true, childList: true, attributes: true });
});
const LONG = `done/${'a-rather-long-branch-name-'.repeat(4)}end`;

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
    const release = gate('POST branches/cleanup'), confirmed = await listed(bar);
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
    await until(() => posts.length > 0, 1000, 'the request, with nothing asked first');
    assert.equal(posts.length, 1, 'asked once');
    sentAs(posts[0], confirmed, KEPT);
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
    const described = await row(panel, 'recent', 'done/02').locator('.ws-row-main').getAttribute('aria-describedby');
    assert.match(await page.evaluate(id => document.getElementById(id)?.textContent ?? '', described), /cannot lock ref/, 'the row is described by why');
    assert.equal(await panel.locator('[role=status], [role=alert]', { hasText: 'cannot lock ref' }).count(), 1, 'announced in one place');
    await shot('9-one-refused');
    await until(() => focusInMenu(page), 1000, 'the focus on the row');
    assert.ok(branches().includes('done/02'));
    assert.deepEqual(errors, []);
  });
}

/** When something changes under an open question, and who finds it: a refresh, or the server once it is pressed
 * (`held`: the request had left the page before the change). */
for (const [when, branchToo] of [['refresh', true], ['refresh', false], ['press', true], ['press', false], ['held', false]]) {
  test(`a worktree made while the question is open${branchToo ? ', and a branch,' : ''} is asked about again (${when})`, async () => {
    const { git, branches } = await repository({ merged: 6, kept: [] });
    const { page, panel, show, shot, posts, gate, errors } = await open('desktop');
    let fetched;
    const wait = new Promise(done => { fetched = done; });
    await page.route(/\/git\/fetch$/, async route => { await wait; await route.fulfill({ json: {} }).catch(() => {}); });
    await show();
    await panel.locator('.ws-sweep').click();
    const bar = panel.locator('.ws-clean-confirm'), press = bar.locator('.danger');
    assert.equal((await listed(bar)).length, 6);
    assert.doesNotMatch(await bar.innerText(), /独立目录/);
    const release = when === 'held' ? gate('POST branches/cleanup') : undefined;
    if (release) { await press.click(); await until(() => posts.length === 1, 10000, 'the request to be on its way'); }
    const tree = join(gateway.home, `extra-${repos}`), before = branches();
    git('worktree', 'add', '-q', tree, 'done/03');
    if (branchToo) git('branch', 'done/new', 'main~2');
    if (when === 'refresh') fetched();
    else if (release) release();
    else await press.click();
    const asked = bar.getByText(/重新确认/), over = panel.getByText(/已清理/);
    await until(async () => (await asked.count()) + (await over.count()) > 0, 20000, 'an answer');
    assert.ok(existsSync(join(tree, 'README.md')) && git('worktree', 'list').includes(tree), 'the worktree is still there');
    assert.equal(await asked.count(), 1, 'asked again');
    assert.equal(posts.length, when === 'refresh' ? 0 : 1);
    for (const name of before) assert.ok(branches().includes(name), `${name} is still there`);
    assert.match(await bar.innerText(), /独立目录会一起删除/);
    assert.match(await bar.locator('li', { hasText: 'done/03' }).innerText(), /连同工作树/);
    assert.equal(await bar.locator('.ws-clean-new').count(), branchToo ? 2 : 1, 'what is new is marked');
    await until(() => bar.locator('[data-cancel]').evaluate(button => button === document.activeElement), 1000, 'the focus on Cancel again');
    await shot(`10-asked-again-${when}${branchToo ? '-branch' : ''}`);
    const confirmed = await listed(bar), count = branchToo ? 7 : 6;
    assert.equal(confirmed.length, count);
    posts.length = 0;
    await press.click(); // waits until the new list has been up for a moment
    await panel.getByText(`已清理 ${count} 个分支`).waitFor(GIT);
    assert.equal(posts.length, 1);
    sentAs(posts[0], confirmed, ['done/03']);
    assert.ok(!git('worktree', 'list').includes(tree));
    assert.deepEqual(branches().sort(), ['main', ...OPEN, ...GONE].sort());
    assert.deepEqual(errors, []);
  });
}

for (const device of Object.keys(DEVICES))
  test(`${device}: a question with nothing left to ask about says so, and leaves the focus where Esc works`, async () => {
    const { git } = await repository({ merged: 6, kept: [] });
    const { page, panel, show, shot, posts, errors } = await open(device);
    let fetched;
    const wait = new Promise(done => { fetched = done; });
    await page.route(/\/git\/fetch$/, async route => { await wait; await route.fulfill({ json: {} }).catch(() => {}); });
    await show();
    await panel.locator('.ws-sweep').click();
    const bar = panel.locator('.ws-clean-confirm');
    await bar.waitFor();
    for (let index = 1; index <= 6; index++) git('branch', '-D', `done/${number(index)}`);
    fetched();
    await panel.locator('[role=alert]', { hasText: /没有可清理的分支/ }).waitFor();
    await bar.waitFor({ state: 'detached' });
    await until(() => focusInMenu(page), 1000, 'the focus in the menu');
    await shot('13-nothing-left');
    await page.keyboard.press('Escape');
    await panel.waitFor({ state: 'detached' });
    assert.deepEqual(posts, []);
    assert.deepEqual(errors, []);
  });

test('a server from before the confirmation was sent deletes nothing, and the page says why', async () => {
  const { branches } = await repository({ merged: 6, kept: [] });
  const { page, panel, show, posts } = await open('desktop');
  const before = branches();
  await page.route(/\/git\/branches\/cleanup$/, route => route.request().method() === 'GET' ? route.fallback()
    : (posts.push(route.request().postDataJSON()), route.fulfill({ status: 422, contentType: 'text/plain', body: 'Failed to deserialize the JSON body into the target type: unknown field `confirmed`' })));
  await show();
  await panel.locator('.ws-sweep').click();
  await panel.locator('.ws-clean-confirm .danger').click();
  await panel.locator('.ws-clean-confirm [role=alert]', { hasText: /比 Tendly 服务的版本新.*没有删除/ }).waitFor();
  await page.waitForTimeout(500);
  assert.equal(posts.length, 1, 'not sent again the old way');
  assert.deepEqual(branches(), before);
});

/** Two workspaces side by side; the status bar's branch menu follows the pane in use. */
async function twoWorkspaces() {
  const a = await repository({ merged: 6, kept: [] }), b = await repository({ merged: 5, kept: [] });
  b.git('checkout', '-qb', 'other');
  const pane = ({ workspace }, id) => ({ type: 'pane', id, kind: 'git_diff', title: id, metadata: { workspace_id: workspace.id } });
  await setLayout(browser.api, split(pane(a, 'gitA'), pane(b, 'gitB')));
  const view = await open('desktop'), chip = view.page.locator('footer.statusbar .ws-branch');
  const use = async (index, branch) => {
    await view.page.locator('.git-pane .git-toolbar').nth(index).click({ position: { x: 2, y: 2 } });
    await until(async () => (await chip.innerText()).includes(branch), 5000, `the status bar to show ${branch}`);
  };
  await use(1, 'other');
  await use(0, 'main');
  await chip.click();
  await view.panel.getByText('6 个已合并分支可清理').waitFor();
  return { ...view, a, b, chip, use };
}
test('what one workspace listed is never offered in, or sent to, another', async () => {
  const { panel, gate, posts, errors, a, b, chip, use } = await twoWorkspaces();
  await panel.locator('.ws-sweep').click();
  const before = a.branches();
  await use(1, 'other');
  const release = gate('GET branches/cleanup');
  await chip.click();
  await panel.locator('.ws-row').first().waitFor();
  assert.equal(await panel.locator('.ws-sweep, .ws-clean-confirm').count(), 0, 'nothing to confirm before this workspace has been read');
  assert.match(await panel.locator('.ws-clean').innerText(), /正在检查/);
  release();
  await panel.getByText('5 个已合并分支可清理').waitFor();
  await panel.locator('.ws-sweep').click();
  const bar = panel.locator('.ws-clean-confirm'), confirmed = await listed(bar);
  assert.equal(confirmed.length, 5);
  await bar.locator('.danger').click();
  await panel.getByText('已清理 5 个分支').waitFor(GIT);
  assert.equal(posts.length, 1);
  assert.ok(posts[0].url.includes(b.workspace.id));
  sentAs(posts[0], confirmed);
  assert.deepEqual(a.branches(), before, 'the other repository is as it was');
  assert.deepEqual(errors, []);
});
test('switching workspace after the press cleans up only the one it was confirmed in, and tells it there', async () => {
  const { panel, gate, posts, errors, a, b, chip, use } = await twoWorkspaces();
  const before = b.branches();
  await panel.locator('.ws-sweep').click();
  const release = gate('POST branches/cleanup'), confirmed = await listed(panel.locator('.ws-clean-confirm'));
  await panel.locator('.ws-clean-confirm .danger').click();
  await until(() => posts.length === 1, 1000, 'the request');
  await use(1, 'other');
  release();
  await until(() => a.branches().length === 1 + OPEN.length + GONE.length, GIT.timeout, 'the clean-up');
  assert.equal(posts.length, 1);
  assert.ok(posts[0].url.includes(a.workspace.id));
  sentAs(posts[0], confirmed);
  assert.deepEqual(b.branches(), before);
  await chip.click();
  await panel.getByText('5 个已合并分支可清理').waitFor();
  assert.deepEqual(errors, []);
});

test('a failure that came with the menu closed waits for its workspace to be shown again', async () => {
  const { page, panel, chip, use } = await twoWorkspaces();
  let release;
  const wait = new Promise(done => { release = done; });
  await page.route(/\/git\/branches\/cleanup$/, async route => {
    if (route.request().method() === 'GET') return route.fallback();
    await wait;
    await route.fulfill({ status: 409, json: { error: 'held cleanup' } });
  });
  await panel.locator('.ws-sweep').click();
  const answered = page.waitForResponse(response => response.request().method() === 'POST' && /branches\/cleanup$/.test(response.url()));
  const sent = page.waitForRequest(request => request.method() === 'POST' && /branches\/cleanup$/.test(request.url()));
  await panel.locator('.ws-clean-confirm .danger').click();
  await sent;
  await chip.click();
  await panel.waitFor({ state: 'detached' });
  release();
  await answered;
  await use(1, 'other');
  await use(0, 'main');
  await chip.click();
  await panel.locator('[role=alert]', { hasText: 'held cleanup' }).waitFor();
});

for (const device of Object.keys(DEVICES))
  test(`${device}: a request that fails with the menu closed is told when it opens again`, async () => {
    await repository({ merged: 6, kept: [] });
    const { page, panel, show, shot, errors } = await open(device);
    let release;
    const refuse = kind => {
      const wait = new Promise(done => { release = done; });
      return page.route(new RegExp(`/git/branches/${kind}$`), async route => {
        if (route.request().method() === 'GET') return route.fallback();
        await wait;
        await route.fulfill({ status: 409, json: { error: `held ${kind}` } });
      });
    };
    const away = async () => { await page.locator('.git-pane .ws-branch').click(); await panel.waitFor({ state: 'detached' }); };
    // Opened again before the answer: still at work, then the reason.
    await refuse('cleanup');
    await show();
    await panel.locator('.ws-sweep').click();
    let sent = page.waitForRequest(request => request.method() === 'POST' && /branches\/cleanup$/.test(request.url()));
    await panel.locator('.ws-clean-confirm .danger').click();
    await sent;
    await away();
    await show();
    await panel.locator('.ws-clean', { hasText: '正在清理 6 个' }).waitFor();
    release();
    await panel.locator('[role=alert]', { hasText: 'held cleanup' }).waitFor();
    await shot('11-failure-after-reopening');
    await away();
    // And after it, for one branch.
    await refuse('delete');
    await show();
    assert.equal(await panel.getByText('held cleanup').count(), 0, 'told once');
    await panel.getByText('6 个已合并分支可清理').waitFor();
    await row(panel, 'recent', 'wip/1').locator('.ws-more').click();
    await page.getByRole('menuitem', { name: /删除分支/ }).click();
    sent = page.waitForResponse(response => /branches\/delete$/.test(response.url()));
    await row(panel, 'recent', 'wip/1').locator('.ws-confirm .danger').click();
    await away();
    release();
    await sent;
    await show();
    await panel.locator('[role=alert]', { hasText: /wip\/1.*held delete/ }).waitFor();
    assert.deepEqual(errors, []);
  });

test('phone: a long branch name can be read in full before it is deleted', async () => {
  const { git } = await repository({ merged: 3, kept: [] });
  git('branch', LONG, 'main~2');
  const { page, panel, show, shot } = await open('phone');
  await show();
  await panel.locator('.ws-sweep').click();
  const name = panel.locator('.ws-clean-confirm li > span', { hasText: LONG });
  await name.scrollIntoViewIfNeeded();
  assert.ok(await name.evaluate(item => item.scrollWidth <= item.clientWidth && getComputedStyle(item).textOverflow !== 'ellipsis' && item.getBoundingClientRect().height > 30), 'wrapped, not cut');
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  await page.waitForTimeout(250);
  await shot('12-long-name');
});

for (const [merged, all] of [[12, true], [41, false]])
  test(`${merged} at once ${all ? 'close up together, and take no pointer or focus meanwhile' : 'are too many to close up, and just go'}`, async () => {
    await repository({ merged, kept: [] });
    const { page, panel, show, errors } = await open('desktop');
    await show();
    await panel.locator('.ws-clean-toggle[aria-expanded]').click();
    await panel.locator('.ws-show-all', { hasText: String(merged) }).last().click();
    const drawn = await panel.locator('.ws-row [data-ref^="done/"]').count();
    await watchLeaving(panel);
    await panel.locator('.ws-sweep').click();
    await panel.locator('.ws-clean-confirm .danger').click();
    await panel.getByText(`已清理 ${merged} 个分支`).waitFor(GIT);
    await until(async () => (await panel.locator('[data-leaving]').count()) === 0, 1500, 'all of them to have left');
    const { most, usable } = await page.evaluate(() => window.leaving);
    assert.equal(most, all ? drawn : 0);
    assert.equal(usable, 0);
    assert.deepEqual(errors, []);
  });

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
