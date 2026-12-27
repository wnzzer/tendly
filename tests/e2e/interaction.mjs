// What using the app has to feel like, measured in the browser. The rules are
// in docs/ui-design.md, 5.0.1 交互规则; those that can be told apart by a machine
// are here:
//
//   missed()    a row that can be clicked is clickable at its left, middle and right
//   follow()    what was clicked keeps its place, and does not go away and come back
//   shifted()   what is on show stays put while slower answers come in
//   focusLost() the keyboard focus is somewhere after every action and every Esc
//   asked()     a question that opens in place is at most 200px high and starts on Cancel
//   feedback()  what was pressed says it is busy, and no other button changes its words
//   restored()  a box or switch whose write failed shows what the server holds, and why, once
//   refused()   what could not be done says so in words, and its control is as the server has it
//   small()     on a phone, what can be pressed takes a finger: 40 by 40, and none lies over another
//   cut()       a menu is within the window whatever its width, and scrolls to its last item
//
// Nothing here compares milliseconds: only what is where, and in which order.
// `PAGES` comes from the router, so a new route is checked by existing; a new
// dialog has to be added to `DIALOGS` (interaction-coverage.test.mjs says so).
import { readFileSync } from 'node:fs';

// ------------------------------------------------------------------ pages

/** What to put for a parameter in a route's path. */
const PARAMS = { section: sections => sections, id: () => ['$session'] };

/** The addresses that show a page: every route but the redirects, and Settings once per section. */
export function pagesOf(source) {
  const sections = [...(source.match(/SETTINGS_SECTIONS\s*=\s*\[([^\]]*)\]/)?.[1] ?? '').matchAll(/["']([^"']+)["']/g)].map(match => match[1]);
  if (!sections.length) throw Error('router.ts: SETTINGS_SECTIONS was not found');
  const routes = source.slice(source.indexOf('routes:')).split(/(?=\bpath:\s*["'`])/).slice(1);
  if (!routes.length) throw Error('router.ts: no routes were found');
  return routes.flatMap(route => {
    const path = route.match(/^path:\s*["'`]([^"'`]*)["'`]/)[1];
    if (/\bredirect\s*:/.test(route)) return [];
    const parameter = path.match(/:(\w+)[^/]*/);
    if (!parameter) return [path];
    const values = PARAMS[parameter[1]];
    if (!values) throw Error(`router.ts: say in PARAMS (tests/e2e/interaction.mjs) what "${parameter[1]}" can be in ${path}`);
    return values(sections).map(value => path.replace(parameter[0], value));
  });
}
export const PAGES = pagesOf(readFileSync(new URL('../../apps/web/src/router.ts', import.meta.url), 'utf8'));

// ---------------------------------------------------------------- dialogs

const sidebarMenu = async (page, row, item) => {
  await row.locator('[data-menu-focus]').first().click({ button: 'right', position: { x: 30, y: 10 } });
  await page.getByRole('menuitem', { name: item }).first().click();
};
const sessionRow = (page, id) => page.locator(`.workspace-groups [data-sidebar-session-id="${id}"]`);
export const workspaceMenu = async (page, item) => {
  await page.locator('section.workspace-group .workspace-group-title').first().hover();
  await page.locator('section.workspace-group .workspace-more-button').first().click();
  await page.locator('.context-menu button', { hasText: item }).click();
};
const newSession = async page => {
  await page.locator('.new-session-more > summary').click();
  await page.locator('.new-session-menu button', { hasText: '自定义新建会话' }).click();
};
const gitMenu = async (page, item) => {
  await page.getByRole('button', { name: '更多 Git 操作' }).click();
  await page.getByRole('menuitem', { name: item }).first().click();
};

/**
 * Every dialog, by the component that shows it, and how a person opens it.
 * `on` is what the canvas shows (see `show` in interaction.e2e.mjs) and `at`
 * the address; `open` ends with the dialog asked for. One that cannot be
 * opened, or not here, has a `why` instead of an `open`.
 */
export const DIALOGS = [
  { component: 'AuthDialog', signedOut: true, stays: 'there is nothing to go back to without signing in', open: async () => {} },
  { component: 'WorkspaceDialog', open: page => page.locator('.workspace-group-label button[aria-label="添加工作区"]').click() },
  { component: 'CreateSessionDialog', open: newSession },
  { component: 'WorktreeSetupDialog', open: async page => {
    await newSession(page);
    const dialog = page.getByRole('dialog').last();
    await dialog.locator('.session-place label').nth(1).click();
    await dialog.locator('.session-place-setup button').click();
    await page.locator('.setup-field').first().waitFor();
  } },
  { component: 'SessionRunInfo', open: (page, { chat }) => sidebarMenu(page, sessionRow(page, chat.id), '运行信息') },
  { component: 'SessionEnvironmentDialog', open: (page, { chat }) => sidebarMenu(page, sessionRow(page, chat.id), '会话环境配置') },
  { component: 'SessionRenameDialog', open: async page => {
    await page.locator('[data-pane-id="chat"]').click({ position: { x: 300, y: 200 } });
    await page.keyboard.press('F2');
  } },
  { component: 'WorkspaceMemoryDialog', open: page => workspaceMenu(page, '记忆') },
  { component: 'LoadHistoryDialog', open: page => workspaceMenu(page, '载入已有会话') },
  { component: 'ShortcutsDialog', open: async page => {
    await page.locator('.chat-composer textarea').click();
    await page.keyboard.press('ControlOrMeta+/');
  } },
  { component: 'HostFilePreview', open: async page => {
    await page.locator('.chat-pane').getByRole('button', { name: /outside\.txt/ }).or(page.locator('.chat-pane a', { hasText: 'outside.txt' })).first().click();
  } },
  { component: 'BrainLifecycleDialog', open: page => sidebarMenu(page, page.locator('nav.sa .sa-row', { has: page.locator('.sa-brain') }).first(), '归档会话') },
  { component: 'TaskReviewDialog', on: 'task', open: async page => {
    await page.locator('.chat-branch > summary').first().click();
    await page.locator('.chat-branch-review').click();
  } },
  { component: 'GitPrompt', on: 'git', open: page => gitMenu(page, '储藏所有变更…') },
  { component: 'GitRepoDialog', on: 'git', open: page => gitMenu(page, '远程与标签…') },
  { component: 'GitWorktrees', on: 'git', open: async page => {
    // Only a ticket that ended leaves a worktree that is safe to remove; here the plain one is said to be.
    await page.route(/\/worktrees\/cleanup/, async route => {
      if (route.request().method() !== 'GET') return route.abort();
      const response = await route.fetch(), found = await response.json();
      await route.fulfill({ response, json: { ...found, worktrees: found.worktrees.map(tree => ({ ...tree, status: 'removable', reasons: [] })) } });
    });
    await page.locator('.git-pane').getByRole('tab', { name: /工作树/ }).click();
    await page.getByRole('button', { name: '清理可回收的…' }).click();
  } },
  { component: 'ProfileCopyDialog', at: '/settings/endpoints', open: async page => {
    await page.locator('.profiles-list').getByRole('button', { name: 'claude_code fixture 的操作' }).click();
    await page.getByRole('menuitem', { name: '复制为新配置' }).click();
  } },
  { component: 'RequirementDetails', on: 'brain', open: page => page.locator('.orch-drawer .gh-info').first().click() },
  { component: 'TicketDetails', on: 'brain', open: page => page.locator('.orch-drawer [data-ticket] .tr').first().click() },
  { component: 'RiskDialog', on: 'brain', open: async page => {
    await sidebarMenu(page, page.locator('.orch-drawer .gh-row', { has: page.locator('.gh-approve') }).first(), '打开需求');
    await page.locator('.requirement-details').getByRole('button', { name: '修改档位', exact: true }).click();
  } },
  { component: 'OrchestratorPane', on: 'brain', open: page => sidebarMenu(page, page.locator('.orch-drawer [data-ticket]').first(), '取消工单') },
  { component: 'AccountsDialog', why: 'only ever embedded in Settings, which /settings/accounts checks' },
  { component: 'ProfilesDialog', why: 'only ever embedded in Settings, which /settings/endpoints checks' },
];

// ----------------------------------------------------------------- phones

/** A phone, as Playwright is told of it. The narrow one is the smallest still in use. */
export const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };
export const NARROW = { ...PHONE, viewport: { width: 320, height: 640 } };
/** What may be smaller than 40 by 40 on a phone, and why. */
export const SMALL = [
  { selector: '.xterm-helper-textarea, .terminal-host textarea', why: 'it takes the keys for the terminal, which is pressed as a whole' },
  { selector: 'p a, li a, .chat-markdown a, .chat-markdown button.chat-file-ref', why: 'a link within a sentence is as high as its line; more would lie over the lines around it' },
];

const drawer = page => page.locator('.mobile-menu').first().click();
const gitTab = name => page => page.locator('.git-pane').getByRole('tab', { name }).click();
/**
 * What a phone shows besides the pages and the dialogs: `on` as in DIALOGS,
 * `open` how it is come to. `within` keeps the check to what was opened, where
 * the rest is still behind it.
 */
export const PHONE_VIEWS = [
  { name: 'a conversation' },
  { name: "the conversation's menu", open: page => page.locator('summary[aria-label="会话操作"]:visible').click(), within: '.chat-tab-menu nav' },
  { name: 'the models', open: page => page.locator('.chat-model > summary').first().click(), within: '.chip-menu-panel' },
  { name: 'the views that are open', open: page => page.locator('.mobile-title').click() },
  { name: 'the drawer', open: drawer, within: '.sidebar' },
  { name: "a session's menu", open: async (page, { chat }) => { await drawer(page); await sessionRow(page, chat.id).locator('.row-more').click(); } },
  { name: "a workspace's menu", open: async page => { await drawer(page); await page.locator('section.workspace-group .workspace-more-button').first().click(); } },
  { name: 'the files', open: async page => { await drawer(page); await workspaceMenu(page, '文件'); }, within: '.explorer-panel' },
  { name: 'an isolated task', on: 'task' },
  { name: 'a file', on: 'tabs' },
  { name: 'a terminal', on: 'terminal' },
  { name: 'Git', on: 'git' },
  { name: 'search and commands', on: 'git', open: page => page.locator('.topbar-search').click(), within: '.palette' },
  { name: "a changed file's menu", on: 'git', open: page => page.locator('.git-file .git-row-quick button:visible').last().click() },
  { name: 'the history', on: 'git', open: gitTab(/历史/) },
  { name: 'the stashes', on: 'git', open: gitTab(/储藏/) },
  { name: 'the worktrees', on: 'git', open: gitTab(/工作树/) },
  { name: 'a super agent', on: 'brain' },
  { name: 'its tickets', on: 'brain', open: page => page.locator('.orch-sheet-handle').click(), within: '.orch-drawer' },
  { name: 'what waits for the person', on: 'brain', open: page => page.locator('.att-toggle').click() },
  // Last: the question stays on for what comes after it.
  { name: 'the quick replies to a question', on: 'brain', open: async (page, { ask }) => { await ask(); await page.locator('.att-toggle').click(); await page.locator('.orch-att .ask-option').nth(3).waitFor(); }, within: '.orch-att' },
  { name: 'the quick replies among its tickets', on: 'brain', open: async (page, { ask }) => { await ask(); await page.locator('.orch-sheet-handle').click(); await page.locator('.orch-drawer .ask-option').nth(3).waitFor(); }, within: '.orch-drawer' },
];

// ------------------------------------------------------------- in the page

/** Runs in the page: puts `interaction` on the window. Every rule reads through it. */
function install() {
  if (window.interaction) return;
  const CLICKABLE = 'button, a[href], summary, label:has(input), [role=button], [role=option], [role=menuitem], [role=menuitemradio], [role=menuitemcheckbox], [role=tab], [role=treeitem], [role=switch]';
  const LANDMARKS = `${CLICKABLE}, h1, h2, h3, h4, input, textarea, select, li, [data-menu-row], [role=row], [role=dialog]`;
  const shown = element => element.isConnected && element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: true }) && element.getClientRects().length > 0;
  const words = element => (element.getAttribute('aria-label') || element.innerText || element.getAttribute('placeholder') || '').trim().replace(/\s+/g, ' ');
  const kind = element => element.tagName.toLowerCase() + [...element.classList].slice(0, 2).map(part => '.' + part).join('');
  const name = element => `${kind(element)}${words(element) ? ` "${words(element).slice(0, 24)}"` : ''}`;
  const front = () => [...document.querySelectorAll(':modal, [aria-modal=true]')].filter(shown).at(-1);
  /** Settings and the sessions page lie over the canvas, which stays mounted: what is under them is not on show. */
  const under = () => {
    const sheet = [...document.querySelectorAll('.page-shell')].filter(shown).at(-1), area = sheet?.closest('main');
    return element => !!area && area.contains(element) && !sheet.contains(element);
  };
  /** The row an element belongs to: the furthest box around it that is still about one line high, or says it is a row. */
  const rowOf = element => {
    const height = element.getBoundingClientRect().height;
    let row = element;
    for (let node = element.parentElement; node && node !== document.body; node = node.parentElement) {
      if (node.getBoundingClientRect().height > Math.max(height * 1.6, 56)) break;
      row = node;
    }
    return element.closest('li, [role=row], [data-menu-row]') ?? row;
  };
  /** Whether a point of `element` is on show: inside the window and every box that cuts it off. */
  const onShow = (element, x, y) => {
    if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return false;
    for (let node = element; node && node !== document.documentElement; node = node.parentElement) {
      const { overflowX, overflowY, position } = getComputedStyle(node), box = node.getBoundingClientRect();
      // Nothing around what is fixed to the window cuts it off.
      if (node !== element && overflowX !== 'visible' && (x < box.left || x > box.right)) return false;
      if (node !== element && overflowY !== 'visible' && (y < box.top || y > box.bottom)) return false;
      if (position === 'fixed') return true;
    }
    return true;
  };
  /** A list's own sticky heading, over what is scrolled under it. */
  const sticky = (hit, element) => {
    for (let node = hit; node && !node.contains(element); node = node.parentElement) if (getComputedStyle(node).position === 'sticky') return true;
    return false;
  };
  let marks = 0;
  const mark = element => (element.dataset.interaction ??= String(++marks));
  const find = id => document.querySelector(`[data-interaction="${id}"]`);
  let following;
  const first = new Map();

  window.interaction = {
    /** The wide things on show that can be clicked: a row in a list, a menu item, a long button. */
    rows(within) {
      const root = front() ?? document, hidden = under();
      return [...root.querySelectorAll(CLICKABLE)]
        .filter(element => (!within || element.closest(within)) && shown(element) && !hidden(element) && !element.disabled && !element.closest('[inert], [aria-hidden=true], [aria-disabled=true]'))
        .filter(element => { const { width, height } = element.getBoundingClientRect(); return width >= 100 && height >= 16 && height <= 96; })
        .map(element => {
          const { left, top, width, height } = element.getBoundingClientRect(), y = top + height / 2;
          const points = [['left', 0.1], ['middle', 0.5], ['right', 0.9]].map(([side, at]) => ({ side, x: left + width * at, y })).filter(({ x }) => onShow(element, x, y));
          return { id: mark(element), points };
        })
        .filter(({ points }) => points.length);
    },
    /** Waits for the pointer moved to (x, y) to be felt there, and for what it brings up to be drawn. */
    async pointed(x, y) {
      const frame = () => new Promise(requestAnimationFrame);
      for (let turn = 0; !document.elementFromPoint(x, y)?.matches(':hover'); turn++) {
        if (turn > 600) throw Error(`the pointer never came to ${x}, ${y}`);
        await frame();
      }
      await frame();
      await frame();
    },
    /** What a click at (x, y) meets, if that is neither the row nor a button of its own. */
    hit(id, x, y) {
      const element = find(id);
      if (!element || !shown(element) || !onShow(element, x, y)) return null;
      const hit = document.elementFromPoint(x, y);
      if (!hit || element.contains(hit) || sticky(hit, element)) return null;
      const button = hit.closest(CLICKABLE + ', input, select');
      if (button && (button.contains(element) || rowOf(element).contains(button))) return null;
      return { row: name(element), kind: kind(element), by: kind(hit) };
    },
    /** Follows whatever matches `selector`, frame by frame: Vue may put another element in its place. */
    follow(selector) {
      const seen = [];
      following = { selector, seen, on: true };
      const mine = following;
      const look = () => {
        if (!mine.on) return;
        const element = document.querySelector(selector);
        if (element && shown(element)) {
          const { left, top } = element.getBoundingClientRect(), last = seen.at(-1);
          if (!last || last[0] !== left || last[1] !== top) seen.push([left, top]);
        }
        requestAnimationFrame(look);
      };
      look();
    },
    followed() { following.on = false; return following.seen; },
    /** Notes what is on show at rest, and how far each thing is from where it was at rest first. */
    look() {
      const hidden = under();
      for (const element of document.querySelectorAll(LANDMARKS)) {
        if (!shown(element) || hidden(element)) continue;
        const { left, top } = element.getBoundingClientRect(), was = first.get(element);
        if (!was) { first.set(element, { left, top, x: 0, y: 0 }); continue; }
        if (Math.abs(left - was.left) > Math.abs(was.x)) was.x = left - was.left;
        if (Math.abs(top - was.top) > Math.abs(was.y)) was.y = top - was.top;
      }
    },
    looked(limit) {
      const groups = new Map();
      for (const [element, { x, y }] of first) {
        if (Math.abs(x) <= limit && Math.abs(y) <= limit) continue;
        const key = `${Math.round(x)},${Math.round(y)}`;
        if (!groups.has(key)) groups.set(key, { x: Math.round(x), y: Math.round(y), count: 0, name: name(element) });
        groups.get(key).count++;
      }
      return [...groups.values()];
    },
    /** Where everything is, to tell when nothing moves any more. */
    places() {
      return [...document.querySelectorAll(LANDMARKS)].map(element => { const { x, y, width, height } = element.getBoundingClientRect(); return `${x | 0},${y | 0},${width | 0},${height | 0}`; }).join(' ');
    },
    /** Marks what is pressed and keeps the words of every other button. */
    before(element) {
      const row = rowOf(element), said = new Map();
      for (const button of document.querySelectorAll('button, [role=button], summary')) if (shown(button)) said.set(button, button.innerText);
      window.interaction.pressed = { element, row, said };
    },
    /** Whether what was pressed, or its row, says it is at work; and which other buttons changed. */
    after() {
      const { element, row, said } = window.interaction.pressed;
      const BUSY = '[aria-busy=true], .spinner, .is-busy, progress, [role=progressbar]';
      const busy = [element, row].some(node => node.isConnected && (node.matches(BUSY) || !!node.querySelector(BUSY))) || (element.isConnected && said.has(element) && element.innerText !== said.get(element));
      // A count of minutes may tick over meanwhile: digits do not count as words.
      const plain = text => text.replace(/\d+/g, '#').replace(/\s+/g, ' ').trim();
      const others = [...said].filter(([button, text]) => button.isConnected && shown(button) && !row.contains(button) && !button.contains(element) && plain(button.innerText) !== plain(text)).map(([button, text]) => `${kind(button)} "${text.trim()}" → "${button.innerText.trim()}"`);
      return { name: name(element), busy, others };
    },
    /** The texts on the page that hold `words`, one for each place, behind a dialog too. */
    said(words) {
      return [...document.querySelectorAll('body *')].filter(element => shown(element) && [...element.childNodes].some(node => node.nodeType === Node.TEXT_NODE && node.data.includes(words))).map(element => element.textContent.trim().replace(/\s+/g, ' '));
    },
    /** The questions on show in the page itself, not in a dialog of their own; `fresh` leaves out those already noted. */
    questions(fresh) {
      const all = [...document.querySelectorAll('[role=alertdialog]:not([aria-modal=true])')].filter(shown);
      const known = window.interaction.known ?? [];
      if (!fresh) window.interaction.known = all;
      return all.filter(element => !fresh || !known.includes(element)).map(element => ({
        name: name(element), height: Math.round(element.getBoundingClientRect().height),
        cancel: !!document.activeElement?.closest('[data-cancel]') && element.contains(document.activeElement),
      }));
    },
    /** What a finger can press that is smaller than `least` each way, or that lies over something else. `apart` are left out. */
    targets({ least, within, apart }) {
      const PRESSED = `${CLICKABLE}, select, textarea, input:not([type=hidden], .sr-only), [role=checkbox], [role=radio], [role=slider]`;
      const menu = [...document.querySelectorAll('.context-menu')].filter(shown).at(-1), root = menu ?? front() ?? document, hidden = under(), wrong = [];
      const DELETES = /删除|移除|丢弃|清除|清空|停止/, deletes = element => element.matches('[class*=danger]') || DELETES.test(words(element));
      /** What a press on `node` works: the label, for a box in one. */
      const works = node => { const found = node?.closest?.(PRESSED); return found?.closest('label:has(input)') ?? found; };
      const at = (x, y) => works(document.elementFromPoint(x, y));
      const all = new Set([...root.querySelectorAll(PRESSED)].filter(element => (!within || element.closest(within)) && shown(element) && !hidden(element) && !element.closest('[inert], [aria-hidden=true]')).map(works));
      let checked = 0;
      for (const element of all) {
        if (apart.some(selector => element.matches(selector))) continue;
        // Measured in the middle of the window, then all is put back: nothing is drawn in between.
        const scrolled = [];
        for (let node = element.parentElement; node; node = node.parentElement) scrolled.push([node, node.scrollLeft, node.scrollTop]);
        element.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
        const box = [...element.getClientRects()].sort((a, b) => b.width * b.height - a.width * a.height)[0];
        const inside = (rect, x, y) => x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
        const starts = [0.5, 0.25, 0.75, 0.1, 0.9].map(part => [box.left + box.width * part, box.top + box.height / 2]).filter(([x, y]) => onShow(element, x, y));
        if (starts.length && box.width && box.height) {
          checked++;
          const reach = (x, y, dx, dy) => { let far = 0; while (far < least && at(x + dx * (far + 0.5), y + dy * (far + 0.5)) === element) far += 0.5; return far; };
          let best = [0, 0];
          for (const [x, y] of starts) {
            if (at(x, y) !== element) continue;
            const size = [reach(x, y, -1, 0) + reach(x, y, 1, 0), reach(x, y, 0, -1) + reach(x, y, 0, 1)];
            if (Math.min(...size) > Math.min(...best)) best = size;
            if (Math.min(...best) >= least - 1) break;
          }
          if (!best[0]) wrong.push({ kind: kind(element), says: `${name(element)} is under ${(hit => hit ? name(hit) : 'nothing')(document.elementFromPoint(...starts[0]))}` });
          else if (Math.min(...best) < least - 1) wrong.push({ kind: kind(element), says: `${name(element)} takes a finger on ${best.map(side => side >= least ? `${least}+` : Math.round(side)).join('×')}, drawn ${Math.round(box.width)}×${Math.round(box.height)}` });
          for (const [x, y] of [[box.left + 3, box.top + box.height / 2], [box.right - 3, box.top + box.height / 2], [box.left + box.width / 2, box.top + 3], [box.left + box.width / 2, box.bottom - 3]]) {
            const over = onShow(element, x, y) && at(x, y);
            if (!over || over === element || over.contains(element) || element.contains(over) || [...over.getClientRects()].some(rect => inside(rect, x, y))) continue;
            wrong.push({ kind: `${kind(over)} ${kind(element)}`, says: `a press on ${name(element)} works ${name(over)}, which only reaches there unseen` });
            break;
          }
          // A finger that just misses this must not delete something else.
          for (const [x, y] of [[box.left - 3, box.top + box.height / 2], [box.right + 3, box.top + box.height / 2], [box.left + box.width / 2, box.top - 3], [box.left + box.width / 2, box.bottom + 3]]) {
            const beside = at(x, y);
            if (!beside || beside === element || beside.contains(element) || !deletes(beside) || [...beside.getClientRects()].some(rect => inside(rect, x, y))) continue;
            wrong.push({ kind: `${kind(beside)} beside ${kind(element)}`, says: `a press just beside ${name(element)} works ${name(beside)}` });
            break;
          }
        }
        for (const [node, left, top] of scrolled) { if (node.scrollLeft !== left) node.scrollLeft = left; if (node.scrollTop !== top) node.scrollTop = top; }
      }
      return { checked, wrong };
    },
    /** Of the menus that are open, what the window or the menu itself cuts off. */
    menus() {
      const wrong = [], menus = [...document.querySelectorAll('.context-menu, .menu-flyout')].filter(shown);
      for (const menu of menus) {
        const box = menu.getBoundingClientRect(), says = text => wrong.push(`${name(menu).slice(0, 40)} ${text}`);
        const spill = { left: -box.left, top: -box.top, right: box.right - innerWidth, bottom: box.bottom - innerHeight };
        // On a phone a flyout is part of the sheet it opened in, and scrolls with it.
        if (getComputedStyle(menu).position === 'fixed') for (const [side, by] of Object.entries(spill)) if (by > 0.5) says(`is ${Math.round(by)}px outside the window at the ${side}`);
        if (menu.scrollWidth > menu.clientWidth + 1) says(`is ${menu.scrollWidth - menu.clientWidth}px wider than it shows`);
        for (const item of menu.querySelectorAll(':scope > button')) {
          item.scrollIntoView({ block: 'nearest', behavior: 'instant' });
          const { left, top, width, height } = item.getBoundingClientRect(), hit = document.elementFromPoint(left + width / 2, top + height / 2);
          // The flyout of an item may lie over the ones below it.
          if (!item.contains(hit) && !hit?.closest('.menu-flyout')) says(`does not come to show ${name(item)}`);
        }
        menu.scrollTop = 0;
      }
      return { open: menus.length, wrong };
    },
    /** The row the focus is in, by what it says first; the name of what has it, where that is in none. */
    focusRow() {
      const element = document.activeElement, row = element?.closest('[data-menu-row], .git-row');
      return row ? words(row.querySelector('[data-menu-focus]') ?? row).split(' · ')[0] : this.focus();
    },
    focus() {
      const element = document.activeElement;
      return !element || element === document.body || element === document.documentElement ? null : name(element);
    },
  };
}

/** Puts the measuring on every document `page` shows from now on, and counts its requests. */
export async function instrument(page) {
  const open = new Set();
  page.on('request', request => { if (/\/api\//.test(request.url()) && !['eventsource', 'websocket'].includes(request.resourceType()) && !page.polled?.has(request.url())) open.add(request); });
  for (const event of ['requestfinished', 'requestfailed']) page.on(event, request => open.delete(request));
  page.requestsOpen = open;
  // What a document still had out when another took its place is never said to have ended. Chrome says
  // this once the new one is there and before it asks for anything, and not for a mere change of address.
  const session = await page.context().newCDPSession(page);
  session.on('Page.frameNavigated', ({ frame }) => { if (!frame.parentId) open.clear(); });
  await session.send('Page.enable');
  await page.addInitScript(install);
}

/** Waits until no request is out and nothing has moved for a while. Says so if that never comes. */
export async function quiet(page, { held = () => 0 } = {}) {
  let last, same = 0;
  for (let turn = 0; turn < 1200; turn++) {
    const now = await page.evaluate(() => window.interaction?.places());
    same = now !== undefined && now === last && page.requestsOpen.size <= held() ? same + 1 : 0;
    if (same >= 6) return;
    last = now;
    await page.waitForTimeout(50);
  }
  throw Error(`the page never came to rest; still open: ${[...page.requestsOpen].map(request => new URL(request.url()).pathname).join(', ') || 'nothing, but something keeps moving'}`);
}

// ------------------------------------------------------------------ rules

/** 点得到: the rows that take no click at one of three points. `within` keeps to a part of the page. */
export async function missed(page, { within } = {}) {
  const rows = await page.evaluate(within => window.interaction.rows(within), within);
  const wrong = new Map();
  for (const { id, points } of rows) {
    // A row shows its buttons to a pointer over it, so there has to be one.
    const { x, y } = points[points.length >> 1];
    await page.mouse.move(x, y);
    await page.evaluate(([x, y]) => window.interaction.pointed(x, y), [x, y]);
    for (const { side, ...hit } of await page.evaluate(([id, points]) => points.flatMap(({ side, x, y }) => { const hit = window.interaction.hit(id, x, y); return hit ? [{ side, ...hit }] : []; }), [id, points])) {
      const key = `${hit.kind} ${side} ${hit.by}`;
      if (!wrong.has(key)) wrong.set(key, { ...hit, side, ids: new Set() });
      wrong.get(key).ids.add(id);
    }
  }
  await page.mouse.move(0, 0);
  return { checked: rows.length, wrong: [...wrong.values()].map(({ row, side, by, ids }) => `a click on the ${side} of ${row} meets ${by}${ids.size > 1 ? ` (${ids.size} rows)` : ''}`) };
}

/** Makes a phone of a page that was opened on a desktop, and of a phone a narrower one. */
export async function turn(page, { viewport: { width, height }, deviceScaleFactor }) {
  const session = page.emulation ??= await page.context().newCDPSession(page);
  await session.send('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor, mobile: true });
  await session.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  await page.waitForFunction(width => innerWidth === width && matchMedia('(pointer: coarse)').matches, width);
}

/** 手机热区: what is too small for a finger, each kind once. The page has to be on a phone. `within` keeps to a part of it. */
export async function small(page, { least = 40, within } = {}) {
  const { checked, wrong } = await page.evaluate(options => window.interaction.targets(options), { least, within, apart: SMALL.map(({ selector }) => selector) });
  const kinds = new Map();
  for (const { kind, says } of wrong) kinds.set(kind, [...kinds.get(kind) ?? [], says]);
  return { checked, wrong: [...kinds.values()].map(all => all[0] + (all.length > 1 ? ` (${all.length} of them)` : '')) };
}

/** What is cut off of the menus that are open; `open` is how many of them there should be. */
export async function cut(page, open = 1) {
  // It is placed by its size, which is known a moment after it is drawn.
  await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  const found = await page.evaluate(() => window.interaction.menus());
  return found.open === open ? found.wrong : [...found.wrong, `${found.open} menus are open, not ${open}`];
}

/** 不跳: does `act` while following `selector`; what is wrong with the way it went. */
export async function follow(page, selector, act, { limit = 8 } = {}) {
  await page.evaluate(selector => window.interaction.follow(selector), selector);
  await act();
  await quiet(page);
  const seen = await page.evaluate(() => window.interaction.followed());
  return jumps(seen, limit);
}
/** `seen`: the places it was at, in order. */
export function jumps(seen, limit = 8) {
  if (!seen.length) return ['it was never on show'];
  const wrong = [];
  for (const [axis, way] of [[0, 'sideways'], [1, 'up or down']]) {
    const at = seen.map(place => place[axis]), far = Math.max(...at.map(value => Math.abs(value - at[0])));
    if (far <= limit) continue;
    let back = false, high = at[0], low = at[0];
    // There and back again: it leaves a place by more than the limit, then returns by as much.
    let up = false, down = false;
    for (const value of at) {
      if (value > low + limit) up = true;
      if (value < high - limit) down = true;
      if (up && down) back = true;
      high = Math.max(high, value); low = Math.min(low, value);
    }
    wrong.push(`it goes ${way} by ${Math.round(far)}px${back ? ' and comes back' : ''}: ${at.map(Math.round).filter((value, index, all) => value !== all[index - 1]).slice(0, 8).join(' → ')}`);
  }
  return wrong;
}

/**
 * 不跳: what moved once it was there, while `load` gets its answers late.
 * Answers come in rounds: all that was asked for is held for `ms` and until the
 * page is at rest, then let go together. So what is compared is one rest with
 * the next, and a slow machine finds the same as a fast one.
 */
export async function shifted(page, load, { ms = 1000, limit = 8 } = {}) {
  // Only the first answer from an address is late, and waited for: the app asks some again every few seconds.
  page.polled = new Set();
  const held = [];
  const late = async route => {
    const request = route.request();
    if (request.method() === 'GET' && !page.polled.has(request.url())) {
      page.polled.add(request.url());
      await new Promise(go => held.push(go));
    }
    await route.fallback().catch(() => {});
  };
  await page.route(/\/api\//, late);
  try {
    await load();
    for (;;) {
      await Promise.all([quiet(page, { held: () => held.length }), held.length && page.waitForTimeout(ms)]);
      await page.evaluate(() => window.interaction.look());
      if (!held.length) break;
      for (const go of held.splice(0)) go();
    }
  } finally {
    for (const go of held.splice(0)) go();
    await page.unroute(/\/api\//, late);
    page.polled = undefined;
  }
  const moved = await page.evaluate(limit => window.interaction.looked(limit), limit);
  return moved.map(({ x, y, count, name }) => `${name}${count > 1 ? ` and ${count - 1} more` : ''} moved by ${[x && `${Math.abs(x)}px ${x > 0 ? 'right' : 'left'}`, y && `${Math.abs(y)}px ${y > 0 ? 'down' : 'up'}`].filter(Boolean).join(' and ')} after it was there`);
}

/** 焦点不丢: true if the focus is nowhere, once it has had its chance to be put back. */
export async function focusLost(page) {
  for (let turn = 0; turn < 20; turn++) {
    if (await page.evaluate(() => window.interaction.focus())) return false;
    await page.waitForTimeout(50);
  }
  return true;
}

/** 确认不大: does `act`, which asks something in place; what is wrong with the question. */
export async function asked(page, act, { limit = 200 } = {}) {
  await page.evaluate(() => { window.interaction.questions(); });
  await act();
  let found = [];
  for (let turn = 0; turn < 200 && !found.length; turn++) {
    await page.waitForTimeout(50);
    found = await page.evaluate(() => window.interaction.questions(true));
  }
  if (!found.length) return ['nothing was asked'];
  await quiet(page);
  return (await page.evaluate(() => window.interaction.questions(true))).flatMap(({ name, height, cancel }) => [
    ...(height > limit ? [`${name} is ${height}px high, more than ${limit}px`] : []),
    ...(cancel ? [] : [`${name} does not start on Cancel`]),
  ]);
}

/**
 * 反馈在被点处: presses `control` and holds the write it makes (`url`), which
 * never reaches the server. What was pressed or its row has to look busy, and
 * no other button may change its words.
 */
export async function feedback(page, control, url, { press = () => control.click() } = {}) {
  let held, arrived;
  const asked = new Promise(done => { arrived = done; });
  await page.route(url, route => { if (route.request().method() === 'GET') return route.fallback(); held ??= route; arrived(); });
  await control.scrollIntoViewIfNeeded();
  await control.evaluate(element => window.interaction.before(element));
  await press();
  let timer;
  const wrote = await Promise.race([asked.then(() => true), new Promise(done => { timer = setTimeout(done, 10000, false); })]);
  clearTimeout(timer);
  if (!wrote) return [`pressing it asked nothing of the server (${url})`];
  let state;
  for (let turn = 0; turn < 20; turn++) {
    state = await page.evaluate(() => window.interaction.after());
    if (state.busy) break;
    await page.waitForTimeout(50);
  }
  await held.abort().catch(() => {});
  await page.unroute(url);
  return [...(state.busy ? [] : [`${state.name} does not say it is busy, nor does its row`]), ...state.others.map(other => `another button changes its words: ${other}`)];
}

/**
 * 失败后回到真实状态: presses the box or switch `control` and answers its write
 * (`url`) with a 500. It has to end up as the server has it (`truth`), and the
 * page has to say once what did not happen, in more words than the server's
 * own. `kept`: the write went through and only its answer is a 500, so the box
 * keeps what was asked for and nothing is said to have failed.
 */
export async function restored(page, control, url, truth, { kept = false, retry } = {}) {
  const wrong = [], reason = 'disk is full (e2e)';
  const answer = async route => {
    if (route.request().method() === 'GET') return route.fallback();
    if (kept) await route.fetch();
    await route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ error: reason }) });
  };
  const before = await truth();
  if (await control.isChecked() !== before) return [`it does not show what the server holds (${before}) to begin with`];
  await page.route(url, answer);
  try {
    const answered = page.waitForResponse(response => response.request().method() !== 'GET' && response.status() === 500);
    await control.click();
    await answered;
    await quiet(page);
    const holds = await truth();
    if (holds !== (kept ? !before : before)) wrong.push(`the server holds ${holds}, which this check did not expect`);
    let shows;
    for (let turn = 0; turn < 20 && (shows = await control.isChecked()) !== holds; turn++) await page.waitForTimeout(50);
    if (shows !== holds) wrong.push(`it shows ${shows} after the 500, and the server holds ${holds}`);
    if (!await control.isEnabled()) wrong.push('it cannot be pressed again');
    // Said by InlineError, the server's own words are folded in it.
    const said = [...await page.evaluate(reason => window.interaction.said(reason), reason), ...await page.locator('.explained-error .explained-text').allInnerTexts()];
    if (said.length !== (kept ? 0 : 1)) wrong.push(`the failure is said ${said.length} times: ${said.join(' | ')}`);
    if (said.some(text => text.replace(reason, '').replace(/[\s:：.。]/g, '').length < 4)) wrong.push(`only the server's own words are shown: ${said.join(' | ')}`);
    if (retry && !kept && !await retry.count()) wrong.push('there is no way to try again beside it');
  } finally { await page.unroute(url, answer); }
  return wrong;
}

/**
 * 失败要退回: `act` on `control` while the server refuses the write (`url`) it
 * makes, or cannot be reached (`status` 0). One message near the control says
 * what was not done, with the original words folded in it and nowhere else;
 * the control then shows what the server has (`truth`), and the focus is kept.
 */
export async function refused(page, control, url, { act, read = element => element.value, truth, status = 500, error = 'e2e: refused for no known reason', reads = false, near } = {}) {
  let asked = 0;
  const refuse = route => {
    if (!reads && route.request().method() === 'GET') return route.fallback();
    asked++;
    return status ? route.fulfill({ status, json: { error } }) : route.abort('connectionrefused');
  };
  await page.route(url, refuse);
  const wrong = [], said = page.locator('.explained-error');
  try {
    await control.scrollIntoViewIfNeeded();
    await act(control);
    const came = await said.first().waitFor({ timeout: 10000 }).then(() => true, () => false);
    if (!asked) wrong.push(`it asked nothing of the server (${url})`);
    if (!came) return [...wrong, 'nothing says that it did not work'];
    await quiet(page);
    if (await said.count() !== 1) wrong.push(`it is said ${await said.count()} times`);
    const text = (await said.locator('.explained-text').first().innerText()).trim();
    if (!/^没能.+。/.test(text)) wrong.push(`it does not say what was not done: ${text}`);
    const original = said.locator('.explained-original').first();
    if (await original.evaluate(element => element.open)) wrong.push('the original words are not folded');
    // Folded text is not in innerText: whatever is found is another place that says it.
    if (status && await page.evaluate(error => document.body.innerText.includes(error), error)) wrong.push('the original words are shown as well');
    await original.locator('summary').click();
    if (status && (await original.locator('pre').innerText()).trim() !== error) wrong.push('the original words are not kept as they came');
    if (!(await original.locator('.copy-icon-button').isVisible())) wrong.push('the original words cannot be copied');
    const height = (await said.first().boundingBox()).height;
    if (height > 200) wrong.push(`it takes ${Math.round(height)}px, unfolded`);
    if (near && !(await page.locator(near).locator('.explained-error').count())) wrong.push(`it is not said in ${near}`);
    if (truth !== undefined) {
      const shown = await control.evaluate(read);
      if (shown !== truth) wrong.push(`the control shows ${shown}, the server has ${truth}`);
    }
    await original.locator('summary').click();
  } finally { await page.unroute(url, refuse); }
  return wrong;
}
