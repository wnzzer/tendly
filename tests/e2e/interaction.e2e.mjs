// How the app feels to use, checked on every page and in every dialog: rows
// can be clicked all along, nothing jumps, the focus is never lost, what is
// pressed is what answers, and what fails says so and goes back. The rules are in interaction.mjs, and in words in
// docs/ui-design.md, 5.0.1 交互规则.
//
// Pages come from router.ts and dialogs from DIALOGS, so a new one is checked
// without a test written here. The groups run side by side, each on a gateway of
// its own and in a fixed order, so a run finds what the last one did.
//
// TENDLY_E2E_SHOTS=/some/dir keeps a picture of each page a check failed on.
import { after, before, describe, test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { chromium } from 'playwright-core';
import { createSession, endpointFor, openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';
import { DIALOGS, PAGES, asked, feedback, focusLost, follow, instrument, jumps, missed, pagesOf, quiet, refused, restored, shifted } from './interaction.mjs';

const VIEWPORT = { width: 1440, height: 900 };
const { TENDLY_E2E_SHOTS: SHOTS } = process.env;

/** A gateway with something on every page, and a browser on it. */
async function stand() {
  const gateway = await startGateway();
  const browser = await openBrowser(gateway, VIEWPORT);
  const { api } = browser, root = gateway.workspace;
  const git = (...args) => execFileSync('git', args, { cwd: root, stdio: 'ignore' });
  for (let index = 0; index < 12; index++) git('branch', `feature/${index}`);
  git('remote', 'add', 'origin', 'https://example.invalid/fixture.git');
  for (const name of ['one.txt', 'two.txt', 'three.txt']) await writeFile(join(root, name), `${name}\n`);
  git('add', 'three.txt');
  await writeFile(join(gateway.home, 'outside.txt'), 'outside\n');
  git('worktree', 'add', '-q', '-b', 'done', join(`${root}.worktrees`, 'done'));
  const workspace = await api('/workspaces', { name: 'E2E', root_path: root });
  const sessions = [];
  for (let index = 0; index < 6; index++) sessions.push(await createSession(api, workspace.id, { provider: 'claude_code', title: `会话 ${index + 1}`, interaction_mode: 'structured' }));
  const endpoint = await endpointFor(api, 'claude_code');
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: endpoint.id });
  await api(`/sessions/${brain.id}/start`, {});
  // Two requirements: one at work, and one that is still a draft.
  const plan = async title => {
    const known = new Set((await requirements()).map(idOf));
    const call = { name: 'tendly_ticket', arguments: { action: 'plan', title, acceptance: [{ label: '看过结果', kind: 'person' }], tickets: ['A', 'B'].map(key => ({ key, title: `${title} ${key}`, task: 'Correct the total', provider: 'claude_code', endpoint_id: endpoint.id, deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'total.txt exists', kind: 'file', path: 'total.txt' }] })) } };
    await api(`/sessions/${brain.id}/conversation/message`, { id: randomUUID(), content: `tendly-call ${JSON.stringify(call)}`, target_ref: { kind: 'session', id: brain.id } });
    let made;
    await until(async () => (made = (await requirements()).map(idOf).find(id => !known.has(id))), 30000, `the plan ${title}`);
    return made;
  };
  const requirements = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? [];
  const idOf = view => view.requirement?.id ?? view.id;
  const working = await plan('修正合计');
  await api(`/orchestrator/requirements/${working}/approve`, null);
  await until(async () => (await api(`/orchestrator/requirements/${working}`)).tickets.every(ticket => ticket.session_id && ticket.activity === 'idle'), 60000, 'the workers');
  await plan('整理导出');
  const [chat, ...others] = sessions;
  // It has been talked to, about a file that is not in the workspace.
  await api(`/sessions/${chat.id}/start`, {});
  await api(`/sessions/${chat.id}/conversation/message`, { id: randomUUID(), content: `看一下 ${join(gateway.home, 'outside.txt')}`, target_ref: { kind: 'session', id: chat.id } });
  await api(`/sessions/${chat.id}`, { title: '会话 1' }, 'PATCH');
  // The machine's own readings change by the second and reorder themselves: one is enough.
  const readings = new Map();
  const reading = async route => {
    const { pathname } = new URL(route.request().url());
    if (!readings.has(pathname)) readings.set(pathname, api(pathname.slice('/api'.length)));
    await route.fulfill({ json: await readings.get(pathname) });
  };
  const shared = await browser.browser.newContext({ viewport: VIEWPORT, locale: 'zh-CN', reducedMotion: 'reduce', storageState: await browser.context.storageState() });
  return {
    gateway, browser, api, workspace, chat, others, brain, working,
    /** What the canvas shows. */
    async show(what = 'chat', session = chat) {
      if (what === 'task') {
        session = await createSession(api, workspace.id, { provider: 'claude_code', title: '隔离任务', interaction_mode: 'structured' });
        session = await api(`/sessions/${session.id}/checkout`, { isolated: true, base: 'main' });
        session = (await api('/sessions')).find(item => item.id === session.id) ?? session;
      }
      const root = {
        chat: () => paneFor('chat', session),
        task: () => paneFor('chat', session),
        git: () => ({ type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } }),
        brain: () => ({ type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } }),
        tabs: () => ({ type: 'stack', kind: 'stack', id: 'tabs', activePaneId: 'file', panes: [paneFor('chat', session), { type: 'pane', id: 'file', kind: 'editor', title: 'README.md', metadata: { workspace_id: workspace.id, path: 'README.md' } }] }),
      }[what]();
      // The page before may still be saving the canvas it had.
      await until(() => setLayout(api, root).then(() => true, cause => { if (!/: 409 /.test(cause.message)) throw cause; }), 10000, 'the canvas to be free');
    },
    /** A page, measured, not yet anywhere. A `cold` one remembers nothing of the others. */
    async page({ cold, signedOut } = {}) {
      const context = cold || signedOut ? await browser.browser.newContext({ viewport: VIEWPORT, locale: 'zh-CN', reducedMotion: 'reduce', ...(!signedOut && { storageState: await browser.context.storageState() }) }) : shared;
      const page = await context.newPage();
      page.leave = () => (context === shared ? page : context).close();
      // How long something takes is not what is checked; the machine may be busy.
      page.setDefaultTimeout(60000);
      // Only where it matters: a page with a route has no HTTP cache, and loads all of the app again.
      if (cold) await page.route(/\/api\/host\/(system|resources)$/, reading);
      // To the page all this was half an hour ago. "Just now" is shorter than what a row says
      // for most of its life, and would turn into something else in the middle of a run.
      await page.addInitScript(() => {
        const Real = Date, now = () => Real.now() + 30 * 60000;
        window.Date = new Proxy(Real, {
          construct: (target, args, self) => Reflect.construct(target, args.length ? args : [now()], self),
          get: (target, key) => key === 'now' ? now : Reflect.get(target, key),
        });
      });
      await instrument(page);
      return page;
    },
    async close() { await browser.close(); await gateway.stop(); },
  };
}
/** Runs `body` on `page`, and with TENDLY_E2E_SHOTS keeps a picture of it if that failed. */
async function on(page, name, body) {
  try { await body(); }
  catch (cause) {
    if (SHOTS) { await mkdir(SHOTS, { recursive: true }); await page.screenshot({ path: join(SHOTS, `${name.replace(/[^\p{L}\p{N}]+/gu, '-')}.png`) }).catch(() => {}); }
    throw cause;
  }
}
/** The pages of one group: checks of the same view share a page, until one fails on it or uses it up. */
function views() {
  let page, key;
  const leave = async () => { await page?.leave(); page = undefined; };
  return {
    leave,
    async use(app, { what = 'chat', at = '/', signedOut, spent } = {}, name, body) {
      const wanted = [what, at, signedOut].join(' ');
      if (!page || key !== wanted) {
        await leave();
        await app.show(what);
        page = await app.page({ signedOut });
        key = wanted;
      }
      let done = false;
      try {
        await on(page, name, async () => {
          if (page.url() === 'about:blank') await page.goto(app.gateway.base + at);
          if (!signedOut) await quiet(page);
          done = await body(page) !== false && !spent;
        });
      } finally { if (!done) await leave(); }
    },
  };
}
/** Everything that is wrong with a page or dialog, said at once. */
function right(problems) { assert.ok(!problems.length, `\n  ${problems.join('\n  ')}\n`); }

describe('interaction', { concurrency: true }, () => {
  describe('pages', { concurrency: 4 }, () => {
    let app;
    before(async () => { app = await stand(); await app.show(); });
    after(() => app?.close());
    for (const path of PAGES) test(`page ${path}`, async t => {
      const page = await app.page({ cold: true });
      try {
        await t.test(`page ${path} stays put while it loads`, () => on(page, `page ${path} moved`, async () => {
          right(await shifted(page, () => page.goto(app.gateway.base + path.replace('$session', app.chat.id))));
        }));
        await t.test(`page ${path} can be clicked`, () => on(page, `page ${path} covered`, async () => {
          const { wrong, checked } = await missed(page);
          right(checked ? wrong : ['no row was found to click']);
        }));
      } finally { await page.leave(); }
    });
  });

  describe('dialogs', { concurrency: 1 }, () => {
    let app;
    const view = views();
    before(async () => { app = await stand(); });
    after(() => app?.close());
    for (const { component, on: what, at, signedOut, stays, open } of DIALOGS.filter(dialog => dialog.open)) test(`dialog ${component}`, () => view.use(app, { what, at, signedOut }, `dialog ${component}`, async page => {
      const wrong = [], dialogs = page.locator('[role=dialog], dialog[open]');
      await open(page, app);
      await dialogs.last().waitFor();
      await quiet(page);
      if (await focusLost(page)) wrong.push('the focus is nowhere once it is open');
      wrong.push(...(await missed(page)).wrong);
      const count = await dialogs.count();
      await page.keyboard.press('Escape');
      if (!stays && !(await until(async () => await dialogs.count() < count, 5000).then(() => true, () => false))) wrong.push('Esc does not close it');
      else if (await focusLost(page)) wrong.push('the focus is nowhere after Esc');
      right(wrong);
      // One opened from another is back at that one: the next starts afresh.
      return !(await dialogs.count());
    }));
  });

  describe('actions', { concurrency: 1 }, () => {
    let app;
    const view = views();
    before(async () => { app = await stand(); });
    after(() => app?.close());
    /** One thing a person does. `spent`: it leaves another view behind. */
    const action = (name, what, body, { spent } = {}) => test(name, () => view.use(app, { what, spent }, name, async page => { await body(page); }));
    const say = async (page, text) => { await page.locator('.chat-composer textarea').fill(text); await page.locator('.chat-send:not(.chat-stop)').last().click(); };
    const kept = async (page, after) => { if (await focusLost(page)) right([`the focus is nowhere after ${after}`]); };

    // ------------------------------------------------ nothing jumps
    action('opening a session leaves its row where it is', 'chat', async page => {
      const row = `.workspace-groups [data-sidebar-session-id="${app.others[0].id}"]`;
      right(await follow(page, row, async () => { await page.locator(`${row} .workspace-session`).click({ position: { x: 30, y: 10 } }); await page.locator(`${row} .workspace-session.active`).waitFor(); }));
    }, { spent: true });
    action('showing a changed file leaves its row where it is', 'git', async page => {
      const row = '.git-file:has([title="two.txt"])';
      right(await follow(page, row, () => page.locator(`${row} .git-file-open`).click()));
    });
    // The same row on the same page, once made to jump and once covered: a check that passes has to fail then.
    action('a page that is broken on purpose is caught', 'git', async page => {
      const row = '.git-file:has([title="one.txt"])', open = page.locator(`${row} .git-file-open`);
      const spoil = css => page.evaluate(css => { const sheet = new CSSStyleSheet(); sheet.replaceSync(css); document.adoptedStyleSheets = [sheet]; }, css);
      const covered = async () => (await missed(page, { within: '.git-file' })).wrong;
      assert.deepEqual(await covered(), []);
      await spoil('.git-file { position: relative } .git-file::after { content: ""; position: absolute; inset: 0 }');
      assert.match((await covered()).join(), /git-file-open/);
      await spoil('.git-file:focus-within { position: relative; top: 40px }');
      assert.match((await follow(page, row, () => open.click())).join(), /up or down by 40px/);
    }, { spent: true });
    action('opening a ticket leaves its row where it is', 'brain', async page => {
      const row = '.orch-drawer [data-ticket]';
      right(await follow(page, row, () => page.locator(`${row} .tr`).first().click()));
    }, { spent: true });

    // ------------------------------------------------ the focus stays
    action('the focus after stopping a reply', 'chat', async page => {
      await say(page, 'hold');
      await page.locator('.chat-stop').click();
      await page.locator('.chat-stop').waitFor({ state: 'detached' });
      await kept(page, 'stopping');
    });
    action('the focus after allowing a request', 'chat', async page => {
      await say(page, 'approve');
      await page.locator('.chat-approval-dock').getByRole('button', { name: '允许本次' }).click();
      await page.locator('.chat-approval-dock').waitFor({ state: 'detached' });
      await kept(page, 'allowing it');
    });
    action('the focus after Esc in the search of a conversation', 'chat', async page => {
      await page.locator('.chat-composer textarea').click();
      await page.keyboard.press('ControlOrMeta+f');
      await page.locator('.chat-search input').waitFor();
      await page.keyboard.press('Escape');
      await page.locator('.chat-search').waitFor({ state: 'detached' });
      await kept(page, 'Esc');
    });
    action('the focus after closing a tab', 'tabs', async page => {
      await page.locator('.dock-tab.is-active .dock-tab-close').click();
      await page.locator('.dock-tab', { hasText: 'README.md' }).waitFor({ state: 'detached' });
      await kept(page, 'closing it');
    }, { spent: true });
    action('the focus after Esc in search and commands', 'chat', async page => {
      await page.locator('.chat-composer textarea').click();
      await page.keyboard.press('ControlOrMeta+k');
      await page.locator('.palette').waitFor();
      await page.keyboard.press('Escape');
      await page.locator('.palette').waitFor({ state: 'detached' });
      await kept(page, 'Esc');
    });
    action("the focus after Esc in a session's menu", 'chat', async page => {
      await page.locator(`.workspace-groups [data-sidebar-session-id="${app.others[1].id}"] .workspace-session`).click({ button: 'right', position: { x: 30, y: 10 } });
      await page.locator('.context-menu').waitFor();
      right((await missed(page, { within: '.context-menu' })).wrong);
      await page.keyboard.press('Escape');
      await page.locator('.context-menu').waitFor({ state: 'detached' });
      await kept(page, 'Esc');
    });

    // ------------------------------------------------ what is pressed answers
    const WRITES = [
      ['staging a file', 'git', page => page.getByRole('button', { name: '暂存 one.txt' }), /\/git\/stage/],
      ['staging everything', 'git', page => page.getByRole('button', { name: '全部暂存', exact: true }), /\/git\/stage/],
      ['committing', 'git', page => page.locator('.commit-form .primary-button').first(), /\/git\/commit/, page => page.locator('.commit-form textarea').fill('Message')],
      ['archiving a session', 'chat', page => page.locator(`.workspace-groups [data-sidebar-session-id="${app.others[2].id}"] .session-archive-quick`), /\/api\/sessions\//, page => page.locator(`.workspace-groups [data-sidebar-session-id="${app.others[2].id}"]`).hover()],
      ['starting a plan', 'brain', page => page.locator('.orch-drawer .gh-approve').first(), /\/approve$/],
    ];
    for (const [name, what, control, url, prepare] of WRITES) action(`${name} shows where it was pressed`, what, async page => {
      await prepare?.(page);
      right(await feedback(page, control(page), url));
    });

    // ------------------------------------------------ what failed is not shown as done
    // Every box and switch that writes as it is pressed: how to come to it, and what the server holds.
    const preference = key => async () => (await app.api('/preferences'))[key] !== false;
    const FAILS = [
      ['ticking a condition', { what: 'brain' }, page => page.locator('.requirement-details .ac-check').first(), /\/orchestrator\/requirements\/[^/]+\/acceptance\//,
        async () => (await app.api(`/orchestrator/requirements/${app.working}`)).requirement.acceptance[0].met,
        { prepare: page => page.locator('.orch-drawer .gh-info').first().click(), retry: page => page.locator('.requirement-details .ac-refused').getByRole('button', { name: '重试' }) }],
      ...['agent_tools', 'cross_review', 'auto_deliver_low_risk', 'resource_monitoring'].map(key =>
        [`the switch ${key}`, { at: '/settings/preferences' }, page => page.locator(`[data-preference="${key}"]`), /\/api\/preferences$/, preference(key), {}]),
    ];
    for (const [name, where, control, url, truth, { prepare, retry }] of FAILS) test(`${name} shows what the server holds after a 500`, () => view.use(app, { ...where, spent: true }, name, async page => {
      await prepare?.(page);
      await control(page).waitFor();
      await quiet(page);
      const wrong = await restored(page, control(page), url, truth, { retry: retry?.(page) });
      if (await focusLost(page)) wrong.push('the focus is nowhere after it');
      right(wrong);
      // The same with the answer alone lost: it is on the server, so it is on the page. What was said before is gone first.
      await page.reload();
      await quiet(page);
      await prepare?.(page);
      await control(page).waitFor();
      right(await restored(page, control(page), url, truth, { kept: true }));
    }));

    // ------------------------------------------------ a question is small
    /** The menu of the workspace's branches. It asks the remote what is gone, and here there is none to answer. */
    const branches = async page => {
      await page.route(/\/git\/fetch$/, route => route.fulfill({ json: {} }));
      await page.locator('footer.statusbar .ws-branch').click();
    };
    action('deleting a branch asks in a small space', 'chat', async page => {
      await branches(page);
      await page.locator('.ws-row-main', { hasText: 'feature/3' }).click({ button: 'right' });
      right(await asked(page, () => page.getByRole('menuitem', { name: '删除分支…' }).click()));
    }, { spent: true });
    // The last one: it leaves every session here running.
    action('switching the branch under many running sessions asks under the row, in a small space', 'chat', async page => {
      for (const { id } of app.others) await app.api(`/sessions/${id}/start`, {});
      await branches(page);
      const row = '.ws-row:has([data-ref="feature/3"])', open = page.locator(`${row} [data-ref]`);
      await open.waitFor();
      await quiet(page);
      right(await asked(page, () => open.click()));
      assert.equal(await page.locator(`${row} .ws-blocking li`).count(), 4, 'three by name and the rest as a number');
      await page.keyboard.press('Enter');
      await page.locator('.ws-blocking').waitFor({ state: 'detached' });
      await until(() => open.evaluate(element => element === document.activeElement), 5000, 'the focus back on the row');
    }, { spent: true });
  });

  // ------------------------------------------------ what fails goes back
  describe('failures', { concurrency: 1 }, () => {
    let app;
    const view = views();
    const peer = { id: 'one', name: 'box-one', url: 'http://one.invalid/', grant: 'view', granted: 'view', paired_at: '2026-01-01T00:00:00Z', online: false };
    // One paired machine, and a tailnet that answers: what this machine's own Tailscale says is not checked here.
    const peers = async page => {
      await page.route(/\/api\/peers$/, route => route.fulfill({ json: { name: 'here', peers: [peer] } }));
      await page.route(/\/api\/peers\/discover$/, route => route.fulfill({ json: [] }));
    };
    before(async () => { app = await stand(); });
    after(() => app?.close());
    const REFUSALS = [[500, 'e2e: refused for no known reason'], [403, 'Permission denied (os error 13)'], [0]];
    const pick = value => control => control.selectOption(value);
    const press = control => control.click();
    const checked = element => element.checked;
    /**
     * Where a failure is said by InlineError: `act` on `control` writes to
     * `url`, and `truth` is what the server still has. A place that takes it
     * over from a bare `.inline-error` is added here.
     */
    const FAILURES = [
      { name: 'a switch in Preferences', at: '/settings/preferences', control: page => page.getByRole('switch', { name: '给 agent 的 Tendly 工具' }), url: /\/api\/preferences$/, act: press, read: checked, truth: true },
      { name: "a client's default in Preferences", at: '/settings/preferences', control: page => page.locator('.preference-card:has(.preference-mark.claude_code) select').first(), url: /\/api\/preferences$/, act: pick('high'), truth: '' },
      { name: "a machine's grant", at: '/settings/machines', prepare: peers, control: page => page.locator('.machine-row .machine-grants select'), url: /\/api\/peers\/one$/, act: pick('control'), truth: 'view', near: '.machine-row' },
      { name: 'looking for machines', at: '/settings/machines', prepare: peers, control: page => page.locator('.machine-tailnet .small-button').first(), url: /\/api\/peers\/discover$/, act: press, reads: true, near: '.machine-tailnet' },
      { name: 'saving a file', what: 'tabs', control: page => page.locator('.file-pane .code-editor'), url: /\/file(\?|$)/, act: async control => { await control.fill('# Draft\n'); await control.press('ControlOrMeta+s'); }, truth: '# Draft\n', near: '.file-pane' },
      { name: 'fetching', what: 'git', control: page => page.locator('.git-sync').getByRole('button', { name: '从所有远程获取' }), url: /\/git\/fetch/, act: press, near: '.git-pane' },
    ];
    for (const { name, what, at, control, url, prepare, ...rest } of FAILURES)
      for (const [status, error] of REFUSALS)
        test(`${name}: ${status || 'no connection'}`, () => view.use(app, { what, at, spent: true }, `${name} ${status}`, async page => {
          if (prepare) { await prepare(page); await page.reload(); await quiet(page); }
          const wrong = await refused(page, control(page), url, { status, error, ...rest });
          if (await focusLost(page)) wrong.push('the focus is nowhere');
          right(wrong);
        }));
    test('with Tendly gone, a fetch leaves the repository on show', () => view.use(app, { what: 'git', spent: true }, 'fetch offline', async page => {
      const files = await page.locator('.git-file').count(), buttons = await page.locator('.git-sync button').count();
      assert.ok(files);
      const gone = route => route.abort('connectionrefused');
      await page.route(/\/api\//, gone);
      await page.locator('.git-sync').getByRole('button', { name: '从所有远程获取' }).click();
      await page.locator('.git-pane .explained-error').waitFor();
      await page.waitForTimeout(500);
      assert.equal(await page.locator('.git-pane :is(.explained-error, .inline-error)').count(), 1);
      assert.equal(await page.locator('.git-unavailable').count(), 0);
      assert.equal(await page.locator('.git-file').count(), files);
      assert.equal(await page.locator('.git-sync button').count(), buttons);
      await page.unroute(/\/api\//, gone);
    }));
  });

  // The rules themselves, on a page made for it: each lets the good one through and stops the bad one.
  describe('rules', { concurrency: 1 }, () => {
    let browser, page;
    const show = async html => {
      await page?.close();
      page = await browser.newPage();
      await instrument(page);
      await page.route('http://rules.invalid/**', route => route.request().url().endsWith('/') ? route.fulfill({ contentType: 'text/html', body: `<!doctype html><meta charset="utf-8"><style>body{margin:0}.row{position:relative;width:300px;height:30px}.row>.open{width:300px;height:30px}.over{position:absolute;right:0;top:0;width:160px;height:30px}</style>${html}` }) : route.fulfill({ json: {} }));
      await page.goto('http://rules.invalid/');
    };
    before(async () => { browser = await chromium.launch({ headless: true, executablePath: process.env.TENDLY_E2E_CHROME ?? '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' }); });
    after(() => browser?.close());
    test('rule: a covered row is found, its own button is not a cover', async () => {
      const row = over => `<ul><li class="row"><button class="open">Row</button>${over}</li></ul>`;
      await show(row('<button class="over">Archive</button>'));
      assert.deepEqual(await missed(page), { checked: 2, wrong: [] });
      await show(row('<div class="over"></div>'));
      assert.deepEqual((await missed(page)).wrong, ['a click on the middle of button.open "Row" meets div.over', 'a click on the right of button.open "Row" meets div.over']);
    });
    test('rule: a row that leaves and returns is found', () => {
      assert.deepEqual(jumps([[0, 100], [0, 104], [0, 100]]), []);
      assert.match(jumps([[0, 800], [0, 550], [0, 800]])[0], /250px and comes back/);
      assert.match(jumps([[0, 800], [0, 550]])[0], /by 250px: 800 → 550/);
    });
    test('rule: late content that pushes the rest down is found', async () => {
      const late = height => `<div id="late" style="height:${height}px"></div><button>Below</button><script>fetch('/api/late').then(() => { late.style.height = '40px'; })</script>`;
      const load = html => async () => { await show(html); };
      for (const [html, count] of [[late(40), 0], [late(0), 1]]) {
        await load(html)();
        await quiet(page);
        assert.equal((await shifted(page, () => page.reload(), { ms: 300 })).length, count);
      }
    });
    test('rule: a focus that is not put back is found', async () => {
      for (const [back, lost] of [['input.focus()', false], ['', true]]) {
        await show(`<input id="input"><button id="gone" onclick="this.remove();${back}">Close</button>`);
        await page.locator('#gone').click();
        assert.equal(await focusLost(page), lost);
      }
    });
    test('rule: a question that is too high, or does not start on Cancel, is found', async () => {
      const ask = (height, focus) => `<button id="go" onclick="document.body.insertAdjacentHTML('beforeend', '<div role=alertdialog style=height:${height}px><button data-cancel>Cancel</button><button id=yes>Yes</button></div>');document.querySelector('${focus}').focus()">Delete</button>`;
      const press = () => asked(page, () => page.locator('#go').click());
      await show(ask(200, '[data-cancel]'));
      assert.deepEqual(await press(), []);
      await show(ask(201, '#yes'));
      assert.deepEqual((await press()).map(problem => problem.replace(/^.*?" /, '')), ['is 201px high, more than 200px', 'does not start on Cancel']);
    });
    test('rule: a button that keeps quiet, and one that speaks for another, are found', async () => {
      const html = (own, other) => `<ul><li><button id="a">Save</button></li></ul><p style="height:90px"></p><div><button id="b">Commit</button></div><script>a.onclick = () => { ${own}; ${other}; fetch('/api/save', { method: 'POST' }).catch(() => {}); }</script>`;
      await show(html("a.ariaBusy = 'true'", ''));
      assert.deepEqual(await feedback(page, page.locator('#a'), /\/api\/save/), []);
      await show(html('', "b.textContent = 'Working…'"));
      assert.deepEqual(await feedback(page, page.locator('#a'), /\/api\/save/), ['button "Save" does not say it is busy, nor does its row', 'another button changes its words: button "Commit" → "Working…"']);
    });
    test('rule: a box that stays ticked after a 500, and a failure said twice or barely, are found', async () => {
      const html = (after, says) => `<label><input type="checkbox" id="a">Read</label><p id="p"></p><p id="q"></p><script>a.onchange = async () => { const { error } = await (await fetch('/api/tick', { method: 'POST' })).json(); ${after}; ${says} }</script>`;
      const check = async (after, says) => { await show(html(after, says)); return (await restored(page, page.locator('#a'), /\/api\/tick/, () => false)).join('; '); };
      const back = 'a.checked = false', told = "p.textContent = 'Not saved: ' + error";
      assert.equal(await check(back, told), '');
      assert.match(await check('', told), /it shows true after the 500, and the server holds false/);
      assert.match(await check(back, `${told}; q.textContent = p.textContent`), /said 2 times/);
      assert.match(await check(back, 'p.textContent = error'), /only the server's own words/);
      assert.match(await check(back, ''), /said 0 times/);
    });
    test('rule: a failure that is only raw words, or a control left as it was not saved, is found', async () => {
      const html = (after, said) => `<input type="checkbox" id="a" checked><p id="p"></p><script>a.onchange = async () => { const answer = await fetch('/api/save', { method: 'PUT' }), { error } = await answer.json(); ${after}; p.innerHTML = ${said}; }</script>`;
      const good = "'<div class=\"explained-error\"><span class=\"explained-text\">没能保存。</span><details class=\"explained-original\"><summary>原文</summary><pre>' + error + '</pre><button class=\"copy-icon-button\">c</button></details></div>'";
      const check = () => refused(page, page.locator('#a'), /\/api\/save/, { act: control => control.click(), read: element => element.checked, truth: true });
      await show(html('a.checked = true', good));
      assert.deepEqual(await check(), []);
      await show(html('', good));
      assert.deepEqual(await check(), ['the control shows false, the server has true']);
      await show(html('a.checked = true', `${good} + error`));
      assert.deepEqual(await check(), ['the original words are shown as well']);
      await show(html('a.checked = true', 'error'));
      assert.deepEqual(await check(), ['nothing says that it did not work']);
    });
    test('rule: every route is a page, and an unknown parameter is refused', () => {
      const source = extra => `SETTINGS_SECTIONS = ["one", "two"] as const; routes: [{ path: "/" }, { path: "/old", redirect: "/" }, { path: "/settings/:section?" }, ${extra}]`;
      assert.deepEqual(pagesOf(source('{ path: "/new" }')), ['/', '/settings/one', '/settings/two', '/new']);
      assert.throws(() => pagesOf(source('{ path: "/new/:thing" }')), /say in PARAMS/);
    });
  });
});
