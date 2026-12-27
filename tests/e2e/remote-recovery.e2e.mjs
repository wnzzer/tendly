// What the person does when a ticket's machine fails under it, on two real
// gateways: the one that works is killed as by a power cut and started again.
// Its ticket says it was interrupted, and "Continue" or "Send out anew" in the
// window takes it from there, also while it waits to be accepted. Last, the
// pairing itself is ended. Nothing in the server's answers is changed.
//
// TENDLY_E2E_SHOTS=/some/dir also saves a picture of each step.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { until } from './harness.mjs';
import { BUSY, SIZES, commit, openPanel, openTicket, shoot, startRig } from './remote-rig.mjs';

let rig;
before(async () => { rig = await startRig(); }, { timeout: 60000 });
after(() => rig?.close());

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
/** At work there, killed in the middle of it, and up again. */
async function interrupted(title) {
  await rig.plan(title, { task: BUSY });
  const worker = await rig.worker(title);
  await rig.there.kill();
  await rig.settled(title, item => item.remote.reachable === false, 'to be out of reach');
  await rig.there.up();
  await rig.settled(title, item => item.remote.status === 'interrupted', 'to be interrupted', 60000);
  return worker;
}
const waiting = async () => (await rig.mine.api('/orchestrator/brains')).brains.find(brain => brain.session.id === rig.brain.id);

test('an interrupted ticket goes on when the person says so, and not before', async t => {
  const worker = await interrupted('Go on');
  const { id } = await rig.find('Go on');
  // What it is told to go on with; it may be reminded to report besides, as any worker is.
  const told = async () => (await rig.events(rig.theirs.api, worker.id)).filter(event => event.type === 'message' && event.role === 'user' && /was interrupted/.test(event.text)).length;
  for (const colorScheme of ['light', 'dark']) for (const [size, options] of Object.entries(SIZES)) {
    const page = await openPanel(t, rig, { ...options, colorScheme });
    await shoot(page, `interrupted-row-${size}-${colorScheme}`);
    const dialog = await openTicket(page, id);
    const actions = dialog.locator('[data-remote-actions]');
    await actions.getByRole('button', { name: '继续', exact: true }).waitFor();
    assert.ok(await actions.getByRole('button', { name: '重派…' }).isEnabled());
    await shoot(page, `interrupted-${size}-${colorScheme}`);
    await page.context().close();
  }
  assert.equal(await told(), 0, 'nothing goes on by itself');

  // The first try fails and says why, in the page's language; the second is held for a moment.
  // In the page itself: a route set in the browser at times leaves the fonts of new words loading, and no screenshot is taken.
  const answer = path => {
    const real = window.fetch;
    window.asked = 0;
    window.fetch = async (input, init) => {
      if (!String(input?.url ?? input).endsWith(path)) return real(input, init);
      if (!window.asked++) return new Response(JSON.stringify({ error: 'How the run stands changes just now. Look at the ticket again.' }), { status: 409, headers: { 'Content-Type': 'application/json' } });
      await new Promise(done => { window.letGo = done; });
      return real(input, init);
    };
  };
  let page, actions, go;
  for (const size of ['phone-390', 'desktop']) {
    await page?.context().close();
    page = await openPanel(t, rig, SIZES[size]);
    actions = (await openTicket(page, id)).locator('[data-remote-actions]');
    await page.evaluate(answer, `/api/orchestrator/tickets/${id}/continue`);
    go = actions.getByRole('button', { name: '继续', exact: true });
    await go.click();
    const refusal = page.locator('dialog.ticket-details[open] .inline-error[role="alert"]');
    await refusal.waitFor();
    assert.equal((await refusal.innerText()).trim(), '工单的状态刚刚变了，请看一眼最新状态再操作。');
    await refusal.scrollIntoViewIfNeeded();
    await shoot(page, `continue-failed-${size}-light`);
  }
  await go.click();
  const busy = actions.getByRole('button', { name: /正在继续/ });
  await busy.waitFor();
  await busy.click({ force: true, timeout: 1000 }).catch(() => {});
  assert.ok(await actions.getByRole('button', { name: '重派…' }).isDisabled());
  await shoot(page, 'continuing-desktop-light');
  await page.evaluate(() => window.letGo());
  await rig.settled('Go on', item => item.remote.status === 'finished' && !item.remote.continuing, 'to go on there');
  assert.equal(await page.evaluate(() => window.asked), 2, 'the one refused and the one held');
  assert.equal((await rig.find('Go on')).remote.session_id, worker.id, 'the same session goes on');
  assert.equal(await told(), 1, 'and is told once');
  await rig.deliver(rig.theirs.api, worker);
  await rig.settled('Go on', item => item.stage === 'delivered', 'to be delivered');
});

test('sent out anew to this machine, a late result of the old run stays out of the new work', async t => {
  const worker = await interrupted('Anew');
  const old = await rig.find('Anew');
  const page = await openPanel(t, rig);
  const actions = (await openTicket(page, old.id)).locator('[data-remote-actions]');
  await actions.getByRole('button', { name: '重派…' }).waitFor();
  // Cut off, the old session still commits and hands over: nobody here hears of it yet.
  rig.line.unplugged = true;
  await rig.theirs.api(`/sessions/${worker.id}/start`, {});
  await commit(worker.checkout_path, 'late.txt');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'ready', summary: 'A late result' });
  await until(async () => (await rig.theirs.api(`/sessions/${worker.id}/reports`)).reports.some(report => report.summary === 'A late result'), 20000, 'the late report');

  await actions.getByRole('button', { name: '重派…' }).click();
  await actions.locator('[data-anew-machine]').selectOption('');
  await actions.locator('[data-left-there]').waitFor();
  await actions.getByRole('button', { name: '确认重派' }).click();
  await rig.settled('Anew', item => !item.machine && item.session_id && item.session_id !== old.session_id && item.stage === 'running', 'to run here');
  const now = await rig.find('Anew');
  const local = await rig.mine.api(`/sessions/${now.session_id}`);
  rig.line.unplugged = false;
  await until(async () => !['running', 'starting'].includes((await rig.theirs.api(`/sessions/${worker.id}`)).status), 60000, 'the old session to stop');
  await new Promise(done => setTimeout(done, 3000));
  const after = await rig.find('Anew');
  assert.deepEqual([after.stage, after.session_id], ['running', now.session_id]);
  assert.ok(!existsSync(`${local.checkout_path}/late.txt`));
  const { reports } = await rig.mine.api(`/sessions/${now.session_id}/reports`);
  assert.ok(!reports.some(report => report.summary === 'A late result'));
  await rig.deliver(rig.mine.api, local);
  await rig.settled('Anew', item => item.stage === 'delivered', 'to be delivered');
  assert.doesNotMatch(git(rig.here.workspace, 'log', '--format=%s', after.checkout_branch), /late/);
});

test('sending out anew names the machines, their endpoints and what stays behind', async t => {
  const worker = await interrupted('Choose');
  await commit(worker.checkout_path, 'half.txt');
  await rig.settled('Choose', item => item.remote.head_there && item.remote.head_there !== item.remote.base, 'to say what it committed', 75000);
  const { id } = await rig.find('Choose');
  for (const colorScheme of ['light', 'dark']) for (const [size, options] of Object.entries(SIZES)) {
    const page = await openPanel(t, rig, { ...options, colorScheme });
    const dialog = await openTicket(page, id), actions = dialog.locator('[data-remote-actions]');
    await actions.getByRole('button', { name: '重派…' }).click();
    await until(async () => /Claude there/.test(await actions.locator('[data-anew-endpoint]').innerText()), 15000, 'the endpoints there');
    assert.equal(await actions.locator('[data-anew-machine]').inputValue(), rig.machine);
    assert.match(await actions.locator('[data-left-there]').innerText(), /提交/);
    await actions.locator('[data-left-there]').scrollIntoViewIfNeeded();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    await shoot(page, `anew-${size}-${colorScheme}`);
    await actions.locator('[data-anew-machine]').selectOption('');
    await until(async () => /Claude here/.test(await actions.locator('[data-anew-endpoint]').innerText()), 5000, 'the endpoints here');
  }
  await rig.mine.api(`/orchestrator/tickets/${id}/cancel`, {});
});

test('waiting for the person is counted alike before and after the panel is opened', async t => {
  const count = async () => (await waiting()).waiting;
  await until(async () => !(await count()), 20000, 'nothing to wait');
  await interrupted('Counted');
  assert.equal(await count(), 1, JSON.stringify(await waiting()));
  const { id } = await rig.find('Counted');
  const page = await openPanel(t, rig);
  await openTicket(page, id);
  assert.equal(await count(), 1);
  await rig.mine.api(`/orchestrator/tickets/${id}/cancel`, {});
  await until(async () => !(await count()), 20000, 'it to be settled');
});

test('a ticket cancelled while its machine is away is cancelled there once it is back', async () => {
  await rig.plan('Away', { task: BUSY });
  const worker = await rig.worker('Away');
  await rig.there.kill();
  await rig.settled('Away', item => item.remote.reachable === false, 'to be out of reach');
  await rig.mine.api(`/orchestrator/tickets/${(await rig.find('Away')).id}/cancel`, {});
  assert.equal((await rig.find('Away')).stage, 'cancelled');
  assert.ok(existsSync(worker.checkout_path));
  await rig.there.up();
  await until(() => !existsSync(worker.checkout_path), 90000, 'its worktree there to go');
  assert.ok(!['running', 'starting'].includes((await rig.theirs.api(`/sessions/${worker.id}`)).status));
});

test('code that cannot be taken says why on the row, and which files in the details', async t => {
  await rig.plan('Case');
  const worker = await rig.worker('Case', 'finished');
  // Both names in one commit, also where the disk keeps only one of them.
  const there = worker.checkout_path;
  await commit(there, 'Case.txt');
  const blob = git(there, 'rev-parse', 'HEAD:Case.txt');
  git(there, 'config', 'core.ignorecase', 'false');
  git(there, 'update-index', '--add', '--cacheinfo', `100644,${blob},case.txt`);
  git(there, '-c', 'user.name=e2e', '-c', 'user.email=e2e@example.invalid', 'commit', '-qm', 'Add case.txt');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'ready', summary: 'Both are there' });
  // Told so, it only ends its turn.
  await rig.settled('Case', item => item.remote.code_refused && item.remote.status === 'finished' && item.stall, 'to be refused and rest', 60000);
  const { id } = await rig.find('Case');
  for (const [size, options] of Object.entries(SIZES)) {
    const page = await openPanel(t, rig, options);
    const note = page.locator(`.orch-drawer [data-ticket="${id}"] + .tr-note`);
    await note.waitFor();
    assert.match(await note.innerText(), /^代码没能取回：文件名只有大小写不同/);
    await note.scrollIntoViewIfNeeded();
    await shoot(page, `code-refused-row-${size}`);
    const dialog = await openTicket(page, id), why = dialog.locator('[data-code-refused]');
    assert.match(await why.innerText(), /代码没能取回：文件名只有大小写不同\s+Case\.txt ↔ case\.txt/);
    assert.match(await dialog.locator('.td-ago').innerText(), /最后进展：刚刚|最后进展 [1-9]\d* 分钟前/);
    await why.scrollIntoViewIfNeeded();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
    await shoot(page, `code-refused-details-${size}`);
  }
  await rig.mine.api(`/orchestrator/tickets/${id}/cancel`, {});
});

/** Handed over there and waiting to be accepted by the person here. */
async function handedOver(title) {
  await rig.plan(title, { acceptance: [{ label: 'Read by the person', kind: 'person' }] });
  const worker = await rig.worker(title, 'finished');
  await rig.deliver(rig.theirs.api, worker);
  await rig.settled(title, item => item.stage === 'review', 'to wait for the person');
  return worker;
}

test('a rework cut off while the ticket waits for acceptance goes on when the person says so', async t => {
  const worker = await handedOver('Rework');
  const { id } = await rig.find('Rework');
  await rig.tool(rig.mine.api, rig.brain.id, 'tendly_session', { action: 'message', session_id: id, text: `Mend it. ${BUSY}` });
  await rig.settled('Rework', item => item.remote.status === 'running', 'to be worked on again');
  const page = await openPanel(t, rig);
  const dialog = await openTicket(page, id), actions = dialog.locator('[data-remote-actions]');
  await dialog.locator('[data-there]').waitFor();
  assert.equal(await actions.count(), 0, 'nothing to decide while it works');
  await rig.there.kill();
  await rig.settled('Rework', item => item.remote.reachable === false, 'to be out of reach');
  await rig.there.up();
  await rig.settled('Rework', item => item.remote.status === 'interrupted', 'to be interrupted', 60000);
  assert.equal((await rig.find('Rework')).stage, 'review');
  await actions.getByRole('button', { name: '重派…' }).waitFor();
  await shoot(page, 'review-interrupted-desktop-light');
  await actions.getByRole('button', { name: '继续', exact: true }).click();
  await rig.settled('Rework', item => item.remote.status === 'finished' && !item.remote.continuing, 'to go on there');
  assert.equal((await rig.find('Rework')).remote.session_id, worker.id);
  await rig.deliver(rig.theirs.api, worker, 'mended.txt', 'Mended');
  await rig.settled('Rework', item => item.delivery_report?.summary === 'Mended', 'to be handed over again');
  await rig.mine.api(`/orchestrator/tickets/${id}/cancel`, {});
});

// The last one: the two machines are not paired after it.
test('once the pairing is ended, a ticket at work and one to be accepted say so in the page\'s language, and go on here', async t => {
  await handedOver('To accept');
  await rig.plan('At work');
  const worker = await rig.worker('At work', 'finished');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'progress', summary: 'Half way through', detail: 'The export is next.' });
  await rig.settled('At work', item => item.last_report?.summary === 'Half way through', 'to report');
  await rig.mine.api(`/peers/${rig.machine}`, undefined, 'DELETE');
  await rig.settled('To accept', item => item.remote.status === 'lost', 'to be lost');
  await rig.settled('At work', item => item.remote.status === 'lost' && item.stall, 'to be lost and held up');
  const reason = (await rig.find('At work')).remote.problem;
  assert.match(reason, /[a-z]{3}/, 'the server says why in English');
  const reports = { 'To accept': 'The total is right', 'At work': 'Half way through' };
  for (const colorScheme of ['light', 'dark']) for (const [size, options] of Object.entries(SIZES)) {
    const page = await openPanel(t, rig, { ...options, colorScheme });
    for (const [title, report] of Object.entries(reports)) {
      const dialog = await openTicket(page, (await rig.find(title)).id);
      const actions = dialog.locator('[data-remote-actions]');
      await actions.getByRole('button', { name: '重派…' }).waitFor();
      assert.deepEqual(await actions.locator('button').allInnerTexts(), ['重派…', '取消工单'], title);
      // All of the page, with everything that folds unfolded.
      for (const more of await dialog.locator('button[aria-expanded="false"].td-more').all()) await more.click();
      await dialog.locator('details').evaluateAll(all => all.forEach(one => { one.open = true; }));
      const text = await dialog.innerText();
      assert.ok(text.includes(report), `${title}: ${text}`);
      assert.ok(!text.includes(reason), `${title}: ${text}`);
      assert.doesNotMatch(text, /paired|Noted by Tendly|restart|does not know/i, title);
      assert.match(text, /失联/, title);
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth > innerWidth), false);
      await shoot(page, `unpaired-${title === 'At work' ? 'running' : 'review'}-${size}-${colorScheme}`);
      await page.keyboard.press('Escape');
      await dialog.waitFor({ state: 'hidden' });
    }
  }
  const { id, session_id } = await rig.find('To accept');
  const page = await openPanel(t, rig);
  const actions = (await openTicket(page, id)).locator('[data-remote-actions]');
  await actions.getByRole('button', { name: '重派…' }).click();
  await actions.locator('[data-anew-machine]').selectOption('');
  await actions.getByRole('button', { name: '确认重派' }).click();
  await rig.settled('To accept', item => !item.machine && item.session_id && item.session_id !== session_id && item.stage === 'running', 'to run here');
  const local = await rig.mine.api(`/sessions/${(await rig.find('To accept')).session_id}`);
  assert.ok(existsSync(`${local.checkout_path}/total.txt`), 'what was fetched is gone on from');
});
