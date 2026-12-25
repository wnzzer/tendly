// Every text field the app shows, focused with the mouse and the keyboard, in
// both themes, on a desktop and a phone: its outermost border changes colour
// all the way round, and nothing else does (docs/ui-design.md, 输入框聚焦).
// The rule itself is in field-focus.mjs. Each test opens a part of the app and
// checks whatever fields are there, so a new one is checked by being shown.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each focused field.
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
const SHOTS = process.env.TENDLY_E2E_SHOTS;

let gateway, browser, api, workspace, brain;
const contexts = [];
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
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
});
afterEach(async () => {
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
/** Checks the fields on show, that there are at least `atLeast`, and reports the wrong ones together. */
async function check(page, what, { atLeast = 1, ...options } = {}) {
  const { width, height } = page.viewportSize();
  const shot = SHOTS && (async ({ name, theme, rect }) => {
    const x = Math.max(0, rect.left - 28), y = Math.max(0, rect.top - 28);
    const clip = { x, y, width: Math.min(width, rect.right + 28) - x, height: Math.min(height, rect.bottom + 28) - y };
    if (clip.width > 0 && clip.height > 0) await page.screenshot({ path: join(SHOTS, `${slug(what)}--${slug(name)}-${width}-${theme}.png`), clip });
  });
  const { wrong, checked } = await checkFields(page, { ...options, shot });
  if (process.env.TENDLY_E2E_FIELDS) console.log(`${what} (${width}): ${checked.join(' · ')}`);
  assert.ok(checked.length >= atLeast, `${what}: ${checked.length} fields on show, expected ${atLeast}: ${checked.join(', ')}`);
  assert.deepEqual(wrong, [], `${what} at ${width}px`);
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
    await check(page, 'question', { within: '.chat-approval-dock', atLeast: 1 });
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

  for (const section of ['preferences', 'agents', 'endpoints', 'accounts', 'usage', 'system', 'remote', 'machines', 'updates']) {
    test(`${device}: settings, ${section}`, async () => {
      const page = await open(options, `/settings/${section}`);
      await page.locator('.settings-nav').waitFor();
      await page.waitForTimeout(600);
      if (section === 'endpoints') await page.locator('.profiles-list > .secondary-button, .profiles-list .secondary-button').first().click();
      await page.evaluate(() => { for (const fold of document.querySelectorAll('.page-shell details')) fold.open = true; });
      await page.waitForTimeout(200);
      await check(page, `settings ${section}`, { within: '.page-shell', atLeast: { preferences: 9, endpoints: 6, machines: 1 }[section] ?? 0 });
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
    await check(page, 'sessions', { within: '.page-shell', atLeast: 3 });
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
      await check(page, what, { within: '.git-pane', atLeast: 0 });
    }
  });

  test(`${device}: a file`, async () => {
    await setLayout(api, editorPane());
    const page = await open(options);
    await page.locator('.file-pane, .code-surface').first().waitFor();
    await page.waitForTimeout(400);
    await check(page, 'file', { within: '.dock-pane', atLeast: 0 });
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
  const { wrong, checked } = await checkRings(page, '.chat-composer');
  assert.ok(checked >= 4, `${checked} buttons in the composer`);
  assert.deepEqual(wrong, []);
  await page.goto(gateway.base + '/sessions');
  await page.locator('.sessions-search').waitFor();
  assert.deepEqual((await checkRings(page, '.sessions-page')).wrong, []);
});

test('desktop: a super agent beside two other panes, and the messages it is given', async () => {
  const [one, two] = [await chat(), await chat('codex')];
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
  await check(page, 'canvas', { atLeast: 4 });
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
  await page.keyboard.press('ControlOrMeta+f');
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
for (const [name, show] of Object.entries(DIALOGS)) test(`desktop: the dialog for ${name}`, async () => {
  await setLayout(api, paneFor('chat', await chat()));
  const page = await open(DESKTOP);
  await page.locator('.chat-composer').waitFor();
  await show(page);
  const dialog = page.getByRole('dialog').last();
  await dialog.waitFor();
  await check(page, name);
  if (name === 'a new session') {
    // In a worktree of its own it asks for a branch as well.
    await dialog.locator('.session-place label').nth(1).click();
    await check(page, `${name} in a worktree`);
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
  await check(page, 'new account', { within: '.accounts-layout, dialog, [role=dialog]' });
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

test("desktop: a ticket's properties, and a message to its worker", async () => {
  const say = (session, content, target = { kind: 'session', id: session }) => api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
  await say(brain.id, call('tendly_ticket', { action: 'plan', title: '修正合计', tickets: [{
    key: 'A', title: '修正合计', task: 'Correct the total', provider: 'claude_code', endpoint_id: brain.endpoint,
    deliverable: 'code', review: false, workspace: 'E2E', acceptance: [{ label: 'total.txt exists', kind: 'file', path: 'total.txt' }],
  }] }));
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan');
  const id = requirement.requirement?.id ?? requirement.id;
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
  await say(worker, call('tendly_report', { state: 'ready', summary: '合计已修正' }), { kind: 'ticket', id: ticketId });
  await until(async () => { const now = await ticket(); return now.stage === 'review' && now.acceptance[0].status === 'failed' && now.activity === 'idle'; }, 20000, 'the failed check');
  const page = await open(DESKTOP, `/session/${brain.id}?orchestrator=1&requirement=${id}&ticket=${ticketId}`);
  await page.locator('dialog').getByRole('button', { name: '看失败', exact: true }).click();
  await page.getByRole('button', { name: '让它修', exact: true }).click();
  await page.locator('form.orch-fix').getByRole('textbox').waitFor();
  await check(page, 'message to a worker', { within: 'form.orch-fix' });
});
