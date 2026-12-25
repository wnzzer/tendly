// A Git action shows it is working where it was started, and nowhere else; and
// a discard asks beside what it is about, and takes exactly what it named.
// Every request to Git is held for 0.9 s. Discards and pushes only touch
// repositories and a bare remote made here. TENDLY_E2E_SHOTS=dir saves pictures.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { access, mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SLOW = 900, SHOTS = process.env.TENDLY_E2E_SHOTS;
let gateway, browser;
before(async () => { if (SHOTS) await mkdir(SHOTS, { recursive: true }); gateway = await startGateway(); browser = await openBrowser(gateway, { width: 1300, height: 900 }); });
afterEach(() => browser.reset());
after(async () => { await browser?.close(); await gateway?.stop(); });

let repos = 0;
/** A repository one commit ahead of a bare remote beside it, with three files changed and one new. */
async function open({ width, files = ['a.txt', 'b.txt', 'c.txt'] } = {}) {
  const root = join(gateway.home, `repo-${++repos}`), remote = `${root}.git`;
  await mkdir(root);
  const git = (...args) => execFileSync('git', ['-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', ...args], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] });
  git('init', '-q', '-b', 'main'); git('init', '-q', '--bare', remote);
  for (const name of files) await writeFile(join(root, name), 'one\n');
  git('add', '.'); git('commit', '-qm', 'Initial');
  git('remote', 'add', 'origin', remote); git('push', '-qu', 'origin', 'main');
  git('commit', '-q', '--allow-empty', '-m', 'Ahead');
  for (const name of files) await writeFile(join(root, name), 'two\n');
  await writeFile(join(root, 'new.txt'), 'fresh\n');
  const workspace = await browser.api('/workspaces', { name: `Repo ${repos}`, root_path: root });
  await setLayout(browser.api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
  const page = await browser.newPage();
  await page.goto(gateway.base);
  const pane = page.locator('.git-pane');
  await until(async () => (await pane.locator('.git-file').count()) === files.length + 1, 10000, 'the changes');
  if (width) await pane.evaluate((node, px) => { node.parentElement.style.width = `${px}px`; node.parentElement.style.flex = 'none'; }, width);
  await page.route(/\/git\/(stage|unstage|discard|commit|push|status)$/, async route => {
    await new Promise(done => setTimeout(done, SLOW));
    await route.continue().catch(() => {});
  });
  const shot = async name => { if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}${width ? `-${width}` : ''}.png`) }); };
  return { root, remote, git, page, pane, shot };
}
const row = (pane, name) => pane.locator('.git-file', { has: pane.page().locator(`.git-file-open[title="${name}"]`) });
const button = (pane, name) => pane.getByRole('button', { name, exact: true });
/** The words of every button, less the one named: what must not change while another works. */
const words = (pane, but) => pane.evaluate((node, but) => [...node.querySelectorAll('button')].filter(item => !item.closest('.git-discard-confirm') && item.getAttribute('aria-label') !== but).map(item => item.innerText.trim()), but);
/** Faded controls that were not before: `opacity` once the delay before fading has passed. */
const faded = pane => pane.evaluate(node => [...node.querySelectorAll('button, textarea, input')].filter(item => getComputedStyle(item).opacity === '0.5').length);
const focused = page => page.evaluate(() => { const at = document.activeElement; return at?.closest('.git-file')?.querySelector('.git-file-open')?.title ?? at?.innerText?.trim(); });
const box = locator => locator.boundingBox();
/** Drawn, and not cut off by the pane or anything in it. */
const seen = locator => locator.evaluate(node => {
  const at = node.getBoundingClientRect(), top = document.elementFromPoint(at.x + at.width / 2, at.y + at.height / 2);
  let opacity = 1;
  for (let up = node; up; up = up.parentElement) opacity *= Number(getComputedStyle(up).opacity);
  return at.width > 0 && opacity > 0.9 && !!top && (node.contains(top) || top.contains(node));
});
const exists = path => access(path).then(() => true, () => false);
const read = path => readFile(path, 'utf8');

for (const width of [undefined, 300]) test(`stage, commit and push each show on their own button${width ? ` in ${width} pixels` : ''}`, async () => {
  const { git, remote, page, pane, shot } = await open({ width });
  const commit = pane.locator('.git-commit-buttons > .primary-button').first();
  await pane.locator('textarea').first().fill('Second');

  /** Presses `name`, looks half-way, and waits for the end. */
  async function press(name, picture, ended) {
    const target = button(pane, name), before = await words(pane, name), dim = await faded(pane);
    await target.click();
    await page.waitForTimeout(500);
    await shot(picture);
    assert.ok(await seen(target.locator('.spinner')), `${name}: its own spinner is in view`);
    assert.ok(await seen(pane.locator('.git-working .spinner')), `${name}: so is the pane's`);
    assert.deepEqual(await words(pane, name), before, `${name}: no other button changes its words`);
    assert.ok(await faded(pane) <= dim, `${name}: the rest of the pane does not go grey`);
    assert.equal(await pane.locator('button:not(.git-tabs *) .spinner').count(), 1, `${name}: only one button is at work`);
    await until(ended, 8000, `${name} to end`);
    await until(async () => (await pane.locator('.spinner').count()) === 0, 8000, `${name} to settle`);
  }
  await row(pane, 'a.txt').hover();
  await press('暂存 a.txt', 'stage', () => git('status', '--porcelain').startsWith('M  a.txt'));
  await until(() => commit.isEnabled(), 5000, 'the commit button');
  await press('推送到 origin/main', 'push', () => git('--git-dir', remote, 'log', '--format=%s', '-1', 'main').trim() === 'Ahead');

  const label = await commit.innerText();
  assert.match(label, /提交暂存变更（1）/);
  await commit.click();
  await until(async () => /提交中…/.test(await commit.innerText()), 400, 'the commit button to say it is committing');
  await shot('commit');
  assert.ok(await seen(commit.locator('.spinner')));
  await until(() => git('log', '--format=%s', '-1').trim() === 'Second', 8000, 'the commit');
  assert.deepEqual(browser.errors, []);
});

for (const width of [undefined, 300]) test(`a discard is asked and shown under its row${width ? ` in ${width} pixels` : ''}`, async () => {
  const { root, page, pane, shot } = await open({ width });
  const bar = pane.getByRole('alertdialog'), commit = pane.locator('.git-commit-buttons > .primary-button').first();
  const ask = async name => { await row(pane, name).hover(); await button(pane, `丢弃 ${name} 的改动`).click(); await bar.waitFor(); };
  /** From the first row to the one asked about; the list itself may scroll. */
  const gap = async () => Math.round((await box(row(pane, 'b.txt'))).y - (await box(row(pane, 'a.txt'))).y);
  const before = await gap();
  await ask('b.txt');
  await page.waitForTimeout(250);
  await shot('discard-asks');
  const at = await box(row(pane, 'b.txt')), asked = await box(bar);
  assert.ok(Math.abs(asked.y - (at.y + at.height)) <= 8, `right under its row, not ${asked.y - at.y - at.height} px away`);
  assert.ok(asked.height <= 200, `${asked.height} px high`);
  assert.equal(await gap(), before, 'nothing opens above it');
  assert.equal(await focused(page), '取消');
  // Both ways out go back to the row.
  await bar.getByRole('button', { name: '取消' }).click();
  await until(async () => (await focused(page)) === 'b.txt', 2000, 'the focus on b.txt after Cancel');
  await page.keyboard.press('Delete'); await bar.waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await focused(page)) === 'b.txt', 2000, 'the focus on b.txt after Esc');
  // So does the row's menu, whose item is gone by then.
  await row(pane, 'c.txt').click({ button: 'right' });
  await page.locator('.context-menu button', { hasText: '丢弃更改…' }).click(); await bar.waitFor();
  await page.keyboard.press('Escape');
  await until(async () => (await focused(page)) === 'c.txt', 2000, 'the focus on c.txt after Esc');
  assert.equal(await read(join(root, 'b.txt')), 'two\n', 'nothing discarded yet');

  await ask('b.txt');
  const label = await commit.innerText();
  await bar.locator('.danger').click();
  await bar.locator('.spinner').waitFor({ timeout: 400 });
  await page.waitForTimeout(400);
  await shot('discard');
  assert.ok(await seen(bar.locator('.spinner')));
  assert.equal(await commit.innerText(), label, 'the commit button keeps its words');
  await until(async () => (await row(pane, 'b.txt').count()) === 0, 8000, 'b.txt to leave');
  assert.equal(await read(join(root, 'b.txt')), 'one\n');
  assert.equal(await read(join(root, 'a.txt')), 'two\n');
  await until(async () => (await focused(page)) === 'c.txt', 3000, 'the focus on the row that took its place');
  assert.deepEqual(browser.errors, []);
});

test('files that change while a discard is asked about are not discarded with it', async () => {
  const { root, git, page, pane, shot } = await open();
  const bar = pane.getByRole('alertdialog');
  await button(pane, '全部丢弃').click(); await bar.waitFor();
  await page.waitForTimeout(250);
  await shot('discard-all');
  assert.ok((await box(bar)).height <= 200);
  const header = await box(button(pane, '全部丢弃'));
  assert.ok((await box(bar)).y - header.y - header.height < 16, 'under the header of its group');
  assert.match(await bar.innerText(), /丢弃 4 个文件/);
  // One file joins the list, one leaves it.
  await writeFile(join(root, 'later.txt'), 'keep me\n');
  git('add', 'c.txt');
  await until(async () => (await row(pane, 'later.txt').count()) === 1 && /丢弃 3 个文件/.test(await bar.innerText()), 15000, 'the list and the question to follow');
  await shot('discard-changed');
  const named = await bar.locator('li').allTextContents();
  assert.deepEqual(named, ['a.txt', 'b.txt', 'new.txt']);
  assert.match(await bar.innerText(), /名单刚有变化/);
  let sent;
  page.on('request', request => { if (request.url().endsWith('/git/discard')) sent = request.postDataJSON().paths; });
  await bar.locator('.danger').click();
  await until(async () => (await bar.count()) === 0, 10000, 'the discard to end');
  assert.deepEqual(sent, named, 'sent what it named');
  assert.equal(await read(join(root, 'later.txt')), 'keep me\n');
  assert.equal(await read(join(root, 'c.txt')), 'two\n');
  assert.equal(await read(join(root, 'a.txt')), 'one\n');
  assert.equal(await exists(join(root, 'new.txt')), false);
  assert.deepEqual(browser.errors, []);
});

test('a change the page has not heard of yet stops the discard', async () => {
  const { root, git, page, pane } = await open();
  const bar = pane.getByRole('alertdialog');
  await row(pane, 'a.txt').hover();
  await button(pane, '丢弃 a.txt 的改动').click(); await bar.waitFor();
  let sent = false;
  page.on('request', request => { sent ||= request.url().endsWith('/git/discard'); });
  // Out of the index, a.txt would be deleted for good rather than put back.
  git('rm', '-q', '--cached', 'a.txt');
  await bar.locator('.danger').click();
  await until(async () => (await bar.count()) === 0, 10000, 'the question to be withdrawn');
  await page.getByText('没有丢弃任何内容').first().waitFor();
  assert.equal(sent, false);
  assert.equal(await read(join(root, 'a.txt')), 'two\n');
  assert.deepEqual(browser.errors, []);
});

test('a failed action gives its button back, and the question stays', async () => {
  const { root, page, pane } = await open();
  const bar = pane.getByRole('alertdialog');
  await page.route(/\/git\/discard$/, route => route.fulfill({ status: 500, contentType: 'application/json', body: '{"error":"disk full"}' }));
  await row(pane, 'a.txt').hover();
  await button(pane, '丢弃 a.txt 的改动').click();
  await bar.locator('.danger').click();
  await pane.locator('.git-message', { hasText: 'disk full' }).waitFor();
  await until(async () => (await pane.locator('.spinner').count()) === 0, 8000, 'the spinners to go');
  assert.ok(await bar.locator('.danger').isEnabled());
  assert.equal(await read(join(root, 'a.txt')), 'two\n');
});

test('a push refused for commits the remote got meanwhile offers to pull, and then goes through', async () => {
  const { root, remote, git, page, pane, shot } = await open();
  // Somebody else's commit, made in a clone of the bare remote beside it.
  const other = `${root}-other`;
  execFileSync('git', ['clone', '-qb', 'main', remote, other], { stdio: 'ignore' });
  const there = (...args) => execFileSync('git', ['-c', 'user.name=o', '-c', 'user.email=o@example.invalid', ...args], { cwd: other, stdio: 'ignore' });
  await writeFile(join(other, 'theirs.txt'), 'theirs\n');
  there('add', '.'); there('commit', '-qm', 'Theirs'); there('push', '-q', 'origin', 'HEAD:main');

  const said = pane.locator('.explained-error'), push = button(pane, '推送到 origin/main');
  await push.click();
  await said.waitFor();
  assert.match(await said.locator('.explained-text').innerText(), /^没能推送到 origin\/main。远程有新的提交，先拉取再推送。\s*拉取$/);
  assert.match(await said.locator('pre').textContent(), /\[rejected\]/);
  await shot('push-behind');
  await until(() => said.getByRole('button', { name: '拉取' }).isEnabled(), 8000, 'the way out');
  await said.getByRole('button', { name: '拉取' }).click();
  await until(() => git('log', '--format=%s').includes('Theirs'), 8000, 'their commit here');
  await until(async () => (await pane.locator('.spinner').count()) === 0, 8000, 'the pull to settle');
  assert.equal(await said.count(), 0);
  await until(() => page.evaluate(() => document.activeElement?.classList.contains('git-push')), 3000, 'the focus on pushing again');
  await page.keyboard.press('Enter');
  await until(() => git('--git-dir', remote, 'log', '--format=%s', 'main').includes('Ahead'), 8000, 'the push');
  await until(async () => (await pane.locator('.spinner').count()) === 0, 8000, 'the push to settle');

  // Refused by a rule of the remote: no pull changes that, so none is offered.
  await writeFile(join(remote, 'hooks', 'pre-receive'), '#!/bin/sh\necho "GitLab: You are not allowed to push code to protected branches on this project."\nexit 1\n', { mode: 0o755 });
  git('commit', '-q', '--allow-empty', '-m', 'Refused');
  await push.click();
  await said.waitFor();
  assert.match(await said.locator('.explained-text').innerText(), /受保护/);
  assert.equal(await said.getByRole('button', { name: '拉取' }).count(), 0);
  assert.deepEqual(browser.errors.filter(error => !/^409 POST \/api\/workspaces\/[^/]+\/git\/push$/.test(error)), []);
});

test('Git opened with nobody answering says it could not be read, and shows the repository once it can', async () => {
  const { page, pane, shot } = await open();
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  for (const [name, answer] of [
    ['no connection', route => route.abort('connectionrefused')],
    ['a gateway in between', route => route.fulfill({ status: 502, json: { error: 'Bad gateway' } })],
  ]) {
    await page.route(/\/git\//, answer);
    await page.reload();
    const said = pane.locator('.git-unread');
    await said.waitFor({ timeout: 10000 });
    assert.match(await said.locator('.explained-text').innerText(), /^没能读取 Git 状态。/, name);
    assert.equal(await pane.locator('.git-unavailable').count(), 0, `${name}: it is not said to be no repository`);
    assert.equal(await pane.getByRole('button', { name: '初始化仓库' }).count(), 0, name);
    await shot(`unread-${name.replaceAll(' ', '-')}`);
    const again = said.getByRole('button', { name: '重试' });
    await again.click();
    await until(() => again.isEnabled(), 5000, 'the answer to the second time');
    assert.equal(await pane.locator('.git-unavailable').count(), 0, name);
    await page.unroute(/\/git\//, answer);
    await again.click();
    await until(async () => (await pane.locator('.git-file').count()) === 4, 8000, 'the changes');
    assert.equal(await said.count(), 0);
    await until(() => page.evaluate(() => !!document.activeElement?.closest('.git-tabs')), 3000, 'the focus in the pane');
  }
});
