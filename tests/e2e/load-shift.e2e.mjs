// What is on show stays where it is while slower answers come in: the
// worktrees, the file tree, the controls under the message box, and the
// Preferences, System, Usage and Machines pages, on a desktop (light) and a
// phone (dark). Every frame's place of everything in view is recorded; more
// than 8px from where a thing was first drawn fails.
// interaction.e2e.mjs compares one rest with the next on every page; here the
// answers come one after another, so what each of them pushes is seen as well.
//
// TENDLY_E2E_SHOTS=/some/dir also saves pictures of each page as it loads.
import { after, before, describe, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { createSession, endpointFor, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';
import { startGitPreview } from './git-preview.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const LIMIT = 8;
const SIZES = {
  desktop: { viewport: { width: 1440, height: 900 }, colorScheme: 'light' },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2, colorScheme: 'dark' },
};

/** Runs in the page: follows everything in `scope`, frame by frame, from the moment each thing is drawn. */
function record() {
  const THINGS = 'button, h1, h2, h3, h4, input, select, strong, small, summary, article, section, li, label, output, [role=listitem], [role=treeitem]';
  window.follow = scope => {
    const first = new Map(), moves = new Map();
    const mine = (window.following = { moves, frames: 0, words: 0 });
    const look = () => {
      if (window.following !== mine) return;
      mine.frames++;
      const root = document.querySelector(scope);
      for (const element of root?.querySelectorAll(THINGS) ?? []) {
        if (element.closest('.skeleton')) continue;
        // A row of a long list has a guessed height until the browser draws what is in it.
        const drawn = { checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: true };
        if (!element.checkVisibility(drawn) || (element.matches('.git-tree-row') && !element.firstElementChild.checkVisibility(drawn))) continue;
        const { left, right, top } = element.getBoundingClientRect(), was = first.get(element);
        if (!was) {
          // From when it can be seen: a list below the fold is laid out as it is scrolled to.
          if (top >= 0 && top < innerHeight && left < innerWidth) first.set(element, { left, right, top });
          continue;
        }
        // Something that grows keeps one of its sides; something that moves keeps neither.
        const x = Math.min(Math.abs(left - was.left), Math.abs(right - was.right)), y = Math.abs(top - was.top);
        const far = Math.round(Math.max(x, y));
        if (far > (moves.get(element)?.far ?? 0)) moves.set(element, { far, name: `${element.tagName.toLowerCase()}.${element.className} "${(element.getAttribute('aria-label') || element.innerText || '').trim().replace(/\s+/g, ' ').slice(0, 30)}"` });
      }
      if (root) mine.words = Math.max(mine.words, root.innerText.split('计算').length - 1);
      requestAnimationFrame(look);
    };
    look();
  };
}
const moved = page => page.evaluate(limit => [...window.following.moves.values()].filter(({ far }) => far > limit).sort((a, b) => b.far - a.far).map(({ far, name }) => `${name} by ${far}px`), LIMIT);
function still(moves) { assert.ok(!moves.length, `${moves.length} moved after being drawn:\n  ${moves.slice(0, 8).join('\n  ')}`); }

/** Holds each GET back by `late(path)` ms. */
const slow = (page, late) => page.route(/\/api\//, async route => {
  const wait = route.request().method() === 'GET' ? late(new URL(route.request().url()).pathname) : 0;
  if (wait) await new Promise(done => setTimeout(done, wait));
  await route.fallback().catch(() => {});
});
async function visit(browser, size) {
  const context = await browser.browser.newContext({ locale: 'zh-CN', reducedMotion: 'reduce', ...SIZES[size], storageState: await browser.context.storageState() });
  await context.addInitScript(record);
  const page = await context.newPage();
  page.setDefaultTimeout(20000);
  const errors = [];
  page.on('pageerror', error => errors.push(error.stack ?? String(error)));
  return { page, close: async () => { await context.close(); assert.deepEqual(errors, [], 'the page raised no error'); } };
}
const shot = async (page, name) => { if (SHOTS) await page.screenshot({ path: join(SHOTS, `${name}.png`) }); };
before(async () => { if (SHOTS) await mkdir(SHOTS, { recursive: true }); });

describe('settings and files', () => {
  let gateway, browser, workspace, root;
  before(async () => {
    gateway = await startGateway();
    browser = await openBrowser(gateway);
    root = join(gateway.home, 'tree');
    for (const dir of ['alpha/inner', 'beta', 'zeta']) await mkdir(join(root, dir), { recursive: true });
    for (const file of ['alpha/a.txt', 'alpha/b.txt', 'alpha/c.txt', 'alpha/d.txt', 'alpha/inner/deep.txt', 'beta/one.txt', 'last.txt']) await writeFile(join(root, file), 'x\n');
    execFileSync('git', ['init', '-q', '-b', 'main'], { cwd: root });
    workspace = await browser.api('/workspaces', { name: 'Tree', root_path: root });
    await setLayout(browser.api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
  });
  after(async () => { await browser?.close(); await gateway?.stop(); });

  for (const size of Object.keys(SIZES)) {
    /** Which answer comes last decides what it pushes. */
    const ORDERS = {
      'all a second late': () => 1000,
      'its folders last': path => (path.endsWith('/host/roots') ? 1800 : path.endsWith('/host/grants') ? 1400 : 700),
      'its choices last': path => (path.endsWith('/preferences') ? 1800 : 700),
    };
    for (const [order, late] of Object.entries(ORDERS)) test(`Preferences stays put, ${order}, ${size}`, async () => {
      const { page, close } = await visit(browser, size);
      try {
        await page.route(/\/api\/host\/grants$/, route => route.fulfill({ json: [{ path: '/tmp/shared/report.pdf', directory: false }] }));
        await slow(page, late);
        await page.goto(`${gateway.base}/settings/preferences`);
        await page.evaluate(() => window.follow('.preferences-page'));
        await page.locator('.preferences-page').waitFor();
        await page.waitForTimeout(900);
        await shot(page, `preferences-${size}-loading`);
        await page.locator('.appearance-card').waitFor();
        await page.locator('.grant-path', { hasText: 'report.pdf' }).waitFor();
        await page.waitForTimeout(1500);
        await shot(page, `preferences-${size}-loaded`);
        still(await moved(page));
      } finally { await close(); }
    });

    test(`System stays put, ${size}`, async () => {
      const { page, close } = await visit(browser, size);
      try {
        // The machine's own figures change by the second, and its sensors are listed hottest first: one reading is enough.
        let reading;
        await page.route(/\/api\/host\/system$/, async route => {
          reading ??= browser.api('/host/system').then(now => ({ ...now, cpu: { ...now.cpu, brand: 'Apple M4', frequency_mhz: 4400 }, cpu_frequencies: [] }));
          await route.fulfill({ json: await reading });
        });
        await slow(page, () => 1000);
        await page.goto(`${gateway.base}/settings/system`);
        await page.evaluate(() => window.follow('.settings-page'));
        // Where the figures will be is where their places were held.
        await page.locator('.settings-page .skeleton').last().waitFor({ state: 'attached' });
        const top = selector => page.locator(selector).first().evaluate(element => element.getBoundingClientRect().top);
        const held = await top('.settings-page .skeleton.cards');
        await page.waitForTimeout(500);
        await shot(page, `system-${size}-loading`);
        await page.locator('.system-tile').first().waitFor();
        const drawn = await top('.system-tile');
        // The next readings come every two seconds.
        await page.locator('.system-grid').waitFor();
        await page.waitForTimeout(3500);
        await shot(page, `system-${size}-loaded`);
        still(await moved(page));
        assert.ok(Math.abs(drawn - held) <= LIMIT, `the figures are drawn ${Math.round(drawn - held)}px from the place held for them`);
      } finally { await close(); }
    });

    test(`Machines is as high while it looks on the tailnet as with a short answer, ${size}`, async () => {
      const { page, close } = await visit(browser, size);
      try {
        const ANSWERS = {
          'no other machine': { json: [] },
          'the tailnet cannot be read': { status: 409, json: { error: 'The tailnet could not be read: `tailscale status --json` was not readable: expected value at line 1 column 1' } },
        };
        let answer;
        await page.route(/\/api\/peers\/discover$/, route => route.fulfill(answer));
        await slow(page, path => (path.endsWith('/peers/discover') ? 1500 : 0));
        const widths = size === 'phone' ? [390, 320] : [1440];
        for (const width of widths) for (const what of Object.keys(ANSWERS)) {
          answer = ANSWERS[what];
          await page.setViewportSize({ ...SIZES[size].viewport, width });
          await page.goto(`${gateway.base}/settings/machines`);
          const looking = page.locator('.machine-tailnet .skeleton');
          await looking.waitFor();
          await page.waitForTimeout(300);
          // At the end of the page, where a card that shrinks takes what is above along.
          await page.locator('.machine-add').evaluate(card => card.scrollIntoView({ block: 'end', behavior: 'instant' }));
          const places = () => page.locator('.machine-add').evaluate(card => ({ height: card.getBoundingClientRect().height, choice: card.querySelector('select').getBoundingClientRect().top }));
          const before = await places();
          await shot(page, `machines-${width}-looking`);
          await looking.waitFor({ state: 'detached' });
          await page.waitForTimeout(300);
          await shot(page, `machines-${width}-${what.replaceAll(' ', '-')}`);
          assert.deepEqual(await places(), before, `${what}, ${width}px`);
        }
      } finally { await close(); }
    });

    test(`Usage's filters stay put, ${size}`, async () => {
      const { page, close } = await visit(browser, size);
      try {
        await page.route(/\/api\/usage\?/, async route => {
          const response = await route.fetch(), report = await response.json();
          report.options = { providers: ['claude_code', 'codex', 'pi'], models: ['claude-opus-5-6-20261101', 'gpt-5-codex'], projects: ['/tmp/a-project-with-a-rather-long-name', '/tmp/b'] };
          await route.fulfill({ response, json: report });
        });
        await slow(page, () => 1000);
        await page.goto(`${gateway.base}/settings/usage`);
        await page.evaluate(() => window.follow('.usage .filters'));
        await page.locator('.usage .filters').waitFor();
        await page.waitForTimeout(400);
        await shot(page, `usage-${size}-loading`);
        await page.locator('.usage .tiles').waitFor();
        await page.waitForTimeout(500);
        await shot(page, `usage-${size}-loaded`);
        assert.equal(await page.locator('.usage .filters option').count(), 10);
        still(await moved(page));
      } finally { await close(); }
    });

    test(`the file tree opens a folder in one step, ${size}`, async () => {
      const { page, close } = await visit(browser, size);
      try {
        let late = 0;
        await slow(page, path => (path.endsWith('/files') ? late : 0));
        await page.goto(gateway.base);
        const tree = page.locator('.explorer-panel .file-tree'), row = name => tree.locator(`.tree-row[title="${name}"]`);
        const show = async () => {
          if (size === 'desktop') return page.getByRole('button', { name: '展开文件面板' }).click();
          await page.locator('.mobile-title').first().click();
          await page.locator('.sheet-row', { hasText: '文件' }).last().click();
        };
        await page.locator('.git-pane').waitFor();
        if (!await tree.isVisible()) await show();
        await row('last.txt').waitFor();
        await page.waitForTimeout(400);
        /** The places `below` was at while `act` was carried out, and the most room a placeholder ever took. */
        const watch = async (below, act, done) => {
          await page.evaluate(below => {
            const seen = (window.seen = { tops: [], held: 0, gone: 0, spun: 0 });
            const look = () => {
              if (window.seen !== seen) return;
              const element = document.querySelector(`.explorer-panel .tree-row[title="${below}"]`);
              if (!element) seen.gone++;
              else { const top = Math.round(element.getBoundingClientRect().top); if (seen.tops.at(-1) !== top) seen.tops.push(top); }
              for (const place of document.querySelectorAll('.explorer-panel .skeleton')) seen.held = Math.max(seen.held, place.getBoundingClientRect().height);
              seen.spun += document.querySelectorAll('.explorer-panel .tree-row .spinner').length;
              requestAnimationFrame(look);
            };
            look();
          }, below);
          await act();
          await done();
          await page.waitForTimeout(200);
          return page.evaluate(() => { const seen = window.seen; window.seen = undefined; return seen; });
        };
        // Quick: straight to its files, with nothing in between.
        const quick = await watch('last.txt', () => row('beta').click(), () => row('beta/one.txt').waitFor());
        assert.equal(quick.tops.length, 2, `the row below went ${quick.tops.join(' → ')}`);
        assert.equal(quick.held, 0, 'a placeholder took room');
        assert.equal(quick.spun, 0, 'a quick answer shows no loading state');
        // Slow: the folder itself says so, and the rows below wait for its files.
        late = 1000;
        const tardy = await watch('last.txt', () => row('alpha').click(), async () => { await page.waitForTimeout(600); await shot(page, `tree-${size}-loading`); await row('alpha/d.txt').waitFor(); });
        await shot(page, `tree-${size}-loaded`);
        assert.equal(tardy.tops.length, 2, `the row below went ${tardy.tops.join(' → ')}`);
        assert.equal(tardy.held, 0, 'a placeholder took room');
        assert.ok(tardy.spun, 'a slow folder says it is being read');
        // Refreshed: the old rows stay until the new ones are there.
        await row('alpha/inner').click();
        await row('alpha/inner/deep.txt').waitFor();
        await writeFile(join(root, 'zz-new.txt'), 'x\n');
        const again = await watch('last.txt', () => page.locator('.explorer-panel').getByRole('button', { name: '刷新文件' }).click(), async () => { await row('zz-new.txt').waitFor(); await page.waitForTimeout(3300); });
        assert.deepEqual([again.gone, again.tops.length, again.held], [0, 1, 0], `a refresh keeps the rows: ${JSON.stringify(again)}`);
        // Closed and opened again: what was open is drawn once, in place.
        await page.locator(size === 'desktop' ? '[aria-label="收起文件面板"]' : '.explorer-close').first().click();
        await tree.waitFor({ state: 'detached' });
        await page.evaluate(() => window.follow('.explorer-panel .file-tree'));
        await show();
        await row('alpha/inner/deep.txt').waitFor();
        await page.waitForTimeout(1500);
        still(await moved(page));
      } finally { await close(); }
    });
  }
});

describe('worktrees', () => {
  let preview, browser;
  before(async () => {
    preview = await startGitPreview({ measureMs: 1 });
    browser = await openBrowser(preview);
    await setLayout(browser.api, { type: 'pane', id: 'git', kind: 'git_diff', title: 'git', metadata: { workspace_id: preview.workspace.id } });
  });
  after(async () => { await browser?.close(); await preview?.stop(); });

  for (const size of Object.keys(SIZES)) test(`the worktrees stay put, and one place says they are being measured, ${size}`, async () => {
    const { page, close } = await visit(browser, size);
    try {
      // Both listings are taken beforehand: how long the server looks into the directories is not what is checked.
      const listing = started => { preview.state.started = started; return browser.api(`/workspaces/${preview.workspace.id}/worktrees/cleanup`); };
      const unmeasured = await listing(Infinity), measured = await listing(0);
      let answer = unmeasured;
      await page.route(/\/worktrees\/cleanup$/, route => route.fulfill({ json: answer }));
      await slow(page, path => (path.endsWith('/worktrees/cleanup') ? 2500 : path.endsWith('/git/branches') ? 300 : 0));
      await page.goto(preview.base);
      const tab = page.getByRole('tab', { name: /工作树/ }), sizes = page.locator('.git-tree-size');
      await tab.waitFor();
      await page.evaluate(() => window.follow('.git-trees'));
      await tab.click();
      // The names and paths do not wait for the server to look into every directory.
      await page.locator('.git-tree-row').first().waitFor();
      assert.equal(await page.locator('.git-tree-row').count(), preview.trees.length);
      assert.equal(await page.locator('.git-tree-status').count(), 0, 'before what can become of them is known');
      const order = () => page.locator('.git-tree-title strong').allTextContents(), first = await order();
      const bar = await page.locator('.git-tree-statuses').boundingBox();
      await page.waitForTimeout(400);
      await shot(page, `worktrees-${size}-loading`);
      // Nothing can be deleted of which it is not known what is in it.
      await page.locator('.git-tree-more').first().click();
      assert.ok(await page.getByRole('menuitem', { name: /删除工作树/ }).isDisabled());
      await page.keyboard.press('Escape');
      await page.locator('.git-tree-status').first().waitFor();
      await page.waitForTimeout(300);
      assert.deepEqual(await order(), first, 'the same rows in the same order');
      assert.equal((await page.locator('.git-tree-statuses').boundingBox()).height, bar.height);
      await shot(page, `worktrees-${size}-measuring`);
      const spinners = await page.locator('.git-trees .spinner').count();
      answer = measured;
      await until(async () => (await sizes.allTextContents()).every(text => /[MG]B/.test(text)), 20000, 'the sizes');
      await page.waitForTimeout(300);
      await shot(page, `worktrees-${size}-measured`);
      still(await moved(page));
      assert.equal(spinners, 1, 'one spinner for all of it');
      assert.equal(await page.evaluate(() => window.following.words), 1, 'it is said in one place');
      // Back from another tab: the list is there at once, as it was.
      await page.getByRole('tab', { name: /变更/ }).click();
      await page.locator('.git-tree-row').first().waitFor({ state: 'detached' });
      await page.evaluate(() => window.follow('.git-trees'));
      await tab.click();
      await page.waitForTimeout(100);
      assert.equal(await page.locator('.git-tree-row').count(), preview.trees.length);
      await page.waitForTimeout(1800);
      still(await moved(page));
    } finally { await close(); }
  });
});

describe('a conversation', () => {
  let gateway, browser, api, workspace;
  before(async () => {
    gateway = await startGateway();
    browser = await openBrowser(gateway);
    api = browser.api;
    workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  });
  after(async () => { await browser?.close(); await gateway?.stop(); });

  const structured = (provider, more) => createSession(api, workspace.id, { provider, title: provider, interaction_mode: 'structured', ...more });
  const start = async session => { await api(`/sessions/${session.id}/start`, {}); return session; };
  const CASES = {
    'one that is stopped': () => structured('claude_code'),
    'Claude Code at work': async () => start(await structured('claude_code')),
    'Codex at work': async () => start(await structured('codex')),
    // Its client is up two seconds after it was asked for.
    'Codex as it starts': async () => {
      const profile = await api('/endpoint-profiles', { name: 'Slow to start', provider: 'codex', model: 'gpt-fixture', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' }, FIXTURE_CODEX_LIST_DELAY: { kind: 'literal', value: '2500' } } });
      return structured('codex', { endpoint_profile_id: profile.id });
    },
    'the super agent': async () => {
      const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: (await endpointFor(api, 'claude_code')).id });
      return start(brain);
    },
  };
  const WIDTHS = { desktop: [1440, 900], phone: [390, 320] };
  for (const [what, make] of Object.entries(CASES)) for (const size of Object.keys(SIZES)) test(`the controls under the message box are drawn where they stay, ${what}, ${size}`, async () => {
    for (const width of WIDTHS[size]) {
      const session = await make(), brain = what === 'the super agent', starts = what === 'Codex as it starts';
      await setLayout(api, brain ? { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: session.id } } : paneFor('chat', session));
      const { page, close } = await visit(browser, size);
      try {
        await page.setViewportSize({ ...SIZES[size].viewport, width });
        // The conversation, then what else the row is made of; the models only once the row was looked at without.
        let told;
        const known = new Promise(done => (told = done));
        await page.route(/\/api\/endpoint-profiles\/[^/]+\/models$/, async route => {
          await known;
          await route.fulfill({ json: { models: [{ id: 'fixture-large', name: 'Fixture Large 5.6', isDefault: true, efforts: ['low', 'high'] }] } }).catch(() => {});
        });
        await slow(page, path => (path.endsWith('/conversation') ? 300 : path.endsWith('/speed') ? 700 : 0));
        if (starts) void api(`/sessions/${session.id}/start`, {}).catch(() => {});
        await page.goto(gateway.base);
        await page.evaluate(() => window.follow('.chat-chip-strip'));
        const strip = page.locator('.chat-chip-strip'), name = `controls-${what.replaceAll(' ', '-')}-${width}`;
        const mark = strip.locator('.chat-chip-place, .chat-boot-chip');
        await strip.locator('.chat-chip-place, .chat-boot-chip, .chat-effort').and(page.locator(':visible')).first().waitFor();
        await page.waitForTimeout(400);
        const marks = await mark.count(), endpoint = await strip.locator('.chat-endpoint').isVisible();
        await shot(page, `${name}-loading`);
        told();
        await strip.locator('.chat-model').waitFor();
        await page.waitForTimeout(1500);
        await shot(page, `${name}-loaded`);
        still(await moved(page));
        assert.equal(marks, 1, 'a mark stands where the rest will be');
        // In a narrower pane all wait, as what each gives up depends on the rest.
        if (width === 1440) assert.ok(endpoint, 'the endpoint waits for nothing');
        assert.equal(await mark.count(), 0, 'nothing is waited for');
      } finally { await close(); }
      await api(`/sessions/${session.id}/stop`, {}).catch(() => {});
    }
  });

  /** How much further the row scrolls for the light that passes over `chip`, at its furthest: the chips are fitted by how far it scrolls. */
  const lightWidens = chip => {
    const strip = chip.parentElement, kept = strip.style.cssText;
    const light = document.getAnimations().find(({ animationName, effect }) => animationName?.startsWith('chat-shimmer') && effect.target === chip);
    if (!light) return 'no light';
    // As narrow as can be, so that all it holds counts.
    strip.style.cssText = 'flex: none; width: 0';
    light.pause();
    const lit = [0, 0.5, 0.99].map(part => { light.currentTime = light.effect.getComputedTiming().duration * part; return strip.scrollWidth; });
    light.play();
    const none = document.head.appendChild(document.createElement('style'));
    none.textContent = '.chat-boot-chip::before { content: none !important; }';
    const unlit = strip.scrollWidth;
    none.remove();
    strip.style.cssText = kept;
    return Math.max(...lit) - unlit;
  };
  test('the light that passes over the mark of a client that starts is no part of its row', async () => {
    const session = await start(await structured('codex'));
    await setLayout(api, paneFor('chat', session));
    const { page, close } = await visit(browser, 'phone');
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    try {
      // The mark stands until the conversation is there.
      let told;
      const known = new Promise(done => (told = done));
      await page.route(/\/conversation(\?|$)/, async route => { await known; await route.continue().catch(() => {}); });
      await page.goto(gateway.base);
      const chip = page.locator('.chat-boot-chip');
      await chip.waitFor();
      await page.waitForTimeout(400);
      await shot(page, 'boot-chip');
      const widened = await chip.evaluate(lightWidens);
      told();
      assert.equal(widened, 0, 'the row scrolls no further for it');
    } finally { await close(); }
    await api(`/sessions/${session.id}/stop`, {}).catch(() => {});
  });
});
