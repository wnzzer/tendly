// Every text field the app shows, focused with the mouse and the keyboard, in
// both themes, on a desktop and a phone: its outermost border changes colour
// all the way round, and nothing else does (docs/ui-design.md, 输入框聚焦).
// The rule itself is in field-focus.mjs. Each test opens a part of the app and
// checks whatever fields are there, so a new one is checked by being shown.
//
// TENDLY_E2E_SHOTS=/some/dir saves a picture of each field, at rest and focused.
// TENDLY_E2E_FAILURES=/some/dir saves only the wrong fields and the page a test
// failed on; CI keeps those.
import { after, afterEach, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { checkFields, checkRings } from './field-focus.mjs';
import { createSession, openBrowser, paneFor, row, sendMessage, setLayout, startGateway, until } from './harness.mjs';

const DESKTOP = { viewport: { width: 1440, height: 900 } };
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
const { TENDLY_E2E_SHOTS: SHOTS, TENDLY_E2E_FAILURES: FAILURES } = process.env;

let gateway, browser, api, workspace, brain;
const contexts = [];
before(async () => {
  for (const dir of [SHOTS, FAILURES]) if (dir) await mkdir(dir, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway, DESKTOP.viewport);
  api = browser.api;
  workspace = await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const git = (...args) => execFileSync('git', args, { cwd: gateway.workspace, stdio: 'ignore' });
  for (let index = 0; index < 12; index++) git('branch', `feature/${index}`);
  git('remote', 'add', 'origin', 'https://example.invalid/fixture.git');
  await writeFile(join(gateway.workspace, 'changed.txt'), 'changed\n');
  const endpoint = await api('/endpoint-profiles', { name: 'Brain fixture', provider: 'claude_code', model: 'claude-sonnet-5-fixture', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: endpoint.id });
  brain.endpoint = endpoint.id;
  // Its composer starts it when first focused, which brings its effort slider to life: not the focus's doing.
  await api(`/sessions/${brain.id}/start`, {});
});
afterEach(async t => {
  if (FAILURES && !t.passed) for (const [index, page] of contexts.flatMap(context => context.pages()).entries()) await page.screenshot({ path: join(FAILURES, `${slug(t.name)}--page-${index}.png`) }).catch(() => {});
  for (const context of contexts.splice(0)) await context.close();
  await browser.reset();
  for (const session of await api('/sessions')) if (session.id !== brain.id && !['stopped', 'failed'].includes(session.status)) await api(`/sessions/${session.id}/stop`, {}).catch(() => {});
});
after(async () => { await browser?.close(); await gateway?.stop(); });

/** A signed-in page of its own on `device`. */
async function open(device, path = '/', { signedIn = true } = {}) {
  const context = await browser.browser.newContext({ locale: 'zh-CN', reducedMotion: 'reduce', ...device });
  contexts.push(context);
  if (signedIn) await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  // The fixture endpoints have no catalog to ask.
  await page.route(/\/api\/endpoint-profiles\/[^/]+\/(models|ticket-options)/, route => route.fulfill({ json: { models: [] } }));
  await page.goto(gateway.base + path);
  return page;
}
const chat = (provider = 'claude_code') => createSession(api, workspace.id, { provider, title: `${provider} e2e`, interaction_mode: 'structured' });
const brainPane = { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', get metadata() { return { brain_session_id: brain.id }; } };
const gitPane = () => ({ type: 'pane', id: 'git', kind: 'git_diff', title: 'Changes', metadata: { workspace_id: workspace.id } });
const editorPane = () => ({ type: 'pane', id: 'file', kind: 'editor', title: 'README.md', metadata: { workspace_id: workspace.id, path: 'README.md' } });
async function prefix(page, key) {
  await page.keyboard.press('Control+b');
  await page.locator('.prefix-hint').waitFor();
  await page.keyboard.press(key);
}

const slug = text => text.replace(/[^\p{L}\p{N}]+/gu, '-').replace(/^-|-$/g, '').slice(0, 70);
/**
 * Checks the fields on show, that there are at least `atLeast`, and reports the
 * wrong ones together. A part of the app known to have none says why in `none`:
 * once it has one, that has to go, so an empty page never passes unnoticed.
 */
async function check(page, what, { atLeast = 1, none, ...options } = {}) {
  const { width, height } = page.viewportSize();
  const shot = (SHOTS || FAILURES) && (async ({ name, theme, state, rect, wrong }) => {
    const x = Math.max(0, rect.left - 28), y = Math.max(0, rect.top - 28);
    const clip = { x, y, width: Math.min(width, rect.right + 28) - x, height: Math.min(height, rect.bottom + 28) - y };
    if (clip.width <= 0 || clip.height <= 0) return;
    for (const dir of [SHOTS, wrong && FAILURES]) if (dir) await page.screenshot({ path: join(dir, `${slug(what)}--${slug(name)}-${width}-${theme}-${state}.png`), clip });
  });
  const { wrong, checked } = await checkFields(page, { ...options, shot });
  if (process.env.TENDLY_E2E_FIELDS) console.log(`${what} (${width}) ${checked.length}: ${checked.join(' · ')}`);
  assert.deepEqual(wrong, [], `${what} at ${width}px`);
  if (none) assert.deepEqual(checked, [], `${what} has fields now; it was left out because ${none}`);
  else assert.ok(checked.length >= atLeast, `${what}: ${checked.length} fields on show, expected ${atLeast}: ${checked.join(', ')}`);
}
const box = locator => locator.evaluate(element => { const { left, right, top, bottom, width, height } = element.getBoundingClientRect(); return { left, right, top, bottom, width, height }; });
function flush(a, b, what) {
  assert.ok(Math.abs(a.left - b.left) <= 1 && Math.abs(a.right - b.right) <= 1, `${what}: ${a.left}–${a.right} against ${b.left}–${b.right}`);
}
/** The composer's own controls keep to one margin, and its text to one left edge. */
async function composerAligned(pane) {
  const [outer, attach, send] = [await box(pane.locator('.chat-composer')), await box(pane.locator('.chat-attach')), await box(pane.locator('.chat-send').last())];
  assert.ok(Math.abs(attach.left - outer.left - (outer.right - send.right)) <= 1, `attach ${attach.left - outer.left}px from the left, send ${outer.right - send.right}px from the right`);
}

/** Sends from the only conversation on show; a phone has no pane around it. */
async function say(page, text) {
  await page.locator('.chat-composer textarea').fill(text);
  await page.locator('.chat-send').last().click();
}

for (const [device, options] of [['desktop', DESKTOP], ['phone', PHONE]]) {
  const phone = device === 'phone';

  test(`${device}: a conversation's composer, empty and with a file`, async () => {
    const session = await chat();
    await setLayout(api, paneFor('chat', session));
    const page = await open(options);
    const pane = page.locator('.chat-pane');
    await say(page, 'hello');
    await pane.locator('article.chat-message.assistant').first().waitFor();
    // The page focuses its composer by itself; held back here, so the check is
    // the first to, and sees it before.
    await page.addInitScript(() => {
      const { focus } = HTMLElement.prototype;
      HTMLElement.prototype.focus = function (...options) { if (window.fieldFocus) focus.apply(this, options); };
    });
    await page.reload();
    await pane.locator('article.chat-message.assistant').first().waitFor();
    await check(page, 'conversation', { within: '.chat-composer' });
    await composerAligned(pane);
    // The messages above it keep to its edges.
    const message = await box(pane.locator('article.chat-message.assistant').first()), composer = await box(pane.locator('.chat-composer'));
    if (!phone) flush(message, composer, 'the messages and the composer');
    const [chooser] = await Promise.all([page.waitForEvent('filechooser'), pane.locator('button.chat-attach').click()]);
    await chooser.setFiles([{ name: 'notes.txt', mimeType: 'text/plain', buffer: Buffer.from('hello') }]);
    await pane.locator('.chat-attachments li').waitFor();
    await check(page, 'conversation with a file', { within: '.chat-composer' });
  });

  test(`${device}: the fields in the composer's menus`, async () => {
    const session = await chat();
    await setLayout(api, paneFor('chat', session));
    const page = await open(options);
    await say(page, 'hello');
    const pane = page.locator('.chat-pane');
    await pane.locator('article.chat-message.assistant').first().waitFor();
    for (const chip of phone ? ['model'] : ['model', 'branch']) {
      await pane.locator(`.chat-${chip} > summary`).first().click();
      await page.locator('.chip-menu[open] .chip-menu-panel').waitFor();
      await check(page, `${chip} menu`, { within: '.chip-menu-panel' });
      await page.keyboard.press('Escape');
    }
  });

  test(`${device}: a question's own answer`, async () => {
    const session = await chat();
    await setLayout(api, paneFor('chat', session));
    const page = await open(options);
    await say(page, 'ask');
    await page.locator('.chat-approval-dock .chat-question').nth(1).waitFor();
    await check(page, 'question', { within: '.chat-approval-dock', atLeast: 2 });
    // Once typed in, it is also the chosen answer: marked and tinted, with the border left for the focus.
    const others = page.locator('.chat-answer-other input');
    for (let index = 0; index < 2; index++) await others.nth(index).fill('review');
    assert.equal(await page.locator('.chat-answer-other.selected').count(), 2);
    await check(page, 'question answered', { within: '.chat-approval-dock', atLeast: 2 });
  });

  test(`${device}: a super agent's composer, empty and joined to the ticket sheet`, async () => {
    await setLayout(api, brainPane);
    const page = await open(options);
    const pane = page.locator('.orch-chat');
    await pane.locator('.chat-reference-editor .cm-content').waitFor();
    await page.waitForTimeout(1500); // its chips come in one by one
    await check(page, 'super agent', { within: '.chat-composer' });
    await composerAligned(pane);
    if (phone) {
      const wrap = pane.locator('.chat-composer-wrap.has-dock');
      flush(await box(wrap), await box(wrap.locator('.chat-composer')), 'the ticket sheet and the composer');
      flush(await box(wrap.locator('.orch-sheet-handle')), await box(wrap.locator('.chat-composer')), 'the sheet handle and the composer');
    }
  });

  test(`${device}: search and commands`, async () => {
    await chat();
    const page = await open(options, '/sessions');
    await page.locator('.sessions-search').waitFor();
    await page.keyboard.press('ControlOrMeta+k');
    await page.locator('.palette').waitFor();
    await check(page, 'palette', { within: '.palette' });
  });

  if (phone) test('phone: the sidebar drawer', async () => {
    await setLayout(api, paneFor('chat', await chat()));
    const page = await open(options);
    await page.locator('.mobile-menu').click();
    await page.locator('.workspace-group-search input').waitFor();
    await check(page, 'sidebar', { within: '.workspace-sidebar' });
  });

  const SECTIONS = {
    preferences: { atLeast: 20 },
    agents: { none: 'its settings are buttons' },
    endpoints: { atLeast: 20 },
    accounts: { none: 'the form for a new account opens on its own, below' },
    usage: { atLeast: 3 },
    system: { none: 'it only shows readings' },
    remote: { none: 'its one control is a switch' },
    machines: { atLeast: 2 },
    updates: { none: 'its one control is a switch' },
  };
  for (const [section, fields] of Object.entries(SECTIONS)) {
    test(`${device}: settings, ${section}`, async () => {
      const page = await open(options, `/settings/${section}`);
      await page.locator('.settings-nav').waitFor();
      await page.waitForTimeout(600);
      if (section === 'endpoints') await page.locator('.profiles-list > .secondary-button, .profiles-list .secondary-button').first().click();
      await page.evaluate(() => { for (const fold of document.querySelectorAll('.page-shell details')) fold.open = true; });
      await page.waitForTimeout(200);
      await check(page, `settings ${section}`, { within: '.page-shell', ...fields });
    });
  }

  test(`${device}: pairing with another machine, once the invite is split in two`, async () => {
    const page = await open(options, '/settings/machines');
    const link = page.locator('.pair-link');
    await link.locator('.pair-address input').fill('http://192.0.2.1:9999/#tendly-pair=0123456789AB');
    await link.locator('.pair-code input').waitFor();
    await check(page, 'pairing', { within: '.pair-link', atLeast: 2 });
  });

  test(`${device}: all sessions`, async () => {
    await chat();
    const page = await open(options, '/sessions');
    await page.locator('.sessions-search').waitFor();
    await check(page, 'sessions', { within: '.page-shell', atLeast: 5 });
    // With something in it, the search has a button of its own beside the field.
    await page.locator('.sessions-search input').fill('a');
    await page.locator('.sessions-search button').waitFor();
    await check(page, 'sessions, searched', { within: '.sessions-search' });
  });

  test(`${device}: Git changes, history and worktrees`, async () => {
    await setLayout(api, gitPane());
    const page = await open(options);
    const pane = page.locator('.git-pane');
    await pane.locator('.commit-form textarea').waitFor();
    await check(page, 'git changes', { within: '.git-pane' });
    for (const [name, what] of [[/历史/, 'git history'], [/工作树/, 'git worktrees']]) {
      await pane.getByRole('tab', { name }).click();
      await page.waitForTimeout(500);
      await check(page, what, { within: '.git-pane' });
    }
  });

  test(`${device}: a file`, async () => {
    await setLayout(api, editorPane());
    const page = await open(options);
    // A phone opens Markdown rendered.
    if (phone) await page.getByRole('button', { name: '编辑', exact: true }).click();
    await page.locator('.code-surface > textarea.code-editor').waitFor();
    await page.waitForTimeout(400);
    await check(page, 'file', { within: '.dock-pane', none: 'the file itself is one of EXCEPTIONS' });
  });

  test(`${device}: signing in`, async () => {
    const page = await open(options, '/', { signedIn: false });
    await page.getByRole('dialog', { name: '连接 Tendly' }).waitFor();
    await check(page, 'sign in');
  });
}

for (const [device, options] of [['desktop', DESKTOP], ['phone', PHONE]]) test(`${device}: buttons still show a whole ring for the keyboard`, async () => {
  const session = await chat();
  await setLayout(api, paneFor('chat', session));
  const page = await open(options);
  await say(page, 'hello');
  await page.locator('article.chat-message.assistant').first().waitFor();
  await page.waitForTimeout(800);
  const { wrong, checked } = await checkRings(page, '.chat-composer', { reach: ['.chat-composer textarea', ...(device === 'desktop' ? ['.workspace-group-search input'] : [])] });
  assert.deepEqual(wrong, []);
  assert.ok(checked >= 4, `${checked} buttons in the composer`);
  await page.goto(gateway.base + '/sessions');
  await page.locator('.sessions-search').waitFor();
  const sessions = await checkRings(page, '.sessions-page', { reach: ['.sessions-search input'] });
  assert.deepEqual(sessions.wrong, []);
  assert.ok(sessions.checked >= 1, `${sessions.checked} buttons on the sessions page`);
});

test('desktop: a super agent beside two other panes, and the messages it is given', async () => {
  const [one, two] = [await chat(), await chat('codex')];
  for (const { id } of [one, two]) await api(`/sessions/${id}/start`, {}); // or the first focus does
  await setLayout(api, row(brainPane, paneFor('one', one), paneFor('two', two)));
  const page = await open(DESKTOP);
  await page.locator('.orch-chat .cm-content').waitFor();
  await check(page, 'three narrow panes', { within: '.chat-composer', atLeast: 3 });
  const wrap = page.locator('.chat-composer-wrap.has-dock');
  flush(await box(wrap.locator('.orch-sheet-handle')), await box(wrap.locator('.chat-composer')), 'the sheet handle and the composer');
});

test('desktop: the sidebar, the file panel and search in a conversation', async () => {
  const session = await chat();
  await setLayout(api, paneFor('chat', session));
  const page = await open(DESKTOP);
  await sendMessage(page, 'chat', 'hello');
  await page.locator('article.chat-message.assistant').first().waitFor();
  await page.keyboard.press('ControlOrMeta+f');
  await page.locator('.chat-search').waitFor();
  await check(page, 'canvas', { atLeast: 5 });
  const line = page.locator(`.workspace-groups [data-sidebar-session-id="${session.id}"]`);
  await line.locator('.workspace-session').focus();
  await page.keyboard.press('F2');
  await line.locator('.sidebar-session-rename input').waitFor();
  await check(page, 'rename in the sidebar', { within: '.sidebar-session-rename' });
});

test('desktop: naming a file in the file panel', async () => {
  await setLayout(api, editorPane());
  const page = await open(DESKTOP);
  const explorer = page.locator('.explorer-panel');
  const readme = explorer.locator('.tree-row', { hasText: 'README.md' });
  await readme.waitFor();
  await explorer.getByRole('button', { name: '新建文件', exact: true }).click();
  await explorer.locator('.tree-compose input').waitFor();
  await check(page, 'new file', { within: '.tree-compose' });
  await page.keyboard.press('Escape');
  await readme.focus();
  await page.keyboard.press('F2');
  await explorer.locator('.tree-rename input').waitFor();
  await check(page, 'rename a file', { within: '.tree-rename' });
});

test('desktop: search in a terminal', async () => {
  const session = await createSession(api, workspace.id, { provider: 'terminal', title: 'shell' });
  await api(`/sessions/${session.id}/start`, {});
  await setLayout(api, paneFor('shell', session));
  const page = await open(DESKTOP);
  await page.locator('[data-pane-id="shell"] .terminal-host').click();
  // Off a Mac, Ctrl+F is the shell's.
  await page.keyboard.press(process.platform === 'darwin' ? 'Meta+f' : 'Control+Shift+f');
  await page.locator('.terminal-search').waitFor();
  await check(page, 'terminal search', { within: '.terminal-search' });
});

test('desktop: branch menu', async () => {
  await setLayout(api, gitPane());
  const page = await open(DESKTOP);
  await page.locator('footer.statusbar .ws-branch').click();
  const panel = page.locator('.ws-branch-panel');
  await panel.getByText('新分支…').click();
  await panel.locator('.ws-create input').waitFor();
  await check(page, 'branch menu', { within: '.ws-branch-panel', atLeast: 2 });
});

/** One of the workspace's own menu items in the sidebar. */
async function workspaceMenu(page, item) {
  await page.locator('section.workspace-group .workspace-group-title').first().hover();
  await page.locator('section.workspace-group .workspace-more-button').first().click();
  await page.locator('.context-menu button', { hasText: item }).click();
}
const DIALOGS = {
  'a new session': async page => { await page.locator('.new-session-more > summary').click(); await page.locator('.new-session-menu button', { hasText: '自定义新建会话' }).click(); },
  'adding a workspace': async page => { await page.locator('.workspace-group-label button[aria-label="添加工作区"]').click(); await page.locator('.advanced-directory summary').click(); },
  'renaming a session': async page => { await page.locator('[data-pane-id="chat"]').click({ position: { x: 300, y: 200 } }); await page.keyboard.press('F2'); },
  'the memory': page => workspaceMenu(page, '记忆'),
};
const DIALOG_FIELDS = { 'adding a workspace': 4, 'the memory': 2 };
for (const [name, show] of Object.entries(DIALOGS)) test(`desktop: the dialog for ${name}`, async () => {
  await setLayout(api, paneFor('chat', await chat()));
  const page = await open(DESKTOP);
  await page.locator('.chat-composer').waitFor();
  await show(page);
  const dialog = page.getByRole('dialog').last();
  await dialog.waitFor();
  await check(page, name, { atLeast: DIALOG_FIELDS[name] });
  if (name === 'a new session') {
    // In a worktree of its own it asks for a branch as well.
    await dialog.locator('.session-place label').nth(1).click();
    await check(page, `${name} in a worktree`, { atLeast: 3 });
    await dialog.locator('.session-place-setup button').click();
    await page.locator('.setup-field').first().waitFor();
    await check(page, 'preparing a worktree', { atLeast: 2 });
  }
});

test('desktop: a new super agent, before there is one', async () => {
  await setLayout(api, { type: 'pane', id: 'setup', kind: 'orchestrator', title: 'Super agent', metadata: {} });
  const page = await open(DESKTOP);
  await page.locator('.orch-setup input').first().waitFor();
  await check(page, 'new super agent', { within: '.orch-setup' });
});

test('desktop: a new account', async () => {
  const page = await open(DESKTOP, '/settings/accounts');
  await page.getByRole('button', { name: '添加账号' }).first().click();
  await check(page, 'new account', { within: '.accounts-layout, dialog, [role=dialog]', atLeast: 2 });
});

/** Picks an entry of the menu that is open. */
const choose = (page, item) => page.getByRole('menuitem', { name: item }).first().click();
for (const [device, options] of [['desktop', DESKTOP], ['phone', PHONE]]) test(`${device}: the Git dialogs`, async () => {
  await setLayout(api, gitPane());
  const page = await open(options);
  const pane = page.locator('.git-pane'), dialog = page.getByRole('dialog').last();
  await pane.locator('.commit-form textarea').waitFor();
  for (const [item, what, atLeast] of [['远程与标签…', 'remotes', 4], ['储藏所有变更…', 'stash', 1], ['将分支合并到当前分支…', 'merge', 1]]) {
    await pane.getByRole('button', { name: '更多 Git 操作' }).click();
    await choose(page, item);
    await dialog.waitFor();
    if (what === 'remotes') await dialog.getByRole('button', { name: '编辑 origin' }).click();
    await check(page, `git ${what}`, { within: '[role=dialog], dialog', atLeast });
    await page.keyboard.press('Escape');
    await dialog.waitFor({ state: 'detached' });
  }
  await pane.getByRole('tab', { name: /历史/ }).click();
  if (device === 'phone') await pane.getByRole('button', { name: 'Initial 的更多操作' }).click();
  else await pane.locator('.git-log-meta').first().click({ button: 'right' });
  await choose(page, '在此创建标签…');
  await dialog.waitFor();
  await check(page, 'git tag', { within: '[role=dialog], dialog', atLeast: 2 });
});

test('desktop: loading existing sessions', async () => {
  const page = await open(DESKTOP);
  await workspaceMenu(page, '载入已有会话');
  const dialog = page.getByRole('dialog').last();
  await dialog.locator('.file-search input').waitFor();
  await dialog.locator('.history-controls select:enabled').waitFor();
  await check(page, 'load history', { atLeast: 2 });
});

test("desktop: an endpoint's balance, and a copy of it", async () => {
  const page = await open(DESKTOP, '/settings/endpoints');
  const menu = async item => { await page.locator('.profiles-list').getByRole('button', { name: 'Brain fixture 的操作' }).click(); await choose(page, item); };
  await menu('复制为新配置');
  await page.getByRole('dialog').waitFor();
  await check(page, 'copying an endpoint', { within: '[role=dialog], dialog', atLeast: 3 });
  await page.getByRole('dialog').getByRole('button', { name: '取消' }).click();
  await page.getByRole('dialog').waitFor({ state: 'detached' });
  await menu('编辑');
  const editor = page.locator('.balance-fields');
  await page.getByRole('radio', { name: '法币余额' }).click();
  await editor.locator('.cm-content').waitFor();
  const auth = editor.locator('select').first();
  for (const [value, atLeast] of [['header', 8], ['query', 7]]) {
    await auth.selectOption(value);
    await check(page, `balance with a ${value}`, { within: '.balance-fields', atLeast });
  }
});

test('phone: pasting into a dark terminal in the light interface', async () => {
  const session = await createSession(api, workspace.id, { provider: 'terminal', title: 'shell' });
  await api(`/sessions/${session.id}/start`, {});
  await setLayout(api, paneFor('shell', session));
  const page = await open(PHONE);
  await page.evaluate(() => { Object.defineProperty(navigator, 'clipboard', { value: undefined }); });
  await page.locator('.native-terminal').waitFor();
  await page.getByRole('button', { name: '更多按键' }).click();
  await page.getByRole('button', { name: '粘贴' }).first().click();
  await page.locator('.terminal-paste textarea').waitFor();
  for (const dark of [false, true]) {
    // As TerminalPane marks it with the terminal's own colours chosen.
    await page.locator('.native-terminal').evaluate((element, on) => element.classList.toggle('dark', on), dark);
    await check(page, dark ? 'paste in a dark terminal' : 'paste in a light terminal', { within: '.terminal-paste' });
  }
});

const tell = (session, content, target = { kind: 'session', id: session }) => api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
/** The super agent's one requirement, planned the first time it is asked for. */
let planned;
const plan = () => planned ??= (async () => {
  await tell(brain.id, call('tendly_ticket', { action: 'plan', title: '修正合计', tickets: [{
    key: 'A', title: '修正合计', task: 'Correct the total', provider: 'claude_code', endpoint_id: brain.endpoint,
    deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'total.txt exists', kind: 'file', path: 'total.txt' }],
  }] }));
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan');
  return requirement.requirement?.id ?? requirement.id;
})();

for (const [device, options] of [['desktop', DESKTOP], ['phone', PHONE]]) test(`${device}: a super agent's composer with a reference in it`, async () => {
  await plan();
  await setLayout(api, brainPane);
  const page = await open(options);
  const pane = page.locator('.orch-chat'), text = pane.locator('.chat-reference-editor .cm-content');
  await text.click();
  await page.keyboard.type('#修正');
  await pane.getByRole('option', { name: /修正合计/ }).first().click();
  await pane.locator('.chat-inline-reference').waitFor();
  await page.keyboard.type(' look at this');
  await page.waitForTimeout(1500); // its chips come in one by one
  await check(page, 'super agent with a reference', { within: '.chat-composer' });
  assert.equal(await pane.locator('.chat-inline-reference').count(), 1);
  await composerAligned(pane);
});

test("desktop: a ticket's properties, and a message to its worker", async () => {
  const id = await plan();
  const ticket = async () => (await api(`/orchestrator/requirements/${id}`)).tickets[0];
  await setLayout(api, brainPane);
  const draft = await open(DESKTOP, `/session/${brain.id}?orchestrator=1&requirement=${id}&ticket=${(await ticket()).id}`);
  await draft.getByRole('button', { name: '修改档位', exact: true }).click();
  await check(draft, 'the risk of a requirement', { atLeast: 2 });
  await draft.keyboard.press('Escape');
  await draft.locator('dialog').getByText('Claude Code · claude-sonnet-5-fixture').click();
  await draft.locator('#td-configuration select').first().waitFor();
  await check(draft, 'a ticket before it starts', { within: '#td-configuration' });
  await api(`/orchestrator/requirements/${id}/approve`, null);
  await until(async () => { const now = await ticket(); return now.session_id && now.activity === 'idle'; }, 30000, 'the worker');
  const { id: ticketId, session_id: worker } = await ticket();
  await tell(worker, call('tendly_report', { state: 'ready', summary: '合计已修正' }), { kind: 'ticket', id: ticketId });
  await until(async () => { const now = await ticket(); return now.stage === 'review' && now.acceptance[0].status === 'failed' && now.activity === 'idle'; }, 20000, 'the failed check');
  const page = await open(DESKTOP, `/session/${brain.id}?orchestrator=1&requirement=${id}&ticket=${ticketId}`);
  await page.locator('dialog').getByRole('button', { name: '看失败', exact: true }).click();
  await page.getByRole('button', { name: '让它修', exact: true }).click();
  await page.locator('form.orch-fix').getByRole('textbox').waitFor();
  await check(page, 'message to a worker', { within: 'form.orch-fix' });
  // The same worker among the ones picked for a message to all.
  const list = await open(DESKTOP);
  await list.locator('.tr-pick').first().check({ force: true });
  await list.locator('.orch-bar input').waitFor();
  await check(list, 'message to the picked workers', { within: '.orch-bar' });
});
