// What waits for the person is laid out in one place at a time: beside the
// conversation while the ticket panel is open, above it only while that is
// shut. The number is the same at the top, in the panel and in the sidebar, it
// leads to each item in turn, and nothing that waits goes missing because
// something is folded, narrowed or scrolled out of view.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { after, before, test } from 'node:test';
import { endpointFor, openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const ACCEPT = /\/api\/orchestrator\/tickets\/[^/]+\/accept$/;
const TOTAL = 12;
const QUESTION = 'Which way should it go? The first keeps the old names and is quick; the second renames them everywhere, which takes a day and touches the documents as well. THE-END-OF-THE-QUESTION';

let gateway, browser, brain, plans;
const PHONE = { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 };

before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  gateway = await startGateway();
  browser = await openBrowser(gateway);
  const { api } = browser;
  const claude = await endpointFor(api, 'claude_code');
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const second = join(gateway.home, 'second');
  await mkdir(second);
  await api('/workspaces', { name: 'Second', root_path: second });
  brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  // Nothing waits yet: that is said, and no number is shown anywhere.
  for (const [name, options] of Object.entries({ desktop: {}, phone: PHONE })) {
    for (const colorScheme of ['light', 'dark']) {
      const page = await open({ ...options, colorScheme });
      await page.getByText('没有等你处理的事').first().waitFor();
      assert.equal(await page.locator('.att-toggle, .sa-count').count(), 0);
      await shoot(page, `none-${name}-${colorScheme}`);
      await page.context().close();
    }
  }

  const say = (session, content, target = { kind: 'session', id: session }) =>
    api(`/sessions/${session}/conversation/message`, { id: randomUUID(), content, target_ref: target });
  const call = (name, args) => `tendly-call ${JSON.stringify({ name, arguments: args })}`;
  const all = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? [];
  const plan = async (title, keys) => {
    await say(brain.id, call('tendly_ticket', { action: 'plan', title, tickets: keys.map((key, index) => ({
      key, title: `Conclusion ${key}`, task: 'Look into it', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'conclusion',
      workspace: index % 2 ? 'Second' : 'E2E', acceptance: [{ label: 'Read by the person', kind: 'person' }],
    })) }));
    let id;
    await until(async () => (id = (await all()).find(view => view.requirement.title === title)?.requirement.id), 20000, `the plan ${title}`);
    return id;
  };
  // Ten tickets of two requirements, a plan to approve and a command of the super agent's own.
  plans = { first: await plan('First', ['F1', 'F2', 'F3', 'F4', 'F5']), second: await plan('Second', ['S1', 'S2', 'S3', 'S4', 'S5']), draft: await plan('Draft', ['D1', 'D2']) };
  await api(`/orchestrator/requirements/${plans.first}/approve`, null);
  await api(`/orchestrator/requirements/${plans.second}/approve`, null);
  const report = key => /[12]$/.test(key)
    ? { state: 'ready', summary: `${key} is done` }
    : /3$/.test(key)
      ? { state: 'waiting', summary: 'Two ways', question: QUESTION, options: ['One', 'Two'] }
      : { state: 'blocked', summary: `${key} cannot go on: the account it needs is not there` };
  const told = new Set();
  await until(async () => {
    const tickets = (await all()).flatMap(view => view.tickets).filter(ticket => ticket.stage !== 'draft');
    for (const ticket of tickets)
      if (!told.has(ticket.id) && ticket.stage === 'running' && ticket.session_id && ticket.activity === 'idle') {
        told.add(ticket.id);
        // One asks to run a command nobody may allow but the person.
        await say(ticket.session_id, ticket.key === 'F4' ? 'danger' : call('tendly_report', report(ticket.key)), { kind: 'ticket', id: ticket.id });
      }
    return tickets.length === 10 && tickets.every(ticket => ticket.stage === 'review' || ticket.approvals?.length || ['waiting', 'blocked'].includes(ticket.last_report?.state));
  }, 120000, 'ten tickets to wait for the person');
  await say(brain.id, 'approve');
  await until(async () => (await summary()).approvals?.length === 1, 20000, 'the super agent to ask');
}, { timeout: 180000 });
after(async () => { await browser?.close(); await gateway?.stop(); });

const summary = async () => (await browser.api('/orchestrator/brains')).brains.find(item => item.session.id === brain.id);
async function open(options = {}) {
  const context = await browser.browser.newContext({ viewport: { width: 1600, height: 1000 }, locale: 'zh-CN', ...options });
  await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
  const page = await context.newPage();
  await page.goto(gateway.base);
  return page;
}
async function look(t, options) {
  const page = await open(options);
  t.after(() => page.context().close());
  await page.locator('.att-toggle').waitFor();
  await until(async () => await number(page) === TOTAL, 10000, `the top to say ${TOTAL}`);
  return page;
}
async function shoot(page, name) {
  if (!SHOTS) return;
  await page.waitForTimeout(500);
  await page.screenshot({ path: join(SHOTS, `${name}.png`) });
}
const number = async page => Number(await page.locator('.att-toggle-count').innerText());
/** Entries of the list above the conversation. */
const above = page => page.locator('.orch-att .att-row, .orch-att .orch-permission');
/** What has the focus, as one of the things that wait, and whether it is in view in the panel. */
const focused = page => page.evaluate(() => {
  const at = document.activeElement;
  const item = at?.closest('.orch-drawer [data-ticket], .orch-drawer [data-requirement], .orch-drawer [data-approval]');
  const scroll = document.querySelector('.drawer-scroll')?.getBoundingClientRect();
  const box = at?.getBoundingClientRect();
  return {
    item: item && (item.dataset.ticket ?? item.dataset.approval ?? item.dataset.requirement),
    seen: !!scroll && !!box && box.height > 0 && box.top >= scroll.top - 1 && box.bottom <= scroll.bottom + 1,
  };
});
const menu = async (page, name) => {
  await page.locator('.dh-menu > button').click();
  await page.locator('.dh-menu-list').getByRole('menuitemradio', { name }).click();
};

test('with the panel open they are listed there only, and all three numbers agree', async t => {
  const page = await look(t);
  await page.locator('.orch-drawer [data-ticket]').first().waitFor();
  // As after a visit with the list open: the choice is remembered, the panel still comes first.
  await page.evaluate(() => localStorage.setItem('tendly.orchestrator.waiting-open', '1'));
  await page.reload();
  await until(async () => await page.locator('.att-toggle-count').count() && await number(page) === TOTAL, 10000, 'the page again');
  await shoot(page, 'twelve-panel-open-light');
  assert.equal(await above(page).count(), 0, 'nothing is listed a second time above the conversation');
  assert.equal(await page.locator('.att-peek').count(), 0, 'the line is the number alone');
  await until(async () => (await page.locator('.sa-brain .sa-count').innerText()).trim() === String(TOTAL), 10000, 'the sidebar to say the same');
  await page.locator('.dh-menu > button').click();
  assert.match(await page.locator('.dh-menu-list').getByRole('menuitemradio', { name: /^等你/ }).innerText(), new RegExp(`${TOTAL}\\s*$`));
  await page.locator('.dh-menu > button').click();
  // The panel narrowed to them has as many entries as the number says.
  await menu(page, /^等你/);
  const rows = await page.locator('.orch-drawer [data-ticket]').count();
  const drafts = await page.locator('.orch-drawer .gh-approve').count();
  assert.equal(rows + drafts + await page.locator('.orch-drawer .drawer-permission.own').count(), TOTAL);
});

test('the number leads to each of them in turn, folded or filtered away as they may be', async t => {
  const page = await look(t);
  const accepted = [];
  page.on('request', request => ACCEPT.test(request.url()) && accepted.push(request.url()));
  await page.locator('.orch-drawer .gh', { hasText: 'Second' }).click();
  await page.locator('.orch-drawer [data-ticket]').nth(5).waitFor({ state: 'detached' });
  assert.equal((await page.locator('.orch-drawer .gh', { hasText: 'Second' }).locator('.gh-wait').innerText()).trim(), '5', 'a folded requirement says how many wait in it');
  await shoot(page, 'folded-light');
  await menu(page, /^运行/);
  const seen = [];
  for (let step = 0; step < TOTAL; step++) {
    await page.locator('.att-toggle').click();
    await until(async () => { const { item, seen: shown } = await focused(page); return item && shown && item !== seen.at(-1); }, 3000, `item ${step + 1} to be shown and focused`);
    seen.push((await focused(page)).item);
    if (step === 1) await shoot(page, 'jumped-light');
  }
  assert.equal(new Set(seen).size, TOTAL, 'each of them once');
  await page.locator('.att-toggle').click();
  await until(async () => (await focused(page)).item === seen[0], 3000, 'the first again');
  // The keyboard goes the same way.
  await page.keyboard.press('Alt+ArrowDown');
  await until(async () => (await focused(page)).item === seen[1], 3000, 'the second by the keyboard');
  await page.keyboard.press('Alt+ArrowUp');
  await until(async () => (await focused(page)).item === seen[0], 3000, 'and back');
  // A workspace the panel is narrowed to does not hide one either.
  await menu(page, 'Second');
  assert.equal(await number(page), TOTAL);
  for (const item of [seen[1], seen[2]]) {
    await page.locator('.att-toggle').click();
    await until(async () => (await focused(page)).item === item, 3000, 'one of another workspace');
  }
  // A question is there in full, and no list accepts by itself.
  await page.locator('.orch-drawer .tr-note', { hasText: 'THE-END-OF-THE-QUESTION' }).first().waitFor();
  assert.ok(await page.locator('.orch-drawer .tr-note', { hasText: 'THE-END-OF-THE-QUESTION' }).first().evaluate(note => note.scrollHeight <= note.clientHeight + 1 && note.scrollWidth <= note.clientWidth + 1), 'the question is not cut');
  await page.locator('.orch-drawer [data-action="accept"]').first().click();
  await page.locator('dialog[open]').waitFor();
  assert.deepEqual(accepted, []);
});

test('with the panel shut they are listed above, and it shows that there are more', async t => {
  const page = await look(t);
  await page.locator('.dh-close').click();
  await page.locator('.orch-drawer').waitFor({ state: 'detached' });
  if (!await above(page).count()) await page.locator('.att-toggle').click();
  await above(page).first().waitFor();
  assert.equal(await above(page).count(), TOTAL);
  assert.equal(await number(page), TOTAL);
  await shoot(page, 'twelve-panel-shut-light');
  const more = page.locator('.att-more');
  await more.waitFor();
  const below = () => page.evaluate(() => {
    const scroll = document.querySelector('.att-scroll').getBoundingClientRect();
    return [...document.querySelectorAll('.att-scroll .att-row, .att-scroll .orch-permission')].filter(row => row.getBoundingClientRect().bottom > scroll.bottom + 1).length;
  });
  assert.ok(await below() > 0);
  assert.match(await more.innerText(), new RegExp(`${await below()}`), 'it says how many are below');
  for (let step = 0; step < TOTAL && await more.count(); step++) { await more.click(); await page.waitForTimeout(150); }
  assert.equal(await more.count(), 0, 'at the end nothing says there is more');
  assert.equal(await below(), 0);
  await shoot(page, 'twelve-panel-shut-end-light');
  // What was being written goes along when the panel opens, and back.
  const row = page.locator('.att-row', { hasText: 'F3' });
  await row.locator('[data-action="answer"]').click();
  await page.locator('.orch-att form.inline input').fill('Half a sentence');
  await page.locator('.orch-quiet').click();
  await page.locator('.orch-drawer form.inline input').waitFor();
  assert.equal(await above(page).count(), 0);
  assert.equal(await page.locator('.orch-drawer form.inline input').inputValue(), 'Half a sentence');
  await page.locator('.dh-close').click();
  assert.equal(await page.locator('.orch-att form.inline input').inputValue(), 'Half a sentence');
});

test('a requirement folds with the shared motion, and without any for who asked for less', async t => {
  const played = async page => {
    await page.locator('.orch-drawer [data-ticket]').first().waitFor();
    await page.waitForTimeout(700);
    await page.evaluate(() => {
      // The motion each part is given as it goes or comes; its events may be late on a busy machine.
      window.played = [];
      const note = element => element.classList && /fold-(enter|leave)-active/.test(element.className) && window.played.push(getComputedStyle(element).animationName);
      new MutationObserver(changes => {
        for (const change of changes) change.type === 'attributes' ? note(change.target) : change.addedNodes.forEach(note);
      }).observe(document.querySelector('.drawer-scroll'), { subtree: true, childList: true, attributes: true, attributeFilter: ['class'] });
    });
    const head = page.locator('.orch-drawer .gh', { hasText: 'First' });
    const group = page.locator(`[data-requirement="${plans.first}"]`);
    await head.click();
    await group.locator('[data-ticket]').first().waitFor({ state: 'detached' });
    const folded = await page.evaluate(() => window.played.splice(0));
    assert.equal(await head.evaluate(element => element === document.activeElement), true, 'the focus stays on the heading');
    await head.click();
    await group.locator('[data-ticket]').first().waitFor();
    await page.waitForTimeout(400);
    // Twice at once: it ends as it was, with one copy of each row.
    const opened = await page.evaluate(() => window.played.splice(0));
    await head.evaluate(element => { element.click(); setTimeout(() => element.click(), 40); });
    await page.waitForTimeout(500);
    assert.equal(await group.locator('[data-ticket]').count(), 5);
    return { folded: [...new Set(folded)], opened: [...new Set(opened)] };
  };
  const moving = await played(await look(t));
  assert.deepEqual(moving, { folded: ['row-leave'], opened: ['reveal'] });
  const still = await played(await look(t, { reducedMotion: 'reduce' }));
  assert.deepEqual(still, { folded: ['none'], opened: ['none'] });
});

test('on a phone the list opens above, and the sheet takes it over', async t => {
  for (const colorScheme of ['light', 'dark']) {
    const page = await look(t, { ...PHONE, colorScheme });
    assert.equal(await page.locator('.orch-drawer').count(), 0);
    if (!await above(page).count()) await page.locator('.att-toggle').tap();
    await above(page).first().waitFor();
    await shoot(page, `twelve-phone-${colorScheme}`);
    await page.locator('.att-more').waitFor();
    assert.ok((await page.locator('.att-more').boundingBox()).height >= 40, 'it can be hit with a finger');
    assert.equal(await above(page).count(), TOTAL);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    await page.locator('.orch-sheet-handle').tap();
    await page.locator('.orch-drawer [data-ticket]').first().waitFor();
    assert.equal(await above(page).count(), 0);
    assert.equal(await number(page), TOTAL);
    await shoot(page, `twelve-phone-sheet-${colorScheme}`);
  }
});

test('dark, on a desktop', { skip: !SHOTS }, async t => {
  const page = await look(t, { colorScheme: 'dark' });
  await shoot(page, 'twelve-panel-open-dark');
  await page.locator('.dh-close').click();
  if (!await above(page).count()) await page.locator('.att-toggle').click();
  await above(page).first().waitFor();
  await shoot(page, 'twelve-panel-shut-dark');
});
